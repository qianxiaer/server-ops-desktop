<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { Box, Copy, FileText, MoreHorizontal, Play, Plus, RefreshCw, RotateCw, ShieldCheck, Terminal, Trash2 } from 'lucide-vue-next'
import type {
  CommandExecResult,
  DockerContainer,
  OpsAuditLog,
  QuickCommand,
  ServerConfig,
  SystemdService,
} from '../api/tauri'
import { api } from '../api/tauri'
import ContextMenu, { menuAnchorFromEvent, type ContextMenuItem } from '../components/ContextMenu.vue'
import { copyToClipboard } from '../utils/clipboard'
import { formatDateTime } from '../utils/format'

const props = defineProps<{
  servers: ServerConfig[]
  visible?: boolean
  lockedServerId?: number | null
}>()

const emit = defineEmits<{
  (e: 'navigate', tab: 'docker'): void
}>()

const targetId = ref<number | null>(null)
const subTab = ref<'systemd' | 'docker' | 'commands' | 'audit'>('systemd')
const searchKey = ref('')
const loading = ref(false)
const errMsg = ref('')

const services = ref<SystemdService[]>([])
const dockerAvailable = ref(true)
const containers = ref<DockerContainer[]>([])
const quickCmds = ref<QuickCommand[]>([])
const auditLogs = ref<OpsAuditLog[]>([])

const customCmd = ref('')
const cmdOutput = ref<CommandExecResult | null>(null)
const logModalTitle = ref('')
const logModalText = ref('')
const showLogModal = ref(false)

const showNewCmdModal = ref(false)
const newCmdForm = ref({ name: '', category: '自定义', command: '', requireConfirm: true })

watch(
  () => [props.servers, props.lockedServerId] as const,
  ([list, locked]) => {
    if (locked && list.some((s) => s.id === locked)) {
      if (targetId.value !== locked) targetId.value = locked
      return
    }
    if (list.length > 0 && (!targetId.value || !list.some((s) => s.id === targetId.value))) {
      targetId.value = list[0].id
    }
  },
  { immediate: true }
)

const filteredServices = computed(() => {
  const q = searchKey.value.trim().toLowerCase()
  if (!q) return services.value
  return services.value.filter(
    (s) => s.unit.toLowerCase().includes(q) || s.description.toLowerCase().includes(q)
  )
})

let loadSeq = 0
const systemdCache = new Map<number, SystemdService[]>()
const dockerCache = new Map<number, { dockerAvailable: boolean; containers: DockerContainer[] }>()

async function refreshTab(force = true) {
  errMsg.value = ''
  if (subTab.value === 'commands') {
    quickCmds.value = await api.listQuickCommands()
    return
  }
  if (subTab.value === 'audit') {
    auditLogs.value = await api.listAuditLogs(80)
    return
  }
  if (!targetId.value) return
  const sid = targetId.value
  const tab = subTab.value
  if (tab === 'systemd' && !force && systemdCache.has(sid)) {
    ++loadSeq
    services.value = systemdCache.get(sid)!
    loading.value = false
    return
  }
  if (tab === 'docker' && !force && dockerCache.has(sid)) {
    ++loadSeq
    const cached = dockerCache.get(sid)!
    dockerAvailable.value = cached.dockerAvailable
    containers.value = cached.containers
    loading.value = false
    return
  }
  const seq = ++loadSeq
  loading.value = true
  try {
    if (tab === 'systemd') {
      const list = await api.listSystemdServices(sid)
      if (seq !== loadSeq) return
      systemdCache.set(sid, list)
      services.value = list
    } else if (tab === 'docker') {
      const res = await api.listDockerContainers(sid)
      if (seq !== loadSeq) return
      dockerCache.set(sid, { dockerAvailable: res.dockerAvailable, containers: res.containers })
      dockerAvailable.value = res.dockerAvailable
      containers.value = res.containers
    }
  } catch (e) {
    if (seq !== loadSeq) return
    errMsg.value = String(e)
  } finally {
    if (seq === loadSeq) loading.value = false
  }
}

watch(
  [targetId, subTab],
  () => {
    void refreshTab(false)
  },
  { immediate: true }
)

async function restartService(unit: string) {
  if (!targetId.value) return
  if (!confirm(`确定重启服务 ${unit} 吗？`)) return
  loading.value = true
  errMsg.value = ''
  try {
    const res = await api.restartSystemdService(targetId.value, unit)
    logModalTitle.value = `重启 ${unit} 结果 (exit=${res.exitCode})`
    logModalText.value = res.stdout || res.stderr || '执行成功，无输出'
    showLogModal.value = true
    await refreshTab()
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    loading.value = false
  }
}

async function viewServiceLogs(unit: string) {
  if (!targetId.value) return
  loading.value = true
  try {
    const res = await api.getSystemdLogs(targetId.value, unit, 120)
    logModalTitle.value = `${unit} 最近日志`
    logModalText.value = res.stdout || res.stderr || '(暂无日志)'
    showLogModal.value = true
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    loading.value = false
  }
}

async function restartContainer(c: DockerContainer) {
  if (!targetId.value) return
  if (!confirm(`确定重启容器 ${c.name} (${c.id}) 吗？`)) return
  loading.value = true
  try {
    const res = await api.restartDockerContainer(targetId.value, c.id)
    logModalTitle.value = `重启容器 ${c.name} (exit=${res.exitCode})`
    logModalText.value = res.stdout || res.stderr || '已重启'
    showLogModal.value = true
    await refreshTab()
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    loading.value = false
  }
}

async function viewContainerLogs(c: DockerContainer) {
  if (!targetId.value) return
  loading.value = true
  try {
    const res = await api.getDockerLogs(targetId.value, c.id, 120)
    logModalTitle.value = `容器 ${c.name} 日志`
    logModalText.value = res.stdout || res.stderr || '(暂无日志)'
    showLogModal.value = true
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    loading.value = false
  }
}

async function runQuick(cmd: QuickCommand) {
  if (!targetId.value) return
  if (cmd.requireConfirm && !confirm(`确认在目标服务器执行命令？\n${cmd.command}`)) return
  loading.value = true
  errMsg.value = ''
  try {
    cmdOutput.value = await api.executeOpsCommand(targetId.value, cmd.command, 'manual')
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    loading.value = false
  }
}

async function runCustom() {
  if (!targetId.value || !customCmd.value.trim()) return
  if (!confirm(`确认执行以下命令？\n${customCmd.value}`)) return
  loading.value = true
  errMsg.value = ''
  try {
    cmdOutput.value = await api.executeOpsCommand(targetId.value, customCmd.value, 'manual')
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    loading.value = false
  }
}

async function addQuickCmd() {
  errMsg.value = ''
  try {
    await api.saveQuickCommand(newCmdForm.value)
    showNewCmdModal.value = false
    newCmdForm.value = { name: '', category: '自定义', command: '', requireConfirm: true }
    quickCmds.value = await api.listQuickCommands()
  } catch (e) {
    errMsg.value = String(e)
  }
}

async function deleteQuick(id: number) {
  await api.deleteQuickCommand(id)
  quickCmds.value = await api.listQuickCommands()
}

const ctxMenu = ref<{
  open: boolean
  x: number
  y: number
  title: string
  items: ContextMenuItem[]
}>({
  open: false,
  x: 0,
  y: 0,
  title: '',
  items: [],
})

function openServiceMenu(svc: SystemdService, ev: MouseEvent, fromButton = false) {
  const pos = fromButton ? menuAnchorFromEvent(ev) : { x: ev.clientX, y: ev.clientY }
  ctxMenu.value = {
    open: true,
    x: pos.x,
    y: pos.y,
    title: svc.unit,
    items: [
      { label: '查看最近日志', icon: FileText, action: () => viewServiceLogs(svc.unit) },
      { label: '重启服务', icon: RotateCw, action: () => restartService(svc.unit) },
      { divider: true },
      { label: '复制 Unit 名称', icon: Copy, action: () => void copyToClipboard(svc.unit) },
    ],
  }
}

function openLegacyContainerMenu(c: DockerContainer, ev: MouseEvent, fromButton = false) {
  const pos = fromButton ? menuAnchorFromEvent(ev) : { x: ev.clientX, y: ev.clientY }
  ctxMenu.value = {
    open: true,
    x: pos.x,
    y: pos.y,
    title: c.name,
    items: [
      { label: '查看最近日志', icon: FileText, action: () => viewContainerLogs(c) },
      { label: '重启容器', icon: RotateCw, action: () => restartContainer(c) },
      { divider: true },
      { label: '复制容器名称', icon: Copy, action: () => void copyToClipboard(c.name) },
      { label: '复制容器 ID', icon: Copy, action: () => void copyToClipboard(c.id) },
    ],
  }
}
</script>

<template>
  <div class="ops-page">
    <div class="toolbar">
      <div>
        <h2 class="page-title">日常运维接管台</h2>
        <div class="page-sub">
          <ShieldCheck :size="13" style="color: var(--ok); vertical-align: -2px" />
          已启用宝塔安全护栏：自动拦截防火墙、Fail2Ban 与面板目录改动，仅接管服务/容器与巡检。
        </div>
      </div>
      <div class="controls">
        <select v-if="!lockedServerId" v-model="targetId" style="min-width: 210px">
          <option v-if="servers.length === 0" :value="null">暂无可选节点</option>
          <option v-for="s in servers" :key="s.id" :value="s.id">{{ s.name }} ({{ s.host }})</option>
        </select>
        <button class="btn" :disabled="loading" @click="refreshTab(true)">
          <RefreshCw :size="14" /> 刷新
        </button>
      </div>
    </div>

    <div class="tabs-bar">
      <button class="btn" :class="{ 'btn-primary': subTab === 'systemd' }" @click="subTab = 'systemd'">
        Systemd 服务
      </button>
      <button class="btn" :class="{ 'btn-primary': subTab === 'docker' }" @click="subTab = 'docker'">
        <Box :size="14" /> Docker 容器
      </button>
      <button class="btn" :class="{ 'btn-primary': subTab === 'commands' }" @click="subTab = 'commands'">
        <Terminal :size="14" /> 快捷巡检与命令
      </button>
      <button class="btn" :class="{ 'btn-primary': subTab === 'audit' }" @click="subTab = 'audit'">
        操作审计日志
      </button>
    </div>

    <div v-if="errMsg" class="card err-banner">{{ errMsg }}</div>

    <!-- Systemd -->
    <div v-if="subTab === 'systemd'" class="card panel">
      <div class="panel-head">
        <span>Systemd 服务列表 ({{ filteredServices.length }})</span>
        <input v-model="searchKey" placeholder="搜索服务名或描述..." style="width: 240px" />
      </div>
      <table class="tbl">
        <thead>
          <tr>
            <th>Unit 名称</th>
            <th>状态</th>
            <th>子状态</th>
            <th>描述</th>
            <th style="text-align: right">操作</th>
          </tr>
        </thead>
        <tbody>
          <tr v-if="filteredServices.length === 0">
            <td colspan="5" class="empty-cell">{{ loading ? '正在通过 SSH 读取服务列表...' : '暂无数据' }}</td>
          </tr>
          <tr v-for="svc in filteredServices" :key="svc.unit" @contextmenu.prevent="openServiceMenu(svc, $event)">
            <td class="mono">{{ svc.unit }}</td>
            <td>
              <span class="badge" :class="svc.active === 'active' ? 'badge-ok' : 'badge-warn'">
                {{ svc.active }}
              </span>
            </td>
            <td class="mono">{{ svc.sub }}</td>
            <td class="sub">{{ svc.description }}</td>
            <td style="text-align: right">
              <div class="row-actions">
                <button class="btn btn-sm" @click="viewServiceLogs(svc.unit)"><FileText :size="12" /> 日志</button>
                <button
                  class="btn btn-sm"
                  title="更多操作（或右键点击行）"
                  @click.stop="openServiceMenu(svc, $event, true)"
                >
                  <MoreHorizontal :size="13" />
                </button>
              </div>
            </td>
          </tr>
        </tbody>
      </table>
    </div>

    <!-- Docker -->
    <div v-if="subTab === 'docker'" class="card panel">
      <div class="panel-head">
        <span>Docker 容器管理</span>
        <button class="btn btn-sm" @click="emit('navigate', 'docker')">
          前往完整 Docker 管理
        </button>
      </div>
      <div v-if="!dockerAvailable" class="empty-cell">目标服务器未检测到 Docker 环境。</div>
      <table v-else class="tbl">
        <thead>
          <tr>
            <th>容器名</th>
            <th>镜像</th>
            <th>状态</th>
            <th>运行详情</th>
            <th>端口</th>
            <th style="text-align: right">操作</th>
          </tr>
        </thead>
        <tbody>
          <tr v-if="containers.length === 0">
            <td colspan="6" class="empty-cell">{{ loading ? '读取容器中...' : '暂无容器' }}</td>
          </tr>
          <tr v-for="c in containers" :key="c.id" @contextmenu.prevent="openLegacyContainerMenu(c, $event)">
            <td><strong>{{ c.name }}</strong> <span class="mono sub">({{ c.id }})</span></td>
            <td class="mono sub">{{ c.image }}</td>
            <td>
              <span class="badge" :class="c.state === 'running' ? 'badge-ok' : 'badge-warn'">{{ c.state }}</span>
            </td>
            <td class="sub">{{ c.status }}</td>
            <td class="mono sub">{{ c.ports || '-' }}</td>
            <td style="text-align: right">
              <div class="row-actions">
                <button class="btn btn-sm" @click="viewContainerLogs(c)"><FileText :size="12" /> 日志</button>
                <button
                  class="btn btn-sm"
                  title="更多操作（或右键点击行）"
                  @click.stop="openLegacyContainerMenu(c, $event, true)"
                >
                  <MoreHorizontal :size="13" />
                </button>
              </div>
            </td>
          </tr>
        </tbody>
      </table>
    </div>

    <!-- 快捷命令 -->
    <div v-if="subTab === 'commands'" class="cmds-layout">
      <div class="card panel">
        <div class="panel-head">
          <span>快捷运维命令</span>
          <button class="btn btn-primary btn-sm" @click="showNewCmdModal = true">
            <Plus :size="12" /> 新增命令
          </button>
        </div>
        <div class="cmd-list">
          <div v-for="cmd in quickCmds" :key="cmd.id" class="cmd-item">
            <div class="cmd-info">
              <div>
                <strong>{{ cmd.name }}</strong>
                <span class="badge badge-muted" style="margin-left: 6px">{{ cmd.category }}</span>
              </div>
              <div class="mono sub">{{ cmd.command }}</div>
            </div>
            <div class="row-actions">
              <button class="btn btn-sm btn-primary" :disabled="!targetId || loading" @click="runQuick(cmd)">
                <Play :size="12" /> 执行
              </button>
              <button v-if="!cmd.isBuiltin" class="btn btn-sm btn-danger" @click="deleteQuick(cmd.id)">
                <Trash2 :size="12" />
              </button>
            </div>
          </div>
        </div>
      </div>

      <div class="card panel terminal-box">
        <div class="panel-head">
          <span>自定义命令执行 & 输出回显</span>
          <span v-if="cmdOutput" class="badge" :class="cmdOutput.exitCode === 0 ? 'badge-ok' : 'badge-danger'">
            exit={{ cmdOutput.exitCode }} · {{ cmdOutput.durationMs }}ms
          </span>
        </div>
        <div class="custom-bar">
          <input
            v-model="customCmd"
            class="mono"
            style="flex: 1"
            placeholder="输入 Linux 巡检或运维指令，回车执行..."
            @keyup.enter="runCustom"
          />
          <button class="btn btn-primary" :disabled="!targetId || loading || !customCmd.trim()" @click="runCustom">
            执行
          </button>
        </div>
        <pre class="term-out mono">{{
          cmdOutput ? (cmdOutput.stdout || cmdOutput.stderr || '(无输出)') : '选择左侧快捷命令或上方输入指令执行...'
        }}</pre>
      </div>
    </div>

    <!-- 审计日志 -->
    <div v-if="subTab === 'audit'" class="card panel">
      <div class="panel-head"><span>运维操作审计日志</span></div>
      <table class="tbl">
        <thead>
          <tr>
            <th>时间</th>
            <th>节点</th>
            <th>来源</th>
            <th>命令</th>
            <th>Exit</th>
            <th>输出摘要</th>
          </tr>
        </thead>
        <tbody>
          <tr v-if="auditLogs.length === 0">
            <td colspan="6" class="empty-cell">暂无操作审计日志</td>
          </tr>
          <tr v-for="log in auditLogs" :key="log.id">
            <td class="tabular">{{ formatDateTime(log.executedAt) }}</td>
            <td>{{ log.serverName }}</td>
            <td><span class="badge badge-muted">{{ log.source }}</span></td>
            <td class="mono">{{ log.command }}</td>
            <td class="tabular">{{ log.exitCode }}</td>
            <td class="mono sub" style="max-width: 320px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap">
              {{ log.outputPreview }}
            </td>
          </tr>
        </tbody>
      </table>
    </div>

    <!-- 日志弹窗 -->
    <div v-if="showLogModal" class="modal-mask" @click.self="showLogModal = false">
      <div class="card modal-box">
        <div class="modal-head">
          <h3>{{ logModalTitle }}</h3>
          <button class="btn btn-sm" @click="showLogModal = false">关闭</button>
        </div>
        <pre class="log-pre mono">{{ logModalText }}</pre>
      </div>
    </div>

    <!-- 新增快捷命令弹窗 -->
    <div v-if="showNewCmdModal" class="modal-mask" @click.self="showNewCmdModal = false">
      <div class="card modal-box" style="max-width: 500px">
        <div class="modal-head">
          <h3>新增快捷命令</h3>
          <button class="btn btn-sm" @click="showNewCmdModal = false">关闭</button>
        </div>
        <div class="modal-body">
          <label class="col-lbl"><span>命令名称</span><input v-model="newCmdForm.name" placeholder="例如：查看 PHP 进程数" /></label>
          <label class="col-lbl"><span>分类</span><input v-model="newCmdForm.category" /></label>
          <label class="col-lbl"><span>Shell 指令</span><textarea v-model="newCmdForm.command" rows="3" class="mono" /></label>
          <label class="chk"><input v-model="newCmdForm.requireConfirm" type="checkbox" /> 执行前弹窗确认</label>
        </div>
        <div class="modal-foot">
          <button class="btn" @click="showNewCmdModal = false">取消</button>
          <button class="btn btn-primary" @click="addQuickCmd">保存</button>
        </div>
      </div>
    </div>

    <ContextMenu
      :open="ctxMenu.open"
      :x="ctxMenu.x"
      :y="ctxMenu.y"
      :title="ctxMenu.title"
      :items="ctxMenu.items"
      @close="ctxMenu.open = false"
    />
  </div>
</template>

<style scoped>
.ops-page {
  display: flex;
  flex-direction: column;
  gap: 14px;
}
.toolbar {
  display: flex;
  justify-content: space-between;
  align-items: flex-start;
  gap: 12px;
  flex-wrap: wrap;
}
.page-title {
  margin: 0;
  font-size: 18px;
}
.page-sub {
  font-size: 12px;
  color: var(--text-secondary);
  margin-top: 3px;
}
.controls,
.tabs-bar {
  display: flex;
  gap: 8px;
  flex-wrap: wrap;
}
.err-banner {
  padding: 10px 14px;
  border-color: rgba(248, 81, 73, 0.45);
  background: var(--danger-soft);
  color: var(--danger);
}
.panel {
  overflow-x: auto;
}
.panel-head {
  padding: 12px 16px;
  border-bottom: 1px solid var(--border-subtle);
  display: flex;
  justify-content: space-between;
  align-items: center;
  font-weight: 600;
}
.tbl {
  width: 100%;
  border-collapse: collapse;
}
.tbl th,
.tbl td {
  padding: 10px 14px;
  border-bottom: 1px solid var(--border-subtle);
  text-align: left;
}
.tbl th {
  font-size: 12px;
  color: var(--text-secondary);
}
.tbl tr:last-child td {
  border-bottom: none;
}
.sub {
  font-size: 11.5px;
  color: var(--text-secondary);
}
.row-actions {
  display: inline-flex;
  gap: 6px;
}
.empty-cell {
  text-align: center;
  color: var(--text-secondary);
  padding: 32px !important;
}
.cmds-layout {
  display: grid;
  grid-template-columns: 1fr 1.15fr;
  gap: 14px;
  align-items: start;
}
.cmd-list {
  padding: 10px;
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.cmd-item {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 10px;
  padding: 10px 12px;
  border: 1px solid var(--border-subtle);
  border-radius: var(--radius-md);
}
.cmd-info {
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 3px;
}
.custom-bar {
  padding: 12px 14px;
  display: flex;
  gap: 8px;
  border-bottom: 1px solid var(--border-subtle);
}
.term-out {
  margin: 0;
  padding: 14px;
  min-height: 320px;
  max-height: 460px;
  overflow: auto;
  font-size: 12px;
  line-height: 1.55;
  white-space: pre-wrap;
  word-break: break-all;
  background: #0a0d12;
  border-bottom-left-radius: var(--radius-lg);
  border-bottom-right-radius: var(--radius-lg);
}
.modal-mask {
  position: fixed;
  inset: 0;
  background: rgba(0, 0, 0, 0.65);
  display: flex;
  align-items: center;
  justify-content: center;
  z-index: 40;
  padding: 20px;
}
.modal-box {
  width: 100%;
  max-width: 780px;
  max-height: 88vh;
  display: flex;
  flex-direction: column;
}
.modal-head {
  padding: 12px 16px;
  border-bottom: 1px solid var(--border-subtle);
  display: flex;
  justify-content: space-between;
  align-items: center;
}
.modal-head h3 {
  margin: 0;
}
.modal-body {
  padding: 16px;
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.modal-foot {
  padding: 12px 16px;
  border-top: 1px solid var(--border-subtle);
  display: flex;
  justify-content: flex-end;
  gap: 8px;
}
.col-lbl {
  display: flex;
  flex-direction: column;
  gap: 5px;
  font-size: 12px;
  color: var(--text-secondary);
}
.chk {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  cursor: pointer;
}
.log-pre {
  margin: 0;
  padding: 14px;
  overflow: auto;
  font-size: 12px;
  line-height: 1.55;
  white-space: pre-wrap;
  background: #0a0d12;
}
</style>
