<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { save } from '@tauri-apps/plugin-dialog'
import {
  Activity,
  Archive,
  Box,
  Cable,
  Copy,
  Download,
  Eye,
  FolderOpen,
  HeartPulse,
  KeyRound,
  Link2,
  ListChecks,
  Play,
  Plus,
  RefreshCw,
  RotateCw,
  ScrollText,
  Search,
  Send,
  Settings,
  Shield,
  Square,
  Terminal,
  Trash2,
  Unplug,
  Users,
  X,
} from 'lucide-vue-next'
import type {
  RmqBackupItem,
  RmqBindingItem,
  RmqConnectionItem,
  RmqDetectionResult,
  RmqExchangeItem,
  RmqOverviewResult,
  RmqPeekMessage,
  RmqPermissionItem,
  RmqQueueItem,
  RmqTestResult,
  RmqUserItem,
  RmqVhostItem,
  ServerConfig,
} from '../api/tauri'
import { api, isTauriEnv } from '../api/tauri'
import ContextMenu, { type ContextMenuItem } from '../components/ContextMenu.vue'
import { copyToClipboard } from '../utils/clipboard'
import { formatBytes } from '../utils/format'

const props = defineProps<{
  servers: ServerConfig[]
  visible?: boolean
  lockedServerId?: number | null
}>()

const emit = defineEmits<{
  (e: 'changed'): void
  (e: 'open-terminal', serverId: number, initialDir?: string, options?: { command?: string; title?: string }): void
  (e: 'open-files', serverId: number, path: string): void
  (e: 'navigate', tab: 'servers' | 'docker'): void
}>()

type SubTab = 'overview' | 'queues' | 'exchanges' | 'connections' | 'admin'

const targetId = ref<number | null>(null)
const subTab = ref<SubTab>('overview')
const loading = ref(false)
const busy = ref(false)
const errMsg = ref('')
const noticeMsg = ref('')
let noticeTimer: number | null = null

const detection = ref<RmqDetectionResult | null>(null)
const overview = ref<RmqOverviewResult | null>(null)
const overviewError = ref('')
const diagOutput = ref('')
const diagExit = ref<number | null>(null)

// 远端备份
const backupDir = ref('/www/backup/rabbitmq')
const backups = ref<RmqBackupItem[]>([])

// 队列
const vhostFilter = ref('')
const vhosts = ref<RmqVhostItem[]>([])
const queues = ref<RmqQueueItem[]>([])
const queueMode = ref<'api' | 'cli'>('api')
const queueHint = ref('')
const queueSearch = ref('')
const queueStateFilter = ref<'all' | 'backlog' | 'noconsumer'>('all')
const createQueueModal = ref({
  open: false,
  vhost: '/',
  name: '',
  queueType: 'classic' as 'classic' | 'quorum' | 'stream',
  durable: true,
  autoDelete: false,
})
const peekModal = ref({
  open: false,
  vhost: '/',
  queue: '',
  count: 5,
  loading: false,
  items: [] as RmqPeekMessage[],
})
const publishModal = ref({
  open: false,
  vhost: '/',
  exchange: '',
  routingKey: '',
  payload: '{"hello":"rabbitmq"}',
  deliveryMode: 2 as 1 | 2,
})
const deleteQueueModal = ref({
  open: false,
  item: null as RmqQueueItem | null,
  confirmName: '',
})

// 交换机与绑定
const exchanges = ref<RmqExchangeItem[]>([])
const bindings = ref<RmqBindingItem[]>([])
const exSearch = ref('')
const createExModal = ref({
  open: false,
  vhost: '/',
  name: '',
  exchangeType: 'direct' as 'direct' | 'topic' | 'fanout' | 'headers',
  durable: true,
  autoDelete: false,
  internal: false,
})
const createBindModal = ref({
  open: false,
  vhost: '/',
  exchange: '',
  destination: '',
  destinationType: 'queue' as 'queue' | 'exchange',
  routingKey: '',
})

// 连接
const connections = ref<RmqConnectionItem[]>([])

// VHost 与用户权限
const users = ref<RmqUserItem[]>([])
const userMode = ref<'api' | 'cli'>('api')
const userHint = ref('')
const permissions = ref<RmqPermissionItem[]>([])
const createVhostModal = ref({ open: false, name: '', description: '' })
const deleteVhostModal = ref({ open: false, name: '', confirmName: '' })
const upsertUserModal = ref({
  open: false,
  username: '',
  password: '',
  tags: 'administrator',
  useCli: false,
})
const pwdModal = ref({ open: false, username: '', newPassword: '' })
const permModal = ref({
  open: false,
  vhost: '/',
  username: '',
  configure: '.*',
  write: '.*',
  read: '.*',
})

// 日志弹窗
const logModal = ref({
  open: false,
  lines: 200,
  filter: '',
  text: '',
  loading: false,
})

// 快捷配置弹窗
const configModal = ref({
  open: false,
  rmqEnabled: true,
  rmqUrl: 'http://127.0.0.1:15672',
  rmqViaSshTunnel: true,
  rmqUsername: '',
  rmqPassword: '',
  rmqDeployHint: '',
  testing: false,
  saving: false,
  testResult: null as RmqTestResult | null,
})

const currentServer = computed(() => props.servers.find((s) => s.id === targetId.value) ?? null)
const apiReady = computed(
  () =>
    Boolean(currentServer.value?.rmqUrl?.trim()) &&
    Boolean(currentServer.value?.rmqUsername?.trim()) &&
    Boolean(currentServer.value?.hasSavedRmqPassword)
)

const filteredQueues = computed(() => {
  const q = queueSearch.value.trim().toLowerCase()
  return queues.value.filter((item) => {
    if (queueStateFilter.value === 'backlog' && item.messages === 0) return false
    if (queueStateFilter.value === 'noconsumer' && item.consumers > 0) return false
    if (!q) return true
    return item.name.toLowerCase().includes(q) || item.vhost.toLowerCase().includes(q)
  })
})

const filteredExchanges = computed(() => {
  const q = exSearch.value.trim().toLowerCase()
  if (!q) return exchanges.value
  return exchanges.value.filter(
    (e) => (e.name || '(AMQP default)').toLowerCase().includes(q) || e.exchangeType.toLowerCase().includes(q)
  )
})

function showNotice(msg: string) {
  noticeMsg.value = msg
  if (noticeTimer !== null) window.clearTimeout(noticeTimer)
  noticeTimer = window.setTimeout(() => {
    noticeMsg.value = ''
  }, 4500)
}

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

watch(
  [targetId, () => props.visible],
  ([sid, vis], prev) => {
    const prevSid = prev?.[0]
    if (!sid || vis === false || !isTauriEnv()) return
    if (sid !== prevSid) {
      detection.value = null
      overview.value = null
      queues.value = []
      exchanges.value = []
      bindings.value = []
      connections.value = []
      users.value = []
      permissions.value = []
      queueHint.value = ''
      userHint.value = ''
    }
    void loadOverview()
    if (subTab.value === 'queues') void loadQueues()
    if (subTab.value === 'exchanges' && apiReady.value) void loadExchangesAndBindings()
    if (subTab.value === 'connections' && apiReady.value) void loadConnections()
    if (subTab.value === 'admin') void loadAdminData()
  },
  { immediate: true }
)

watch(subTab, (tab) => {
  if (!targetId.value || !isTauriEnv()) return
  if (tab === 'queues') void loadQueues()
  if (tab === 'exchanges' && apiReady.value) void loadExchangesAndBindings()
  if (tab === 'connections' && apiReady.value) void loadConnections()
  if (tab === 'admin') void loadAdminData()
})

async function loadOverview() {
  if (!targetId.value || !isTauriEnv()) return
  loading.value = true
  errMsg.value = ''
  overviewError.value = ''
  try {
    detection.value = await api.rmqDetect(targetId.value)
    const [bRes] = await Promise.allSettled([
      api.rmqListBackups(targetId.value, backupDir.value),
    ])
    if (bRes.status === 'fulfilled') {
      backupDir.value = bRes.value.backupDir
      backups.value = bRes.value.items
    }
    if (apiReady.value) {
      try {
        overview.value = await api.rmqOverview(targetId.value)
      } catch (e) {
        overview.value = null
        overviewError.value = String(e)
      }
    } else {
      overview.value = null
    }
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    loading.value = false
  }
}

async function runServiceAction(action: 'start' | 'stop' | 'restart') {
  if (!targetId.value) return
  const label = action === 'start' ? '启动' : action === 'stop' ? '停止' : '重启'
  if (action !== 'start' && !confirm(`确定要${label}当前服务器上的 RabbitMQ 服务吗？`)) return
  busy.value = true
  errMsg.value = ''
  try {
    await api.rmqServiceAction(targetId.value, action)
    showNotice(`已执行${label} RabbitMQ 服务`)
    await loadOverview()
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

async function enableMgmtPlugin() {
  if (!targetId.value) return
  busy.value = true
  errMsg.value = ''
  try {
    const msg = await api.rmqEnableManagement(targetId.value)
    showNotice(msg)
    await loadOverview()
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

async function runDiagnostics() {
  if (!targetId.value) return
  busy.value = true
  errMsg.value = ''
  try {
    const res = await api.rmqDiagnostics(targetId.value)
    diagExit.value = res.exitCode
    diagOutput.value = res.stdout || res.stderr || '(无输出)'
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

async function openLogsModal() {
  if (!targetId.value) return
  logModal.value.open = true
  await refreshLogs()
}

async function refreshLogs() {
  if (!targetId.value) return
  logModal.value.loading = true
  try {
    logModal.value.text =
      (await api.rmqLogs(targetId.value, logModal.value.lines, logModal.value.filter)) || '(暂无日志输出)'
  } catch (e) {
    logModal.value.text = `读取日志失败: ${String(e)}`
  } finally {
    logModal.value.loading = false
  }
}

function openRmqFiles() {
  if (!targetId.value) return
  const path = detection.value?.composeWorkdir || detection.value?.hostDataDir || '/'
  emit('open-files', targetId.value, path)
}

function openRmqTerminal() {
  if (!targetId.value) return
  const det = detection.value
  if (det?.deployMode === 'docker' && det.containerName) {
    emit('open-terminal', targetId.value, det.composeWorkdir || det.hostDataDir || undefined, {
      command: `docker exec -it ${det.containerName} sh`,
      title: `RMQ容器(${det.containerName})`,
    })
  } else {
    emit('open-terminal', targetId.value, det?.hostDataDir || undefined, {
      title: 'RabbitMQ 终端',
    })
  }
}

function openConfigModal() {
  const srv = currentServer.value
  if (!srv) return
  configModal.value = {
    open: true,
    rmqEnabled: true,
    rmqUrl: srv.rmqUrl || detection.value?.suggestedUrl || 'http://127.0.0.1:15672',
    rmqViaSshTunnel: srv.rmqViaSshTunnel ?? true,
    rmqUsername: srv.rmqUsername || detection.value?.suggestedUsername || 'guest',
    rmqPassword: '',
    rmqDeployHint: srv.rmqDeployHint || detection.value?.containerName || '',
    testing: false,
    saving: false,
    testResult: null,
  }
}

function applyDetected() {
  if (!detection.value) return
  if (detection.value.suggestedUrl) configModal.value.rmqUrl = detection.value.suggestedUrl
  if (detection.value.suggestedUsername) configModal.value.rmqUsername = detection.value.suggestedUsername
  if (detection.value.containerName) configModal.value.rmqDeployHint = detection.value.containerName
  configModal.value.rmqViaSshTunnel = true
}

async function testQuickConfig() {
  if (!targetId.value) return
  configModal.value.testing = true
  configModal.value.testResult = null
  try {
    configModal.value.testResult = await api.rmqTestConnection(
      targetId.value,
      configModal.value.rmqUrl,
      configModal.value.rmqViaSshTunnel,
      configModal.value.rmqUsername,
      configModal.value.rmqPassword ? configModal.value.rmqPassword : null
    )
  } catch (e) {
    configModal.value.testResult = {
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
    configModal.value.testing = false
  }
}

async function saveQuickConfig() {
  if (!targetId.value) return
  configModal.value.saving = true
  errMsg.value = ''
  try {
    await api.rmqSaveQuickConfig({
      serverId: targetId.value,
      rmqEnabled: configModal.value.rmqEnabled,
      rmqUrl: configModal.value.rmqUrl,
      rmqViaSshTunnel: configModal.value.rmqViaSshTunnel,
      rmqUsername: configModal.value.rmqUsername,
      rmqDeployHint: configModal.value.rmqDeployHint,
      rmqPassword: configModal.value.rmqPassword ? configModal.value.rmqPassword : null,
    })
    configModal.value.open = false
    emit('changed')
    showNotice('RabbitMQ 接管配置已保存')
    await loadOverview()
    if (subTab.value === 'queues') await loadQueues()
    if (subTab.value === 'exchanges' && apiReady.value) await loadExchangesAndBindings()
    if (subTab.value === 'connections' && apiReady.value) await loadConnections()
    if (subTab.value === 'admin') await loadAdminData()
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    configModal.value.saving = false
  }
}

// ───────── 备份 ─────────

async function refreshBackups() {
  if (!targetId.value) return
  try {
    const res = await api.rmqListBackups(targetId.value, backupDir.value)
    backupDir.value = res.backupDir
    backups.value = res.items
  } catch (e) {
    errMsg.value = String(e)
  }
}

async function createBackupOnServer() {
  if (!targetId.value) return
  busy.value = true
  errMsg.value = ''
  try {
    const item = await api.rmqCreateBackup(targetId.value, backupDir.value)
    showNotice(`已生成远端备份：${item.filename} (${formatBytes(item.sizeBytes)})`)
    await refreshBackups()
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

async function downloadBackup(item: RmqBackupItem) {
  if (!targetId.value || !isTauriEnv()) return
  const dest = await save({ title: '下载 RabbitMQ 备份到本地', defaultPath: item.filename })
  if (!dest) return
  busy.value = true
  try {
    const res = await api.fsDownloadFile(targetId.value, item.fullPath, dest)
    if (res.ok) showNotice(`已下载至 ${dest}`)
    else errMsg.value = res.message
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

async function removeBackup(item: RmqBackupItem) {
  if (!targetId.value) return
  if (!confirm(`确定删除远端备份 ${item.filename} 吗？`)) return
  busy.value = true
  try {
    const msg = await api.rmqDeleteBackup(targetId.value, item.filename, backupDir.value)
    showNotice(msg)
    await refreshBackups()
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

async function exportDefinitionsLocal() {
  if (!targetId.value || !isTauriEnv()) return
  busy.value = true
  errMsg.value = ''
  try {
    const jsonText = await api.rmqExportDefinitions(targetId.value)
    const dest = await save({
      title: '导出 RabbitMQ Definitions JSON',
      defaultPath: `rabbitmq-definitions-${Date.now()}.json`,
    })
    if (!dest) return
    // 通过 clipboard/提示或本地写文件：前端用 Blob 下载兜底提示；实际写入通过 Tauri dialog 选路径后不可直接写盘，改用创建远端备份下载或浏览器 Blob
    const blob = new Blob([jsonText], { type: 'application/json' })
    const a = document.createElement('a')
    a.href = URL.createObjectURL(blob)
    a.download = dest.split(/[\\/]/).pop() || 'rabbitmq-definitions.json'
    a.click()
    URL.revokeObjectURL(a.href)
    showNotice('已导出 RabbitMQ Definitions JSON')
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

// ───────── 队列 ─────────

async function ensureVhostsLoaded() {
  if (!targetId.value || !apiReady.value) return
  try {
    vhosts.value = await api.rmqListVhosts(targetId.value)
  } catch {
    vhosts.value = []
  }
}

async function loadQueues() {
  if (!targetId.value) return
  loading.value = true
  errMsg.value = ''
  queueHint.value = ''
  try {
    if (apiReady.value) {
      try {
        await ensureVhostsLoaded()
        queues.value = await api.rmqListQueues(targetId.value, vhostFilter.value)
        queueMode.value = 'api'
        return
      } catch (e) {
        queueHint.value = `API 队列拉取受限（${String(e)}），已自动切换 SSH CLI 模式`
      }
    } else {
      queueHint.value = '未配置 Management API 账号密码，已切换 SSH CLI 模式读取队列'
    }
    queueMode.value = 'cli'
    queues.value = await api.rmqCliListQueues(targetId.value, vhostFilter.value || '/')
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    loading.value = false
  }
}

async function submitCreateQueue() {
  if (!targetId.value) return
  busy.value = true
  errMsg.value = ''
  try {
    const msg = await api.rmqCreateQueue({
      serverId: targetId.value,
      vhost: createQueueModal.value.vhost,
      name: createQueueModal.value.name,
      queueType: createQueueModal.value.queueType,
      durable: createQueueModal.value.durable,
      autoDelete: createQueueModal.value.autoDelete,
    })
    createQueueModal.value.open = false
    showNotice(msg)
    await loadQueues()
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

async function openPeek(q: RmqQueueItem) {
  if (!targetId.value) return
  peekModal.value = {
    open: true,
    vhost: q.vhost,
    queue: q.name,
    count: 5,
    loading: true,
    items: [],
  }
  await refreshPeek()
}

async function refreshPeek() {
  if (!targetId.value) return
  peekModal.value.loading = true
  try {
    peekModal.value.items = await api.rmqPeekQueue(
      targetId.value,
      peekModal.value.vhost,
      peekModal.value.queue,
      peekModal.value.count
    )
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    peekModal.value.loading = false
  }
}

function openPublishToQueue(q: RmqQueueItem) {
  publishModal.value = {
    open: true,
    vhost: q.vhost,
    exchange: '',
    routingKey: q.name,
    payload: '{"hello":"rabbitmq"}',
    deliveryMode: 2,
  }
}

function openPublishToExchange(ex: RmqExchangeItem) {
  publishModal.value = {
    open: true,
    vhost: ex.vhost,
    exchange: ex.name,
    routingKey: '',
    payload: '{"event":"test"}',
    deliveryMode: 2,
  }
}

async function submitPublish() {
  if (!targetId.value) return
  busy.value = true
  errMsg.value = ''
  try {
    const routed = await api.rmqPublishMessage({
      serverId: targetId.value,
      vhost: publishModal.value.vhost,
      exchange: publishModal.value.exchange,
      routingKey: publishModal.value.routingKey,
      payload: publishModal.value.payload,
      deliveryMode: publishModal.value.deliveryMode,
    })
    publishModal.value.open = false
    showNotice(routed ? '消息已成功路由投递' : '消息已发送，但当前无匹配绑定队列 (routed=false)')
    if (subTab.value === 'queues') await loadQueues()
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

async function runPurgeQueue(q: RmqQueueItem) {
  if (!targetId.value) return
  if (!confirm(`确定清空队列 ${q.name} (${q.messages} 条消息) 吗？此操作不可恢复！`)) return
  busy.value = true
  errMsg.value = ''
  try {
    const msg = await api.rmqPurgeQueue(targetId.value, q.vhost, q.name)
    showNotice(msg)
    await loadQueues()
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

async function confirmDeleteQueue() {
  if (!targetId.value || !deleteQueueModal.value.item) return
  const q = deleteQueueModal.value.item
  if (deleteQueueModal.value.confirmName.trim() !== q.name) return
  busy.value = true
  errMsg.value = ''
  try {
    const msg = await api.rmqDeleteQueue(targetId.value, q.vhost, q.name)
    deleteQueueModal.value.open = false
    showNotice(msg)
    await loadQueues()
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

// ───────── 交换机与绑定 ─────────

async function loadExchangesAndBindings() {
  if (!targetId.value || !apiReady.value) return
  loading.value = true
  errMsg.value = ''
  try {
    await ensureVhostsLoaded()
    const [ex, bd] = await Promise.all([
      api.rmqListExchanges(targetId.value, vhostFilter.value),
      api.rmqListBindings(targetId.value, vhostFilter.value),
    ])
    exchanges.value = ex
    bindings.value = bd
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    loading.value = false
  }
}

async function submitCreateExchange() {
  if (!targetId.value) return
  busy.value = true
  errMsg.value = ''
  try {
    const msg = await api.rmqCreateExchange({
      serverId: targetId.value,
      vhost: createExModal.value.vhost,
      name: createExModal.value.name,
      exchangeType: createExModal.value.exchangeType,
      durable: createExModal.value.durable,
      autoDelete: createExModal.value.autoDelete,
      internal: createExModal.value.internal,
    })
    createExModal.value.open = false
    showNotice(msg)
    await loadExchangesAndBindings()
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

async function removeExchange(ex: RmqExchangeItem) {
  if (!targetId.value) return
  if (!confirm(`确定删除交换机 ${ex.name} (vhost: ${ex.vhost}) 吗？`)) return
  busy.value = true
  errMsg.value = ''
  try {
    const msg = await api.rmqDeleteExchange(targetId.value, ex.vhost, ex.name)
    showNotice(msg)
    await loadExchangesAndBindings()
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

async function submitCreateBinding() {
  if (!targetId.value) return
  busy.value = true
  errMsg.value = ''
  try {
    const msg = await api.rmqCreateBinding({
      serverId: targetId.value,
      vhost: createBindModal.value.vhost,
      exchange: createBindModal.value.exchange,
      destination: createBindModal.value.destination,
      destinationType: createBindModal.value.destinationType,
      routingKey: createBindModal.value.routingKey,
    })
    createBindModal.value.open = false
    showNotice(msg)
    await loadExchangesAndBindings()
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

async function removeBinding(b: RmqBindingItem) {
  if (!targetId.value) return
  if (!confirm(`确定解除绑定 ${b.source} -> ${b.destination} (${b.routingKey}) 吗？`)) return
  busy.value = true
  errMsg.value = ''
  try {
    const msg = await api.rmqDeleteBinding(
      targetId.value,
      b.vhost,
      b.source,
      b.destination,
      b.destinationType,
      b.propertiesKey
    )
    showNotice(msg)
    await loadExchangesAndBindings()
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

// ───────── 连接监控 ─────────

async function loadConnections() {
  if (!targetId.value || !apiReady.value) return
  loading.value = true
  errMsg.value = ''
  try {
    connections.value = await api.rmqListConnections(targetId.value)
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    loading.value = false
  }
}

async function forceCloseConnection(c: RmqConnectionItem) {
  if (!targetId.value) return
  if (!confirm(`确定强制断开客户端连接 ${c.name} (${c.user}) 吗？`)) return
  busy.value = true
  errMsg.value = ''
  try {
    const msg = await api.rmqCloseConnection(targetId.value, c.name)
    showNotice(msg)
    await loadConnections()
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

// ───────── VHost 与用户权限 ─────────

async function loadAdminData() {
  if (!targetId.value) return
  loading.value = true
  errMsg.value = ''
  userHint.value = ''
  try {
    if (apiReady.value) {
      try {
        const [vh, us, pm] = await Promise.all([
          api.rmqListVhosts(targetId.value),
          api.rmqListUsers(targetId.value),
          api.rmqListPermissions(targetId.value),
        ])
        vhosts.value = vh
        users.value = us
        permissions.value = pm
        userMode.value = 'api'
        return
      } catch (e) {
        userHint.value = `API 管理受限（${String(e)}），已自动切换 SSH CLI 应急模式`
      }
    } else {
      userHint.value = '未配置 Management API 账号密码，使用 rabbitmqctl CLI 应急模式管理用户'
    }
    users.value = await api.rmqCliListUsers(targetId.value)
    userMode.value = 'cli'
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    loading.value = false
  }
}

async function submitCreateVhost() {
  if (!targetId.value) return
  busy.value = true
  errMsg.value = ''
  try {
    const msg = await api.rmqCreateVhost(
      targetId.value,
      createVhostModal.value.name,
      createVhostModal.value.description
    )
    createVhostModal.value.open = false
    showNotice(msg)
    await loadAdminData()
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

async function confirmDeleteVhost() {
  if (!targetId.value) return
  if (deleteVhostModal.value.confirmName.trim() !== deleteVhostModal.value.name) return
  busy.value = true
  errMsg.value = ''
  try {
    const msg = await api.rmqDeleteVhost(targetId.value, deleteVhostModal.value.name)
    deleteVhostModal.value.open = false
    showNotice(msg)
    await loadAdminData()
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

async function submitUpsertUser() {
  if (!targetId.value) return
  busy.value = true
  errMsg.value = ''
  try {
    const tags = upsertUserModal.value.tags
      .split(',')
      .map((s) => s.trim())
      .filter(Boolean)
    const msg = await api.rmqUpsertUser(
      {
        serverId: targetId.value,
        username: upsertUserModal.value.username,
        password: upsertUserModal.value.password,
        tags,
      },
      upsertUserModal.value.useCli
    )
    upsertUserModal.value.open = false
    showNotice(msg)
    await loadAdminData()
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

async function submitCliPwd() {
  if (!targetId.value) return
  busy.value = true
  errMsg.value = ''
  try {
    const msg = await api.rmqCliChangePassword(
      targetId.value,
      pwdModal.value.username,
      pwdModal.value.newPassword
    )
    pwdModal.value.open = false
    showNotice(msg)
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

async function removeUser(u: RmqUserItem) {
  if (!targetId.value) return
  if (!confirm(`确定删除 RabbitMQ 用户 ${u.name} 吗？`)) return
  busy.value = true
  errMsg.value = ''
  try {
    const msg = await api.rmqDeleteUser(targetId.value, u.name)
    showNotice(msg)
    await loadAdminData()
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

function openPermModal(u: RmqUserItem) {
  const existing = permissions.value.find((p) => p.user === u.name)
  permModal.value = {
    open: true,
    vhost: existing?.vhost || vhosts.value[0]?.name || '/',
    username: u.name,
    configure: existing?.configure || '.*',
    write: existing?.write || '.*',
    read: existing?.read || '.*',
  }
}

async function submitPermission() {
  if (!targetId.value) return
  busy.value = true
  errMsg.value = ''
  try {
    const msg = await api.rmqSetPermission({
      serverId: targetId.value,
      vhost: permModal.value.vhost,
      username: permModal.value.username,
      configure: permModal.value.configure,
      write: permModal.value.write,
      read: permModal.value.read,
    })
    permModal.value.open = false
    showNotice(msg)
    await loadAdminData()
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

// ───────────────────── 右键菜单 ─────────────────────

const ctxMenu = ref<{
  open: boolean
  x: number
  y: number
  title: string
  subtitle: string
  items: ContextMenuItem[]
}>({
  open: false,
  x: 0,
  y: 0,
  title: '',
  subtitle: '',
  items: [],
})

async function copyField(val: string, label: string) {
  if (!val) return
  const ok = await copyToClipboard(val)
  showNotice(ok ? `已复制${label}：${val}` : '复制失败')
}

function openQueueMenu(q: RmqQueueItem, ev: MouseEvent) {
  const isApi = queueMode.value === 'api'
  ctxMenu.value = {
    open: true,
    x: ev.clientX,
    y: ev.clientY,
    title: q.name,
    subtitle: `vhost: ${q.vhost} · 消息 ${q.messages}`,
    items: [
      {
        label: '预览消息 (Peek)',
        icon: Eye,
        disabled: !isApi,
        action: () => void openPeek(q),
      },
      {
        label: '发送测试消息',
        icon: Send,
        disabled: !isApi,
        action: () => openPublishToQueue(q),
      },
      { divider: true },
      {
        label: '复制队列名',
        icon: Copy,
        action: () => void copyField(q.name, '队列名'),
      },
      { divider: true },
      {
        label: '清空队列',
        icon: RefreshCw,
        danger: true,
        disabled: !isApi || q.messages === 0,
        action: () => void runPurgeQueue(q),
      },
      {
        label: '删除队列',
        icon: Trash2,
        danger: true,
        disabled: !isApi,
        action: () => {
          deleteQueueModal.value = { open: true, item: q, confirmName: '' }
        },
      },
    ],
  }
}

function openExchangeMenu(ex: RmqExchangeItem, ev: MouseEvent) {
  const items: ContextMenuItem[] = [
    {
      label: '发送测试消息',
      icon: Send,
      action: () => openPublishToExchange(ex),
    },
    {
      label: '复制交换机名',
      icon: Copy,
      action: () => void copyField(ex.name || '(AMQP default)', '交换机名'),
    },
  ]
  if (ex.name && !ex.name.startsWith('amq.')) {
    items.push(
      { divider: true },
      {
        label: '删除交换机',
        icon: Trash2,
        danger: true,
        action: () => void removeExchange(ex),
      }
    )
  }
  ctxMenu.value = {
    open: true,
    x: ev.clientX,
    y: ev.clientY,
    title: ex.name || '(AMQP default)',
    subtitle: `${ex.exchangeType} · vhost: ${ex.vhost}`,
    items,
  }
}

function openBindingMenu(b: RmqBindingItem, ev: MouseEvent) {
  const items: ContextMenuItem[] = [
    {
      label: '复制 Routing Key',
      icon: Copy,
      disabled: !b.routingKey,
      action: () => void copyField(b.routingKey, 'Routing Key'),
    },
  ]
  if (b.source) {
    items.push(
      { divider: true },
      {
        label: '解除绑定',
        icon: Link2,
        danger: true,
        action: () => void removeBinding(b),
      }
    )
  }
  ctxMenu.value = {
    open: true,
    x: ev.clientX,
    y: ev.clientY,
    title: `${b.source || '(AMQP default)'} → ${b.destination}`,
    subtitle: `vhost: ${b.vhost}`,
    items,
  }
}

function openConnectionMenu(c: RmqConnectionItem, ev: MouseEvent) {
  ctxMenu.value = {
    open: true,
    x: ev.clientX,
    y: ev.clientY,
    title: c.name,
    subtitle: `${c.user} · ${c.vhost}`,
    items: [
      {
        label: '复制连接名',
        icon: Copy,
        action: () => void copyField(c.name, '连接名'),
      },
      { divider: true },
      {
        label: '强制断开连接',
        icon: Unplug,
        danger: true,
        action: () => void forceCloseConnection(c),
      },
    ],
  }
}

function openBackupMenu(b: RmqBackupItem, ev: MouseEvent) {
  ctxMenu.value = {
    open: true,
    x: ev.clientX,
    y: ev.clientY,
    title: b.filename,
    subtitle: formatBytes(b.sizeBytes),
    items: [
      {
        label: '下载到本地',
        icon: Download,
        action: () => void downloadBackup(b),
      },
      {
        label: '复制远端路径',
        icon: Copy,
        action: () => void copyField(b.fullPath, '备份路径'),
      },
      { divider: true },
      {
        label: '删除备份',
        icon: Trash2,
        danger: true,
        action: () => void removeBackup(b),
      },
    ],
  }
}
</script>

<template>
  <div class="rmq-page">
    <div class="toolbar">
      <div>
        <h2 class="page-title">RabbitMQ 服务接管</h2>
        <div class="page-sub">
          双通道零侵入：支持宝塔 Docker（如 <span class="mono">rabbitmq_7hCD</span> 与非默认映射端口）及 Systemd 自动探测；经 SSH 隧道安全接管队列、交换机与集群状态。
        </div>
      </div>
      <div class="toolbar-actions">
        <select v-if="!lockedServerId" v-model="targetId" class="srv-select">
          <option v-if="servers.length === 0" :value="null">请先添加服务器</option>
          <option v-for="s in servers" :key="s.id" :value="s.id">
            {{ s.name }} ({{ s.host }})
          </option>
        </select>
        <button class="btn" :disabled="!targetId || loading" @click="openConfigModal">
          <Settings :size="14" /> API 配置
        </button>
        <button class="btn btn-primary" :disabled="!targetId || loading" @click="loadOverview">
          <RefreshCw :size="14" /> {{ loading ? '探测中...' : '重新探测' }}
        </button>
      </div>
    </div>

    <div v-if="errMsg" class="card err-banner">
      <span>{{ errMsg }}</span>
      <button class="btn btn-sm" @click="errMsg = ''">关闭</button>
    </div>
    <div v-if="noticeMsg" class="card ok-banner">
      <span>{{ noticeMsg }}</span>
    </div>

    <div class="subtab-bar">
      <button class="subtab" :class="{ active: subTab === 'overview' }" @click="subTab = 'overview'">
        <Activity :size="14" /> 概览与运维
      </button>
      <button class="subtab" :class="{ active: subTab === 'queues' }" @click="subTab = 'queues'">
        <ListChecks :size="14" /> 队列管理
      </button>
      <button class="subtab" :class="{ active: subTab === 'exchanges' }" @click="subTab = 'exchanges'">
        <Link2 :size="14" /> 交换机与绑定
      </button>
      <button class="subtab" :class="{ active: subTab === 'connections' }" @click="subTab = 'connections'">
        <Cable :size="14" /> 连接监控
      </button>
      <button class="subtab" :class="{ active: subTab === 'admin' }" @click="subTab = 'admin'">
        <Users :size="14" /> VHost 与用户
      </button>
    </div>

    <!-- Tab 1: 概览与运维 -->
    <div v-if="subTab === 'overview'" class="tab-body">
      <div v-if="!targetId" class="card empty-box">
        请先在「服务器配置」中添加服务器节点。
        <button class="btn btn-primary btn-sm" style="margin-left: 10px" @click="emit('navigate', 'servers')">前往配置</button>
      </div>
      <template v-else-if="detection">
        <div v-if="!detection.detected" class="card empty-box">
          <div>{{ detection.notes || '未检测到 RabbitMQ 实例' }}</div>
          <div style="margin-top: 10px; display: flex; justify-content: center; gap: 8px">
            <button class="btn btn-sm" @click="openConfigModal">填写容器名/服务名提示</button>
            <button class="btn btn-sm btn-primary" @click="loadOverview">重新探测</button>
          </div>
        </div>

        <template v-else>
          <div class="stat-grid">
            <div class="card stat-card">
              <div class="stat-label">运行状态</div>
              <div class="stat-val-row">
                <span class="badge" :class="detection.running ? 'badge-ok' : 'badge-warn'">
                  {{ detection.running ? '运行中' : '已停止' }}
                </span>
                <span class="mono muted-sm">{{ detection.statusText }}</span>
              </div>
              <div class="muted-sm mono">节点：{{ detection.nodeName || '-' }}</div>
            </div>
            <div class="card stat-card">
              <div class="stat-label">部署容器 / 服务</div>
              <div class="stat-val">
                {{
                  detection.deployMode === 'docker'
                    ? 'Docker 容器'
                    : detection.deployMode === 'process'
                      ? '原生进程'
                      : 'Systemd 服务'
                }}
              </div>
              <div class="muted-sm mono">
                {{ detection.deployMode === 'docker' ? detection.containerName : detection.serviceUnit }}
              </div>
            </div>
            <div class="card stat-card">
              <div class="stat-label">版本与管理插件</div>
              <div class="stat-val mono">v{{ detection.version || '未知' }}</div>
              <div class="stat-val-row">
                <span class="badge" :class="detection.managementEnabled ? 'badge-ok' : 'badge-warn'">
                  Management {{ detection.managementEnabled ? '已启用' : '未启用' }}
                </span>
              </div>
            </div>
            <div class="card stat-card">
              <div class="stat-label">端口映射 / 数据占用</div>
              <div class="stat-val mono tabular">
                AMQP {{ detection.amqpPort }} · Mgmt {{ detection.mgmtPort }}
              </div>
              <div class="muted-sm">磁盘占用：{{ detection.dataDiskUsage || '未知' }}</div>
            </div>
          </div>

          <div class="card action-bar">
            <div class="action-left">
              <button class="btn btn-sm" :disabled="busy || detection.running" @click="runServiceAction('start')">
                <Play :size="13" /> 启动
              </button>
              <button class="btn btn-sm" :disabled="busy" @click="runServiceAction('restart')">
                <RotateCw :size="13" /> 重启
              </button>
              <button class="btn btn-sm btn-danger" :disabled="busy || !detection.running" @click="runServiceAction('stop')">
                <Square :size="13" /> 停止
              </button>
              <button class="btn btn-sm" :disabled="busy" @click="openLogsModal">
                <ScrollText :size="13" /> 实时日志
              </button>
              <button class="btn btn-sm" :disabled="busy" @click="runDiagnostics">
                <HeartPulse :size="13" /> 健康体检
              </button>
              <button
                v-if="!detection.managementEnabled && detection.running"
                class="btn btn-sm btn-primary"
                :disabled="busy"
                @click="enableMgmtPlugin"
              >
                启用 Management 插件
              </button>
            </div>
            <div class="action-right">
              <button class="btn btn-sm" @click="openRmqFiles">
                <FolderOpen :size="13" /> 数据/应用目录
              </button>
              <button class="btn btn-sm" @click="openRmqTerminal">
                <Terminal :size="13" /> 进入终端
              </button>
              <button v-if="detection.composeProject" class="btn btn-sm" @click="emit('navigate', 'docker')">
                <Box :size="13" /> Docker 管理
              </button>
            </div>
          </div>

          <div v-if="diagOutput" class="card panel">
            <div class="panel-head">
              <strong>RabbitMQ 节点体检输出 (exit={{ diagExit }})</strong>
              <button class="btn btn-sm" @click="diagOutput = ''">清除</button>
            </div>
            <pre class="log-pre">{{ diagOutput }}</pre>
          </div>

          <div class="two-col">
            <div class="card panel">
              <div class="panel-head">
                <strong>API 集群概览与节点水位</strong>
                <button v-if="!apiReady" class="btn btn-sm btn-primary" @click="openConfigModal">
                  <KeyRound :size="12" /> 绑定 Management 账号 ({{ detection.suggestedUrl }})
                </button>
                <button v-else class="btn btn-sm" :disabled="busy" @click="exportDefinitionsLocal">
                  <Download :size="12" /> 导出 Definitions JSON
                </button>
              </div>
              <div v-if="!apiReady" class="empty-cell">
                已自动探测到管理端口 <span class="mono">{{ detection.mgmtPort }}</span>，点击右上角填入密码后即可实时查看消息吞吐、节点内存/磁盘告警与全部队列。
              </div>
              <div v-else-if="overviewError" class="empty-cell" style="color: var(--warn)">
                {{ overviewError }}
              </div>
              <template v-else-if="overview">
                <div class="kv-grid">
                  <div>
                    <span class="kv-k">消息总数 (Ready / Unacked)</span>
                    <span class="mono tabular">{{ overview.messagesTotal }} ({{ overview.messagesReady }} / {{ overview.messagesUnacknowledged }})</span>
                  </div>
                  <div>
                    <span class="kv-k">速率 (Publish / Deliver / Ack)</span>
                    <span class="mono tabular">{{ overview.publishRate.toFixed(1) }} / {{ overview.deliverRate.toFixed(1) }} / {{ overview.ackRate.toFixed(1) }} msg/s</span>
                  </div>
                  <div>
                    <span class="kv-k">对象统计</span>
                    <span class="mono tabular">连接 {{ overview.connectionsCount }} · 队列 {{ overview.queuesCount }} · 交换机 {{ overview.exchangesCount }} · 消费者 {{ overview.consumersCount }}</span>
                  </div>
                  <div>
                    <span class="kv-k">Erlang / 集群</span>
                    <span class="mono">{{ overview.erlangVersion }} · {{ overview.clusterName }}</span>
                  </div>
                </div>
                <div v-for="n in overview.nodes" :key="n.name" class="node-row">
                  <div>
                    <div class="mono"><strong>{{ n.name }}</strong></div>
                    <div class="muted-sm tabular">
                      内存: {{ formatBytes(n.memUsed) }} / {{ formatBytes(n.memLimit) }} · 磁盘余量: {{ formatBytes(n.diskFree) }} · FD: {{ n.fdUsed }}/{{ n.fdTotal }}
                    </div>
                  </div>
                  <div class="tag-row">
                    <span class="badge" :class="n.memAlarm ? 'badge-warn' : 'badge-ok'">
                      {{ n.memAlarm ? '内存告警' : '内存正常' }}
                    </span>
                    <span class="badge" :class="n.diskFreeAlarm ? 'badge-warn' : 'badge-ok'">
                      {{ n.diskFreeAlarm ? '磁盘告警' : '磁盘正常' }}
                    </span>
                  </div>
                </div>
              </template>
            </div>

            <div class="card panel">
              <div class="panel-head">
                <strong><Archive :size="14" style="vertical-align: -2px" /> 远端配置元数据备份</strong>
                <div class="tag-row">
                  <button class="btn btn-sm" :disabled="busy" @click="refreshBackups">刷新</button>
                  <button class="btn btn-primary btn-sm" :disabled="busy" @click="createBackupOnServer">
                    立即备份
                  </button>
                </div>
              </div>
              <div class="tag-row">
                <span class="muted-sm">目录：</span>
                <input v-model="backupDir" class="mono" style="flex: 1" />
              </div>
              <div class="backup-list">
                <div v-if="backups.length === 0" class="empty-cell">暂无备份文件（点击「立即备份」将导出全部队列/交换机/VHost/用户元数据）</div>
                <div v-for="b in backups" :key="b.fullPath" class="cron-row" @contextmenu.prevent.stop="openBackupMenu(b, $event)">
                  <div>
                    <div class="mono"><strong>{{ b.filename }}</strong></div>
                    <div class="muted-sm tabular">{{ formatBytes(b.sizeBytes) }} · {{ b.mtime }}</div>
                  </div>
                  <div class="tag-row">
                    <button class="btn btn-sm" :disabled="busy" @click="downloadBackup(b)">下载</button>
                    <button class="btn btn-sm btn-danger" :disabled="busy" @click="removeBackup(b)">
                      <Trash2 :size="12" />
                    </button>
                  </div>
                </div>
              </div>
            </div>
          </div>
        </template>
      </template>
    </div>

    <!-- Tab 2: 队列管理 -->
    <div v-if="subTab === 'queues'" class="tab-body">
      <div class="card sub-toolbar">
        <div class="search-box">
          <Search :size="14" />
          <input v-model="queueSearch" placeholder="搜索队列名..." />
        </div>
        <select v-if="apiReady" v-model="vhostFilter" class="filter-select" @change="loadQueues">
          <option value="">全部 VHost</option>
          <option v-for="v in vhosts" :key="v.name" :value="v.name">{{ v.name }}</option>
        </select>
        <select v-model="queueStateFilter" class="filter-select">
          <option value="all">全部队列</option>
          <option value="backlog">仅积压 (&gt;0)</option>
          <option value="noconsumer">无消费者</option>
        </select>
        <span class="badge badge-muted">{{ queueMode === 'api' ? 'API 模式' : 'SSH CLI 模式' }}</span>
        <button class="btn btn-sm" :disabled="loading" @click="loadQueues">
          <RefreshCw :size="13" /> 刷新
        </button>
        <button v-if="apiReady" class="btn btn-primary btn-sm" @click="createQueueModal.open = true">
          <Plus :size="13" /> 新建队列
        </button>
      </div>
      <div v-if="queueHint" class="card hint-banner">{{ queueHint }}</div>

      <div class="card table-card">
        <table class="data-table">
          <thead>
            <tr>
              <th>队列名 / VHost</th>
              <th>类型 / 特性</th>
              <th>总消息 (Ready / Unacked)</th>
              <th>消费者</th>
              <th>速率 (进 / 出)</th>
              <th style="text-align: right">操作</th>
            </tr>
          </thead>
          <tbody>
            <tr v-if="filteredQueues.length === 0">
              <td colspan="6" class="empty-cell">{{ loading ? '加载队列中...' : '暂无匹配队列' }}</td>
            </tr>
            <tr v-for="q in filteredQueues" :key="`${q.vhost}:${q.name}`" @contextmenu.prevent.stop="openQueueMenu(q, $event)">
              <td>
                <div class="mono"><strong>{{ q.name }}</strong></div>
                <div class="muted-sm mono">vhost: {{ q.vhost }}</div>
              </td>
              <td>
                <div class="tag-row">
                  <span class="badge badge-muted">{{ q.queueType }}</span>
                  <span v-if="q.durable" class="badge badge-ok">持久化</span>
                  <span v-if="q.autoDelete" class="badge badge-warn">自动删</span>
                </div>
              </td>
              <td class="mono tabular">
                <strong :style="q.messages > 0 ? 'color: var(--warn)' : ''">{{ q.messages }}</strong>
                <span class="muted-sm"> ({{ q.messagesReady }} / {{ q.messagesUnacknowledged }})</span>
              </td>
              <td class="tabular">{{ q.consumers }}</td>
              <td class="mono tabular">{{ q.publishRate.toFixed(1) }} / {{ q.deliverRate.toFixed(1) }}/s</td>
              <td style="text-align: right">
                <div v-if="queueMode === 'api'" class="row-actions">
                  <button class="btn btn-sm" title="只读预览消息" @click="openPeek(q)"><Eye :size="12" /> 预览</button>
                  <button class="btn btn-sm" title="发送测试消息" @click="openPublishToQueue(q)"><Send :size="12" /> 发消息</button>
                  <button class="btn btn-sm" :disabled="busy || q.messages === 0" @click="runPurgeQueue(q)">清空</button>
                  <button class="btn btn-sm btn-danger" @click="deleteQueueModal = { open: true, item: q, confirmName: '' }">
                    <Trash2 :size="12" />
                  </button>
                </div>
                <span v-else class="muted-sm">配置 API 解锁操作</span>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>

    <!-- Tab 3: 交换机与绑定 -->
    <div v-if="subTab === 'exchanges'" class="tab-body">
      <div v-if="!apiReady" class="card empty-box">
        <div>交换机与绑定管理需要连接 RabbitMQ Management API。</div>
        <button class="btn btn-primary" style="margin-top: 12px" @click="openConfigModal">
          <KeyRound :size="14" /> 配置 Management 账号密码
        </button>
      </div>
      <template v-else>
        <div class="card sub-toolbar">
          <div class="search-box">
            <Search :size="14" />
            <input v-model="exSearch" placeholder="搜索交换机名称或类型..." />
          </div>
          <select v-model="vhostFilter" class="filter-select" @change="loadExchangesAndBindings">
            <option value="">全部 VHost</option>
            <option v-for="v in vhosts" :key="v.name" :value="v.name">{{ v.name }}</option>
          </select>
          <button class="btn btn-sm" :disabled="loading" @click="loadExchangesAndBindings">
            <RefreshCw :size="13" /> 刷新
          </button>
          <button class="btn btn-sm" @click="createBindModal.open = true">
            <Link2 :size="13" /> 新建绑定
          </button>
          <button class="btn btn-primary btn-sm" @click="createExModal.open = true">
            <Plus :size="13" /> 新建交换机
          </button>
        </div>

        <div class="card table-card">
          <table class="data-table">
            <thead>
              <tr>
                <th>交换机名称</th>
                <th>VHost</th>
                <th>类型</th>
                <th>特性</th>
                <th style="text-align: right">操作</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="ex in filteredExchanges" :key="`${ex.vhost}:${ex.name}`" @contextmenu.prevent.stop="openExchangeMenu(ex, $event)">
                <td class="mono"><strong>{{ ex.name || '(AMQP default)' }}</strong></td>
                <td class="mono">{{ ex.vhost }}</td>
                <td><span class="badge badge-muted">{{ ex.exchangeType }}</span></td>
                <td>
                  <div class="tag-row">
                    <span v-if="ex.durable" class="badge badge-ok">持久化</span>
                    <span v-if="ex.internal" class="badge badge-warn">内部</span>
                  </div>
                </td>
                <td style="text-align: right">
                  <div class="row-actions">
                    <button class="btn btn-sm" @click="openPublishToExchange(ex)"><Send :size="12" /> 发消息</button>
                    <button
                      v-if="ex.name && !ex.name.startsWith('amq.')"
                      class="btn btn-sm btn-danger"
                      :disabled="busy"
                      @click="removeExchange(ex)"
                    >
                      <Trash2 :size="12" />
                    </button>
                  </div>
                </td>
              </tr>
            </tbody>
          </table>
        </div>

        <div class="card table-card">
          <div class="panel-head" style="padding: 10px 14px">
            <strong>绑定关系 ({{ bindings.length }})</strong>
          </div>
          <table class="data-table">
            <thead>
              <tr>
                <th>源交换机</th>
                <th>目标</th>
                <th>Routing Key</th>
                <th>VHost</th>
                <th style="text-align: right">操作</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="(b, idx) in bindings" :key="idx" @contextmenu.prevent.stop="openBindingMenu(b, $event)">
                <td class="mono">{{ b.source || '(AMQP default)' }}</td>
                <td class="mono">{{ b.destination }} <span class="muted-sm">({{ b.destinationType }})</span></td>
                <td class="mono">{{ b.routingKey || '-' }}</td>
                <td class="mono">{{ b.vhost }}</td>
                <td style="text-align: right">
                  <button
                    v-if="b.source"
                    class="btn btn-sm btn-danger"
                    :disabled="busy"
                    @click="removeBinding(b)"
                  >
                    解绑
                  </button>
                </td>
              </tr>
            </tbody>
          </table>
        </div>
      </template>
    </div>

    <!-- Tab 4: 连接监控 -->
    <div v-if="subTab === 'connections'" class="tab-body">
      <div v-if="!apiReady" class="card empty-box">
        <div>查看与强断活跃客户端连接需要配置 RabbitMQ Management API。</div>
        <button class="btn btn-primary" style="margin-top: 12px" @click="openConfigModal">
          <KeyRound :size="14" /> 配置 Management 账号密码
        </button>
      </div>
      <template v-else>
        <div class="card sub-toolbar">
          <strong>当前活跃客户端连接 ({{ connections.length }})</strong>
          <button class="btn btn-sm" :disabled="loading" @click="loadConnections">
            <RefreshCw :size="13" /> 刷新
          </button>
        </div>
        <div class="card table-card">
          <table class="data-table">
            <thead>
              <tr>
                <th>连接名称 / 客户端</th>
                <th>用户 / VHost</th>
                <th>通道数</th>
                <th>流量 (收 / 发)</th>
                <th>状态</th>
                <th style="text-align: right">操作</th>
              </tr>
            </thead>
            <tbody>
              <tr v-if="connections.length === 0">
                <td colspan="6" class="empty-cell">{{ loading ? '加载中...' : '当前无活跃客户端连接' }}</td>
              </tr>
              <tr v-for="c in connections" :key="c.name" @contextmenu.prevent.stop="openConnectionMenu(c, $event)">
                <td>
                  <div class="mono"><strong>{{ c.name }}</strong></div>
                  <div class="muted-sm">{{ c.clientProduct || c.clientAddr }}</div>
                </td>
                <td class="mono">{{ c.user }} · {{ c.vhost }}</td>
                <td class="tabular">{{ c.channels }}</td>
                <td class="mono tabular">{{ formatBytes(c.recvOct) }} / {{ formatBytes(c.sendOct) }}</td>
                <td><span class="badge badge-ok">{{ c.state || 'running' }}</span></td>
                <td style="text-align: right">
                  <button class="btn btn-sm btn-danger" :disabled="busy" @click="forceCloseConnection(c)">
                    <Unplug :size="12" /> 断开
                  </button>
                </td>
              </tr>
            </tbody>
          </table>
        </div>
      </template>
    </div>

    <!-- Tab 5: VHost 与用户 -->
    <div v-if="subTab === 'admin'" class="tab-body">
      <div v-if="userHint" class="card hint-banner">{{ userHint }}</div>

      <div v-if="userMode === 'api'" class="card table-card">
        <div class="panel-head" style="padding: 10px 14px">
          <strong>Virtual Hosts ({{ vhosts.length }})</strong>
          <button class="btn btn-primary btn-sm" @click="createVhostModal = { open: true, name: '', description: '' }">
            <Plus :size="13" /> 新建 VHost
          </button>
        </div>
        <table class="data-table">
          <thead>
            <tr>
              <th>名称</th>
              <th>描述</th>
              <th>消息数 (Ready / Unacked)</th>
              <th style="text-align: right">操作</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="v in vhosts" :key="v.name">
              <td class="mono"><strong>{{ v.name }}</strong></td>
              <td class="muted-sm">{{ v.description || '-' }}</td>
              <td class="mono tabular">{{ v.messages }} ({{ v.messagesReady }} / {{ v.messagesUnacknowledged }})</td>
              <td style="text-align: right">
                <button
                  v-if="v.name !== '/'"
                  class="btn btn-sm btn-danger"
                  :disabled="busy"
                  @click="deleteVhostModal = { open: true, name: v.name, confirmName: '' }"
                >
                  <Trash2 :size="12" />
                </button>
              </td>
            </tr>
          </tbody>
        </table>
      </div>

      <div class="card table-card">
        <div class="panel-head" style="padding: 10px 14px">
          <div class="tag-row">
            <strong>用户管理 ({{ users.length }})</strong>
            <span class="badge badge-muted">{{ userMode === 'api' ? 'API 模式' : 'CLI 应急模式' }}</span>
          </div>
          <div class="tag-row">
            <button class="btn btn-sm" :disabled="loading" @click="loadAdminData">
              <RefreshCw :size="13" /> 刷新
            </button>
            <button
              class="btn btn-primary btn-sm"
              @click="upsertUserModal = { open: true, username: '', password: '', tags: 'administrator', useCli: userMode === 'cli' }"
            >
              <Plus :size="13" /> 新建用户
            </button>
          </div>
        </div>
        <table class="data-table">
          <thead>
            <tr>
              <th>用户名</th>
              <th>角色标签</th>
              <th>权限范围</th>
              <th style="text-align: right">操作</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="u in users" :key="u.name">
              <td class="mono"><strong>{{ u.name }}</strong></td>
              <td>
                <div class="tag-row">
                  <span v-for="t in u.tags" :key="t" class="badge badge-warn">
                    <Shield :size="10" /> {{ t }}
                  </span>
                  <span v-if="u.tags.length === 0" class="muted-sm">无标签</span>
                </div>
              </td>
              <td class="mono muted-sm">
                {{ permissions.filter((p) => p.user === u.name).map((p) => `${p.vhost}[${p.configure}/${p.write}/${p.read}]`).join(' · ') || '-' }}
              </td>
              <td style="text-align: right">
                <div class="row-actions">
                  <button
                    class="btn btn-sm"
                    @click="pwdModal = { open: true, username: u.name, newPassword: '' }"
                  >
                    <KeyRound :size="12" /> 改密
                  </button>
                  <template v-if="userMode === 'api'">
                    <button class="btn btn-sm" @click="openPermModal(u)">权限</button>
                    <button class="btn btn-sm btn-danger" :disabled="busy" @click="removeUser(u)">
                      <Trash2 :size="12" />
                    </button>
                  </template>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>

    <!-- 弹窗：API 快捷配置 -->
    <div v-if="configModal.open" class="modal-mask" @click.self="configModal.open = false">
      <div class="card modal-box">
        <div class="modal-head">
          <h3>配置 RabbitMQ 接管参数</h3>
          <button class="btn btn-sm" @click="configModal.open = false"><X :size="14" /></button>
        </div>
        <div class="modal-body">
          <div class="form-grid">
            <label>
              <span>Management 地址</span>
              <input v-model="configModal.rmqUrl" class="mono" placeholder="http://127.0.0.1:15670" />
            </label>
            <label>
              <span>部署提示（容器名/服务名）</span>
              <input v-model="configModal.rmqDeployHint" class="mono" placeholder="rabbitmq_7hCD" />
            </label>
          </div>
          <div class="form-grid">
            <label>
              <span>Management 用户名</span>
              <input v-model="configModal.rmqUsername" class="mono" placeholder="guest / admin" />
            </label>
            <label>
              <span>Management 密码</span>
              <input
                v-model="configModal.rmqPassword"
                type="password"
                :placeholder="currentServer?.hasSavedRmqPassword ? '已保存（留空保持不变）' : '输入 Management 登录密码'"
              />
            </label>
          </div>
          <div class="tag-row" style="justify-content: space-between">
            <label class="chk">
              <input v-model="configModal.rmqViaSshTunnel" type="checkbox" />
              <span>通过 SSH 本地回环隧道访问（推荐）</span>
            </label>
            <button v-if="detection?.detected" class="btn btn-sm" type="button" @click="applyDetected">
              一键填入探测端口 ({{ detection.mgmtPort }})
            </button>
          </div>
          <div v-if="configModal.testResult" class="test-box" :class="configModal.testResult.ok ? 'test-ok' : 'test-fail'">
            <div><strong>{{ configModal.testResult.ok ? 'RabbitMQ API 连通成功' : 'RabbitMQ API 连通失败' }}</strong></div>
            <div>{{ configModal.testResult.message }}</div>
          </div>
        </div>
        <div class="modal-foot">
          <button class="btn" :disabled="configModal.testing" @click="testQuickConfig">
            {{ configModal.testing ? '测试中...' : '测试 API 连通' }}
          </button>
          <div class="tag-row">
            <button class="btn" @click="configModal.open = false">取消</button>
            <button class="btn btn-primary" :disabled="configModal.saving" @click="saveQuickConfig">
              {{ configModal.saving ? '保存中...' : '保存配置' }}
            </button>
          </div>
        </div>
      </div>
    </div>

    <!-- 弹窗：实时日志 -->
    <div v-if="logModal.open" class="modal-mask" @click.self="logModal.open = false">
      <div class="card modal-box modal-wide">
        <div class="modal-head">
          <h3>RabbitMQ 服务日志</h3>
          <button class="btn btn-sm" @click="logModal.open = false"><X :size="14" /></button>
        </div>
        <div class="modal-body">
          <div class="tag-row">
            <select v-model.number="logModal.lines">
              <option :value="100">最近 100 行</option>
              <option :value="200">最近 200 行</option>
              <option :value="500">最近 500 行</option>
              <option :value="1000">最近 1000 行</option>
            </select>
            <input v-model="logModal.filter" placeholder="关键字过滤..." style="flex: 1" @keyup.enter="refreshLogs" />
            <button class="btn btn-sm btn-primary" :disabled="logModal.loading" @click="refreshLogs">
              {{ logModal.loading ? '读取中...' : '刷新日志' }}
            </button>
          </div>
          <pre class="log-pre">{{ logModal.text }}</pre>
        </div>
      </div>
    </div>

    <!-- 弹窗：只读 Peek 消息 -->
    <div v-if="peekModal.open" class="modal-mask" @click.self="peekModal.open = false">
      <div class="card modal-box modal-wide">
        <div class="modal-head">
          <h3>只读预览消息：{{ peekModal.queue }} (ack_requeue_true)</h3>
          <button class="btn btn-sm" @click="peekModal.open = false"><X :size="14" /></button>
        </div>
        <div class="modal-body">
          <div class="tag-row" style="justify-content: space-between">
            <span class="muted-sm">消息读取后立即重新入队不丢失；并发消费场景下可能轻微影响尾部顺序。</span>
            <div class="tag-row">
              <select v-model.number="peekModal.count">
                <option :value="5">5 条</option>
                <option :value="10">10 条</option>
                <option :value="20">20 条</option>
              </select>
              <button class="btn btn-sm btn-primary" :disabled="peekModal.loading" @click="refreshPeek">刷新</button>
            </div>
          </div>
          <div v-if="peekModal.items.length === 0" class="empty-cell">
            {{ peekModal.loading ? '拉取消息中...' : '队列当前为空或无消息可预览' }}
          </div>
          <div v-for="(m, idx) in peekModal.items" :key="idx" class="card panel" style="gap: 6px">
            <div class="tag-row" style="justify-content: space-between">
              <span class="mono"><strong>#{{ idx + 1 }}</strong> exchange={{ m.exchange || '(default)' }} · routing_key={{ m.routingKey }}</span>
              <span class="muted-sm tabular">{{ formatBytes(m.payloadBytes) }} · {{ m.payloadEncoding }}</span>
            </div>
            <pre class="log-pre" style="max-height: 180px">{{ m.payload }}</pre>
          </div>
        </div>
      </div>
    </div>

    <!-- 弹窗：发送测试消息 -->
    <div v-if="publishModal.open" class="modal-mask" @click.self="publishModal.open = false">
      <div class="card modal-box">
        <div class="modal-head">
          <h3>发送测试消息</h3>
          <button class="btn btn-sm" @click="publishModal.open = false"><X :size="14" /></button>
        </div>
        <div class="modal-body">
          <div class="form-grid">
            <label><span>VHost</span><input v-model="publishModal.vhost" class="mono" /></label>
            <label><span>交换机（留空用默认交换机）</span><input v-model="publishModal.exchange" class="mono" /></label>
          </div>
          <div class="form-grid">
            <label><span>Routing Key</span><input v-model="publishModal.routingKey" class="mono" /></label>
            <label>
              <span>投递模式</span>
              <select v-model.number="publishModal.deliveryMode">
                <option :value="2">持久化 (2)</option>
                <option :value="1">非持久化 (1)</option>
              </select>
            </label>
          </div>
          <label class="col-label">
            <span>消息体 (Payload)</span>
            <textarea v-model="publishModal.payload" rows="5" class="mono" />
          </label>
        </div>
        <div class="modal-foot">
          <span />
          <div class="tag-row">
            <button class="btn" @click="publishModal.open = false">取消</button>
            <button class="btn btn-primary" :disabled="busy" @click="submitPublish">发送</button>
          </div>
        </div>
      </div>
    </div>

    <!-- 弹窗：新建队列 -->
    <div v-if="createQueueModal.open" class="modal-mask" @click.self="createQueueModal.open = false">
      <div class="card modal-box">
        <div class="modal-head">
          <h3>新建队列</h3>
          <button class="btn btn-sm" @click="createQueueModal.open = false"><X :size="14" /></button>
        </div>
        <div class="modal-body">
          <div class="form-grid">
            <label><span>VHost</span><input v-model="createQueueModal.vhost" class="mono" /></label>
            <label>
              <span>队列类型</span>
              <select v-model="createQueueModal.queueType">
                <option value="classic">classic</option>
                <option value="quorum">quorum</option>
                <option value="stream">stream</option>
              </select>
            </label>
          </div>
          <label class="col-label"><span>队列名称 *</span><input v-model="createQueueModal.name" class="mono" placeholder="orders.events" /></label>
          <div v-if="createQueueModal.queueType === 'classic'" class="tag-row">
            <label class="chk"><input v-model="createQueueModal.durable" type="checkbox" /> <span>持久化</span></label>
            <label class="chk"><input v-model="createQueueModal.autoDelete" type="checkbox" /> <span>自动删除</span></label>
          </div>
        </div>
        <div class="modal-foot">
          <span />
          <div class="tag-row">
            <button class="btn" @click="createQueueModal.open = false">取消</button>
            <button class="btn btn-primary" :disabled="busy || !createQueueModal.name.trim()" @click="submitCreateQueue">创建</button>
          </div>
        </div>
      </div>
    </div>

    <!-- 弹窗：删除队列核对 -->
    <div v-if="deleteQueueModal.open" class="modal-mask" @click.self="deleteQueueModal.open = false">
      <div class="card modal-box">
        <div class="modal-head">
          <h3>高危操作：删除队列</h3>
          <button class="btn btn-sm" @click="deleteQueueModal.open = false"><X :size="14" /></button>
        </div>
        <div class="modal-body">
          <div>请输入队列名称 <strong class="mono">{{ deleteQueueModal.item?.name }}</strong> 确认删除：</div>
          <input v-model="deleteQueueModal.confirmName" class="mono" />
        </div>
        <div class="modal-foot">
          <span />
          <div class="tag-row">
            <button class="btn" @click="deleteQueueModal.open = false">取消</button>
            <button
              class="btn btn-danger"
              :disabled="busy || deleteQueueModal.confirmName.trim() !== deleteQueueModal.item?.name"
              @click="confirmDeleteQueue"
            >
              确认删除
            </button>
          </div>
        </div>
      </div>
    </div>

    <!-- 弹窗：新建交换机 -->
    <div v-if="createExModal.open" class="modal-mask" @click.self="createExModal.open = false">
      <div class="card modal-box">
        <div class="modal-head">
          <h3>新建交换机</h3>
          <button class="btn btn-sm" @click="createExModal.open = false"><X :size="14" /></button>
        </div>
        <div class="modal-body">
          <div class="form-grid">
            <label><span>VHost</span><input v-model="createExModal.vhost" class="mono" /></label>
            <label>
              <span>类型</span>
              <select v-model="createExModal.exchangeType">
                <option value="direct">direct</option>
                <option value="topic">topic</option>
                <option value="fanout">fanout</option>
                <option value="headers">headers</option>
              </select>
            </label>
          </div>
          <label class="col-label"><span>名称 *</span><input v-model="createExModal.name" class="mono" /></label>
          <div class="tag-row">
            <label class="chk"><input v-model="createExModal.durable" type="checkbox" /> <span>持久化</span></label>
            <label class="chk"><input v-model="createExModal.autoDelete" type="checkbox" /> <span>自动删除</span></label>
            <label class="chk"><input v-model="createExModal.internal" type="checkbox" /> <span>内部交换机</span></label>
          </div>
        </div>
        <div class="modal-foot">
          <span />
          <div class="tag-row">
            <button class="btn" @click="createExModal.open = false">取消</button>
            <button class="btn btn-primary" :disabled="busy || !createExModal.name.trim()" @click="submitCreateExchange">创建</button>
          </div>
        </div>
      </div>
    </div>

    <!-- 弹窗：新建绑定 -->
    <div v-if="createBindModal.open" class="modal-mask" @click.self="createBindModal.open = false">
      <div class="card modal-box">
        <div class="modal-head">
          <h3>新建绑定关系</h3>
          <button class="btn btn-sm" @click="createBindModal.open = false"><X :size="14" /></button>
        </div>
        <div class="modal-body">
          <div class="form-grid">
            <label><span>VHost</span><input v-model="createBindModal.vhost" class="mono" /></label>
            <label>
              <span>目标类型</span>
              <select v-model="createBindModal.destinationType">
                <option value="queue">队列 (queue)</option>
                <option value="exchange">交换机 (exchange)</option>
              </select>
            </label>
          </div>
          <div class="form-grid">
            <label><span>源交换机 *</span><input v-model="createBindModal.exchange" class="mono" /></label>
            <label><span>目标名称 *</span><input v-model="createBindModal.destination" class="mono" /></label>
          </div>
          <label class="col-label"><span>Routing Key</span><input v-model="createBindModal.routingKey" class="mono" /></label>
        </div>
        <div class="modal-foot">
          <span />
          <div class="tag-row">
            <button class="btn" @click="createBindModal.open = false">取消</button>
            <button class="btn btn-primary" :disabled="busy" @click="submitCreateBinding">创建绑定</button>
          </div>
        </div>
      </div>
    </div>

    <!-- 弹窗：新建 VHost -->
    <div v-if="createVhostModal.open" class="modal-mask" @click.self="createVhostModal.open = false">
      <div class="card modal-box">
        <div class="modal-head">
          <h3>新建 Virtual Host</h3>
          <button class="btn btn-sm" @click="createVhostModal.open = false"><X :size="14" /></button>
        </div>
        <div class="modal-body">
          <label class="col-label"><span>名称 *</span><input v-model="createVhostModal.name" class="mono" placeholder="app_prod" /></label>
          <label class="col-label"><span>描述</span><input v-model="createVhostModal.description" /></label>
        </div>
        <div class="modal-foot">
          <span />
          <div class="tag-row">
            <button class="btn" @click="createVhostModal.open = false">取消</button>
            <button class="btn btn-primary" :disabled="busy || !createVhostModal.name.trim()" @click="submitCreateVhost">创建</button>
          </div>
        </div>
      </div>
    </div>

    <!-- 弹窗：删除 VHost 核对 -->
    <div v-if="deleteVhostModal.open" class="modal-mask" @click.self="deleteVhostModal.open = false">
      <div class="card modal-box">
        <div class="modal-head">
          <h3>高危操作：删除 VHost</h3>
          <button class="btn btn-sm" @click="deleteVhostModal.open = false"><X :size="14" /></button>
        </div>
        <div class="modal-body">
          <div>删除 VHost 将清除其中所有队列和消息！请输入 <strong class="mono">{{ deleteVhostModal.name }}</strong> 确认：</div>
          <input v-model="deleteVhostModal.confirmName" class="mono" />
        </div>
        <div class="modal-foot">
          <span />
          <div class="tag-row">
            <button class="btn" @click="deleteVhostModal.open = false">取消</button>
            <button
              class="btn btn-danger"
              :disabled="busy || deleteVhostModal.confirmName.trim() !== deleteVhostModal.name"
              @click="confirmDeleteVhost"
            >
              确认删除
            </button>
          </div>
        </div>
      </div>
    </div>

    <!-- 弹窗：新建/编辑用户 -->
    <div v-if="upsertUserModal.open" class="modal-mask" @click.self="upsertUserModal.open = false">
      <div class="card modal-box">
        <div class="modal-head">
          <h3>创建 RabbitMQ 用户 ({{ upsertUserModal.useCli ? 'CLI' : 'API' }})</h3>
          <button class="btn btn-sm" @click="upsertUserModal.open = false"><X :size="14" /></button>
        </div>
        <div class="modal-body">
          <div class="form-grid">
            <label><span>用户名 *</span><input v-model="upsertUserModal.username" class="mono" /></label>
            <label><span>密码 *</span><input v-model="upsertUserModal.password" type="password" /></label>
          </div>
          <label class="col-label">
            <span>角色标签（逗号分隔，如 administrator, monitoring, policymaker）</span>
            <input v-model="upsertUserModal.tags" class="mono" />
          </label>
        </div>
        <div class="modal-foot">
          <span />
          <div class="tag-row">
            <button class="btn" @click="upsertUserModal.open = false">取消</button>
            <button class="btn btn-primary" :disabled="busy" @click="submitUpsertUser">保存</button>
          </div>
        </div>
      </div>
    </div>

    <!-- 弹窗：CLI 重置密码 -->
    <div v-if="pwdModal.open" class="modal-mask" @click.self="pwdModal.open = false">
      <div class="card modal-box">
        <div class="modal-head">
          <h3>重置密码：{{ pwdModal.username }}</h3>
          <button class="btn btn-sm" @click="pwdModal.open = false"><X :size="14" /></button>
        </div>
        <div class="modal-body">
          <label class="col-label"><span>新密码（不少于 4 位）</span><input v-model="pwdModal.newPassword" type="password" /></label>
        </div>
        <div class="modal-foot">
          <span />
          <div class="tag-row">
            <button class="btn" @click="pwdModal.open = false">取消</button>
            <button class="btn btn-primary" :disabled="busy || pwdModal.newPassword.length < 4" @click="submitCliPwd">确认重置</button>
          </div>
        </div>
      </div>
    </div>

    <!-- 弹窗：设置权限 -->
    <div v-if="permModal.open" class="modal-mask" @click.self="permModal.open = false">
      <div class="card modal-box">
        <div class="modal-head">
          <h3>设置 VHost 权限：{{ permModal.username }}</h3>
          <button class="btn btn-sm" @click="permModal.open = false"><X :size="14" /></button>
        </div>
        <div class="modal-body">
          <label class="col-label"><span>VHost</span><input v-model="permModal.vhost" class="mono" /></label>
          <div class="form-grid" style="grid-template-columns: repeat(3, 1fr)">
            <label><span>Configure 正则</span><input v-model="permModal.configure" class="mono" /></label>
            <label><span>Write 正则</span><input v-model="permModal.write" class="mono" /></label>
            <label><span>Read 正则</span><input v-model="permModal.read" class="mono" /></label>
          </div>
        </div>
        <div class="modal-foot">
          <span />
          <div class="tag-row">
            <button class="btn" @click="permModal.open = false">取消</button>
            <button class="btn btn-primary" :disabled="busy" @click="submitPermission">保存权限</button>
          </div>
        </div>
      </div>
    </div>

    <ContextMenu
      :open="ctxMenu.open"
      :x="ctxMenu.x"
      :y="ctxMenu.y"
      :title="ctxMenu.title"
      :subtitle="ctxMenu.subtitle"
      :items="ctxMenu.items"
      @close="ctxMenu.open = false"
    />
  </div>
</template>

<style scoped>
.rmq-page {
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
  margin-top: 2px;
}
.toolbar-actions {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.srv-select {
  min-width: 210px;
}
.err-banner,
.ok-banner,
.hint-banner {
  padding: 10px 14px;
  display: flex;
  justify-content: space-between;
  align-items: center;
  font-size: 12.5px;
}
.err-banner {
  background: var(--danger-soft);
  border-color: rgba(248, 81, 73, 0.4);
  color: var(--danger);
}
.ok-banner {
  background: var(--ok-soft);
  border-color: rgba(63, 185, 80, 0.4);
  color: var(--ok);
}
.hint-banner {
  background: var(--warn-soft);
  border-color: rgba(210, 153, 34, 0.4);
  color: var(--warn);
}
.subtab-bar {
  display: flex;
  gap: 6px;
  border-bottom: 1px solid var(--border-subtle);
  padding-bottom: 8px;
  flex-wrap: wrap;
}
.subtab {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 6px 12px;
  border-radius: var(--radius-sm);
  border: 1px solid transparent;
  background: transparent;
  color: var(--text-secondary);
  font-size: 13px;
}
.subtab:hover {
  background: var(--bg-elevated);
  color: var(--text-primary);
}
.subtab.active {
  background: var(--accent-soft);
  color: var(--accent);
  border-color: rgba(47, 129, 247, 0.35);
}
.tab-body {
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.stat-grid {
  display: grid;
  grid-template-columns: repeat(4, 1fr);
  gap: 12px;
}
.stat-card {
  padding: 14px;
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.stat-label {
  font-size: 12px;
  color: var(--text-secondary);
}
.stat-val {
  font-size: 15.5px;
  font-weight: 600;
}
.stat-val-row {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.muted-sm {
  font-size: 11.5px;
  color: var(--text-secondary);
  word-break: break-all;
}
.action-bar {
  padding: 10px 14px;
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 10px;
  flex-wrap: wrap;
}
.action-left,
.action-right,
.tag-row,
.row-actions {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.row-actions {
  justify-content: flex-end;
}
.two-col {
  display: grid;
  grid-template-columns: 1.15fr 1fr;
  gap: 12px;
}
.panel {
  padding: 14px;
  display: flex;
  flex-direction: column;
  gap: 10px;
}
.panel-head {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 8px;
  padding-bottom: 8px;
  border-bottom: 1px solid var(--border-subtle);
}
.kv-grid {
  display: grid;
  grid-template-columns: repeat(2, 1fr);
  gap: 10px;
}
.kv-grid > div {
  display: flex;
  flex-direction: column;
  gap: 2px;
  font-size: 12.5px;
}
.kv-k {
  font-size: 11px;
  color: var(--text-secondary);
}
.node-row,
.cron-row {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 10px;
  padding: 8px 10px;
  border-radius: var(--radius-sm);
  background: var(--bg-elevated);
}
.backup-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
  max-height: 250px;
  overflow-y: auto;
}
.sub-toolbar {
  padding: 10px 14px;
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 10px;
  flex-wrap: wrap;
}
.search-box {
  display: flex;
  align-items: center;
  gap: 6px;
  flex: 1;
  min-width: 200px;
}
.search-box input {
  flex: 1;
}
.filter-select {
  min-width: 120px;
}
.table-card {
  overflow-x: auto;
}
.data-table {
  width: 100%;
  border-collapse: collapse;
}
.data-table th,
.data-table td {
  padding: 10px 14px;
  text-align: left;
  border-bottom: 1px solid var(--border-subtle);
  vertical-align: middle;
}
.data-table th {
  font-size: 12px;
  color: var(--text-secondary);
  font-weight: 500;
}
.empty-box {
  padding: 28px;
  text-align: center;
  color: var(--text-secondary);
}
.empty-cell {
  padding: 20px;
  text-align: center;
  color: var(--text-secondary);
}
.log-pre {
  margin: 0;
  padding: 12px;
  border-radius: var(--radius-md);
  background: var(--bg-canvas);
  border: 1px solid var(--border-subtle);
  font-family: var(--font-mono);
  font-size: 12px;
  line-height: 1.5;
  max-height: 440px;
  overflow: auto;
  white-space: pre-wrap;
  word-break: break-all;
}
.modal-mask {
  position: fixed;
  inset: 0;
  background: rgba(0, 0, 0, 0.58);
  display: flex;
  align-items: center;
  justify-content: center;
  z-index: 60;
  padding: 20px;
}
.modal-box {
  width: 560px;
  max-width: 100%;
  max-height: 88vh;
  display: flex;
  flex-direction: column;
}
.modal-wide {
  width: 820px;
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
.form-grid label,
.col-label {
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
</style>
