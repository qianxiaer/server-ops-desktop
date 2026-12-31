<script setup lang="ts">
import { computed, ref } from 'vue'
import { open, save } from '@tauri-apps/plugin-dialog'
import { ArrowRight, Bell, Copy, Download, Edit3, FolderOpen, KeyRound, MoreHorizontal, Plus, ShieldAlert, Terminal, Trash2, Upload, X } from 'lucide-vue-next'
import type {
  BaotaTestResult,
  NodeRuntimeState,
  RmqTestResult,
  ServerConfig,
  ServerInput,
  SshConfigCandidate,
  SshKeyItem,
  SshTestResult,
} from '../api/tauri'
import { api, isTauriEnv } from '../api/tauri'
import ContextMenu, { menuAnchorFromEvent, type ContextMenuItem } from '../components/ContextMenu.vue'
import { ALL_SERVER_MENU_KEYS, BASIC_SERVER_MENU_KEYS, SERVER_MENU_ITEMS } from '../constants/serverMenus'
import { copyToClipboard } from '../utils/clipboard'
import { statusLabel } from '../utils/format'

const props = defineProps<{
  servers: ServerConfig[]
  runtimes: Record<number, NodeRuntimeState>
}>()

const emit = defineEmits<{
  (e: 'changed'): void
  (e: 'enter-server', serverId: number): void
  (e: 'open-terminal', serverId: number): void
  (e: 'open-files', serverId: number, path: string): void
  (e: 'navigate', tab: 'ssh_keys' | 'alerts'): void
}>()

const sshKeys = ref<SshKeyItem[]>([])
const keySourceMode = ref<'vault' | 'file'>('vault')

async function loadSshKeys() {
  if (!isTauriEnv()) return
  try {
    sshKeys.value = await api.sshKeyList()
  } catch {
    sshKeys.value = []
  }
}

const showModal = ref(false)
const saving = ref(false)
const testing = ref(false)
const testResult = ref<SshTestResult | null>(null)
const testingBt = ref(false)
const btTestResult = ref<BaotaTestResult | null>(null)
const testingRmq = ref(false)
const rmqTestResult = ref<RmqTestResult | null>(null)
const formError = ref('')
const bannerMsg = ref('')

const candidates = ref<SshConfigCandidate[]>([])
const selectedAliases = ref<string[]>([])
const showImportModal = ref(false)

const showJsonModal = ref(false)
const jsonText = ref('')
const jsonMode = ref<'export' | 'import'>('export')

function defaultForm(): ServerInput {
  return {
    id: null,
    name: '',
    groupName: '默认分组',
    remark: '',
    host: '',
    port: 22,
    username: 'root',
    authType: 'password',
    keyPath: '',
    sshKeyId: null,
    secret: '',
    rememberSecret: true,
    connectTimeoutSec: 10,
    keepaliveSec: 30,
    pollIntervalSec: 10,
    maxBackoffSec: 60,
    autoConnect: true,
    enabled: true,
    btPanelUrl: 'http://127.0.0.1:8888',
    btViaSshTunnel: true,
    btApiEnabled: false,
    btApiKey: '',
    rmqEnabled: false,
    rmqUrl: 'http://127.0.0.1:15672',
    rmqViaSshTunnel: true,
    rmqUsername: '',
    rmqDeployHint: '',
    rmqPassword: '',
    tags: [],
    enabledMenus: null,
    proxyMode: 'direct',
    proxyUrl: '',
    proxyUsername: '',
    proxyPassword: '',
  }
}

const form = ref<ServerInput>(defaultForm())
const tagDraft = ref('')
const customizeMenus = ref(false)
const menuSelection = ref<string[]>([...ALL_SERVER_MENU_KEYS])

const allExistingTags = computed(() => {
  const set = new Set<string>()
  for (const s of props.servers) {
    for (const t of s.tags ?? []) {
      if (t.trim()) set.add(t.trim())
    }
  }
  return Array.from(set).sort()
})

function addFormTag(raw?: string) {
  const val = (raw ?? tagDraft.value).replace(/[,，]/g, '').trim().slice(0, 24)
  if (!val) return
  if (!form.value.tags.some((t) => t.toLowerCase() === val.toLowerCase())) {
    if (form.value.tags.length < 12) {
      form.value.tags.push(val)
    }
  }
  if (!raw) tagDraft.value = ''
}

function removeFormTag(tag: string) {
  form.value.tags = form.value.tags.filter((t) => t !== tag)
}

function toggleFormMenu(key: string) {
  if (key === 'overview') return
  if (menuSelection.value.includes(key)) {
    menuSelection.value = menuSelection.value.filter((k) => k !== key)
  } else {
    menuSelection.value = ALL_SERVER_MENU_KEYS.filter(
      (k) => k === key || menuSelection.value.includes(k)
    )
  }
}
const editingHasSecret = ref(false)
const editingHasBtKey = ref(false)
const editingHasRmqPassword = ref(false)
const editingHasProxyPassword = ref(false)

function openAdd() {
  form.value = defaultForm()
  tagDraft.value = ''
  customizeMenus.value = false
  menuSelection.value = [...ALL_SERVER_MENU_KEYS]
  keySourceMode.value = 'vault'
  void loadSshKeys()
  editingHasSecret.value = false
  editingHasBtKey.value = false
  editingHasRmqPassword.value = false
  editingHasProxyPassword.value = false
  testResult.value = null
  btTestResult.value = null
  rmqTestResult.value = null
  formError.value = ''
  showModal.value = true
}

function openEdit(srv: ServerConfig) {
  form.value = {
    id: srv.id,
    name: srv.name,
    groupName: srv.groupName,
    remark: srv.remark,
    host: srv.host,
    port: srv.port,
    username: srv.username,
    authType: srv.authType,
    keyPath: srv.keyPath,
    sshKeyId: srv.sshKeyId ?? null,
    secret: '',
    rememberSecret: srv.rememberSecret,
    connectTimeoutSec: srv.connectTimeoutSec,
    keepaliveSec: srv.keepaliveSec,
    pollIntervalSec: srv.pollIntervalSec,
    maxBackoffSec: srv.maxBackoffSec,
    autoConnect: srv.autoConnect,
    enabled: srv.enabled,
    btPanelUrl: srv.btPanelUrl || 'http://127.0.0.1:8888',
    btViaSshTunnel: srv.btViaSshTunnel,
    btApiEnabled: srv.btApiEnabled,
    btApiKey: '',
    rmqEnabled: srv.rmqEnabled,
    rmqUrl: srv.rmqUrl || 'http://127.0.0.1:15672',
    rmqViaSshTunnel: srv.rmqViaSshTunnel,
    rmqUsername: srv.rmqUsername || '',
    rmqDeployHint: srv.rmqDeployHint || '',
    rmqPassword: '',
    tags: [...(srv.tags ?? [])],
    enabledMenus: srv.enabledMenus ? [...srv.enabledMenus] : null,
    proxyMode: srv.proxyMode ?? 'direct',
    proxyUrl: srv.proxyUrl ?? '',
    proxyUsername: srv.proxyUsername ?? '',
    proxyPassword: '',
  }
  tagDraft.value = ''
  customizeMenus.value = Array.isArray(srv.enabledMenus)
  menuSelection.value = Array.isArray(srv.enabledMenus)
    ? ALL_SERVER_MENU_KEYS.filter((k) => k === 'overview' || srv.enabledMenus!.includes(k))
    : [...ALL_SERVER_MENU_KEYS]
  editingHasSecret.value = srv.hasSavedSecret
  editingHasBtKey.value = srv.hasSavedBtKey
  editingHasRmqPassword.value = srv.hasSavedRmqPassword
  editingHasProxyPassword.value = srv.hasSavedProxyPassword
  keySourceMode.value = srv.sshKeyId ? 'vault' : srv.authType === 'key' && srv.keyPath ? 'file' : 'vault'
  void loadSshKeys()
  testResult.value = null
  btTestResult.value = null
  rmqTestResult.value = null
  formError.value = ''
  showModal.value = true
}

async function pickKeyFile() {
  if (!isTauriEnv()) return
  const picked = await open({
    multiple: false,
    title: '选择 SSH 私钥文件',
  })
  if (typeof picked === 'string') {
    form.value.keyPath = picked
  }
}

async function runTest() {
  formError.value = ''
  testResult.value = null
  if (form.value.proxyMode === 'custom' && !form.value.proxyUrl.trim()) {
    formError.value = '请填写自定义代理地址（例如 http://127.0.0.1:7897）'
    return
  }
  testing.value = true
  try {
    const payload: ServerInput = {
      ...form.value,
      sshKeyId:
        form.value.authType === 'key' && keySourceMode.value === 'vault'
          ? form.value.sshKeyId ?? null
          : null,
      keyPath:
        form.value.authType === 'key' && keySourceMode.value === 'vault'
          ? ''
          : form.value.keyPath,
      secret: form.value.secret ? form.value.secret : null,
      btApiKey: form.value.btApiKey ? form.value.btApiKey : null,
      rmqPassword: form.value.rmqPassword ? form.value.rmqPassword : null,
      proxyPassword: form.value.proxyPassword ? form.value.proxyPassword : null,
    }
    testResult.value = await api.testServerConnection(payload)
  } catch (e) {
    formError.value = String(e)
  } finally {
    testing.value = false
  }
}

async function runRmqTest() {
  if (!form.value.id) return
  rmqTestResult.value = null
  testingRmq.value = true
  try {
    rmqTestResult.value = await api.rmqTestConnection(
      form.value.id,
      form.value.rmqUrl,
      form.value.rmqViaSshTunnel,
      form.value.rmqUsername,
      form.value.rmqPassword ? form.value.rmqPassword : null
    )
  } catch (e) {
    rmqTestResult.value = {
      ok: false,
      message: String(e),
      version: '',
      erlangVersion: '',
      clusterName: '',
      username: '',
      tags: [],
      latencyMs: 0,
    }
  } finally {
    testingRmq.value = false
  }
}

async function runBtTest() {
  if (!form.value.id) return
  btTestResult.value = null
  testingBt.value = true
  try {
    btTestResult.value = await api.testBaotaConnection(
      form.value.id,
      form.value.btPanelUrl,
      form.value.btViaSshTunnel,
      form.value.btApiKey ? form.value.btApiKey : null
    )
  } catch (e) {
    btTestResult.value = { ok: false, message: String(e), apiFlavor: '', rulesCount: 0 }
  } finally {
    testingBt.value = false
  }
}

async function submitForm() {
  formError.value = ''
  if (!form.value.name.trim() || !form.value.host.trim()) {
    formError.value = '请填写节点名称与主机地址'
    return
  }
  if (form.value.proxyMode === 'custom' && !form.value.proxyUrl.trim()) {
    formError.value = '请填写自定义代理地址（例如 http://127.0.0.1:7897）'
    return
  }
  saving.value = true
  try {
    if (tagDraft.value.trim()) {
      addFormTag()
    }
    const payload: ServerInput = {
      ...form.value,
      sshKeyId:
        form.value.authType === 'key' && keySourceMode.value === 'vault'
          ? form.value.sshKeyId ?? null
          : null,
      keyPath:
        form.value.authType === 'key' && keySourceMode.value === 'vault'
          ? ''
          : form.value.keyPath,
      secret: form.value.secret ? form.value.secret : null,
      btApiKey: form.value.btApiKey ? form.value.btApiKey : null,
      rmqPassword: form.value.rmqPassword ? form.value.rmqPassword : null,
      proxyPassword: form.value.proxyPassword ? form.value.proxyPassword : null,
      tags: [...form.value.tags],
      enabledMenus: customizeMenus.value
        ? ALL_SERVER_MENU_KEYS.filter((k) => k === 'overview' || menuSelection.value.includes(k))
        : null,
    }
    await api.saveServer(payload)
    showModal.value = false
    bannerMsg.value = `已保存服务器「${form.value.name}」配置`
    emit('changed')
  } catch (e) {
    formError.value = String(e)
  } finally {
    saving.value = false
  }
}

async function removeServer(srv: ServerConfig) {
  if (!confirm(`确定删除服务器「${srv.name}」及其本地监控历史吗？`)) return
  await api.deleteServer(srv.id)
  emit('changed')
}

async function cloneOne(id: number) {
  await api.cloneServer(id)
  bannerMsg.value = '已克隆服务器配置（默认关闭自动连接，请核对主机信息后启用）'
  emit('changed')
}

async function resetFp(srv: ServerConfig) {
  await api.resetServerFingerprint(srv.id)
  bannerMsg.value = `已清除「${srv.name}」的旧主机指纹，下次连接将重新记录`
  emit('changed')
}

async function scanSshConfig() {
  const list = await api.scanLocalSshConfig()
  candidates.value = list
  selectedAliases.value = list.map((c) => c.alias)
  showImportModal.value = true
}

async function confirmImportCandidates() {
  const picked = candidates.value.filter((c) => selectedAliases.value.includes(c.alias))
  const count = await api.importSshCandidates(picked)
  showImportModal.value = false
  bannerMsg.value = `成功从 ~/.ssh/config 导入 ${count} 台服务器`
  emit('changed')
}

async function openExport() {
  jsonMode.value = 'export'
  jsonText.value = await api.exportServersJson()
  showJsonModal.value = true
}

function openImportJson() {
  jsonMode.value = 'import'
  jsonText.value = ''
  showJsonModal.value = true
}

async function copyOrSaveExport() {
  if (isTauriEnv()) {
    const path = await save({
      defaultPath: 'server-ops-servers.json',
      filters: [{ name: 'JSON', extensions: ['json'] }],
    })
    if (path) {
      await navigator.clipboard?.writeText(jsonText.value)
      bannerMsg.value = '已复制脱敏配置到剪贴板（可粘贴保存）'
      return
    }
  }
  await navigator.clipboard?.writeText(jsonText.value)
  bannerMsg.value = '已复制脱敏配置到剪贴板'
}

async function confirmImportJson() {
  const count = await api.importServersJson(jsonText.value)
  showJsonModal.value = false
  bannerMsg.value = `成功导入 ${count} 条服务器配置（密码需单独补充）`
  emit('changed')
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

function openServerMenu(srv: ServerConfig, ev: MouseEvent, fromButton = false) {
  const pos = fromButton ? menuAnchorFromEvent(ev) : { x: ev.clientX, y: ev.clientY }
  const addr = `${srv.username}@${srv.host}:${srv.port}`
  const items: ContextMenuItem[] = [
    {
      label: '进入服务器管理',
      icon: ArrowRight,
      action: () => emit('enter-server', srv.id),
    },
    {
      label: '打开 SSH 终端',
      icon: Terminal,
      action: () => emit('open-terminal', srv.id),
    },
    {
      label: '打开文件管理',
      icon: FolderOpen,
      action: () => emit('open-files', srv.id, ''),
    },
    { divider: true },
    { label: '编辑配置', icon: Edit3, action: () => openEdit(srv) },
    { label: '克隆节点', icon: Copy, action: () => cloneOne(srv.id) },
    {
      label: '复制连接地址',
      icon: Copy,
      action: async () => {
        const ok = await copyToClipboard(addr)
        bannerMsg.value = ok ? `已复制地址：${addr}` : '复制失败'
      },
    },
  ]
  if (srv.hostFingerprint) {
    items.push({
      label: '重置主机指纹',
      icon: ShieldAlert,
      action: () => resetFp(srv),
    })
  }
  items.push(
    { divider: true },
    { label: '删除节点', icon: Trash2, danger: true, action: () => removeServer(srv) }
  )
  ctxMenu.value = { open: true, x: pos.x, y: pos.y, title: srv.name, items }
}
</script>

<template>
  <div class="srv-page">
    <div class="toolbar">
      <div>
        <h2 class="page-title">服务器 SSH 连接配置</h2>
        <div class="page-sub">
          敏感密码与私钥口令通过 Windows 凭据管理器加密保存；连接采用长连接复用 + 失败退避，避免触发宝塔 Fail2Ban 误封。
        </div>
      </div>
      <div class="toolbar-actions">
        <button class="btn" @click="emit('navigate', 'ssh_keys')"><KeyRound :size="14" /> SSH 密钥库</button>
        <button class="btn" @click="emit('navigate', 'alerts')"><Bell :size="14" /> 告警中心</button>
        <button class="btn" @click="scanSshConfig"><FolderOpen :size="14" /> 导入 ~/.ssh/config</button>
        <button class="btn" @click="openImportJson"><Upload :size="14" /> 导入 JSON</button>
        <button class="btn" @click="openExport"><Download :size="14" /> 导出配置</button>
        <button class="btn btn-primary" @click="openAdd"><Plus :size="14" /> 添加服务器</button>
      </div>
    </div>

    <div v-if="bannerMsg" class="card banner-info">
      <span>{{ bannerMsg }}</span>
      <button class="btn btn-sm" @click="bannerMsg = ''">关闭</button>
    </div>

    <div class="card table-card">
      <table class="srv-table">
        <thead>
          <tr>
            <th>名称 / 标签</th>
            <th>连接地址</th>
            <th>认证方式</th>
            <th>专属菜单</th>
            <th>采集周期</th>
            <th>主机指纹 (TOFU)</th>
            <th>运行状态</th>
            <th style="text-align: right">操作</th>
          </tr>
        </thead>
        <tbody>
          <tr v-if="servers.length === 0">
            <td colspan="8" class="empty-cell">暂无配置，点击右上角「添加服务器」或「导入 ~/.ssh/config」。</td>
          </tr>
          <tr v-for="srv in servers" :key="srv.id" @contextmenu.prevent="openServerMenu(srv, $event)">
            <td>
              <div class="srv-name srv-name-link" @click="emit('enter-server', srv.id)">{{ srv.name }}</div>
              <div class="srv-sub">{{ srv.groupName }} {{ srv.remark ? `· ${srv.remark}` : '' }}</div>
              <div v-if="srv.tags && srv.tags.length > 0" class="srv-tags-inline">
                <span v-for="t in srv.tags" :key="t" class="tag-pill-sm">{{ t }}</span>
              </div>
            </td>
            <td class="mono">
              <div>{{ srv.username }}@{{ srv.host }}:{{ srv.port }}</div>
              <div v-if="srv.proxyMode && srv.proxyMode !== 'direct'" class="srv-tags-inline">
                <span class="tag-pill-sm">
                  {{ srv.proxyMode === 'system' ? '跟随系统代理' : '自定义代理' }}
                </span>
              </div>
            </td>
            <td>
              <span class="badge badge-muted">
                <KeyRound :size="11" />
                <template v-if="srv.authType === 'key' && srv.sshKeyId">
                  密钥库 · {{ srv.sshKeyName || `#${srv.sshKeyId}` }}
                </template>
                <template v-else>
                  {{ srv.authType === 'key' ? '私钥文件' : '密码' }}
                  {{ srv.hasSavedSecret ? '· 已保存凭据' : '' }}
                </template>
              </span>
            </td>
            <td>
              <span class="badge badge-muted tabular">
                {{ srv.enabledMenus ? `${srv.enabledMenus.length} 项定制` : '全部菜单' }}
              </span>
            </td>
            <td class="tabular">{{ srv.pollIntervalSec }}s</td>
            <td class="mono fp-cell">
              <span v-if="srv.hostFingerprint">{{ srv.hostFingerprint.slice(0, 22) }}...</span>
              <span v-else style="color: var(--text-muted)">首次连接自动记录</span>
            </td>
            <td>
              <span class="badge" :class="statusLabel(runtimes[srv.id]?.status || 'idle').cls">
                {{ statusLabel(runtimes[srv.id]?.status || 'idle').text }}
              </span>
            </td>
            <td style="text-align: right">
              <div class="row-actions">
                <button class="btn btn-sm btn-primary" title="进入该服务器管理工作区" @click="emit('enter-server', srv.id)">
                  进入 <ArrowRight :size="12" />
                </button>
                <button class="btn btn-sm" title="编辑" @click="openEdit(srv)">编辑</button>
                <button
                  class="btn btn-sm"
                  title="更多操作（或右键点击行）"
                  @click.stop="openServerMenu(srv, $event, true)"
                >
                  <MoreHorizontal :size="13" />
                </button>
              </div>
            </td>
          </tr>
        </tbody>
      </table>
    </div>

    <!-- 新增/编辑服务器弹窗 -->
    <div v-if="showModal" class="modal-mask" @click.self="showModal = false">
      <div class="card modal-box">
        <div class="modal-head">
          <h3>{{ form.id ? '编辑服务器 SSH 配置' : '添加服务器' }}</h3>
          <button class="btn btn-sm" @click="showModal = false">关闭</button>
        </div>
        <div class="modal-body">
          <div class="form-grid">
            <label>
              <span>节点名称 *</span>
              <input v-model="form.name" placeholder="例如：香港轻量主站" />
            </label>
            <label>
              <span>分组</span>
              <input v-model="form.groupName" placeholder="生产 / 测试" />
            </label>
            <label>
              <span>主机 IP / 域名 *</span>
              <input v-model="form.host" placeholder="123.45.67.89" />
            </label>
            <label>
              <span>SSH 端口</span>
              <input v-model.number="form.port" type="number" min="1" max="65535" />
            </label>
            <label>
              <span>登录用户名</span>
              <input v-model="form.username" placeholder="root" />
            </label>
            <label>
              <span>认证方式</span>
              <select v-model="form.authType">
                <option value="password">密码认证</option>
                <option value="key">SSH 私钥认证</option>
              </select>
            </label>
          </div>

          <div v-if="form.authType === 'key'" class="key-source-box">
            <div class="key-source-tabs">
              <button
                type="button"
                class="btn btn-sm"
                :class="{ 'btn-primary': keySourceMode === 'vault' }"
                @click="keySourceMode = 'vault'"
              >
                从密钥库选择（推荐）
              </button>
              <button
                type="button"
                class="btn btn-sm"
                :class="{ 'btn-primary': keySourceMode === 'file' }"
                @click="keySourceMode = 'file'; form.sshKeyId = null"
              >
                手动指定本机私钥文件
              </button>
              <button
                type="button"
                class="btn btn-sm"
                style="margin-left: auto"
                @click="showModal = false; emit('navigate', 'ssh_keys')"
              >
                前往 SSH 密钥管理
              </button>
            </div>
            <label v-if="keySourceMode === 'vault'">
              <span>选择密钥库中的 SSH 密钥</span>
              <select v-model="form.sshKeyId">
                <option :value="null">-- 请选择密钥 --</option>
                <option v-for="k in sshKeys" :key="k.id" :value="k.id">
                  {{ k.name }} [{{ k.algorithm }}{{ k.keyBits ? ` ${k.keyBits}` : '' }}] · {{ k.fingerprint.slice(0, 22) }}
                </option>
              </select>
              <span v-if="sshKeys.length === 0" class="srv-sub">
                密钥库暂无密钥，可点击右侧「前往 SSH 密钥管理」一键生成或扫描导入本机 ~/.ssh/。
              </span>
            </label>
            <label v-else>
              <span>私钥文件路径</span>
              <div class="input-group">
                <input v-model="form.keyPath" placeholder="C:\Users\Administrator\.ssh\id_ed25519" style="flex: 1" />
                <button class="btn" type="button" @click="pickKeyFile">浏览...</button>
              </div>
            </label>
          </div>

          <div class="form-grid">
            <label>
              <span>{{
                form.authType === 'key'
                  ? keySourceMode === 'vault'
                    ? '临时覆盖口令 (密钥库已保存口令时留空)'
                    : '私钥口令 (无密码可留空)'
                  : 'SSH 登录密码'
              }}</span>
              <input
                v-model="form.secret"
                type="password"
                :placeholder="
                  form.authType === 'key' && keySourceMode === 'vault'
                    ? '留空直接使用密钥库中托管的口令'
                    : editingHasSecret
                      ? '已保存（留空则保持原凭据不变）'
                      : '输入密码'
                "
              />
            </label>
            <label>
              <span>备注</span>
              <input v-model="form.remark" placeholder="例如：宝塔面板端口 8888" />
            </label>
          </div>

          <div class="form-grid-4">
            <label>
              <span>采集频率(秒)</span>
              <input v-model.number="form.pollIntervalSec" type="number" min="3" max="3600" />
            </label>
            <label>
              <span>连接超时(秒)</span>
              <input v-model.number="form.connectTimeoutSec" type="number" min="3" max="60" />
            </label>
            <label>
              <span>保活心跳(秒)</span>
              <input v-model.number="form.keepaliveSec" type="number" min="10" max="300" />
            </label>
            <label>
              <span>退避上限(秒)</span>
              <input v-model.number="form.maxBackoffSec" type="number" min="15" max="600" />
            </label>
          </div>

          <div class="checks-row">
            <label class="chk">
              <input v-model="form.rememberSecret" type="checkbox" />
              <span>记住密码/口令（加密存入 Windows 凭据管理器）</span>
            </label>
            <label class="chk">
              <input v-model="form.autoConnect" type="checkbox" />
              <span>启动软件自动连接监控</span>
            </label>
            <label class="chk">
              <input v-model="form.enabled" type="checkbox" />
              <span>启用节点</span>
            </label>
          </div>

          <div class="bt-section">
            <div class="bt-head">
              <span><strong>SSH 连接代理（可选）</strong></span>
              <span style="font-size: 11.5px; color: var(--text-muted)">
                直连不通时可走本地系统代理或 HTTP/SOCKS5 代理
              </span>
            </div>
            <div class="bt-fields">
              <div class="form-row-full">
                <label>
                  <span>代理模式</span>
                  <select v-model="form.proxyMode">
                    <option value="direct">直连（默认）</option>
                    <option value="system">跟随系统代理（自动读取 Windows 代理 / 环境变量）</option>
                    <option value="custom">自定义代理（HTTP / SOCKS5）</option>
                  </select>
                </label>
              </div>
              <div v-if="form.proxyMode === 'system'" style="font-size: 11.5px; color: var(--text-secondary)">
                将自动读取当前 Windows 系统代理设置（遵守代理绕过列表）；若未开启系统代理则自动回退直连。注意避免将代理出口指向当前节点自身导致回环。
              </div>
              <template v-if="form.proxyMode === 'custom'">
                <div class="form-row-full">
                  <label>
                    <span>代理地址 *</span>
                    <input
                      v-model="form.proxyUrl"
                      class="mono"
                      placeholder="http://127.0.0.1:7897 或 socks5://127.0.0.1:7897"
                    />
                  </label>
                </div>
                <div class="form-grid">
                  <label>
                    <span>代理用户名（可选）</span>
                    <input v-model="form.proxyUsername" placeholder="无认证可留空" />
                  </label>
                  <label>
                    <span>代理密码（可选）</span>
                    <input
                      v-model="form.proxyPassword"
                      type="password"
                      :placeholder="editingHasProxyPassword ? '已保存（留空保持不变）' : '无认证可留空'"
                    />
                  </label>
                </div>
              </template>
            </div>
          </div>

          <div class="bt-section">
            <div class="bt-head">
              <label class="chk">
                <input v-model="form.btApiEnabled" type="checkbox" />
                <span><strong>启用宝塔面板端口联动（可选）</strong></span>
              </label>
              <button
                v-if="form.id && form.btApiEnabled"
                class="btn btn-sm"
                type="button"
                :disabled="testingBt"
                @click="runBtTest"
              >
                {{ testingBt ? '测试中...' : '测试宝塔 API 联动' }}
              </button>
            </div>
            <div v-if="form.btApiEnabled" class="bt-fields">
              <div class="form-grid">
                <label>
                  <span>宝塔面板地址</span>
                  <input v-model="form.btPanelUrl" class="mono" placeholder="https://127.0.0.1:8888 或 http://127.0.0.1:面板端口（自动兼容 SSL）" />
                </label>
                <label>
                  <span>宝塔 API 密钥 (Secret Key)</span>
                  <input
                    v-model="form.btApiKey"
                    type="password"
                    :placeholder="editingHasBtKey ? '已保存（留空保持不变）' : '在宝塔 设置 -> API接口 中获取'"
                  />
                </label>
              </div>
              <label class="chk">
                <input v-model="form.btViaSshTunnel" type="checkbox" />
                <span>通过 SSH 本地回环转发调用（推荐，宝塔白名单只需填 127.0.0.1，无需开放公网面板端口）</span>
              </label>
              <div v-if="btTestResult" class="test-box" :class="btTestResult.ok ? 'test-ok' : 'test-fail'">
                <div><strong>{{ btTestResult.ok ? '宝塔联动成功' : '宝塔联动失败' }}</strong></div>
                <div>{{ btTestResult.message }}</div>
                <div v-if="btTestResult.apiFlavor" class="mono">接口版本：{{ btTestResult.apiFlavor }}</div>
              </div>
            </div>
          </div>

          <div class="bt-section">
            <div class="bt-head">
              <label class="chk">
                <input v-model="form.rmqEnabled" type="checkbox" />
                <span><strong>启用 RabbitMQ 接管联动（可选）</strong></span>
              </label>
              <button
                v-if="form.id && form.rmqEnabled"
                class="btn btn-sm"
                type="button"
                :disabled="testingRmq"
                @click="runRmqTest"
              >
                {{ testingRmq ? '测试中...' : '测试 RabbitMQ API 连通' }}
              </button>
            </div>
            <div v-if="form.rmqEnabled" class="bt-fields">
              <div class="form-grid">
                <label>
                  <span>Management 地址</span>
                  <input v-model="form.rmqUrl" class="mono" placeholder="http://127.0.0.1:15670 或 http://127.0.0.1:15672" />
                </label>
                <label>
                  <span>部署名称提示（可选，留空自动探测）</span>
                  <input v-model="form.rmqDeployHint" class="mono" placeholder="如 rabbitmq_7hCD 或 rabbitmq-server" />
                </label>
              </div>
              <div class="form-grid">
                <label>
                  <span>Management 用户名</span>
                  <input v-model="form.rmqUsername" class="mono" placeholder="guest / admin" />
                </label>
                <label>
                  <span>Management 密码</span>
                  <input
                    v-model="form.rmqPassword"
                    type="password"
                    :placeholder="editingHasRmqPassword ? '已保存（留空保持不变）' : '输入 Management 登录密码'"
                  />
                </label>
              </div>
              <label class="chk">
                <input v-model="form.rmqViaSshTunnel" type="checkbox" />
                <span>通过 SSH 本地回环隧道访问（推荐）</span>
              </label>
              <div v-if="rmqTestResult" class="test-box" :class="rmqTestResult.ok ? 'test-ok' : 'test-fail'">
                <div><strong>{{ rmqTestResult.ok ? 'RabbitMQ API 连通成功' : 'RabbitMQ API 连通失败' }}</strong></div>
                <div>{{ rmqTestResult.message }}</div>
              </div>
            </div>
          </div>

          <div class="bt-section">
            <div class="bt-head">
              <strong>服务器标签（用于监控总览筛选分组）</strong>
            </div>
            <div class="tag-editor-row">
              <input
                v-model="tagDraft"
                placeholder="输入标签后按回车添加（如：生产、宝塔、华东）"
                @keydown.enter.prevent="addFormTag()"
                @keydown.,.prevent="addFormTag()"
              />
              <button class="btn btn-sm" type="button" @click="addFormTag()">添加</button>
            </div>
            <div v-if="form.tags.length > 0" class="srv-tags-inline">
              <span v-for="t in form.tags" :key="t" class="tag-pill-sm tag-pill-edit">
                {{ t }}
                <button type="button" class="tag-rm-btn" @click="removeFormTag(t)">
                  <X :size="10" />
                </button>
              </span>
            </div>
            <div v-if="allExistingTags.length > 0" class="srv-tags-inline">
              <span class="srv-sub">常用标签：</span>
              <button
                v-for="t in allExistingTags"
                :key="t"
                type="button"
                class="tag-suggest-btn"
                @click="addFormTag(t)"
              >
                + {{ t }}
              </button>
            </div>
          </div>

          <div class="bt-section">
            <div class="bt-head">
              <label class="chk">
                <input v-model="customizeMenus" type="checkbox" />
                <span><strong>定制该服务器专属功能菜单（按需隐藏未装组件）</strong></span>
              </label>
              <div v-if="customizeMenus" style="display: flex; gap: 6px">
                <button class="btn btn-sm" type="button" @click="menuSelection = [...ALL_SERVER_MENU_KEYS]">全选</button>
                <button class="btn btn-sm" type="button" @click="menuSelection = [...BASIC_SERVER_MENU_KEYS]">仅基础运维</button>
              </div>
            </div>
            <div v-if="!customizeMenus" class="srv-sub">
              未开启定制时默认显示全部功能菜单；也可进入该服务器后使用「一键探测远端环境」自动匹配。
            </div>
            <div v-else class="menu-check-grid">
              <label
                v-for="item in SERVER_MENU_ITEMS"
                :key="item.key"
                class="menu-check-item"
                :class="{ locked: item.required }"
              >
                <input
                  type="checkbox"
                  :checked="item.required || menuSelection.includes(item.key)"
                  :disabled="item.required"
                  @change="toggleFormMenu(item.key)"
                />
                <span>{{ item.label }}</span>
              </label>
            </div>
          </div>

          <div v-if="testResult" class="test-box" :class="testResult.ok ? 'test-ok' : 'test-fail'">
            <div>
              <strong>{{ testResult.ok ? '连接成功' : '连接失败' }}</strong>
              <span v-if="testResult.latencyMs" class="tabular"> ({{ testResult.latencyMs }} ms)</span>
            </div>
            <div>{{ testResult.message }}</div>
            <div v-if="testResult.osInfo" class="mono">系统：{{ testResult.osInfo }} · Docker: {{ testResult.hasDocker ? '已安装' : '未检测到' }}</div>
            <div v-if="testResult.fingerprint" class="mono">指纹：{{ testResult.fingerprint }}</div>
          </div>

          <div v-if="formError" class="err-line">{{ formError }}</div>
        </div>
        <div class="modal-foot">
          <button class="btn" :disabled="testing" @click="runTest">
            {{ testing ? '测试连接中...' : '一键测试 SSH 连接' }}
          </button>
          <div style="display: flex; gap: 8px">
            <button class="btn" @click="showModal = false">取消</button>
            <button class="btn btn-primary" :disabled="saving" @click="submitForm">
              {{ saving ? '保存中...' : '保存配置' }}
            </button>
          </div>
        </div>
      </div>
    </div>

    <!-- 导入 ~/.ssh/config 弹窗 -->
    <div v-if="showImportModal" class="modal-mask" @click.self="showImportModal = false">
      <div class="card modal-box">
        <div class="modal-head">
          <h3>从本机 ~/.ssh/config 导入</h3>
          <button class="btn btn-sm" @click="showImportModal = false">关闭</button>
        </div>
        <div class="modal-body">
          <div v-if="candidates.length === 0" class="empty-cell">未在当前用户目录下发现可用的 ~/.ssh/config 主机条目。</div>
          <div v-else class="cand-list">
            <label v-for="c in candidates" :key="c.alias" class="cand-item">
              <input v-model="selectedAliases" type="checkbox" :value="c.alias" />
              <div>
                <div><strong>{{ c.alias }}</strong> <span class="mono">{{ c.username }}@{{ c.host }}:{{ c.port }}</span></div>
                <div class="srv-sub mono">{{ c.authType === 'key' ? `私钥: ${c.keyPath}` : '密码认证' }}</div>
              </div>
            </label>
          </div>
        </div>
        <div class="modal-foot">
          <span class="srv-sub">已选 {{ selectedAliases.length }} 项</span>
          <button class="btn btn-primary" :disabled="selectedAliases.length === 0" @click="confirmImportCandidates">
            导入选中服务器
          </button>
        </div>
      </div>
    </div>

    <!-- 导入/导出 JSON 弹窗 -->
    <div v-if="showJsonModal" class="modal-mask" @click.self="showJsonModal = false">
      <div class="card modal-box">
        <div class="modal-head">
          <h3>{{ jsonMode === 'export' ? '导出脱敏服务器配置 (不含密码)' : '导入 JSON 配置' }}</h3>
          <button class="btn btn-sm" @click="showJsonModal = false">关闭</button>
        </div>
        <div class="modal-body">
          <textarea
            v-model="jsonText"
            rows="12"
            class="mono"
            style="width: 100%; resize: vertical"
            :readonly="jsonMode === 'export'"
            placeholder="在此粘贴之前导出的 ServerOps JSON 配置..."
          />
        </div>
        <div class="modal-foot">
          <button v-if="jsonMode === 'export'" class="btn btn-primary" @click="copyOrSaveExport">复制到剪贴板</button>
          <button v-else class="btn btn-primary" :disabled="!jsonText.trim()" @click="confirmImportJson">执行导入</button>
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
.srv-page {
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
.toolbar-actions {
  display: flex;
  gap: 8px;
  flex-wrap: wrap;
}
.banner-info {
  padding: 10px 14px;
  border-color: rgba(47, 129, 247, 0.4);
  background: var(--accent-soft);
  display: flex;
  justify-content: space-between;
  align-items: center;
}
.table-card {
  overflow-x: auto;
}
.srv-table {
  width: 100%;
  border-collapse: collapse;
}
.srv-table th,
.srv-table td {
  padding: 11px 14px;
  text-align: left;
  border-bottom: 1px solid var(--border-subtle);
}
.srv-table th {
  font-size: 12px;
  color: var(--text-secondary);
  font-weight: 600;
}
.srv-table tr:last-child td {
  border-bottom: none;
}
.srv-name {
  font-weight: 600;
}
.srv-sub {
  font-size: 11.5px;
  color: var(--text-secondary);
}
.fp-cell {
  font-size: 11.5px;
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
.modal-mask {
  position: fixed;
  inset: 0;
  background: rgba(0, 0, 0, 0.62);
  display: flex;
  align-items: center;
  justify-content: center;
  z-index: 40;
  padding: 20px;
}
.modal-box {
  width: 100%;
  max-width: 680px;
  max-height: 90vh;
  display: flex;
  flex-direction: column;
}
.modal-head {
  padding: 14px 18px;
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
  padding: 16px 18px;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.modal-foot {
  padding: 12px 18px;
  border-top: 1px solid var(--border-subtle);
  display: flex;
  justify-content: space-between;
  align-items: center;
}
.form-grid {
  display: grid;
  grid-template-columns: repeat(2, 1fr);
  gap: 10px;
}
.form-grid-4 {
  display: grid;
  grid-template-columns: repeat(4, 1fr);
  gap: 10px;
}
.form-grid label,
.form-grid-4 label,
.form-row-full label {
  display: flex;
  flex-direction: column;
  gap: 5px;
  font-size: 12px;
  color: var(--text-secondary);
}
.input-group {
  display: flex;
  gap: 8px;
}
.checks-row {
  display: flex;
  flex-wrap: wrap;
  gap: 16px;
  padding-top: 4px;
}
.chk {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  cursor: pointer;
  color: var(--text-primary);
}
.test-box {
  padding: 10px 12px;
  border-radius: var(--radius-md);
  font-size: 12px;
  display: flex;
  flex-direction: column;
  gap: 3px;
}
.test-ok {
  background: var(--ok-soft);
  border: 1px solid rgba(63, 185, 80, 0.4);
}
.test-fail {
  background: var(--danger-soft);
  border: 1px solid rgba(248, 81, 73, 0.4);
}
.err-line {
  color: var(--danger);
  font-size: 12.5px;
}
.cand-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.cand-item {
  display: flex;
  align-items: flex-start;
  gap: 10px;
  padding: 8px 10px;
  border: 1px solid var(--border-subtle);
  border-radius: var(--radius-md);
  cursor: pointer;
}
.bt-section {
  padding: 12px;
  border-radius: var(--radius-md);
  background: var(--bg-elevated);
  border: 1px solid var(--border-subtle);
  display: flex;
  flex-direction: column;
  gap: 10px;
}
.bt-head {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 8px;
}
.bt-fields {
  display: flex;
  flex-direction: column;
  gap: 10px;
}
.key-source-box {
  padding: 10px 12px;
  border-radius: var(--radius-md);
  background: var(--bg-elevated);
  border: 1px solid var(--border-subtle);
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.key-source-box label {
  display: flex;
  flex-direction: column;
  gap: 5px;
  font-size: 12px;
  color: var(--text-secondary);
}
.key-source-tabs {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  align-items: center;
}
.srv-name-link {
  cursor: pointer;
  color: var(--text-primary);
}
.srv-name-link:hover {
  color: var(--accent);
}
.srv-tags-inline {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 5px;
  margin-top: 4px;
}
.tag-pill-sm {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  padding: 1px 7px;
  border-radius: 999px;
  font-size: 11px;
  color: var(--accent);
  background: var(--accent-soft);
  border: 1px solid rgba(47, 129, 247, 0.25);
}
.tag-pill-edit {
  padding-right: 4px;
}
.tag-rm-btn {
  border: none;
  background: transparent;
  color: inherit;
  padding: 1px;
  display: inline-flex;
  align-items: center;
}
.tag-editor-row {
  display: flex;
  gap: 8px;
}
.tag-editor-row input {
  flex: 1;
}
.tag-suggest-btn {
  border: 1px dashed var(--border-strong);
  background: transparent;
  color: var(--text-secondary);
  border-radius: 999px;
  padding: 1px 8px;
  font-size: 11px;
}
.tag-suggest-btn:hover {
  border-color: var(--accent);
  color: var(--text-primary);
}
.menu-check-grid {
  display: grid;
  grid-template-columns: repeat(3, 1fr);
  gap: 8px;
}
.menu-check-item {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 6px 9px;
  border: 1px solid var(--border-subtle);
  border-radius: var(--radius-sm);
  background: var(--bg-canvas);
  font-size: 12px;
  cursor: pointer;
}
.menu-check-item.locked {
  opacity: 0.75;
  cursor: default;
}
</style>
