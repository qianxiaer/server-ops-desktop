<script setup lang="ts">
import { computed, onUnmounted, ref, watch } from 'vue'
import { open, save } from '@tauri-apps/plugin-dialog'
import {
  Archive,
  Copy,
  Database,
  Download,
  Edit3,
  Eye,
  EyeOff,
  HardDriveUpload,
  KeyRound,
  MoreHorizontal,
  Plus,
  RefreshCw,
  Search,
  Shield,
  ShieldCheck,
  Terminal,
  Trash2,
  Upload,
  Wrench,
  X,
} from 'lucide-vue-next'
import type {
  BtDatabaseBackupItem,
  BtDatabaseItem,
  BtDatabaseListResult,
  BtDatabaseTableInfo,
  BtDbAccessMode,
  BtDbEngine,
  RemoteFileEntry,
  ServerConfig,
} from '../api/tauri'
import { api } from '../api/tauri'
import ContextMenu, { menuAnchorFromEvent, type ContextMenuItem } from '../components/ContextMenu.vue'
import { copyToClipboard } from '../utils/clipboard'

const props = defineProps<{
  servers: ServerConfig[]
  visible?: boolean
  lockedServerId?: number | null
}>()

const emit = defineEmits<{
  (e: 'open-terminal', serverId: number, initialDir?: string, options?: { command?: string; title?: string }): void
  (e: 'navigate', tab: 'servers'): void
}>()

const engines: Array<{ key: BtDbEngine; label: string }> = [
  { key: 'mysql', label: 'MySQL' },
  { key: 'redis', label: 'Redis' },
  { key: 'pgsql', label: 'PgSQL' },
  { key: 'mongodb', label: 'MongoDB' },
  { key: 'sqlserver', label: 'SQLServer' },
  { key: 'sqlite', label: 'SQLite' },
]

const targetId = ref<number | null>(null)
const activeEngine = ref<BtDbEngine>('mysql')
const searchKey = ref('')
const loading = ref(false)
const busy = ref(false)
const errMsg = ref('')
const noticeMsg = ref('')
let noticeTimer: number | null = null

const overview = ref<BtDatabaseListResult | null>(null)
const selectedIds = ref<string[]>([])
const revealedIds = ref<Record<string, boolean>>({})

// 添加数据库弹窗
const addModal = ref({
  open: false,
  name: '',
  username: '',
  usernameEdited: false,
  password: '',
  coding: 'utf8mb4',
  accessMode: 'local' as BtDbAccessMode,
  customIp: '',
  sid: '0',
  ps: '',
})

// 改密弹窗
const pwdModal = ref({
  open: false,
  item: null as BtDatabaseItem | null,
  password: '',
})

// 权限弹窗
const accessModal = ref({
  open: false,
  loading: false,
  item: null as BtDatabaseItem | null,
  mode: 'local' as BtDbAccessMode,
  customIp: '',
})

// 备注弹窗
const psModal = ref({
  open: false,
  item: null as BtDatabaseItem | null,
  ps: '',
})

// 备份管理弹窗
const backupModal = ref({
  open: false,
  loading: false,
  item: null as BtDatabaseItem | null,
  list: [] as BtDatabaseBackupItem[],
})

// 导入 SQL 弹窗
const importModal = ref({
  open: false,
  loadingRemote: false,
  uploading: false,
  item: null as BtDatabaseItem | null,
  filePath: '',
  remoteFiles: [] as RemoteFileEntry[],
})

// 工具（数据表维护）弹窗
const toolModal = ref({
  open: false,
  loading: false,
  item: null as BtDatabaseItem | null,
  dataSize: '',
  tables: [] as BtDatabaseTableInfo[],
  selectedTables: [] as string[],
})

// 删除二次确认弹窗
const deleteModal = ref({
  open: false,
  targets: [] as BtDatabaseItem[],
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
const engineCache = new Map<string, BtDatabaseListResult>()

watch(
  [targetId, activeEngine],
  () => {
    selectedIds.value = []
    revealedIds.value = {}
    void loadList(false)
  },
  { immediate: true }
)

onUnmounted(() => {
  if (noticeTimer) window.clearTimeout(noticeTimer)
})

function showNotice(msg: string) {
  noticeMsg.value = msg
  if (noticeTimer) window.clearTimeout(noticeTimer)
  noticeTimer = window.setTimeout(() => (noticeMsg.value = ''), 3200)
}

function errText(e: unknown): string {
  return e instanceof Error ? e.message : String(e)
}

async function copyText(text: string, hint = '已复制到剪贴板') {
  if (!text) return
  const ok = await copyToClipboard(text)
  showNotice(ok ? hint : '复制失败，请手动复制')
}

function genRandomPassword(len = 16): string {
  const chars = 'ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnpqrstuvwxyz23456789!@#$%^&*'
  const buf = new Uint32Array(len)
  crypto.getRandomValues(buf)
  let out = ''
  for (let i = 0; i < len; i++) {
    out += chars[buf[i] % chars.length]
  }
  return out
}

const items = computed(() => overview.value?.items ?? [])
const locations = computed(() => overview.value?.locations ?? [])

const filteredItems = computed(() => {
  const q = searchKey.value.trim().toLowerCase()
  if (!q) return items.value
  return items.value.filter(
    (it) =>
      it.name.toLowerCase().includes(q) ||
      it.username.toLowerCase().includes(q) ||
      it.ps.toLowerCase().includes(q) ||
      it.location.toLowerCase().includes(q)
  )
})

const allVisibleSelected = computed(
  () =>
    filteredItems.value.length > 0 &&
    filteredItems.value.every((it) => selectedIds.value.includes(it.id))
)

const selectedItems = computed(() =>
  items.value.filter((it) => selectedIds.value.includes(it.id))
)

function toggleSelectAll() {
  if (allVisibleSelected.value) {
    const visible = new Set(filteredItems.value.map((i) => i.id))
    selectedIds.value = selectedIds.value.filter((id) => !visible.has(id))
  } else {
    const set = new Set(selectedIds.value)
    for (const i of filteredItems.value) set.add(i.id)
    selectedIds.value = [...set]
  }
}

function toggleSelect(id: string) {
  const idx = selectedIds.value.indexOf(id)
  if (idx >= 0) selectedIds.value.splice(idx, 1)
  else selectedIds.value.push(id)
}

async function runBusy(fn: () => Promise<void>) {
  busy.value = true
  errMsg.value = ''
  try {
    await fn()
  } catch (e) {
    errMsg.value = errText(e)
  } finally {
    busy.value = false
  }
}

async function loadList(force = true) {
  if (!targetId.value) return
  const sid = targetId.value
  const eng = activeEngine.value
  const cacheKey = `${sid}:${eng}`
  if (!force && engineCache.has(cacheKey)) {
    ++loadSeq
    const cached = engineCache.get(cacheKey)!
    overview.value = cached
    errMsg.value = ''
    loading.value = false
    const idSet = new Set(cached.items.map((i) => i.id))
    selectedIds.value = selectedIds.value.filter((id) => idSet.has(id))
    return
  }
  const seq = ++loadSeq
  loading.value = true
  errMsg.value = ''
  try {
    const res = await api.btDbList(sid, eng, '')
    if (seq !== loadSeq) return
    engineCache.set(cacheKey, res)
    overview.value = res
    const idSet = new Set(res.items.map((i) => i.id))
    selectedIds.value = selectedIds.value.filter((id) => idSet.has(id))
  } catch (e) {
    if (seq !== loadSeq) return
    overview.value = null
    errMsg.value = errText(e)
  } finally {
    if (seq === loadSeq) loading.value = false
  }
}

// ─────────────── 添加数据库 ───────────────

function openAddModal() {
  const firstSid = locations.value.find((l) => l.kind === 'docker')?.sid || locations.value[0]?.sid || '0'
  addModal.value = {
    open: true,
    name: '',
    username: '',
    usernameEdited: false,
    password: genRandomPassword(),
    coding: 'utf8mb4',
    accessMode: 'local',
    customIp: '',
    sid: firstSid,
    ps: '',
  }
}

function onAddNameInput() {
  if (!addModal.value.usernameEdited) {
    addModal.value.username = addModal.value.name
  }
}

async function submitAdd() {
  if (!targetId.value) return
  const m = addModal.value
  await runBusy(async () => {
    const msg = await api.btDbAdd({
      serverId: targetId.value!,
      name: m.name,
      username: m.username || m.name,
      password: m.password,
      coding: m.coding,
      accessMode: m.accessMode,
      customIp: m.customIp,
      sid: m.sid,
      ps: m.ps || m.name,
    })
    addModal.value.open = false
    showNotice(msg)
    await loadList()
  })
}

// ─────────────── 同步 ───────────────

const syncMode = ref<'' | 'from_server' | 'to_server'>('')
async function handleSyncChange() {
  const mode = syncMode.value
  syncMode.value = ''
  if (!mode || !targetId.value) return
  const dockerSid =
    locations.value.find((l) => l.kind === 'docker')?.sid ||
    items.value.find((i) => i.sid && i.sid !== '0')?.sid ||
    '0'
  await runBusy(async () => {
    const msg = await api.btDbSync(targetId.value!, mode, dockerSid)
    showNotice(msg)
    await loadList()
  })
}

// ─────────────── 改密 / 权限 / 备注 ───────────────

function openPwdModal(item: BtDatabaseItem) {
  pwdModal.value = { open: true, item, password: genRandomPassword() }
}

async function submitPwd() {
  const item = pwdModal.value.item
  if (!targetId.value || !item) return
  await runBusy(async () => {
    const msg = await api.btDbResetPassword(
      targetId.value!,
      item.id,
      item.username || item.name,
      pwdModal.value.password,
      item.sid || '0'
    )
    pwdModal.value.open = false
    showNotice(msg)
    await loadList()
  })
}

async function openAccessModal(item: BtDatabaseItem) {
  if (!targetId.value) return
  accessModal.value = {
    open: true,
    loading: true,
    item,
    mode: item.accept === '%' ? 'any' : item.accept && item.accept !== '127.0.0.1' ? 'custom' : 'local',
    customIp: item.accept && item.accept !== '%' && item.accept !== '127.0.0.1' ? item.accept : '',
  }
  try {
    const info = await api.btDbGetAccess(targetId.value, item.id, item.name, item.sid)
    accessModal.value.mode = (info.mode as BtDbAccessMode) || 'local'
    accessModal.value.customIp = info.mode === 'custom' ? info.customIp : ''
  } catch {
    // 使用列表里已带的值兜底
  } finally {
    accessModal.value.loading = false
  }
}

async function submitAccess() {
  const m = accessModal.value
  if (!targetId.value || !m.item) return
  await runBusy(async () => {
    const msg = await api.btDbSetAccess(
      targetId.value!,
      m.item!.id,
      m.item!.name,
      m.mode,
      m.customIp,
      m.item!.sid
    )
    accessModal.value.open = false
    showNotice(msg)
    await loadList()
  })
}

function openPsModal(item: BtDatabaseItem) {
  psModal.value = { open: true, item, ps: item.ps }
}

async function submitPs() {
  const m = psModal.value
  if (!targetId.value || !m.item) return
  await runBusy(async () => {
    const msg = await api.btDbSetRemark(targetId.value!, m.item!.id, m.ps)
    psModal.value.open = false
    showNotice(msg)
    await loadList()
  })
}

// ─────────────── 备份 / 恢复 / 下载 ───────────────

async function quickBackup(item: BtDatabaseItem) {
  if (!targetId.value) return
  await runBusy(async () => {
    const msg = await api.btDbBackup(targetId.value!, item.id, item.name, item.sid || '0')
    showNotice(msg)
    await loadList()
  })
}

async function openBackupModal(item: BtDatabaseItem) {
  if (!targetId.value) return
  backupModal.value = { open: true, loading: true, item, list: [] }
  await refreshBackups()
}

async function refreshBackups() {
  const m = backupModal.value
  if (!targetId.value || !m.item) return
  m.loading = true
  try {
    m.list = await api.btDbListBackups(targetId.value, m.item.id)
  } catch (e) {
    errMsg.value = errText(e)
  } finally {
    m.loading = false
  }
}

async function createBackupInModal() {
  const item = backupModal.value.item
  if (!targetId.value || !item) return
  await runBusy(async () => {
    const msg = await api.btDbBackup(targetId.value!, item.id, item.name, item.sid || '0')
    showNotice(msg)
    await Promise.all([refreshBackups(), loadList()])
  })
}

async function restoreBackup(b: BtDatabaseBackupItem) {
  const item = backupModal.value.item
  if (!targetId.value || !item || !b.filename) return
  if (!confirm(`确定将备份「${b.name}」恢复导入到数据库 ${item.name} 吗？当前库中同名表将被覆盖！`)) {
    return
  }
  await runBusy(async () => {
    const msg = await api.btDbImportSql(
      targetId.value!,
      item.id,
      item.name,
      b.filename,
      item.sid || '0'
    )
    showNotice(msg)
  })
}

async function downloadBackup(b: BtDatabaseBackupItem) {
  if (!targetId.value || !b.filename) return
  const savePath = await save({
    title: '保存数据库备份到本机',
    defaultPath: b.name || b.filename.split('/').pop() || 'backup.sql.gz',
  })
  if (!savePath) return
  await runBusy(async () => {
    const res = await api.fsDownloadFile(targetId.value!, b.filename, savePath)
    if (res.ok) {
      showNotice(`已下载至 ${res.target}`)
    } else {
      throw new Error(res.message)
    }
  })
}

async function removeBackup(b: BtDatabaseBackupItem) {
  if (!targetId.value) return
  if (!confirm(`确定删除备份记录「${b.name}」吗？`)) return
  await runBusy(async () => {
    const msg = await api.btDbDeleteBackup(targetId.value!, b.id)
    showNotice(msg)
    await Promise.all([refreshBackups(), loadList()])
  })
}

// ─────────────── 导入 SQL ───────────────

async function openImportModal(item: BtDatabaseItem) {
  if (!targetId.value) return
  importModal.value = {
    open: true,
    loadingRemote: true,
    uploading: false,
    item,
    filePath: '',
    remoteFiles: [],
  }
  try {
    const res = await api.fsListDir(targetId.value, '/www/backup/database')
    importModal.value.remoteFiles = res.entries.filter((e) => !e.isDir)
  } catch {
    importModal.value.remoteFiles = []
  } finally {
    importModal.value.loadingRemote = false
  }
}

async function uploadLocalSqlAndImport() {
  const m = importModal.value
  if (!targetId.value || !m.item) return
  const picked = await open({
    title: '选择本地 SQL 备份文件上传并导入',
    multiple: false,
    filters: [{ name: 'SQL / 压缩包', extensions: ['sql', 'gz', 'zip'] }],
  })
  const localPath = typeof picked === 'string' ? picked : null
  if (!localPath) return

  m.uploading = true
  errMsg.value = ''
  try {
    const upRes = await api.fsUploadFiles(
      targetId.value,
      [localPath],
      '/www/backup/database',
      'rename'
    )
    const first = upRes[0]
    if (!first || !first.ok) {
      throw new Error(first?.message || 'SFTP 上传失败')
    }
    m.filePath = first.target
    const msg = await api.btDbImportSql(
      targetId.value,
      m.item.id,
      m.item.name,
      first.target,
      m.item.sid || '0'
    )
    importModal.value.open = false
    showNotice(msg)
  } catch (e) {
    errMsg.value = errText(e)
  } finally {
    importModal.value.uploading = false
  }
}

async function submitImportRemote() {
  const m = importModal.value
  if (!targetId.value || !m.item || !m.filePath.trim()) return
  await runBusy(async () => {
    const msg = await api.btDbImportSql(
      targetId.value!,
      m.item!.id,
      m.item!.name,
      m.filePath.trim(),
      m.item!.sid || '0'
    )
    importModal.value.open = false
    showNotice(msg)
  })
}

// ─────────────── 表工具 ───────────────

async function openToolModal(item: BtDatabaseItem) {
  if (!targetId.value) return
  toolModal.value = {
    open: true,
    loading: true,
    item,
    dataSize: '',
    tables: [],
    selectedTables: [],
  }
  try {
    const container = item.containerName || overview.value?.dockerMysqlContainers?.[0] || ''
    const info = await api.btDbTableInfo(
      targetId.value,
      item.id,
      item.name,
      item.sid || '0',
      container,
      item.username || item.name,
      item.password || ''
    )
    toolModal.value.dataSize = info.dataSize
    toolModal.value.tables = info.tables
  } catch (e) {
    errMsg.value = errText(e)
    toolModal.value.open = false
  } finally {
    toolModal.value.loading = false
  }
}

const allTablesSelected = computed(
  () =>
    toolModal.value.tables.length > 0 &&
    toolModal.value.selectedTables.length === toolModal.value.tables.length
)

function toggleAllTables() {
  if (allTablesSelected.value) {
    toolModal.value.selectedTables = []
  } else {
    toolModal.value.selectedTables = toolModal.value.tables.map((t) => t.tableName)
  }
}

function toggleOneTable(name: string) {
  const list = toolModal.value.selectedTables
  const idx = list.indexOf(name)
  if (idx >= 0) list.splice(idx, 1)
  else list.push(name)
}

async function execTableTool(action: 'repair' | 'optimize' | 'alter_engine', engine = 'InnoDB') {
  const m = toolModal.value
  if (!targetId.value || !m.item) return
  if (m.selectedTables.length === 0) {
    errMsg.value = '请先勾选要维护的数据表'
    return
  }
  await runBusy(async () => {
    const msg = await api.btDbTableTool(
      targetId.value!,
      m.item!.name,
      action,
      m.selectedTables,
      engine,
      m.item!.sid || '0'
    )
    showNotice(msg)
    await openToolModal(m.item!)
  })
}

// ─────────────── 终端直连 & 删除 ───────────────

async function openDbTerminal(item: BtDatabaseItem) {
  if (!targetId.value) return
  if (item.password) {
    await copyText(item.password, `已复制 ${item.name} 密码到剪贴板，终端中直接右键粘贴即可`)
  }
  const safeUser = item.username.replace(/[^A-Za-z0-9_.-]/g, '')
  const safeDb = item.name.replace(/[^A-Za-z0-9_.-]/g, '')
  const fallbackContainer = overview.value?.dockerMysqlContainers?.[0] || ''
  const safeContainer = (item.containerName || fallbackContainer).replace(/[^A-Za-z0-9_.-]/g, '')

  let cmd = `mysql -u'${safeUser}' -p '${safeDb}'`
  if (safeContainer) {
    cmd = `docker exec -it '${safeContainer}' mysql -u'${safeUser}' -p '${safeDb}'`
  }
  emit('open-terminal', targetId.value, undefined, {
    command: cmd,
    title: `DB ${item.name}`,
  })
}

function requestDelete(list: BtDatabaseItem[]) {
  if (list.length === 0) return
  deleteModal.value = { open: true, targets: list }
}

async function submitDelete() {
  if (!targetId.value || deleteModal.value.targets.length === 0) return
  const targets: Array<[string, string, string]> = deleteModal.value.targets.map((it) => [
    it.id,
    it.name,
    it.sid || '0',
  ])
  deleteModal.value.open = false
  await runBusy(async () => {
    const msg = await api.btDbDelete(targetId.value!, targets)
    selectedIds.value = []
    showNotice(msg)
    await loadList()
  })
}

// ─────────────── 右键上下文菜单 ───────────────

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

function openDbMenu(it: BtDatabaseItem, ev: MouseEvent, fromButton = false) {
  const isBatch = selectedIds.value.includes(it.id) && selectedItems.value.length > 1
  const targets = isBatch ? selectedItems.value : [it]
  const pos = fromButton ? menuAnchorFromEvent(ev) : { x: ev.clientX, y: ev.clientY }

  if (isBatch) {
    ctxMenu.value = {
      open: true,
      x: pos.x,
      y: pos.y,
      title: `已选 ${targets.length} 个数据库`,
      items: [
        {
          label: `批量删除所选 (${targets.length})`,
          icon: Trash2,
          danger: true,
          disabled: busy.value,
          action: () => requestDelete(targets),
        },
      ],
    }
    return
  }

  const menu: ContextMenuItem[] = []
  if (activeEngine.value === 'mysql') {
    menu.push(
      {
        label: '终端直连 (MySQL CLI)',
        icon: Terminal,
        action: () => openDbTerminal(it),
      },
      { divider: true }
    )
  }
  menu.push(
    { label: '复制数据库名', icon: Copy, action: () => copyText(it.name, `已复制库名：${it.name}`) },
    { label: '复制用户名', icon: Copy, action: () => copyText(it.username, `已复制用户名：${it.username}`) },
    {
      label: '复制密码',
      icon: KeyRound,
      disabled: !it.password,
      action: () => copyText(it.password, `已复制 ${it.name} 密码`),
    },
    { divider: true },
    { label: '立即备份', icon: Archive, disabled: busy.value, action: () => quickBackup(it) },
    { label: `备份管理 (${it.backupCount})`, icon: Download, action: () => openBackupModal(it) },
    { label: '导入 SQL', icon: Upload, action: () => openImportModal(it) },
    { divider: true },
    { label: '工具（表维护 / 优化）', icon: Wrench, action: () => openToolModal(it) },
    { label: '权限设置', icon: Shield, action: () => openAccessModal(it) },
    { label: '重置密码', icon: KeyRound, action: () => openPwdModal(it) },
    { label: '修改备注', icon: Edit3, action: () => openPsModal(it) },
    { divider: true },
    {
      label: '删除数据库',
      icon: Trash2,
      danger: true,
      disabled: busy.value,
      action: () => requestDelete([it]),
    }
  )

  ctxMenu.value = {
    open: true,
    x: pos.x,
    y: pos.y,
    title: `${it.name} (${it.location})`,
    items: menu,
  }
}
</script>

<template>
  <div class="db-page">
    <div class="toolbar">
      <div>
        <h2 class="page-title">数据库管理（联动宝塔）</h2>
        <div class="page-sub">
          <ShieldCheck :size="13" style="color: var(--ok); vertical-align: -2px" />
          通过加密 SSH 隧道复用宝塔面板接口，直接管理本地及 Docker 容器数据库（密码、备份、导入、权限与表维护）。
        </div>
      </div>
      <div class="controls">
        <select v-if="!lockedServerId" v-model="targetId" style="min-width: 220px">
          <option v-if="servers.length === 0" :value="null">暂无可选节点</option>
          <option v-for="s in servers" :key="s.id" :value="s.id">{{ s.name }} ({{ s.host }})</option>
        </select>
        <button class="btn" :disabled="!targetId || loading" @click="loadList(true)">
          <RefreshCw :size="14" :class="{ spin: loading }" /> 刷新
        </button>
      </div>
    </div>

    <!-- 引擎切换栏 -->
    <div class="engine-bar">
      <div class="engine-tabs">
        <button
          v-for="e in engines"
          :key="e.key"
          class="btn btn-sm"
          :class="{ 'btn-primary': activeEngine === e.key }"
          @click="activeEngine = e.key"
        >
          <Database :size="13" /> {{ e.label }}
        </button>
      </div>
      <div class="status-right">
        <span
          v-if="overview?.dockerMysqlContainers?.length"
          class="badge badge-accent mono"
          title="SSH 实机探测到的运行中 Docker MySQL 容器"
        >
          Docker MySQL: {{ overview.dockerMysqlContainers.join(', ') }}
        </span>
        <span v-if="overview?.btConnected" class="badge badge-ok">
          宝塔已联动 ({{ overview.apiFlavor || 'connected' }})
        </span>
        <span v-else-if="overview && !overview.btConfigured" class="badge badge-warn">未配置宝塔联动</span>
        <span v-else-if="overview && !overview.btConnected" class="badge badge-warn">未获取到列表</span>
        <span v-if="noticeMsg" class="notice-pill">{{ noticeMsg }}</span>
      </div>
    </div>

    <!-- 未配置宝塔引导 -->
    <div v-if="overview && !overview.btConfigured" class="card guide-card">
      <div>
        <strong>当前节点尚未开启宝塔 API 联动</strong>
        <p class="sub" style="margin: 4px 0 0">{{ overview.btError }}</p>
      </div>
      <button class="btn btn-primary btn-sm" @click="emit('navigate', 'servers')">前往服务器配置</button>
    </div>

    <div v-if="errMsg" class="card err-banner">
      <span>{{ errMsg }}</span>
      <button class="icon-btn" @click="errMsg = ''"><X :size="13" /></button>
    </div>

    <!-- 主内容卡片 -->
    <div v-if="!overview || overview.btConfigured" class="card panel">
      <div class="panel-head">
        <div class="head-left">
          <button
            v-if="activeEngine === 'mysql'"
            class="btn btn-primary btn-sm"
            :disabled="!overview?.btConnected || busy"
            @click="openAddModal"
          >
            <Plus :size="13" /> 添加数据库
          </button>
          <select
            v-if="activeEngine === 'mysql'"
            v-model="syncMode"
            class="sync-select"
            :disabled="!overview?.btConnected || busy"
            @change="handleSyncChange"
          >
            <option value="">同步数据库...</option>
            <option value="from_server">从服务器获取数据库</option>
            <option value="to_server">同步所有数据库到服务器</option>
          </select>
          <button
            v-if="selectedIds.length > 0"
            class="btn btn-sm btn-danger"
            :disabled="busy"
            @click="requestDelete(selectedItems)"
          >
            <Trash2 :size="13" /> 批量删除 ({{ selectedIds.length }})
          </button>
        </div>

        <div class="head-right">
          <div class="search-box">
            <Search :size="13" class="search-ico" />
            <input v-model="searchKey" placeholder="搜索数据库名 / 用户名 / 备注..." style="width: 240px; padding-left: 28px" />
          </div>
        </div>
      </div>

      <div v-if="overview && overview.btConfigured && !overview.btConnected && overview.btError" class="warn-banner">
        {{ activeEngine.toUpperCase() }} 查询提示：{{ overview.btError }}
      </div>

      <div class="tbl-wrap">
        <table class="tbl">
          <thead>
            <tr>
              <th style="width: 32px">
                <input type="checkbox" :checked="allVisibleSelected" @change="toggleSelectAll" />
              </th>
              <th>数据库名</th>
              <th>用户名</th>
              <th>密码</th>
              <th>备份 / 导入</th>
              <th>数据库位置</th>
              <th>备注</th>
              <th style="text-align: right">操作</th>
            </tr>
          </thead>
          <tbody>
            <tr v-if="filteredItems.length === 0">
              <td colspan="8" class="empty-cell">
                {{
                  loading
                    ? '正在通过 SSH 隧道读取宝塔数据库列表...'
                    : items.length
                      ? '没有匹配的数据库记录'
                      : `当前 ${activeEngine.toUpperCase()} 暂无数据库记录`
                }}
              </td>
            </tr>
            <tr
              v-for="it in filteredItems"
              :key="it.id"
              :class="{ 'row-selected': selectedIds.includes(it.id) }"
              @contextmenu.prevent="openDbMenu(it, $event)"
            >
              <td><input type="checkbox" :checked="selectedIds.includes(it.id)" @change="toggleSelect(it.id)" /></td>
              <td>
                <strong class="mono">{{ it.name }}</strong>
              </td>
              <td class="mono">{{ it.username }}</td>
              <td>
                <div class="pwd-cell">
                  <span class="mono pwd-txt">
                    {{ it.password ? (revealedIds[it.id] ? it.password : '••••••••••') : '-' }}
                  </span>
                  <button
                    v-if="it.password"
                    class="icon-btn"
                    :title="revealedIds[it.id] ? '隐藏密码' : '显示密码'"
                    @click="revealedIds[it.id] = !revealedIds[it.id]"
                  >
                    <component :is="revealedIds[it.id] ? EyeOff : Eye" :size="12" />
                  </button>
                  <button
                    v-if="it.password"
                    class="icon-btn"
                    title="复制密码"
                    @click="copyText(it.password, `已复制 ${it.name} 密码`)"
                  >
                    <Copy :size="12" />
                  </button>
                </div>
              </td>
              <td>
                <div class="link-group">
                  <button class="text-link" @click="openBackupModal(it)">
                    备份({{ it.backupCount }})
                  </button>
                  <span class="sep-txt">|</span>
                  <button class="text-link ok" @click="openImportModal(it)">导入</button>
                </div>
              </td>
              <td>
                <span class="badge" :class="it.containerName ? 'badge-accent' : 'badge-muted'">
                  {{ it.location }}
                </span>
              </td>
              <td>
                <button class="ps-btn" title="点击修改备注" @click="openPsModal(it)">
                  <span>{{ it.ps || '添加备注' }}</span>
                  <Edit3 :size="11" />
                </button>
              </td>
              <td>
                <div class="row-actions">
                  <button
                    v-if="activeEngine === 'mysql'"
                    class="icon-btn"
                    title="终端直连 (MySQL CLI)"
                    @click="openDbTerminal(it)"
                  >
                    <Terminal :size="13" />
                  </button>
                  <button
                    class="icon-btn"
                    title="更多操作（或右键点击行）"
                    @click.stop="openDbMenu(it, $event, true)"
                  >
                    <MoreHorizontal :size="13" />
                  </button>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>

    <!-- 添加数据库弹窗 -->
    <div v-if="addModal.open" class="modal-backdrop" @click.self="addModal.open = false">
      <div class="card modal-card">
        <div class="modal-head">
          <h3>添加 MySQL 数据库</h3>
          <button class="icon-btn" @click="addModal.open = false"><X :size="14" /></button>
        </div>
        <div class="form-grid">
          <label>数据库名</label>
          <input v-model="addModal.name" class="mono" placeholder="仅限字母、数字、_" @input="onAddNameInput" />

          <label>用户名</label>
          <input v-model="addModal.username" class="mono" placeholder="默认同数据库名" @input="addModal.usernameEdited = true" />

          <label>密码</label>
          <div class="inline-row">
            <input v-model="addModal.password" class="mono" style="flex: 1" />
            <button class="btn btn-sm" @click="addModal.password = genRandomPassword()">随机生成</button>
          </div>

          <label>字符集</label>
          <select v-model="addModal.coding">
            <option value="utf8mb4">utf8mb4（推荐，支持 Emoji）</option>
            <option value="utf8">utf8</option>
            <option value="gbk">gbk</option>
            <option value="big5">big5</option>
          </select>

          <label>数据库位置</label>
          <select v-model="addModal.sid">
            <option v-for="loc in locations" :key="loc.sid" :value="loc.sid">
              {{ loc.name }}
            </option>
          </select>

          <label>访问权限</label>
          <div class="inline-row">
            <select v-model="addModal.accessMode" style="min-width: 150px">
              <option value="local">本地服务器 (127.0.0.1)</option>
              <option value="any">所有人 (%)</option>
              <option value="custom">指定 IP</option>
            </select>
            <input
              v-if="addModal.accessMode === 'custom'"
              v-model="addModal.customIp"
              class="mono"
              placeholder="如 10.0.0.2,192.168.1.5"
              style="flex: 1"
            />
          </div>

          <label>备注</label>
          <input v-model="addModal.ps" placeholder="可选备注信息" />
        </div>
        <div class="modal-actions">
          <button class="btn btn-sm" @click="addModal.open = false">取消</button>
          <button class="btn btn-primary btn-sm" :disabled="busy" @click="submitAdd">创建数据库</button>
        </div>
      </div>
    </div>

    <!-- 改密弹窗 -->
    <div v-if="pwdModal.open" class="modal-backdrop" @click.self="pwdModal.open = false">
      <div class="card modal-card" style="width: min(440px, 92vw)">
        <div class="modal-head">
          <h3>重置密码 · {{ pwdModal.item?.name }}</h3>
          <button class="icon-btn" @click="pwdModal.open = false"><X :size="14" /></button>
        </div>
        <div class="inline-row">
          <input v-model="pwdModal.password" class="mono" style="flex: 1" />
          <button class="btn btn-sm" @click="pwdModal.password = genRandomPassword()">随机</button>
          <button class="btn btn-sm" @click="copyText(pwdModal.password)">复制</button>
        </div>
        <div class="modal-actions">
          <button class="btn btn-sm" @click="pwdModal.open = false">取消</button>
          <button class="btn btn-primary btn-sm" :disabled="busy" @click="submitPwd">确定修改</button>
        </div>
      </div>
    </div>

    <!-- 权限弹窗 -->
    <div v-if="accessModal.open" class="modal-backdrop" @click.self="accessModal.open = false">
      <div class="card modal-card" style="width: min(460px, 92vw)">
        <div class="modal-head">
          <h3>设置访问权限 · {{ accessModal.item?.name }}</h3>
          <button class="icon-btn" @click="accessModal.open = false"><X :size="14" /></button>
        </div>
        <div v-if="accessModal.loading" class="sub">正在读取当前权限...</div>
        <template v-else>
          <select v-model="accessModal.mode">
            <option value="local">本地服务器 (127.0.0.1)</option>
            <option value="any">所有人 (%) —— 需同步确认防火墙与密码强度</option>
            <option value="custom">指定 IP</option>
          </select>
          <input
            v-if="accessModal.mode === 'custom'"
            v-model="accessModal.customIp"
            class="mono"
            placeholder="允许访问的 IP，多个用逗号隔开"
          />
        </template>
        <div class="modal-actions">
          <button class="btn btn-sm" @click="accessModal.open = false">取消</button>
          <button class="btn btn-primary btn-sm" :disabled="busy || accessModal.loading" @click="submitAccess">
            保存权限
          </button>
        </div>
      </div>
    </div>

    <!-- 备注弹窗 -->
    <div v-if="psModal.open" class="modal-backdrop" @click.self="psModal.open = false">
      <div class="card modal-card" style="width: min(420px, 92vw)">
        <div class="modal-head">
          <h3>修改备注 · {{ psModal.item?.name }}</h3>
          <button class="icon-btn" @click="psModal.open = false"><X :size="14" /></button>
        </div>
        <input v-model="psModal.ps" placeholder="输入备注" @keyup.enter="submitPs" />
        <div class="modal-actions">
          <button class="btn btn-sm" @click="psModal.open = false">取消</button>
          <button class="btn btn-primary btn-sm" :disabled="busy" @click="submitPs">保存</button>
        </div>
      </div>
    </div>

    <!-- 备份管理弹窗 -->
    <div v-if="backupModal.open" class="modal-backdrop" @click.self="backupModal.open = false">
      <div class="card modal-card" style="width: min(760px, 94vw)">
        <div class="modal-head">
          <h3>备份管理 · {{ backupModal.item?.name }}</h3>
          <div class="inline-row">
            <button class="btn btn-primary btn-sm" :disabled="busy" @click="createBackupInModal">
              <Archive :size="13" /> 立即备份
            </button>
            <button class="icon-btn" @click="backupModal.open = false"><X :size="14" /></button>
          </div>
        </div>
        <div class="tbl-wrap" style="max-height: 55vh">
          <table class="tbl">
            <thead>
              <tr>
                <th>备份文件</th>
                <th>大小</th>
                <th>备份时间</th>
                <th style="text-align: right">操作</th>
              </tr>
            </thead>
            <tbody>
              <tr v-if="backupModal.list.length === 0">
                <td colspan="4" class="empty-cell">{{ backupModal.loading ? '读取备份列表中...' : '暂无备份记录' }}</td>
              </tr>
              <tr v-for="b in backupModal.list" :key="b.id || b.filename">
                <td>
                  <div class="mono">{{ b.name }}</div>
                  <div class="mono sub ellipsis" :title="b.filename">{{ b.filename }}</div>
                </td>
                <td class="tabular">{{ b.sizeText }}</td>
                <td class="sub">{{ b.addtime }}</td>
                <td>
                  <div class="row-actions">
                    <button class="text-link warn" :disabled="busy" @click="restoreBackup(b)">恢复</button>
                    <button class="text-link" :disabled="busy" @click="downloadBackup(b)">
                      <Download :size="12" /> 下载
                    </button>
                    <button class="text-link danger" :disabled="busy" @click="removeBackup(b)">删除</button>
                  </div>
                </td>
              </tr>
            </tbody>
          </table>
        </div>
      </div>
    </div>

    <!-- 导入 SQL 弹窗 -->
    <div v-if="importModal.open" class="modal-backdrop" @click.self="importModal.open = false">
      <div class="card modal-card" style="width: min(620px, 92vw)">
        <div class="modal-head">
          <h3>导入 SQL · {{ importModal.item?.name }}</h3>
          <button class="icon-btn" @click="importModal.open = false"><X :size="14" /></button>
        </div>
        <div class="import-upload-box">
          <button
            class="btn btn-primary btn-sm"
            :disabled="importModal.uploading || busy"
            @click="uploadLocalSqlAndImport"
          >
            <Upload :size="13" /> {{ importModal.uploading ? '上传并导入中...' : '从本机选择文件上传并导入' }}
          </button>
          <span class="sub">支持 .sql / .sql.gz / .zip，自动通过 SFTP 传至 /www/backup/database 后导入</span>
        </div>

        <div class="sub">或选择服务器已有备份 / 填写远端绝对路径：</div>
        <input v-model="importModal.filePath" class="mono" placeholder="/www/backup/database/example.sql.gz" />

        <div v-if="importModal.loadingRemote" class="sub">正在读取 /www/backup/database 目录...</div>
        <div v-else-if="importModal.remoteFiles.length" class="remote-list">
          <button
            v-for="f in importModal.remoteFiles"
            :key="f.path"
            class="remote-item mono"
            :class="{ active: importModal.filePath === f.path }"
            @click="importModal.filePath = f.path"
          >
            <HardDriveUpload :size="12" /> {{ f.name }}
          </button>
        </div>

        <div class="modal-actions">
          <button class="btn btn-sm" @click="importModal.open = false">取消</button>
          <button
            class="btn btn-primary btn-sm"
            :disabled="busy || importModal.uploading || !importModal.filePath.trim()"
            @click="submitImportRemote"
          >
            导入选中文件
          </button>
        </div>
      </div>
    </div>

    <!-- 工具（表维护）弹窗 -->
    <div v-if="toolModal.open" class="modal-backdrop" @click.self="toolModal.open = false">
      <div class="card modal-card" style="width: min(820px, 94vw)">
        <div class="modal-head">
          <h3>
            数据库工具 · {{ toolModal.item?.name }}
            <span v-if="toolModal.dataSize" class="badge badge-muted" style="margin-left: 8px">
              总大小 {{ toolModal.dataSize }}
            </span>
          </h3>
          <button class="icon-btn" @click="toolModal.open = false"><X :size="14" /></button>
        </div>
        <div class="tool-actions">
          <button class="btn btn-sm" :disabled="busy || !toolModal.selectedTables.length" @click="execTableTool('optimize')">
            优化表
          </button>
          <button class="btn btn-sm" :disabled="busy || !toolModal.selectedTables.length" @click="execTableTool('repair')">
            修复表
          </button>
          <button
            class="btn btn-sm"
            :disabled="busy || !toolModal.selectedTables.length"
            @click="execTableTool('alter_engine', 'InnoDB')"
          >
            转为 InnoDB
          </button>
          <button
            class="btn btn-sm"
            :disabled="busy || !toolModal.selectedTables.length"
            @click="execTableTool('alter_engine', 'MyISAM')"
          >
            转为 MyISAM
          </button>
          <span class="sub" style="margin-left: auto">已选 {{ toolModal.selectedTables.length }} 张表</span>
        </div>
        <div class="tbl-wrap" style="max-height: 55vh">
          <table class="tbl">
            <thead>
              <tr>
                <th style="width: 32px">
                  <input type="checkbox" :checked="allTablesSelected" @change="toggleAllTables" />
                </th>
                <th>表名</th>
                <th>引擎</th>
                <th>字符集</th>
                <th style="text-align: right">行数</th>
                <th style="text-align: right">大小</th>
              </tr>
            </thead>
            <tbody>
              <tr v-if="toolModal.tables.length === 0">
                <td colspan="6" class="empty-cell">{{ toolModal.loading ? '正在读取数据表...' : '当前库暂无数据表' }}</td>
              </tr>
              <tr v-for="t in toolModal.tables" :key="t.tableName">
                <td>
                  <input
                    type="checkbox"
                    :checked="toolModal.selectedTables.includes(t.tableName)"
                    @change="toggleOneTable(t.tableName)"
                  />
                </td>
                <td class="mono"><strong>{{ t.tableName }}</strong></td>
                <td class="mono sub">{{ t.engine }}</td>
                <td class="mono sub">{{ t.collation }}</td>
                <td class="tabular" style="text-align: right">{{ t.rowsCount }}</td>
                <td class="tabular" style="text-align: right">{{ t.dataSize }}</td>
              </tr>
            </tbody>
          </table>
        </div>
      </div>
    </div>

    <!-- 删除二次确认 -->
    <div v-if="deleteModal.open" class="modal-backdrop" @click.self="deleteModal.open = false">
      <div class="card modal-card" style="width: min(460px, 92vw)">
        <div class="modal-head">
          <h3>确认删除数据库</h3>
        </div>
        <p class="modal-desc">将通过宝塔面板永久删除以下 {{ deleteModal.targets.length }} 个数据库及其关联用户，操作不可恢复：</p>
        <ul class="confirm-list mono">
          <li v-for="d in deleteModal.targets" :key="d.id">{{ d.name }} （{{ d.location }}）</li>
        </ul>
        <div class="modal-actions">
          <button class="btn btn-sm" @click="deleteModal.open = false">取消</button>
          <button class="btn btn-sm btn-danger-solid" :disabled="busy" @click="submitDelete">确定删除</button>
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
.db-page {
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.toolbar {
  display: flex;
  align-items: flex-end;
  justify-content: space-between;
  gap: 12px;
  flex-wrap: wrap;
}
.page-title {
  margin: 0;
  font-size: 18px;
}
.page-sub {
  margin-top: 4px;
  font-size: 12px;
  color: var(--text-secondary);
}
.controls {
  display: flex;
  gap: 8px;
  align-items: center;
}
.engine-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  flex-wrap: wrap;
}
.engine-tabs,
.status-right,
.head-left,
.head-right,
.inline-row,
.tool-actions {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.notice-pill {
  padding: 4px 11px;
  border-radius: 999px;
  border: 1px solid rgba(63, 185, 80, 0.4);
  background: var(--ok-soft);
  color: var(--ok);
  font-size: 12px;
}
.guide-card {
  padding: 16px;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
}
.err-banner {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 10px;
  padding: 9px 12px;
  border-color: rgba(248, 81, 73, 0.4);
  background: var(--danger-soft);
  font-size: 12.5px;
  word-break: break-all;
}
.warn-banner {
  padding: 8px 12px;
  border-radius: var(--radius-sm);
  background: var(--warn-soft);
  border: 1px solid rgba(210, 153, 34, 0.4);
  font-size: 12px;
}
.panel {
  padding: 12px 14px;
  display: flex;
  flex-direction: column;
  gap: 10px;
}
.panel-head {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 10px;
  flex-wrap: wrap;
}
.sync-select {
  padding: 5px 8px;
  font-size: 12px;
}
.search-box {
  position: relative;
  display: inline-flex;
  align-items: center;
}
.search-ico {
  position: absolute;
  left: 9px;
  color: var(--text-muted);
  pointer-events: none;
}
.tbl-wrap {
  overflow-x: auto;
}
.tbl {
  width: 100%;
  border-collapse: collapse;
  font-size: 12.5px;
}
.tbl th {
  text-align: left;
  font-weight: 500;
  color: var(--text-secondary);
  padding: 7px 8px;
  border-bottom: 1px solid var(--border-subtle);
  white-space: nowrap;
}
.tbl td {
  padding: 8px;
  border-bottom: 1px solid var(--border-subtle);
  vertical-align: middle;
}
.tbl tbody tr:hover {
  background: var(--bg-hover);
}
.row-selected {
  background: rgba(47, 129, 247, 0.06);
}
.pwd-cell {
  display: inline-flex;
  align-items: center;
  gap: 5px;
}
.pwd-txt {
  max-width: 160px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.icon-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 24px;
  height: 24px;
  border-radius: var(--radius-sm);
  border: 1px solid var(--border-subtle);
  background: var(--bg-elevated);
  color: var(--text-secondary);
}
.icon-btn:hover:not(:disabled) {
  color: var(--text-primary);
  background: var(--bg-hover);
}
.link-group {
  display: inline-flex;
  align-items: center;
  gap: 5px;
}
.sep-txt {
  color: var(--border-strong);
}
.text-link {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  border: none;
  background: transparent;
  color: var(--accent);
  font-size: 12px;
  padding: 2px 3px;
}
.text-link:hover:not(:disabled) {
  text-decoration: underline;
}
.text-link:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}
.text-link.ok {
  color: var(--ok);
}
.text-link.warn {
  color: var(--warn);
}
.text-link.danger {
  color: var(--danger);
}
.badge-accent {
  color: var(--accent);
  background: var(--accent-soft);
}
.ps-btn {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  border: none;
  background: transparent;
  color: var(--text-secondary);
  font-size: 12px;
  padding: 2px 4px;
}
.ps-btn:hover {
  color: var(--text-primary);
}
.row-actions {
  display: flex;
  justify-content: flex-end;
  align-items: center;
  gap: 6px;
}
.sub {
  color: var(--text-muted);
  font-size: 11.5px;
}
.ellipsis {
  max-width: 320px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.empty-cell {
  text-align: center;
  color: var(--text-muted);
  padding: 24px 8px;
}
.spin {
  animation: spin 900ms linear infinite;
}
@keyframes spin {
  to {
    transform: rotate(360deg);
  }
}
.modal-backdrop {
  position: fixed;
  inset: 0;
  background: rgba(0, 0, 0, 0.62);
  display: flex;
  align-items: center;
  justify-content: center;
  z-index: 60;
}
.modal-card {
  width: min(560px, 92vw);
  padding: 16px 18px;
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.modal-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
}
.modal-head h3 {
  margin: 0;
  font-size: 15px;
}
.modal-desc {
  margin: 0;
  font-size: 12.5px;
  color: var(--text-secondary);
}
.form-grid {
  display: grid;
  grid-template-columns: 90px 1fr;
  gap: 10px 12px;
  align-items: center;
}
.form-grid label {
  font-size: 12.5px;
  color: var(--text-secondary);
}
.modal-actions {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
}
.import-upload-box {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: 6px;
  padding: 10px 12px;
  border-radius: var(--radius-md);
  border: 1px dashed var(--border-strong);
  background: var(--bg-canvas);
}
.remote-list {
  max-height: 180px;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.remote-item {
  display: flex;
  align-items: center;
  gap: 6px;
  text-align: left;
  padding: 6px 8px;
  border-radius: var(--radius-sm);
  border: 1px solid var(--border-subtle);
  background: var(--bg-canvas);
  color: var(--text-secondary);
  font-size: 12px;
}
.remote-item.active,
.remote-item:hover {
  border-color: var(--accent);
  color: var(--text-primary);
}
.confirm-list {
  margin: 0;
  padding: 8px 12px 8px 26px;
  background: var(--bg-canvas);
  border: 1px solid var(--border-subtle);
  border-radius: var(--radius-sm);
  font-size: 12px;
}
.btn-danger-solid {
  background: var(--danger);
  border-color: var(--danger);
  color: #fff;
}
</style>
