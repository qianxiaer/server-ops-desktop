<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { Copy, Lock, MoreHorizontal, Plus, RefreshCw, ShieldAlert, ShieldCheck, Trash2 } from 'lucide-vue-next'
import type { PortOverviewItem, PortOverviewResult, ServerConfig } from '../api/tauri'
import { api } from '../api/tauri'
import ContextMenu, { menuAnchorFromEvent, type ContextMenuItem } from '../components/ContextMenu.vue'
import { copyToClipboard } from '../utils/clipboard'

const props = defineProps<{
  servers: ServerConfig[]
  visible?: boolean
  lockedServerId?: number | null
}>()

const targetId = ref<number | null>(null)
const overview = ref<PortOverviewResult | null>(null)
const loading = ref(false)
const errMsg = ref('')
const noticeMsg = ref('')

const viewMode = ref<'cross' | 'bt_raw'>('cross')
const statusFilter = ref<'all' | 'listening_open' | 'listening_closed' | 'listening_local' | 'open_unused'>('all')
const searchKey = ref('')

// 放行端口弹窗
const showOpenModal = ref(false)
const openForm = ref({
  portSpec: '',
  protocol: 'tcp',
  remark: '',
})

// 关闭放行二次确认弹窗
const closeModal = ref<{ open: boolean; item: PortOverviewItem | null }>({
  open: false,
  item: null,
})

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

let loadSeq = 0
const serverCache = new Map<number, PortOverviewResult>()

async function refreshOverview(force = true) {
  if (!targetId.value) return
  const sid = targetId.value
  if (!force && serverCache.has(sid)) {
    ++loadSeq
    overview.value = serverCache.get(sid)!
    errMsg.value = ''
    loading.value = false
    return
  }
  const seq = ++loadSeq
  loading.value = true
  errMsg.value = ''
  try {
    const res = await api.getPortOverview(sid)
    if (seq !== loadSeq) return
    serverCache.set(sid, res)
    overview.value = res
  } catch (e) {
    if (seq !== loadSeq) return
    errMsg.value = String(e)
  } finally {
    if (seq === loadSeq) loading.value = false
  }
}

watch(
  targetId,
  () => {
    void refreshOverview(false)
  },
  { immediate: true }
)

const counts = computed(() => {
  const list = overview.value?.items ?? []
  return {
    all: list.length,
    listening_open: list.filter((i) => i.status === 'listening_open').length,
    listening_closed: list.filter((i) => i.status === 'listening_closed').length,
    listening_local: list.filter((i) => i.status === 'listening_local').length,
    open_unused: list.filter((i) => i.status === 'open_unused').length,
  }
})

const filteredItems = computed(() => {
  const list = overview.value?.items ?? []
  const q = searchKey.value.trim().toLowerCase()
  return list.filter((item) => {
    if (statusFilter.value !== 'all' && item.status !== statusFilter.value) return false
    if (q) {
      const hay = `${item.portSpec} ${item.protocol} ${item.processName} ${item.btRemark}`.toLowerCase()
      if (!hay.includes(q)) return false
    }
    return true
  })
})

interface MergedBtRule {
  port: string
  protocol: string
  strategy: string
  families: string[]
  chain: string
  address: string
  remark: string
  addtime: string
  apiFlavor: string
  ruleIds: string[]
}

const mergedBtRules = computed<MergedBtRule[]>(() => {
  const raw = overview.value?.btRules ?? []
  const map = new Map<string, MergedBtRule>()
  for (const r of raw) {
    const key = r.port
    const existing = map.get(key)
    if (!existing) {
      map.set(key, {
        port: r.port,
        protocol: r.protocol,
        strategy: r.strategy,
        families: r.family ? [r.family] : [],
        chain: r.chain,
        address: r.address || '所有IP',
        remark: r.remark.trim(),
        addtime: r.addtime,
        apiFlavor: r.apiFlavor,
        ruleIds: r.id ? [r.id] : [],
      })
    } else {
      if (r.protocol && existing.protocol !== r.protocol && existing.protocol !== 'tcp/udp') {
        existing.protocol = 'tcp/udp'
      }
      if (r.family && !existing.families.includes(r.family)) {
        existing.families.push(r.family)
      }
      const rem = r.remark.trim()
      if (rem && !existing.remark.split(' / ').includes(rem)) {
        existing.remark = existing.remark ? `${existing.remark} / ${rem}` : rem
      }
      if (r.id && !existing.ruleIds.includes(r.id)) {
        existing.ruleIds.push(r.id)
      }
    }
  }
  const list = Array.from(map.values())
  list.sort((a, b) => {
    const na = parseInt(a.port, 10) || 99999
    const nb = parseInt(b.port, 10) || 99999
    return na - nb
  })
  return list
})

const filteredBtRules = computed(() => {
  const q = searchKey.value.trim().toLowerCase()
  if (!q) return mergedBtRules.value
  return mergedBtRules.value.filter((r) =>
    `${r.port} ${r.protocol} ${r.families.join(' ')} ${r.address} ${r.remark}`.toLowerCase().includes(q)
  )
})

function isMergedRuleProtected(rule: MergedBtRule): boolean {
  const sshP = String(overview.value?.sshPort ?? '')
  const btP = overview.value?.btPort ? String(overview.value.btPort) : ''
  return rule.port === sshP || (btP !== '' && rule.port === btP)
}

function requestCloseMergedRule(rule: MergedBtRule) {
  requestClosePort({
    key: `raw:${rule.port}`,
    portSpec: rule.port,
    protocol: rule.protocol,
    status: 'open_unused',
    listeningAddresses: [],
    processName: '',
    pid: null,
    btRuleId: rule.ruleIds[0] || '',
    btRuleIds: rule.ruleIds,
    families: rule.families,
    btRemark: rule.remark,
    btApiFlavor: rule.apiFlavor,
    protected: isMergedRuleProtected(rule),
    protectedReason: '防锁死护栏保护端口',
  })
}

function statusBadge(st: PortOverviewItem['status']) {
  switch (st) {
    case 'listening_open':
      return { text: '监听中 · 宝塔已放行', cls: 'badge-ok' }
    case 'listening_closed':
      return { text: '监听中 · 未在宝塔放行', cls: 'badge-warn' }
    case 'listening_local':
      return { text: '仅本地监听', cls: 'badge-muted' }
    case 'open_unused':
      return { text: '无监听 · 仍放行 (冗余)', cls: 'badge-danger' }
  }
}

function openCreateModal(presetPort = '', presetProto = 'tcp', presetRemark = '') {
  openForm.value = {
    portSpec: presetPort,
    protocol: presetProto,
    remark: presetRemark,
  }
  showOpenModal.value = true
}

async function submitOpenPort() {
  if (!targetId.value || !openForm.value.portSpec.trim()) return
  loading.value = true
  errMsg.value = ''
  try {
    const msg = await api.btOpenPort(
      targetId.value,
      openForm.value.portSpec.trim(),
      openForm.value.protocol,
      openForm.value.remark.trim()
    )
    showOpenModal.value = false
    noticeMsg.value = msg
    await refreshOverview()
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    loading.value = false
  }
}

function requestClosePort(item: PortOverviewItem) {
  closeModal.value = { open: true, item }
}

async function confirmClosePort() {
  if (!targetId.value || !closeModal.value.item) return
  const it = closeModal.value.item
  loading.value = true
  errMsg.value = ''
  try {
    const msg = await api.btClosePort(
      targetId.value,
      it.btRuleId || '',
      it.portSpec,
      it.protocol,
      it.btApiFlavor || overview.value?.btApiFlavor || 'v2_safe',
      it.btRuleIds?.length ? it.btRuleIds : undefined
    )
    closeModal.value.open = false
    noticeMsg.value = msg
    await refreshOverview()
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    loading.value = false
  }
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

async function copyPortInfo(text: string, label: string) {
  const ok = await copyToClipboard(text)
  noticeMsg.value = ok ? `已复制${label}：${text}` : '复制失败'
}

function openCrossPortMenu(item: PortOverviewItem, ev: MouseEvent, fromButton = false) {
  const pos = fromButton ? menuAnchorFromEvent(ev) : { x: ev.clientX, y: ev.clientY }
  const items: ContextMenuItem[] = []
  if (item.protected) {
    items.push({
      label: item.protectedReason || '受保护端口禁止关闭',
      icon: Lock,
      disabled: true,
    })
  } else if (item.btRuleId !== null && overview.value?.btConnected) {
    items.push({
      label: '关闭宝塔放行规则',
      icon: Trash2,
      danger: true,
      disabled: loading.value,
      action: () => requestClosePort(item),
    })
  } else if (item.status === 'listening_closed' && overview.value?.btConnected) {
    items.push({
      label: '同步放行此端口',
      icon: Plus,
      disabled: loading.value,
      action: () => openCreateModal(item.portSpec, item.protocol, item.processName),
    })
  }

  if (items.length > 0) items.push({ divider: true })
  items.push(
    {
      label: '复制端口号',
      icon: Copy,
      action: () => copyPortInfo(item.portSpec, '端口号'),
    },
    {
      label: '复制进程与监听地址',
      icon: Copy,
      disabled: !item.processName && item.listeningAddresses.length === 0,
      action: () =>
        copyPortInfo(
          `${item.portSpec}/${item.protocol} ${item.processName || ''} (${item.listeningAddresses.join(', ')})`.trim(),
          '端口信息'
        ),
    },
    { divider: true },
    { label: '刷新端口列表', icon: RefreshCw, action: () => void refreshOverview(true) }
  )

  ctxMenu.value = {
    open: true,
    x: pos.x,
    y: pos.y,
    title: `${item.portSpec}/${item.protocol.toUpperCase()}`,
    items,
  }
}

function openBtRuleMenu(
  r: { port: string; protocol: string; address: string; remark: string; btRuleIds?: string[] },
  ev: MouseEvent,
  fromButton = false
) {
  const pos = fromButton ? menuAnchorFromEvent(ev) : { x: ev.clientX, y: ev.clientY }
  const prot = isMergedRuleProtected(r as never)
  ctxMenu.value = {
    open: true,
    x: pos.x,
    y: pos.y,
    title: `规则 ${r.port}/${r.protocol}`,
    items: [
      prot
        ? { label: '核心保护端口，禁止删除', icon: Lock, disabled: true }
        : {
            label: '删除放行规则',
            icon: Trash2,
            danger: true,
            disabled: loading.value,
            action: () => requestCloseMergedRule(r as never),
          },
      { divider: true },
      { label: '复制端口号', icon: Copy, action: () => copyPortInfo(r.port, '端口号') },
      { label: '刷新端口列表', icon: RefreshCw, action: () => void refreshOverview(true) },
    ],
  }
}
</script>

<template>
  <div class="ports-page">
    <div class="toolbar">
      <div>
        <h2 class="page-title">端口管理（联动宝塔防火墙）</h2>
        <div class="page-sub">
          <ShieldCheck :size="13" style="color: var(--ok); vertical-align: -2px" />
          交叉比对 Linux 实时监听端口（ss -tulnp）与宝塔官方防火墙规则；自动锁定 SSH 与宝塔面板端口防误删。
        </div>
      </div>
      <div class="controls">
        <select v-if="!lockedServerId" v-model="targetId" style="min-width: 210px">
          <option v-if="servers.length === 0" :value="null">暂无可选节点</option>
          <option v-for="s in servers" :key="s.id" :value="s.id">{{ s.name }} ({{ s.host }})</option>
        </select>
        <button class="btn" :disabled="!targetId || loading" @click="refreshOverview(true)">
          <RefreshCw :size="14" /> 刷新端口
        </button>
        <button
          class="btn btn-primary"
          :disabled="!targetId || !overview?.btConnected || loading"
          @click="openCreateModal()"
        >
          <Plus :size="14" /> 放行端口
        </button>
      </div>
    </div>

    <!-- 联动状态提示条 -->
    <div v-if="overview" class="card status-strip">
      <div class="strip-left">
        <span class="badge" :class="overview.btConnected ? 'badge-ok' : overview.btConfigured ? 'badge-danger' : 'badge-warn'">
          {{
            overview.btConnected
              ? `宝塔已联动 (${overview.btApiFlavor})`
              : overview.btConfigured
              ? '宝塔联动失败'
              : '未配置宝塔联动（仅显示系统监听端口）'
          }}
        </span>
        <span class="sub mono">SSH 保护端口: {{ overview.sshPort }}</span>
        <span v-if="overview.btPort" class="sub mono">宝塔保护端口: {{ overview.btPort }}</span>
        <span class="sub">系统防火墙: {{ overview.osFirewallHint }}</span>
      </div>
      <div class="sub">提示：若使用阿里云/腾讯云等，放行端口后还需在云控制台安全组同步放行。</div>
    </div>

    <div v-if="overview?.btError" class="card err-banner">
      <span><ShieldAlert :size="14" style="vertical-align: -2px" /> 宝塔 API 连接提示：{{ overview.btError }}</span>
    </div>
    <div v-if="noticeMsg" class="card banner-info">
      <span>{{ noticeMsg }}</span>
      <button class="btn btn-sm" @click="noticeMsg = ''">关闭</button>
    </div>
    <div v-if="errMsg" class="card err-banner">
      <span>{{ errMsg }}</span>
      <button class="btn btn-sm" @click="errMsg = ''">关闭</button>
    </div>

    <!-- 视图切换 + 筛选与搜索 -->
    <div class="filter-bar">
      <div class="tabs">
        <button class="btn btn-sm" :class="{ 'btn-primary': viewMode === 'cross' }" @click="viewMode = 'cross'">
          交叉比对视图 ({{ counts.all }})
        </button>
        <button class="btn btn-sm" :class="{ 'btn-primary': viewMode === 'bt_raw' }" @click="viewMode = 'bt_raw'">
          宝塔放行规则 ({{ mergedBtRules.length }} 端口 / {{ overview?.btRules.length ?? 0 }} 条)
        </button>
        <template v-if="viewMode === 'cross'">
          <span style="width: 1px; background: var(--border-subtle); margin: 0 2px" />
          <button class="btn btn-sm" :class="{ 'btn-primary': statusFilter === 'all' }" @click="statusFilter = 'all'">
            全部
          </button>
          <button
            class="btn btn-sm"
            :class="{ 'btn-primary': statusFilter === 'listening_open' }"
            @click="statusFilter = 'listening_open'"
          >
            监听且已放行 ({{ counts.listening_open }})
          </button>
          <button
            class="btn btn-sm"
            :class="{ 'btn-primary': statusFilter === 'listening_closed' }"
            @click="statusFilter = 'listening_closed'"
          >
            监听未放行 ({{ counts.listening_closed }})
          </button>
          <button
            class="btn btn-sm"
            :class="{ 'btn-primary': statusFilter === 'listening_local' }"
            @click="statusFilter = 'listening_local'"
          >
            仅本地监听 ({{ counts.listening_local }})
          </button>
          <button
            class="btn btn-sm"
            :class="{ 'btn-primary': statusFilter === 'open_unused' }"
            @click="statusFilter = 'open_unused'"
          >
            无监听仍放行 ({{ counts.open_unused }})
          </button>
        </template>
      </div>
      <input v-model="searchKey" placeholder="搜索端口号 / 进程名 / 备注..." style="width: 220px" />
    </div>

    <!-- 交叉比对表 -->
    <div v-if="viewMode === 'cross'" class="card table-card">
      <table class="tbl">
        <thead>
          <tr>
            <th>端口 / 范围</th>
            <th>协议</th>
            <th>交叉状态</th>
            <th>监听地址</th>
            <th>占用进程 (PID)</th>
            <th>宝塔备注</th>
            <th style="text-align: right">联动操作</th>
          </tr>
        </thead>
        <tbody>
          <tr v-if="!targetId">
            <td colspan="7" class="empty-cell">请先添加并选择一台服务器。</td>
          </tr>
          <tr v-else-if="filteredItems.length === 0">
            <td colspan="7" class="empty-cell">{{ loading ? '正在读取监听端口与宝塔规则...' : '暂无匹配端口数据' }}</td>
          </tr>
          <tr v-for="item in filteredItems" :key="item.key" @contextmenu.prevent="openCrossPortMenu(item, $event)">
            <td class="mono">
              <strong>{{ item.portSpec }}</strong>
              <span v-for="fam in item.families" :key="fam" class="badge badge-muted fam-tag">{{ fam }}</span>
            </td>
            <td class="mono">{{ item.protocol.toUpperCase() }}</td>
            <td>
              <span class="badge" :class="statusBadge(item.status).cls">
                {{ statusBadge(item.status).text }}
              </span>
            </td>
            <td class="mono sub">{{ item.listeningAddresses.join(', ') || '-' }}</td>
            <td class="mono sub">
              {{ item.processName ? `${item.processName}${item.pid ? ` (${item.pid})` : ''}` : '-' }}
            </td>
            <td class="sub">{{ item.btRemark || '-' }}</td>
            <td style="text-align: right">
              <div class="row-actions" style="justify-content: flex-end">
                <span v-if="item.protected" class="badge badge-muted" :title="item.protectedReason">
                  <Lock :size="11" /> 受保护
                </span>
                <button
                  v-else-if="item.btRuleId !== null && overview?.btConnected"
                  class="btn btn-sm btn-danger"
                  :disabled="loading"
                  @click="requestClosePort(item)"
                >
                  <Trash2 :size="12" /> 关闭放行
                </button>
                <button
                  v-else-if="item.status === 'listening_closed' && overview?.btConnected"
                  class="btn btn-sm btn-primary"
                  :disabled="loading"
                  @click="openCreateModal(item.portSpec, item.protocol, item.processName)"
                >
                  <Plus :size="12" /> 同步放行
                </button>
                <button
                  class="btn btn-sm"
                  title="更多操作（或右键点击行）"
                  @click.stop="openCrossPortMenu(item, $event, true)"
                >
                  <MoreHorizontal :size="13" />
                </button>
              </div>
            </td>
          </tr>
        </tbody>
      </table>
    </div>

    <!-- 宝塔原始规则 1:1 核对表 -->
    <div v-else class="card table-card">
      <table class="tbl">
        <thead>
          <tr>
            <th>协议</th>
            <th>端口</th>
            <th>策略</th>
            <th>方向</th>
            <th>来源</th>
            <th>备注</th>
            <th>添加时间</th>
            <th style="text-align: right">操作</th>
          </tr>
        </thead>
        <tbody>
          <tr v-if="!overview?.btConnected">
            <td colspan="8" class="empty-cell">尚未连接到宝塔防火墙 API，请先在服务器配置中启用并测试宝塔联动。</td>
          </tr>
          <tr v-else-if="filteredBtRules.length === 0">
            <td colspan="8" class="empty-cell">暂无匹配的宝塔端口规则</td>
          </tr>
          <tr v-for="r in filteredBtRules" :key="r.port" @contextmenu.prevent="openBtRuleMenu(r, $event)">
            <td class="mono">{{ r.protocol }}</td>
            <td class="mono">
              <strong>{{ r.port }}</strong>
              <span v-for="fam in r.families" :key="fam" class="badge badge-muted fam-tag">{{ fam }}</span>
            </td>
            <td>
              <span class="badge" :class="r.strategy === 'drop' ? 'badge-danger' : 'badge-ok'">
                {{ r.strategy === 'drop' ? '屏蔽' : '放行' }}
              </span>
            </td>
            <td class="sub">{{ r.chain === 'OUTPUT' ? '出站' : '入站' }}</td>
            <td class="mono sub">{{ r.address || '所有IP' }}</td>
            <td class="sub">{{ r.remark || '-' }}</td>
            <td class="tabular sub">{{ r.addtime || '-' }}</td>
            <td style="text-align: right">
              <div class="row-actions" style="justify-content: flex-end">
                <span v-if="isMergedRuleProtected(r)" class="badge badge-muted">
                  <Lock :size="11" /> 受保护
                </span>
                <button
                  v-else
                  class="btn btn-sm btn-danger"
                  :disabled="loading"
                  @click="requestCloseMergedRule(r)"
                >
                  <Trash2 :size="12" /> 删除
                </button>
                <button
                  class="btn btn-sm"
                  title="更多操作（或右键点击行）"
                  @click.stop="openBtRuleMenu(r, $event, true)"
                >
                  <MoreHorizontal :size="13" />
                </button>
              </div>
            </td>
          </tr>
        </tbody>
      </table>
    </div>

    <!-- 放行端口弹窗 -->
    <div v-if="showOpenModal" class="modal-mask" @click.self="showOpenModal = false">
      <div class="card modal-box" style="max-width: 460px">
        <div class="modal-head">
          <h3>联动宝塔放行端口</h3>
          <button class="btn btn-sm" @click="showOpenModal = false">关闭</button>
        </div>
        <div class="modal-body">
          <label class="col-lbl">
            <span>端口号或端口范围 *</span>
            <input v-model="openForm.portSpec" class="mono" placeholder="例如：8080 或 8000-8010" />
          </label>
          <label class="col-lbl">
            <span>协议</span>
            <select v-model="openForm.protocol">
              <option value="tcp">TCP</option>
              <option value="udp">UDP</option>
              <option value="tcp/udp">TCP + UDP</option>
            </select>
          </label>
          <label class="col-lbl">
            <span>用途备注</span>
            <input v-model="openForm.remark" placeholder="例如：后端 API 服务" />
          </label>
        </div>
        <div class="modal-foot">
          <button class="btn" @click="showOpenModal = false">取消</button>
          <button class="btn btn-primary" :disabled="!openForm.portSpec.trim() || loading" @click="submitOpenPort">
            确认放行
          </button>
        </div>
      </div>
    </div>

    <!-- 关闭放行确认弹窗 -->
    <div v-if="closeModal.open && closeModal.item" class="modal-mask" @click.self="closeModal.open = false">
      <div class="card modal-box" style="max-width: 460px">
        <div class="modal-head">
          <h3>确认关闭宝塔端口放行？</h3>
          <button class="btn btn-sm" @click="closeModal.open = false">关闭</button>
        </div>
        <div class="modal-body">
          <div>
            将从宝塔防火墙移除放行规则：
            <strong class="mono">{{ closeModal.item.portSpec }}/{{ closeModal.item.protocol }}</strong>
          </div>
          <div v-if="closeModal.item.processName" class="badge badge-warn">
            注意：当前仍有进程 {{ closeModal.item.processName }} 正在监听该端口！
          </div>
        </div>
        <div class="modal-foot">
          <button class="btn" @click="closeModal.open = false">取消</button>
          <button class="btn btn-danger" :disabled="loading" @click="confirmClosePort">确认关闭放行</button>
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
.ports-page {
  display: flex;
  flex-direction: column;
  gap: 12px;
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
.tabs {
  display: flex;
  gap: 8px;
  flex-wrap: wrap;
}
.status-strip {
  padding: 10px 14px;
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 10px;
  flex-wrap: wrap;
}
.strip-left {
  display: flex;
  align-items: center;
  gap: 12px;
  flex-wrap: wrap;
}
.filter-bar {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 10px;
  flex-wrap: wrap;
}
.banner-info {
  padding: 9px 14px;
  border-color: rgba(47, 129, 247, 0.4);
  background: var(--accent-soft);
  display: flex;
  justify-content: space-between;
  align-items: center;
}
.err-banner {
  padding: 9px 14px;
  border-color: rgba(248, 81, 73, 0.45);
  background: var(--danger-soft);
  color: var(--danger);
  display: flex;
  justify-content: space-between;
  align-items: center;
}
.table-card {
  overflow-x: auto;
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
  font-size: 12px;
  color: var(--text-secondary);
}
.empty-cell {
  text-align: center;
  color: var(--text-secondary);
  padding: 34px !important;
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
  font-size: 15px;
}
.modal-body {
  padding: 16px;
  display: flex;
  flex-direction: column;
  gap: 10px;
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
.fam-tag {
  margin-left: 5px;
  font-size: 10.5px;
  padding: 1px 6px;
}
</style>
