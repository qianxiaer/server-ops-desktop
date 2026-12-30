<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import {
  Activity,
  Box,
  Copy,
  Download,
  Eraser,
  Eye,
  EyeOff,
  FileText,
  FolderOpen,
  HardDrive,
  Info,
  Layers,
  MoreHorizontal,
  Network,
  Pause,
  Play,
  RefreshCw,
  RotateCw,
  ScrollText,
  ShieldCheck,
  Square,
  Terminal,
  Trash2,
  X,
} from 'lucide-vue-next'
import type {
  DockerComposeAction,
  DockerComposeProject,
  DockerContainerAction,
  DockerContainerInfo,
  DockerImageInfo,
  DockerNetworkInfo,
  DockerOverview,
  DockerPruneKind,
  DockerVolumeInfo,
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
  (e: 'open-files', serverId: number, path: string): void
}>()

type SubTab = 'containers' | 'images' | 'compose' | 'storage'

const ID_RE = /^[A-Za-z0-9_.@-]+$/
const IMAGE_RE = /^[A-Za-z0-9./:_@-]+$/
const SENSITIVE_RE = /(pass|pwd|secret|token|key|credential|auth)/i

const targetId = ref<number | null>(null)
const subTab = ref<SubTab>('containers')
const overview = ref<DockerOverview | null>(null)
const overviewLoading = ref(false)
const loading = ref(false)
const busy = ref(false)
const errMsg = ref('')
const noticeMsg = ref('')
let noticeTimer: number | null = null

// 容器
const containers = ref<DockerContainerInfo[]>([])
const containerSearch = ref('')
const stateFilter = ref<'all' | 'running' | 'exited' | 'paused'>('all')
const selectedIds = ref<string[]>([])
const autoRefresh = ref(true)
let refreshTimer: number | null = null
let refreshing = false

// 镜像
const images = ref<DockerImageInfo[]>([])
const imageSearch = ref('')
const onlyDangling = ref(false)
const pullRef = ref('')
const selectedImages = ref<string[]>([])

// Compose / 网络 / 卷
const composeProjects = ref<DockerComposeProject[]>([])
const networks = ref<DockerNetworkInfo[]>([])
const volumes = ref<DockerVolumeInfo[]>([])

// 日志弹窗
const logModal = ref({
  open: false,
  container: null as DockerContainerInfo | null,
  lines: 300,
  since: '',
  timestamps: false,
  filter: '',
  text: '',
  loading: false,
})

// 详情抽屉
const inspectDrawer = ref({
  open: false,
  loading: false,
  name: '',
  data: null as Record<string, unknown> | null,
  showSecrets: false,
  showRaw: false,
})

// 输出结果弹窗
const outputModal = ref({ open: false, title: '', text: '' })

// 通用确认弹窗
interface ConfirmCheck {
  key: string
  label: string
  value: boolean
}
const confirmModal = ref({
  open: false,
  title: '',
  message: '',
  items: [] as string[],
  warn: '',
  danger: false,
  ackLabel: '',
  ack: false,
  checks: [] as ConfirmCheck[],
  confirmText: '确定',
  onConfirm: null as null | ((checks: Record<string, boolean>) => Promise<void>),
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

function showNotice(msg: string) {
  noticeMsg.value = msg
  if (noticeTimer) window.clearTimeout(noticeTimer)
  noticeTimer = window.setTimeout(() => (noticeMsg.value = ''), 3000)
}

function errText(e: unknown): string {
  return e instanceof Error ? e.message : String(e)
}

// ───────────── 数据加载 ─────────────

const loadedTabs = new Set<SubTab>()
let lastContainersFetchAt = 0
let mountedReady = false

async function loadOverview() {
  if (!targetId.value) return
  overviewLoading.value = true
  try {
    overview.value = await api.dockerOverview(targetId.value)
  } catch (e) {
    overview.value = null
    errMsg.value = errText(e)
  } finally {
    overviewLoading.value = false
  }
}

async function loadContainers(silent = false, includeStats = true) {
  if (!targetId.value || refreshing) return
  refreshing = true
  if (!silent) loading.value = true
  try {
    const list = await api.dockerListContainers(targetId.value, includeStats)
    containers.value = list
    loadedTabs.add('containers')
    lastContainersFetchAt = Date.now()
    const ids = new Set(list.map((c) => c.id))
    selectedIds.value = selectedIds.value.filter((id) => ids.has(id))
    if (!silent) errMsg.value = ''
  } catch (e) {
    if (!silent) errMsg.value = errText(e)
  } finally {
    refreshing = false
    if (!silent) loading.value = false
  }
}

async function loadImages() {
  if (!targetId.value) return
  loading.value = true
  try {
    images.value = await api.dockerListImages(targetId.value)
    loadedTabs.add('images')
    selectedImages.value = []
    errMsg.value = ''
  } catch (e) {
    errMsg.value = errText(e)
  } finally {
    loading.value = false
  }
}

async function loadCompose() {
  if (!targetId.value) return
  loading.value = true
  try {
    composeProjects.value = await api.dockerListCompose(targetId.value)
    loadedTabs.add('compose')
    errMsg.value = ''
  } catch (e) {
    errMsg.value = errText(e)
  } finally {
    loading.value = false
  }
}

async function loadStorage() {
  if (!targetId.value) return
  loading.value = true
  try {
    const [n, v] = await Promise.all([
      api.dockerListNetworks(targetId.value),
      api.dockerListVolumes(targetId.value),
    ])
    networks.value = n
    volumes.value = v
    loadedTabs.add('storage')
    errMsg.value = ''
  } catch (e) {
    errMsg.value = errText(e)
  } finally {
    loading.value = false
  }
}

async function loadCurrentTab() {
  if (subTab.value === 'containers') await loadContainers(false, true)
  else if (subTab.value === 'images') await loadImages()
  else if (subTab.value === 'compose') await loadCompose()
  else await loadStorage()
}

/** 两阶段极速加载：优先秒出容器列表，随后后台补全实时 stats 与概览信息。 */
async function loadInitialForServer() {
  const sid = targetId.value
  if (!sid) return
  errMsg.value = ''
  if (subTab.value === 'containers') {
    await loadContainers(false, false)
    if (targetId.value !== sid) return
    void loadContainers(true, true)
    void loadOverview()
  } else {
    await Promise.all([loadOverview(), loadCurrentTab()])
  }
}

async function refreshAll() {
  errMsg.value = ''
  await Promise.all([loadOverview(), loadCurrentTab()])
}

watch(targetId, () => {
  containers.value = []
  images.value = []
  composeProjects.value = []
  networks.value = []
  volumes.value = []
  selectedIds.value = []
  overview.value = null
  loadedTabs.clear()
  lastContainersFetchAt = 0
  if (mountedReady) {
    void loadInitialForServer()
  }
})

watch(subTab, (tab) => {
  errMsg.value = ''
  if (!loadedTabs.has(tab)) {
    void loadCurrentTab()
  }
})

watch(
  () => props.visible,
  (isVis) => {
    if (
      isVis &&
      targetId.value &&
      subTab.value === 'containers' &&
      Date.now() - lastContainersFetchAt > 30000
    ) {
      void loadContainers(true, true)
    }
  }
)

function startAutoRefresh() {
  stopAutoRefresh()
  refreshTimer = window.setInterval(() => {
    if (props.visible === false) return
    if (!autoRefresh.value || subTab.value !== 'containers') return
    if (document.visibilityState !== 'visible') return
    if (busy.value || logModal.value.open || confirmModal.value.open) return
    void loadContainers(true, true)
  }, 5000)
}

function stopAutoRefresh() {
  if (refreshTimer) window.clearInterval(refreshTimer)
  refreshTimer = null
}

onMounted(() => {
  mountedReady = true
  void loadInitialForServer()
  startAutoRefresh()
})

onUnmounted(() => {
  stopAutoRefresh()
  if (noticeTimer) window.clearTimeout(noticeTimer)
})

// ───────────── 计算属性 ─────────────

const filteredContainers = computed(() => {
  const q = containerSearch.value.trim().toLowerCase()
  return containers.value.filter((c) => {
    if (stateFilter.value !== 'all' && c.state !== stateFilter.value) return false
    if (!q) return true
    return (
      c.name.toLowerCase().includes(q) ||
      c.image.toLowerCase().includes(q) ||
      c.id.toLowerCase().includes(q) ||
      c.composeProject.toLowerCase().includes(q)
    )
  })
})

const stateCounts = computed(() => {
  const m = { all: containers.value.length, running: 0, exited: 0, paused: 0 }
  for (const c of containers.value) {
    if (c.state === 'running') m.running++
    else if (c.state === 'paused') m.paused++
    else if (c.state === 'exited' || c.state === 'created' || c.state === 'dead') m.exited++
  }
  return m
})

const allVisibleSelected = computed(
  () =>
    filteredContainers.value.length > 0 &&
    filteredContainers.value.every((c) => selectedIds.value.includes(c.id))
)

const selectedContainers = computed(() =>
  containers.value.filter((c) => selectedIds.value.includes(c.id))
)

const filteredImages = computed(() => {
  const q = imageSearch.value.trim().toLowerCase()
  return images.value.filter((img) => {
    if (onlyDangling.value && !img.dangling) return false
    if (!q) return true
    return (
      img.repository.toLowerCase().includes(q) ||
      img.tag.toLowerCase().includes(q) ||
      img.id.toLowerCase().includes(q)
    )
  })
})

const logLines = computed(() => {
  const text = logModal.value.text
  const q = logModal.value.filter.trim().toLowerCase()
  if (!q) return text
  return text
    .split('\n')
    .filter((l) => l.toLowerCase().includes(q))
    .join('\n')
})

// ───────────── 工具函数 ─────────────

function stateBadge(state: string): string {
  if (state === 'running') return 'badge-ok'
  if (state === 'paused' || state === 'restarting') return 'badge-warn'
  if (state === 'dead') return 'badge-danger'
  return 'badge-muted'
}

function stateText(state: string): string {
  const m: Record<string, string> = {
    running: '运行中',
    exited: '已停止',
    paused: '已暂停',
    created: '已创建',
    restarting: '重启中',
    dead: '异常',
    removing: '删除中',
  }
  return m[state] || state
}

function compactPorts(ports: string): string {
  if (!ports) return ''
  const seen = new Set<string>()
  const out: string[] = []
  for (const raw of ports.split(',')) {
    const p = raw.trim().replace(/^0\.0\.0\.0:/, '').replace(/^\[::\]:/, '').replace(/^:::/, '')
    if (p && !seen.has(p)) {
      seen.add(p)
      out.push(p)
    }
  }
  return out.join(', ')
}

function pctClass(v: number | null): string {
  if (v === null) return ''
  if (v >= 85) return 'val-danger'
  if (v >= 60) return 'val-warn'
  return ''
}

function imageRef(img: DockerImageInfo): string {
  if (img.repository && img.repository !== '<none>' && img.tag && img.tag !== '<none>') {
    return `${img.repository}:${img.tag}`
  }
  return img.id
}

function toggleSelectAll() {
  if (allVisibleSelected.value) {
    const visible = new Set(filteredContainers.value.map((c) => c.id))
    selectedIds.value = selectedIds.value.filter((id) => !visible.has(id))
  } else {
    const set = new Set(selectedIds.value)
    for (const c of filteredContainers.value) set.add(c.id)
    selectedIds.value = [...set]
  }
}

function toggleSelect(id: string) {
  const idx = selectedIds.value.indexOf(id)
  if (idx >= 0) selectedIds.value.splice(idx, 1)
  else selectedIds.value.push(id)
}

function toggleImageSelect(ref: string) {
  const idx = selectedImages.value.indexOf(ref)
  if (idx >= 0) selectedImages.value.splice(idx, 1)
  else selectedImages.value.push(ref)
}

function openConfirm(opts: {
  title: string
  message: string
  items?: string[]
  warn?: string
  danger?: boolean
  ackLabel?: string
  checks?: ConfirmCheck[]
  confirmText?: string
  onConfirm: (checks: Record<string, boolean>) => Promise<void>
}) {
  confirmModal.value = {
    open: true,
    title: opts.title,
    message: opts.message,
    items: opts.items ?? [],
    warn: opts.warn ?? '',
    danger: opts.danger ?? false,
    ackLabel: opts.ackLabel ?? '',
    ack: false,
    checks: opts.checks ?? [],
    confirmText: opts.confirmText ?? '确定',
    onConfirm: opts.onConfirm,
  }
}

async function submitConfirm() {
  const m = confirmModal.value
  if (!m.onConfirm) return
  if (m.ackLabel && !m.ack) return
  const checks: Record<string, boolean> = {}
  for (const c of m.checks) checks[c.key] = c.value
  const fn = m.onConfirm
  confirmModal.value.open = false
  await fn(checks)
}

async function runBusy(task: () => Promise<void>) {
  busy.value = true
  errMsg.value = ''
  try {
    await task()
  } catch (e) {
    errMsg.value = errText(e)
  } finally {
    busy.value = false
  }
}

// ───────────── 容器操作 ─────────────

const actionLabels: Record<DockerContainerAction, string> = {
  start: '启动',
  stop: '停止',
  restart: '重启',
  pause: '暂停',
  unpause: '恢复',
  kill: '强制终止',
}

async function doContainerAction(action: DockerContainerAction, list: DockerContainerInfo[]) {
  if (!targetId.value || list.length === 0) return
  const sid = targetId.value
  const exec = async () =>
    runBusy(async () => {
      await api.dockerContainerAction(sid, action, list.map((c) => c.id))
      showNotice(`已${actionLabels[action]} ${list.length} 个容器`)
      await Promise.all([loadContainers(true), loadOverview()])
    })

  if (action === 'start' || action === 'unpause') {
    await exec()
    return
  }
  openConfirm({
    title: `${actionLabels[action]}容器`,
    message: `确定${actionLabels[action]}以下 ${list.length} 个容器吗？`,
    items: list.map((c) => c.name),
    danger: action === 'kill',
    confirmText: actionLabels[action],
    onConfirm: exec,
  })
}

function confirmRemoveContainers(list: DockerContainerInfo[]) {
  if (!targetId.value || list.length === 0) return
  const sid = targetId.value
  const hasRunning = list.some((c) => c.state === 'running' || c.state === 'paused')
  const composeNames = [...new Set(list.map((c) => c.composeProject).filter(Boolean))]
  openConfirm({
    title: '删除容器',
    message: `将永久删除以下 ${list.length} 个容器（数据卷默认保留）：`,
    items: list.map((c) => `${c.name}  (${c.image})`),
    warn: composeNames.length
      ? `其中包含 Compose 项目 [${composeNames.join(', ')}] 的容器，建议改用「Compose 编排 → 下线」统一处理，避免下次 up 时状态不一致。`
      : '',
    danger: true,
    checks: [
      { key: 'force', label: '强制删除运行中的容器 (-f)', value: hasRunning },
      { key: 'volumes', label: '同时删除容器关联的匿名卷 (-v)', value: false },
    ],
    confirmText: '删除',
    onConfirm: async (checks) =>
      runBusy(async () => {
        await api.dockerRemoveContainer(sid, list.map((c) => c.id), !!checks.force, !!checks.volumes)
        showNotice(`已删除 ${list.length} 个容器`)
        selectedIds.value = []
        await Promise.all([loadContainers(true), loadOverview()])
      }),
  })
}

async function openLogs(c: DockerContainerInfo) {
  logModal.value = {
    open: true,
    container: c,
    lines: 300,
    since: '',
    timestamps: false,
    filter: '',
    text: '',
    loading: false,
  }
  await reloadLogs()
}

async function reloadLogs() {
  const m = logModal.value
  if (!targetId.value || !m.container) return
  m.loading = true
  try {
    const res = await api.dockerLogs(targetId.value, m.container.id, m.lines, m.since, m.timestamps)
    m.text = res.stdout || res.stderr || '(暂无日志)'
  } catch (e) {
    m.text = `读取日志失败：${errText(e)}`
  } finally {
    m.loading = false
  }
}

async function copyText(text: string) {
  if (!text) return
  const ok = await copyToClipboard(text)
  showNotice(ok ? '已复制到剪贴板' : '复制失败')
}

function openLiveLogs(c: DockerContainerInfo) {
  if (!targetId.value || !ID_RE.test(c.id)) return
  emit('open-terminal', targetId.value, undefined, {
    command: `docker logs -f --tail 200 ${c.id}`,
    title: `日志 ${c.name}`,
  })
}

function openExec(c: DockerContainerInfo) {
  if (!targetId.value || !ID_RE.test(c.id)) return
  if (c.state !== 'running') {
    errMsg.value = `容器 ${c.name} 未在运行，无法进入`
    return
  }
  emit('open-terminal', targetId.value, undefined, {
    command: `docker exec -it ${c.id} sh -c 'command -v bash >/dev/null 2>&1 && exec bash || exec sh'`,
    title: `容器 ${c.name}`,
  })
}

async function openInspect(c: DockerContainerInfo) {
  if (!targetId.value) return
  inspectDrawer.value = {
    open: true,
    loading: true,
    name: c.name,
    data: null,
    showSecrets: false,
    showRaw: false,
  }
  try {
    inspectDrawer.value.data = await api.dockerInspect(targetId.value, c.id)
  } catch (e) {
    errMsg.value = errText(e)
    inspectDrawer.value.open = false
  } finally {
    inspectDrawer.value.loading = false
  }
}

// inspect 结构化读取
function dig(obj: unknown, path: string[]): unknown {
  let cur: unknown = obj
  for (const k of path) {
    if (cur && typeof cur === 'object' && k in (cur as Record<string, unknown>)) {
      cur = (cur as Record<string, unknown>)[k]
    } else {
      return undefined
    }
  }
  return cur
}

const inspectInfo = computed(() => {
  const d = inspectDrawer.value.data
  if (!d) return null
  const env = (dig(d, ['Config', 'Env']) as string[] | undefined) ?? []
  const labels = (dig(d, ['Config', 'Labels']) as Record<string, string> | null | undefined) ?? {}
  const mounts =
    (dig(d, ['Mounts']) as Array<{ Type?: string; Source?: string; Destination?: string; RW?: boolean; Name?: string }>) ?? []
  const portsObj =
    (dig(d, ['NetworkSettings', 'Ports']) as Record<string, Array<{ HostIp: string; HostPort: string }> | null>) ?? {}
  const netsObj =
    (dig(d, ['NetworkSettings', 'Networks']) as Record<string, { IPAddress?: string; Gateway?: string; MacAddress?: string }>) ?? {}
  const restart = dig(d, ['HostConfig', 'RestartPolicy']) as { Name?: string; MaximumRetryCount?: number } | undefined
  const entry = (dig(d, ['Config', 'Entrypoint']) as string[] | null) ?? []
  const cmd = (dig(d, ['Config', 'Cmd']) as string[] | null) ?? []

  const ports: string[] = []
  for (const [cport, binds] of Object.entries(portsObj)) {
    if (!binds || binds.length === 0) {
      ports.push(`${cport}（未映射）`)
      continue
    }
    const hosts = [...new Set(binds.map((b) => b.HostPort))]
    for (const h of hosts) ports.push(`${h} → ${cport}`)
  }

  return {
    id: String(dig(d, ['Id']) ?? ''),
    created: String(dig(d, ['Created']) ?? ''),
    image: String(dig(d, ['Config', 'Image']) ?? ''),
    status: String(dig(d, ['State', 'Status']) ?? ''),
    startedAt: String(dig(d, ['State', 'StartedAt']) ?? ''),
    restartCount: Number(dig(d, ['RestartCount']) ?? 0),
    restartPolicy: restart?.Name ? `${restart.Name}${restart.MaximumRetryCount ? ` (最多 ${restart.MaximumRetryCount} 次)` : ''}` : 'no',
    command: [...entry, ...cmd].join(' '),
    workingDir: String(dig(d, ['Config', 'WorkingDir']) ?? ''),
    env: env.map((line) => {
      const idx = line.indexOf('=')
      const key = idx >= 0 ? line.slice(0, idx) : line
      const val = idx >= 0 ? line.slice(idx + 1) : ''
      return { key, val, sensitive: SENSITIVE_RE.test(key) }
    }),
    labels: Object.entries(labels ?? {}),
    mounts,
    ports,
    networks: Object.entries(netsObj).map(([name, n]) => ({ name, ip: n.IPAddress || '-', gateway: n.Gateway || '-' })),
  }
})

const inspectRaw = computed(() => {
  if (!inspectDrawer.value.data) return ''
  return JSON.stringify(inspectDrawer.value.data, null, 2)
})

// ───────────── 镜像操作 ─────────────

function pullImage() {
  const ref = pullRef.value.trim()
  if (!targetId.value || !ref) return
  if (!IMAGE_RE.test(ref) || ref.startsWith('-')) {
    errMsg.value = '镜像名称格式不正确，例如 nginx:latest 或 registry.example.com/ns/app:1.0'
    return
  }
  emit('open-terminal', targetId.value, undefined, { command: `docker pull ${ref}`, title: `拉取 ${ref}` })
  pullRef.value = ''
}

function confirmRemoveImages(refs: string[]) {
  if (!targetId.value || refs.length === 0) return
  const sid = targetId.value
  const used = images.value.filter((i) => refs.includes(imageRef(i)) && i.inUse)
  openConfirm({
    title: '删除镜像',
    message: `确定删除以下 ${refs.length} 个镜像吗？`,
    items: refs,
    warn: used.length ? `其中 ${used.length} 个镜像正在被容器使用，需勾选强制删除，或先删除相关容器。` : '',
    danger: true,
    checks: [{ key: 'force', label: '强制删除 (-f)', value: false }],
    confirmText: '删除',
    onConfirm: async (checks) =>
      runBusy(async () => {
        await api.dockerRemoveImage(sid, refs, !!checks.force)
        showNotice(`已删除 ${refs.length} 个镜像`)
        await Promise.all([loadImages(), loadOverview()])
      }),
  })
}

// ───────────── 清理 ─────────────

const pruneMeta: Record<DockerPruneKind, { label: string; desc: string; danger: boolean }> = {
  images: { label: '清理悬空镜像', desc: '删除所有 <none> 悬空镜像（不影响正在使用的镜像）。', danger: false },
  containers: { label: '清理已停止容器', desc: '删除所有处于停止状态的容器。', danger: true },
  networks: { label: '清理未使用网络', desc: '删除没有任何容器连接的自定义网络。', danger: false },
  volumes: { label: '清理未使用数据卷', desc: '删除没有被任何容器引用的匿名数据卷，卷内数据将永久丢失！', danger: true },
  build_cache: { label: '清理构建缓存', desc: '删除 docker build 产生的缓存。', danger: false },
}
const pruneKind = ref<DockerPruneKind | ''>('')

function confirmPrune() {
  const kind = pruneKind.value
  pruneKind.value = ''
  if (!kind || !targetId.value) return
  const sid = targetId.value
  const meta = pruneMeta[kind]
  openConfirm({
    title: meta.label,
    message: meta.desc,
    danger: meta.danger,
    ackLabel: meta.danger ? '我已了解该操作不可恢复' : '',
    confirmText: '开始清理',
    onConfirm: async () =>
      runBusy(async () => {
        const res = await api.dockerPrune(sid, kind)
        outputModal.value = { open: true, title: meta.label, text: res.stdout || res.stderr || '清理完成' }
        await Promise.all([loadOverview(), loadCurrentTab()])
      }),
  })
}

// ───────────── Compose ─────────────

const composeLabels: Record<DockerComposeAction, string> = {
  up: '启动 (up -d)',
  down: '下线 (down)',
  restart: '重启',
  stop: '停止',
  start: '启动已有容器',
  pull: '拉取镜像',
  ps: '查看状态',
}

async function composeInTerminal(p: DockerComposeProject, action: DockerComposeAction) {
  if (!targetId.value) return
  try {
    const cmd = await api.dockerComposeCommand(p.name, p.configFiles, p.workingDir, action)
    emit('open-terminal', targetId.value, undefined, { command: cmd, title: `${p.name} ${action}` })
  } catch (e) {
    errMsg.value = errText(e)
  }
}

function composeExec(p: DockerComposeProject, action: DockerComposeAction) {
  if (!targetId.value) return
  const sid = targetId.value
  const run = async () =>
    runBusy(async () => {
      const res = await api.dockerComposeAction(sid, p.name, p.configFiles, p.workingDir, action)
      outputModal.value = {
        open: true,
        title: `${p.name} · ${composeLabels[action]}`,
        text: res.stdout || res.stderr || '执行完成',
      }
      await Promise.all([loadCompose(), loadOverview()])
    })
  if (action === 'ps') {
    void run()
    return
  }
  openConfirm({
    title: `Compose ${composeLabels[action]}`,
    message: `确定对项目 ${p.name} 执行「${composeLabels[action]}」吗？`,
    items: p.configFiles.length ? p.configFiles : [p.workingDir],
    warn: action === 'down' ? 'down 会停止并删除该项目的容器与默认网络（命名数据卷会保留）。' : '',
    danger: action === 'down',
    confirmText: '执行',
    onConfirm: run,
  })
}

function openComposeDir(p: DockerComposeProject) {
  if (!targetId.value || !p.workingDir) return
  emit('open-files', targetId.value, p.workingDir)
}

function openComposeTerminal(p: DockerComposeProject) {
  if (!targetId.value || !p.workingDir) return
  emit('open-terminal', targetId.value, p.workingDir)
}

// ───────────── 网络 / 卷 ─────────────

function confirmRemoveNetwork(n: DockerNetworkInfo) {
  if (!targetId.value || n.builtin) return
  const sid = targetId.value
  openConfirm({
    title: '删除网络',
    message: `确定删除网络 ${n.name} 吗？仍有容器连接时 Docker 会拒绝删除。`,
    confirmText: '删除',
    danger: true,
    onConfirm: async () =>
      runBusy(async () => {
        await api.dockerRemoveNetwork(sid, [n.name])
        showNotice(`已删除网络 ${n.name}`)
        await loadStorage()
      }),
  })
}

function confirmRemoveVolume(v: DockerVolumeInfo) {
  if (!targetId.value) return
  const sid = targetId.value
  openConfirm({
    title: '删除数据卷',
    message: `将永久删除数据卷 ${v.name}，卷内所有数据无法恢复！`,
    items: v.mountpoint ? [v.mountpoint] : [],
    warn: v.inUse ? '该数据卷仍被容器引用，Docker 会拒绝删除，请先删除相关容器。' : '',
    danger: true,
    ackLabel: '我已确认卷内数据不再需要，删除后无法恢复',
    confirmText: '永久删除',
    onConfirm: async () =>
      runBusy(async () => {
        await api.dockerRemoveVolume(sid, [v.name])
        showNotice(`已删除数据卷 ${v.name}`)
        await Promise.all([loadStorage(), loadOverview()])
      }),
  })
}

// ───────────── 右键上下文菜单 ─────────────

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

function showMenu(ev: MouseEvent, title: string, items: ContextMenuItem[], fromButton = false) {
  const pos = fromButton ? menuAnchorFromEvent(ev) : { x: ev.clientX, y: ev.clientY }
  ctxMenu.value = { open: true, x: pos.x, y: pos.y, title, items }
}

function openContainerMenu(c: DockerContainerInfo, ev: MouseEvent, fromButton = false) {
  const isBatch = selectedIds.value.includes(c.id) && selectedContainers.value.length > 1
  const targets = isBatch ? selectedContainers.value : [c]
  const title = isBatch ? `已选 ${targets.length} 个容器` : c.name

  const items: ContextMenuItem[] = []
  if (!isBatch) {
    items.push(
      {
        label: '进入容器终端',
        icon: Terminal,
        disabled: c.state !== 'running',
        action: () => openExec(c),
      },
      { label: '查看日志', icon: FileText, action: () => openLogs(c) },
      { label: '实时跟踪日志', icon: Activity, action: () => openLiveLogs(c) },
      { label: '查看详情 (inspect)', icon: Info, action: () => openInspect(c) },
      { divider: true }
    )
  }

  if (isBatch || (c.state !== 'running' && c.state !== 'paused')) {
    items.push({
      label: isBatch ? `启动所选 (${targets.length})` : '启动',
      icon: Play,
      disabled: busy.value,
      action: () => doContainerAction('start', targets),
    })
  }
  if (isBatch || c.state === 'running') {
    items.push({
      label: isBatch ? `停止所选 (${targets.length})` : '停止',
      icon: Square,
      disabled: busy.value,
      action: () => doContainerAction('stop', targets),
    })
  }
  items.push({
    label: isBatch ? `重启所选 (${targets.length})` : '重启',
    icon: RotateCw,
    disabled: busy.value,
    action: () => doContainerAction('restart', targets),
  })
  if (!isBatch && c.state === 'running') {
    items.push({
      label: '暂停',
      icon: Pause,
      disabled: busy.value,
      action: () => doContainerAction('pause', [c]),
    })
  }
  if (!isBatch && c.state === 'paused') {
    items.push({
      label: '恢复运行',
      icon: Play,
      disabled: busy.value,
      action: () => doContainerAction('unpause', [c]),
    })
  }
  if (!isBatch) {
    items.push(
      { divider: true },
      { label: '复制容器名', icon: Copy, action: () => copyText(c.name) },
      { label: '复制容器 ID', icon: Copy, action: () => copyText(c.id) }
    )
  }
  items.push(
    { divider: true },
    {
      label: isBatch ? `删除所选 (${targets.length})` : '删除容器',
      icon: Trash2,
      danger: true,
      disabled: busy.value,
      action: () => confirmRemoveContainers(targets),
    }
  )
  showMenu(ev, title, items, fromButton)
}

function openImageMenu(img: DockerImageInfo, ev: MouseEvent, fromButton = false) {
  const refStr = imageRef(img)
  const shortId = img.id.replace('sha256:', '').slice(0, 12)
  showMenu(
    ev,
    refStr,
    [
      { label: '复制镜像名:标签', icon: Copy, action: () => copyText(refStr) },
      { label: '复制镜像 ID', icon: Copy, action: () => copyText(shortId) },
      { divider: true },
      {
        label: '删除镜像',
        icon: Trash2,
        danger: true,
        disabled: busy.value,
        action: () => confirmRemoveImages([refStr]),
      },
    ],
    fromButton
  )
}

function openComposeMenu(p: DockerComposeProject, ev: MouseEvent, fromButton = false) {
  showMenu(
    ev,
    p.name,
    [
      { label: '启动 (up -d)', icon: Play, disabled: busy.value, action: () => composeInTerminal(p, 'up') },
      { label: '重启', icon: RotateCw, disabled: busy.value, action: () => composeExec(p, 'restart') },
      { label: '停止', icon: Square, disabled: busy.value, action: () => composeExec(p, 'stop') },
      { label: '拉取更新镜像', icon: Download, disabled: busy.value, action: () => composeInTerminal(p, 'pull') },
      { label: '查看状态 (ps)', icon: Info, disabled: busy.value, action: () => composeExec(p, 'ps') },
      { divider: true },
      {
        label: '在文件管理中打开目录',
        icon: FolderOpen,
        disabled: !p.workingDir,
        action: () => openComposeDir(p),
      },
      {
        label: '在项目目录打开终端',
        icon: Terminal,
        disabled: !p.workingDir,
        action: () => openComposeTerminal(p),
      },
      { divider: true },
      {
        label: '下线并清理 (down)',
        icon: Trash2,
        danger: true,
        disabled: busy.value,
        action: () => composeExec(p, 'down'),
      },
    ],
    fromButton
  )
}

function openNetworkMenu(n: DockerNetworkInfo, ev: MouseEvent, fromButton = false) {
  showMenu(
    ev,
    n.name,
    [
      { label: '复制网络名称', icon: Copy, action: () => copyText(n.name) },
      { label: '复制网络 ID', icon: Copy, action: () => copyText(n.id) },
      { divider: true },
      {
        label: n.builtin ? '内置网络不可删除' : '删除网络',
        icon: Trash2,
        danger: true,
        disabled: busy.value || n.builtin,
        action: () => confirmRemoveNetwork(n),
      },
    ],
    fromButton
  )
}

function openVolumeMenu(v: DockerVolumeInfo, ev: MouseEvent, fromButton = false) {
  showMenu(
    ev,
    v.anonymous ? `${v.name.slice(0, 12)}…` : v.name,
    [
      { label: '复制数据卷名称', icon: Copy, action: () => copyText(v.name) },
      {
        label: '复制挂载点路径',
        icon: Copy,
        disabled: !v.mountpoint,
        action: () => copyText(v.mountpoint),
      },
      { divider: true },
      {
        label: '删除数据卷',
        icon: Trash2,
        danger: true,
        disabled: busy.value,
        action: () => confirmRemoveVolume(v),
      },
    ],
    fromButton
  )
}
</script>

<template>
  <div class="docker-page">
    <div class="toolbar">
      <div>
        <h2 class="page-title">Docker 管理</h2>
        <div class="page-sub">
          <ShieldCheck :size="13" style="color: var(--ok); vertical-align: -2px" />
          通过 SSH 调用远端 docker 命令，不安装 Agent、不开放 Docker API；与宝塔 Docker 插件管理的是同一份数据。
        </div>
      </div>
      <div class="controls">
        <select v-if="!lockedServerId" v-model="targetId" style="min-width: 220px">
          <option v-if="servers.length === 0" :value="null">暂无可选节点</option>
          <option v-for="s in servers" :key="s.id" :value="s.id">{{ s.name }} ({{ s.host }})</option>
        </select>
        <button class="btn" :disabled="!targetId || loading || overviewLoading" @click="refreshAll">
          <RefreshCw :size="14" :class="{ spin: loading || overviewLoading }" /> 刷新
        </button>
      </div>
    </div>

    <!-- 概览 -->
    <div class="card overview-bar">
      <template v-if="overview && overview.available">
        <div class="ov-item">
          <span class="ov-label">Docker</span>
          <span class="ov-val mono">{{ overview.serverVersion }}</span>
        </div>
        <div class="ov-item">
          <span class="ov-label">Compose</span>
          <span class="ov-val mono">{{ overview.composeVersion || '未安装' }}</span>
        </div>
        <div class="ov-item">
          <span class="ov-label">容器</span>
          <span class="ov-val tabular">
            <span class="val-ok">{{ overview.containersRunning }}</span> 运行 /
            {{ overview.containersStopped }} 停止<template v-if="overview.containersPaused"> /
            {{ overview.containersPaused }} 暂停</template>
          </span>
        </div>
        <div class="ov-item">
          <span class="ov-label">镜像</span>
          <span class="ov-val tabular">{{ overview.images }}</span>
        </div>
        <div class="ov-disk">
          <span v-for="d in overview.disk" :key="d.typeName" class="disk-chip" :title="`可回收 ${d.reclaimable}`">
            <HardDrive :size="12" /> {{ d.typeName }} {{ d.size }}
            <span class="disk-rec">可回收 {{ d.reclaimable }}</span>
          </span>
        </div>
        <select v-model="pruneKind" class="prune-select" :disabled="busy" @change="confirmPrune">
          <option value="">空间清理...</option>
          <option v-for="(m, k) in pruneMeta" :key="k" :value="k">{{ m.label }}</option>
        </select>
      </template>
      <div v-else-if="overviewLoading" class="ov-empty">正在读取 Docker 环境...</div>
      <div v-else-if="overview && !overview.available" class="ov-empty ov-err">
        {{ overview.error || '未检测到可用的 Docker 环境' }}
      </div>
      <div v-else class="ov-empty">请选择服务器节点</div>
    </div>

    <div class="tabs-bar">
      <button class="btn" :class="{ 'btn-primary': subTab === 'containers' }" @click="subTab = 'containers'">
        <Box :size="14" /> 容器
        <span v-if="containers.length" class="tab-count">{{ containers.length }}</span>
      </button>
      <button class="btn" :class="{ 'btn-primary': subTab === 'images' }" @click="subTab = 'images'">
        <Layers :size="14" /> 镜像
      </button>
      <button class="btn" :class="{ 'btn-primary': subTab === 'compose' }" @click="subTab = 'compose'">
        <ScrollText :size="14" /> Compose 编排
      </button>
      <button class="btn" :class="{ 'btn-primary': subTab === 'storage' }" @click="subTab = 'storage'">
        <Network :size="14" /> 网络与数据卷
      </button>
      <span v-if="noticeMsg" class="notice-pill">{{ noticeMsg }}</span>
    </div>

    <div v-if="errMsg" class="card err-banner">
      <span>{{ errMsg }}</span>
      <button class="icon-btn" @click="errMsg = ''"><X :size="13" /></button>
    </div>

    <!-- 容器 -->
    <div v-if="subTab === 'containers'" class="card panel">
      <div class="panel-head">
        <div class="filter-group">
          <button
            v-for="f in (['all', 'running', 'exited', 'paused'] as const)"
            :key="f"
            class="chip"
            :class="{ active: stateFilter === f }"
            @click="stateFilter = f"
          >
            {{ { all: '全部', running: '运行中', exited: '已停止', paused: '已暂停' }[f] }}
            <span class="tabular">{{ stateCounts[f] }}</span>
          </button>
        </div>
        <div class="head-right">
          <label class="toggle" title="页面可见时每 5 秒刷新容器状态与资源占用">
            <input v-model="autoRefresh" type="checkbox" />
            <Activity :size="12" /> 自动刷新
          </label>
          <input v-model="containerSearch" placeholder="搜索名称 / 镜像 / 项目..." style="width: 220px" />
        </div>
      </div>

      <div v-if="selectedIds.length > 0" class="batch-bar">
        <span>已选 {{ selectedIds.length }} 个容器</span>
        <button class="btn btn-sm" :disabled="busy" @click="doContainerAction('start', selectedContainers)">
          <Play :size="12" /> 启动
        </button>
        <button class="btn btn-sm" :disabled="busy" @click="doContainerAction('stop', selectedContainers)">
          <Square :size="12" /> 停止
        </button>
        <button class="btn btn-sm" :disabled="busy" @click="doContainerAction('restart', selectedContainers)">
          <RotateCw :size="12" /> 重启
        </button>
        <button class="btn btn-sm btn-danger" :disabled="busy" @click="confirmRemoveContainers(selectedContainers)">
          <Trash2 :size="12" /> 删除
        </button>
        <button class="btn btn-sm" @click="selectedIds = []">取消选择</button>
      </div>

      <div class="tbl-wrap">
        <table class="tbl">
          <thead>
            <tr>
              <th style="width: 32px">
                <input type="checkbox" :checked="allVisibleSelected" @change="toggleSelectAll" />
              </th>
              <th>容器</th>
              <th>镜像</th>
              <th>状态</th>
              <th style="text-align: right">CPU</th>
              <th>内存</th>
              <th>端口</th>
              <th style="text-align: right">操作</th>
            </tr>
          </thead>
          <tbody>
            <tr v-if="filteredContainers.length === 0">
              <td colspan="8" class="empty-cell">
                {{ loading ? '正在读取容器...' : containers.length ? '没有匹配的容器' : '暂无容器' }}
              </td>
            </tr>
            <tr
              v-for="c in filteredContainers"
              :key="c.id"
              :class="{ 'row-selected': selectedIds.includes(c.id) }"
              @contextmenu.prevent="openContainerMenu(c, $event)"
            >
              <td><input type="checkbox" :checked="selectedIds.includes(c.id)" @change="toggleSelect(c.id)" /></td>
              <td>
                <div class="c-name">
                  <strong>{{ c.name }}</strong>
                  <span v-if="c.composeProject" class="badge badge-muted" :title="`Compose 服务：${c.composeService}`">
                    {{ c.composeProject }}
                  </span>
                </div>
                <div class="mono sub">{{ c.id }} · {{ c.runningFor }}</div>
              </td>
              <td class="mono sub ellipsis" :title="c.image">{{ c.image }}</td>
              <td>
                <span class="badge" :class="stateBadge(c.state)">{{ stateText(c.state) }}</span>
                <div class="sub" :title="c.status">{{ c.status }}</div>
              </td>
              <td class="tabular" style="text-align: right" :class="pctClass(c.cpuPct)">
                {{ c.cpuPct !== null ? `${c.cpuPct.toFixed(1)}%` : '-' }}
              </td>
              <td class="tabular">
                <template v-if="c.memUsage">
                  <span :class="pctClass(c.memPct)">{{ c.memUsage.split('/')[0].trim() }}</span>
                  <div class="sub">{{ c.memPct !== null ? `${c.memPct.toFixed(1)}%` : '' }}</div>
                </template>
                <span v-else class="sub">-</span>
              </td>
              <td class="mono sub ellipsis" :title="c.ports">{{ compactPorts(c.ports) || '-' }}</td>
              <td>
                <div class="row-actions">
                  <button
                    v-if="c.state !== 'running' && c.state !== 'paused'"
                    class="icon-btn ok"
                    title="启动"
                    :disabled="busy"
                    @click="doContainerAction('start', [c])"
                  >
                    <Play :size="13" />
                  </button>
                  <button
                    v-else-if="c.state === 'running'"
                    class="icon-btn"
                    title="停止"
                    :disabled="busy"
                    @click="doContainerAction('stop', [c])"
                  >
                    <Square :size="13" />
                  </button>
                  <button
                    v-else
                    class="icon-btn ok"
                    title="恢复"
                    :disabled="busy"
                    @click="doContainerAction('unpause', [c])"
                  >
                    <Play :size="13" />
                  </button>
                  <button
                    v-if="c.state === 'running'"
                    class="icon-btn"
                    title="进入容器（终端 docker exec）"
                    @click="openExec(c)"
                  >
                    <Terminal :size="13" />
                  </button>
                  <button v-else class="icon-btn" title="查看日志" @click="openLogs(c)">
                    <FileText :size="13" />
                  </button>
                  <button
                    class="icon-btn"
                    title="更多操作（或右键点击行）"
                    @click.stop="openContainerMenu(c, $event, true)"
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

    <!-- 镜像 -->
    <div v-if="subTab === 'images'" class="card panel">
      <div class="panel-head">
        <div class="pull-box">
          <input
            v-model="pullRef"
            class="mono"
            placeholder="nginx:latest / registry.example.com/ns/app:1.0"
            style="width: 320px"
            @keyup.enter="pullImage"
          />
          <button class="btn btn-primary btn-sm" :disabled="!targetId || !pullRef.trim()" @click="pullImage">
            <Download :size="13" /> 拉取镜像（终端查看进度）
          </button>
        </div>
        <div class="head-right">
          <label class="toggle"><input v-model="onlyDangling" type="checkbox" /> 只看悬空镜像</label>
          <button
            v-if="selectedImages.length"
            class="btn btn-sm btn-danger"
            :disabled="busy"
            @click="confirmRemoveImages([...selectedImages])"
          >
            <Trash2 :size="12" /> 删除所选 ({{ selectedImages.length }})
          </button>
          <input v-model="imageSearch" placeholder="搜索仓库 / 标签 / ID..." style="width: 200px" />
        </div>
      </div>
      <div class="tbl-wrap">
        <table class="tbl">
          <thead>
            <tr>
              <th style="width: 32px"></th>
              <th>仓库 : 标签</th>
              <th>镜像 ID</th>
              <th>大小</th>
              <th>创建时间</th>
              <th>使用状态</th>
              <th style="text-align: right">操作</th>
            </tr>
          </thead>
          <tbody>
            <tr v-if="filteredImages.length === 0">
              <td colspan="7" class="empty-cell">{{ loading ? '正在读取镜像...' : '暂无镜像' }}</td>
            </tr>
            <tr
              v-for="img in filteredImages"
              :key="img.id + img.repository + img.tag"
              @contextmenu.prevent="openImageMenu(img, $event)"
            >
              <td>
                <input
                  type="checkbox"
                  :checked="selectedImages.includes(imageRef(img))"
                  @change="toggleImageSelect(imageRef(img))"
                />
              </td>
              <td>
                <strong class="mono">{{ img.repository }}</strong>
                <span class="mono sub">:{{ img.tag }}</span>
              </td>
              <td class="mono sub">{{ img.id.replace('sha256:', '').slice(0, 12) }}</td>
              <td class="tabular">{{ img.size }}</td>
              <td class="sub">{{ img.createdSince }}</td>
              <td>
                <span v-if="img.inUse" class="badge badge-ok">使用中</span>
                <span v-else-if="img.dangling" class="badge badge-warn">悬空</span>
                <span v-else class="badge badge-muted">未使用</span>
              </td>
              <td>
                <div class="row-actions">
                  <button
                    class="icon-btn"
                    title="更多操作（或右键点击行）"
                    @click.stop="openImageMenu(img, $event, true)"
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

    <!-- Compose -->
    <div v-if="subTab === 'compose'" class="card panel">
      <div class="panel-head">
        <span class="sub">
          项目由 <span class="mono">docker compose ls</span> 与容器标签合并识别；「启动 / 拉取」在终端中执行以便查看实时进度。
        </span>
      </div>
      <div class="tbl-wrap">
        <table class="tbl">
          <thead>
            <tr>
              <th>项目</th>
              <th>状态</th>
              <th>配置文件</th>
              <th style="text-align: right">操作</th>
            </tr>
          </thead>
          <tbody>
            <tr v-if="composeProjects.length === 0">
              <td colspan="4" class="empty-cell">
                {{ loading ? '正在识别 Compose 项目...' : '未发现 Compose 项目' }}
              </td>
            </tr>
            <tr
              v-for="p in composeProjects"
              :key="p.name"
              @contextmenu.prevent="openComposeMenu(p, $event)"
            >
              <td>
                <strong>{{ p.name }}</strong>
                <div class="mono sub">{{ p.workingDir || '-' }}</div>
              </td>
              <td>
                <span class="badge" :class="p.running > 0 || p.status.startsWith('running') ? 'badge-ok' : 'badge-muted'">
                  {{ p.status }}
                </span>
              </td>
              <td class="mono sub">
                <div v-for="f in p.configFiles" :key="f" class="ellipsis" :title="f">{{ f }}</div>
                <span v-if="p.configFiles.length === 0">-</span>
              </td>
              <td>
                <div class="row-actions">
                  <button
                    v-if="p.running === 0"
                    class="btn btn-sm"
                    :disabled="busy"
                    @click="composeInTerminal(p, 'up')"
                  >
                    <Play :size="12" /> 启动
                  </button>
                  <button v-else class="btn btn-sm" :disabled="busy" @click="composeExec(p, 'restart')">
                    <RotateCw :size="12" /> 重启
                  </button>
                  <button
                    class="icon-btn"
                    title="更多操作（或右键点击行）"
                    @click.stop="openComposeMenu(p, $event, true)"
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

    <!-- 网络与数据卷 -->
    <div v-if="subTab === 'storage'" class="storage-grid">
      <div class="card panel">
        <div class="panel-head"><span class="panel-title"><Network :size="14" /> 网络</span></div>
        <div class="tbl-wrap">
          <table class="tbl">
            <thead>
              <tr>
                <th>名称</th>
                <th>驱动</th>
                <th>范围</th>
                <th style="text-align: right">操作</th>
              </tr>
            </thead>
            <tbody>
              <tr v-if="networks.length === 0">
                <td colspan="4" class="empty-cell">{{ loading ? '读取中...' : '暂无网络' }}</td>
              </tr>
              <tr v-for="n in networks" :key="n.id" @contextmenu.prevent="openNetworkMenu(n, $event)">
                <td>
                  <strong>{{ n.name }}</strong>
                  <span v-if="n.builtin" class="badge badge-muted" style="margin-left: 6px">内置</span>
                  <div class="mono sub">{{ n.id }}</div>
                </td>
                <td class="sub">{{ n.driver }}</td>
                <td class="sub">{{ n.scope }}</td>
                <td>
                  <div class="row-actions">
                    <button
                      class="icon-btn"
                      title="更多操作（或右键点击行）"
                      @click.stop="openNetworkMenu(n, $event, true)"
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
      <div class="card panel">
        <div class="panel-head"><span class="panel-title"><HardDrive :size="14" /> 数据卷</span></div>
        <div class="tbl-wrap">
          <table class="tbl">
            <thead>
              <tr>
                <th>名称</th>
                <th>挂载点</th>
                <th>状态</th>
                <th style="text-align: right">操作</th>
              </tr>
            </thead>
            <tbody>
              <tr v-if="volumes.length === 0">
                <td colspan="4" class="empty-cell">{{ loading ? '读取中...' : '暂无数据卷' }}</td>
              </tr>
              <tr v-for="v in volumes" :key="v.name" @contextmenu.prevent="openVolumeMenu(v, $event)">
                <td>
                  <strong class="mono ellipsis vol-name" :title="v.name">
                    {{ v.anonymous ? `${v.name.slice(0, 12)}…` : v.name }}
                  </strong>
                  <span v-if="v.anonymous" class="badge badge-muted" style="margin-left: 6px">匿名</span>
                  <div class="sub">{{ v.driver }}</div>
                </td>
                <td class="mono sub ellipsis" :title="v.mountpoint">{{ v.mountpoint || '-' }}</td>
                <td>
                  <span class="badge" :class="v.inUse ? 'badge-ok' : 'badge-muted'">{{ v.inUse ? '使用中' : '未使用' }}</span>
                </td>
                <td>
                  <div class="row-actions">
                    <button
                      class="icon-btn"
                      title="更多操作（或右键点击行）"
                      @click.stop="openVolumeMenu(v, $event, true)"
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
    </div>

    <!-- 日志弹窗 -->
    <div v-if="logModal.open" class="modal-backdrop" @click.self="logModal.open = false">
      <div class="card modal-card log-modal">
        <div class="modal-head">
          <h3>容器日志 · {{ logModal.container?.name }}</h3>
          <button class="icon-btn" @click="logModal.open = false"><X :size="14" /></button>
        </div>
        <div class="log-controls">
          <select v-model.number="logModal.lines" @change="reloadLogs">
            <option :value="100">最近 100 行</option>
            <option :value="300">最近 300 行</option>
            <option :value="1000">最近 1000 行</option>
            <option :value="3000">最近 3000 行</option>
          </select>
          <select v-model="logModal.since" @change="reloadLogs">
            <option value="">不限时间</option>
            <option value="10m">最近 10 分钟</option>
            <option value="1h">最近 1 小时</option>
            <option value="6h">最近 6 小时</option>
            <option value="24h">最近 24 小时</option>
          </select>
          <label class="toggle">
            <input v-model="logModal.timestamps" type="checkbox" @change="reloadLogs" /> 时间戳
          </label>
          <input v-model="logModal.filter" placeholder="关键字过滤..." style="flex: 1; min-width: 140px" />
          <button class="btn btn-sm" :disabled="logModal.loading" @click="reloadLogs">
            <RefreshCw :size="12" :class="{ spin: logModal.loading }" /> 刷新
          </button>
          <button class="btn btn-sm" @click="copyText(logLines)"><Copy :size="12" /> 复制</button>
          <button class="btn btn-sm" @click="logModal.container && openLiveLogs(logModal.container)">
            <Activity :size="12" /> 实时跟踪
          </button>
        </div>
        <pre class="log-pre mono">{{ logModal.loading && !logModal.text ? '读取中...' : logLines || '(无匹配内容)' }}</pre>
      </div>
    </div>

    <!-- 详情抽屉 -->
    <div v-if="inspectDrawer.open" class="drawer-backdrop" @click.self="inspectDrawer.open = false">
      <aside class="drawer card">
        <div class="modal-head">
          <h3>容器详情 · {{ inspectDrawer.name }}</h3>
          <button class="icon-btn" @click="inspectDrawer.open = false"><X :size="14" /></button>
        </div>
        <div v-if="inspectDrawer.loading" class="empty-cell">正在读取 docker inspect...</div>
        <div v-else-if="inspectInfo" class="drawer-body">
          <section>
            <h4>基本信息</h4>
            <dl class="kv">
              <dt>ID</dt><dd class="mono">{{ inspectInfo.id.slice(0, 24) }}</dd>
              <dt>镜像</dt><dd class="mono">{{ inspectInfo.image }}</dd>
              <dt>状态</dt><dd>{{ stateText(inspectInfo.status) }} · 重启 {{ inspectInfo.restartCount }} 次</dd>
              <dt>重启策略</dt><dd class="mono">{{ inspectInfo.restartPolicy }}</dd>
              <dt>启动时间</dt><dd class="mono">{{ inspectInfo.startedAt }}</dd>
              <dt>启动命令</dt><dd class="mono">{{ inspectInfo.command || '-' }}</dd>
              <dt>工作目录</dt><dd class="mono">{{ inspectInfo.workingDir || '-' }}</dd>
            </dl>
          </section>
          <section>
            <h4>端口映射</h4>
            <div v-if="inspectInfo.ports.length === 0" class="sub">无</div>
            <div v-for="p in inspectInfo.ports" :key="p" class="mono line">{{ p }}</div>
          </section>
          <section>
            <h4>挂载</h4>
            <div v-if="inspectInfo.mounts.length === 0" class="sub">无</div>
            <div v-for="(m, i) in inspectInfo.mounts" :key="i" class="mount-line">
              <span class="badge badge-muted">{{ m.Type }}</span>
              <span class="mono">{{ m.Type === 'volume' ? m.Name : m.Source }}</span>
              <span class="sub">→</span>
              <span class="mono">{{ m.Destination }}</span>
              <span class="sub">{{ m.RW ? '读写' : '只读' }}</span>
            </div>
          </section>
          <section>
            <h4>网络</h4>
            <div v-if="inspectInfo.networks.length === 0" class="sub">无</div>
            <div v-for="n in inspectInfo.networks" :key="n.name" class="mono line">
              {{ n.name }} · IP {{ n.ip }} · 网关 {{ n.gateway }}
            </div>
          </section>
          <section>
            <h4>
              环境变量
              <button class="link-btn" @click="inspectDrawer.showSecrets = !inspectDrawer.showSecrets">
                <component :is="inspectDrawer.showSecrets ? EyeOff : Eye" :size="12" />
                {{ inspectDrawer.showSecrets ? '隐藏敏感值' : '显示敏感值' }}
              </button>
            </h4>
            <div v-if="inspectInfo.env.length === 0" class="sub">无</div>
            <div v-for="e in inspectInfo.env" :key="e.key" class="env-line mono">
              <span class="env-key">{{ e.key }}</span>=<span>{{
                e.sensitive && !inspectDrawer.showSecrets ? '••••••••' : e.val
              }}</span>
            </div>
          </section>
          <section v-if="inspectInfo.labels.length">
            <h4>标签</h4>
            <div v-for="[k, v] in inspectInfo.labels" :key="k" class="env-line mono">
              <span class="env-key">{{ k }}</span>=<span>{{ v }}</span>
            </div>
          </section>
          <section>
            <h4>
              原始 JSON
              <button class="link-btn" @click="inspectDrawer.showRaw = !inspectDrawer.showRaw">
                {{ inspectDrawer.showRaw ? '收起' : '展开' }}
              </button>
              <button v-if="inspectDrawer.showRaw" class="link-btn" @click="copyText(inspectRaw)">
                <Copy :size="12" /> 复制
              </button>
            </h4>
            <pre v-if="inspectDrawer.showRaw" class="log-pre mono raw-json">{{ inspectRaw }}</pre>
          </section>
        </div>
      </aside>
    </div>

    <!-- 执行结果 -->
    <div v-if="outputModal.open" class="modal-backdrop" @click.self="outputModal.open = false">
      <div class="card modal-card">
        <div class="modal-head">
          <h3>{{ outputModal.title }}</h3>
          <button class="icon-btn" @click="outputModal.open = false"><X :size="14" /></button>
        </div>
        <pre class="log-pre mono" style="max-height: 50vh">{{ outputModal.text }}</pre>
        <div class="modal-actions">
          <button class="btn btn-sm" @click="copyText(outputModal.text)"><Copy :size="12" /> 复制</button>
          <button class="btn btn-primary btn-sm" @click="outputModal.open = false">关闭</button>
        </div>
      </div>
    </div>

    <!-- 通用确认 -->
    <div v-if="confirmModal.open" class="modal-backdrop" @click.self="confirmModal.open = false">
      <div class="card modal-card confirm-card">
        <div class="modal-head">
          <h3>{{ confirmModal.title }}</h3>
        </div>
        <p class="modal-desc">{{ confirmModal.message }}</p>
        <ul v-if="confirmModal.items.length" class="confirm-list mono">
          <li v-for="it in confirmModal.items.slice(0, 12)" :key="it">{{ it }}</li>
          <li v-if="confirmModal.items.length > 12" class="sub">… 共 {{ confirmModal.items.length }} 项</li>
        </ul>
        <div v-if="confirmModal.warn" class="warn-box">{{ confirmModal.warn }}</div>
        <label v-for="c in confirmModal.checks" :key="c.key" class="toggle">
          <input v-model="c.value" type="checkbox" /> {{ c.label }}
        </label>
        <label v-if="confirmModal.ackLabel" class="toggle ack">
          <input v-model="confirmModal.ack" type="checkbox" /> {{ confirmModal.ackLabel }}
        </label>
        <div class="modal-actions">
          <button class="btn btn-sm" @click="confirmModal.open = false">取消</button>
          <button
            class="btn btn-sm"
            :class="confirmModal.danger ? 'btn-danger-solid' : 'btn-primary'"
            :disabled="!!confirmModal.ackLabel && !confirmModal.ack"
            @click="submitConfirm"
          >
            <Eraser v-if="confirmModal.danger" :size="12" /> {{ confirmModal.confirmText }}
          </button>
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
.docker-page {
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
.overview-bar {
  display: flex;
  align-items: center;
  gap: 20px;
  padding: 10px 14px;
  flex-wrap: wrap;
  min-height: 52px;
}
.ov-item {
  display: flex;
  flex-direction: column;
  gap: 1px;
}
.ov-label {
  font-size: 11px;
  color: var(--text-muted);
}
.ov-val {
  font-size: 13px;
  font-weight: 600;
}
.ov-disk {
  display: flex;
  gap: 6px;
  flex-wrap: wrap;
  flex: 1;
}
.disk-chip {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding: 3px 9px;
  border-radius: 999px;
  border: 1px solid var(--border-subtle);
  background: var(--bg-canvas);
  font-size: 11.5px;
  white-space: nowrap;
}
.disk-rec {
  color: var(--text-muted);
}
.prune-select {
  padding: 5px 8px;
  font-size: 12px;
}
.ov-empty {
  color: var(--text-secondary);
  font-size: 12.5px;
}
.ov-err {
  color: var(--warn);
}
.val-ok {
  color: var(--ok);
}
.val-warn {
  color: var(--warn);
}
.val-danger {
  color: var(--danger);
}
.tabs-bar {
  display: flex;
  gap: 8px;
  align-items: center;
  flex-wrap: wrap;
}
.tab-count {
  font-size: 11px;
  padding: 0 6px;
  border-radius: 999px;
  background: rgba(255, 255, 255, 0.14);
}
.notice-pill {
  margin-left: auto;
  padding: 4px 11px;
  border-radius: 999px;
  border: 1px solid rgba(63, 185, 80, 0.4);
  background: var(--ok-soft);
  color: var(--ok);
  font-size: 12px;
}
.err-banner {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 10px;
  padding: 9px 12px;
  border-color: rgba(248, 81, 73, 0.4);
  background: var(--danger-soft);
  color: var(--text-primary);
  font-size: 12.5px;
  word-break: break-all;
}
.panel {
  padding: 12px 14px;
  display: flex;
  flex-direction: column;
  gap: 10px;
  min-width: 0;
}
.panel-head {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 10px;
  flex-wrap: wrap;
}
.panel-title {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-weight: 600;
}
.head-right,
.pull-box,
.filter-group {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.chip {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 4px 10px;
  border-radius: 999px;
  border: 1px solid var(--border-subtle);
  background: var(--bg-canvas);
  color: var(--text-secondary);
  font-size: 12px;
  transition: background 150ms ease, border-color 150ms ease, color 150ms ease;
}
.chip:hover {
  color: var(--text-primary);
}
.chip.active {
  background: var(--accent-soft);
  border-color: rgba(47, 129, 247, 0.45);
  color: var(--text-primary);
}
.toggle {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: 12px;
  color: var(--text-secondary);
  cursor: pointer;
  user-select: none;
}
.batch-bar {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 7px 10px;
  border-radius: var(--radius-md);
  background: var(--accent-soft);
  border: 1px solid rgba(47, 129, 247, 0.35);
  font-size: 12.5px;
  flex-wrap: wrap;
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
.c-name {
  display: flex;
  align-items: center;
  gap: 6px;
}
.sub {
  color: var(--text-muted);
  font-size: 11.5px;
}
.ellipsis {
  max-width: 220px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.vol-name {
  display: inline-block;
  max-width: 200px;
  vertical-align: middle;
}
.empty-cell {
  text-align: center;
  color: var(--text-muted);
  padding: 22px 8px;
}
.row-actions {
  display: flex;
  justify-content: flex-end;
  align-items: center;
  gap: 4px;
}
.row-actions.wrap {
  flex-wrap: wrap;
}
.sep {
  width: 1px;
  height: 16px;
  background: var(--border-subtle);
  margin: 0 3px;
}
.icon-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 26px;
  height: 26px;
  border-radius: var(--radius-sm);
  border: 1px solid var(--border-subtle);
  background: var(--bg-elevated);
  color: var(--text-secondary);
  transition: background 150ms ease, color 150ms ease, border-color 150ms ease;
}
.icon-btn:hover:not(:disabled) {
  color: var(--text-primary);
  background: var(--bg-hover);
  border-color: var(--border-strong);
}
.icon-btn:disabled {
  opacity: 0.4;
  cursor: not-allowed;
}
.icon-btn.ok:hover:not(:disabled) {
  color: var(--ok);
}
.icon-btn.danger:hover:not(:disabled) {
  color: var(--danger);
  border-color: rgba(248, 81, 73, 0.4);
}
.storage-grid {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(420px, 1fr));
  gap: 12px;
}
.spin {
  animation: spin 900ms linear infinite;
}
@keyframes spin {
  to {
    transform: rotate(360deg);
  }
}
.modal-backdrop,
.drawer-backdrop {
  position: fixed;
  inset: 0;
  background: rgba(0, 0, 0, 0.6);
  z-index: 60;
}
.modal-backdrop {
  display: flex;
  align-items: center;
  justify-content: center;
}
.modal-card {
  width: min(620px, 92vw);
  padding: 16px 18px;
  display: flex;
  flex-direction: column;
  gap: 10px;
}
.log-modal {
  width: min(1100px, 94vw);
  height: 82vh;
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
  color: var(--text-secondary);
  font-size: 12.5px;
}
.modal-actions {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
}
.log-controls {
  display: flex;
  gap: 8px;
  align-items: center;
  flex-wrap: wrap;
}
.log-controls select {
  padding: 5px 8px;
  font-size: 12px;
}
.log-pre {
  flex: 1;
  margin: 0;
  padding: 10px 12px;
  background: var(--bg-canvas);
  border: 1px solid var(--border-subtle);
  border-radius: var(--radius-md);
  overflow: auto;
  font-size: 12px;
  line-height: 1.5;
  white-space: pre-wrap;
  word-break: break-all;
  min-height: 120px;
}
.confirm-card {
  width: min(520px, 92vw);
}
.confirm-list {
  margin: 0;
  padding: 8px 12px 8px 26px;
  background: var(--bg-canvas);
  border: 1px solid var(--border-subtle);
  border-radius: var(--radius-sm);
  font-size: 12px;
  max-height: 200px;
  overflow: auto;
}
.warn-box {
  padding: 8px 10px;
  border-radius: var(--radius-sm);
  background: var(--warn-soft);
  border: 1px solid rgba(210, 153, 34, 0.4);
  font-size: 12px;
}
.toggle.ack {
  color: var(--danger);
}
.btn-danger-solid {
  background: var(--danger);
  border-color: var(--danger);
  color: #fff;
}
.btn-danger-solid:disabled {
  opacity: 0.45;
}
.drawer {
  position: absolute;
  top: 0;
  right: 0;
  bottom: 0;
  width: min(560px, 92vw);
  border-radius: 0;
  padding: 16px 18px;
  display: flex;
  flex-direction: column;
  gap: 12px;
  overflow: hidden;
}
.drawer-body {
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  gap: 16px;
  padding-right: 4px;
}
.drawer-body h4 {
  margin: 0 0 6px;
  font-size: 13px;
  display: flex;
  align-items: center;
  gap: 10px;
}
.kv {
  display: grid;
  grid-template-columns: 80px 1fr;
  gap: 5px 10px;
  margin: 0;
  font-size: 12px;
}
.kv dt {
  color: var(--text-muted);
}
.kv dd {
  margin: 0;
  word-break: break-all;
}
.line,
.mount-line {
  font-size: 12px;
  padding: 2px 0;
}
.mount-line {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.env-line {
  font-size: 12px;
  word-break: break-all;
  padding: 1px 0;
}
.env-key {
  color: var(--accent);
}
.link-btn {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  border: none;
  background: transparent;
  color: var(--accent);
  font-size: 11.5px;
  padding: 0;
}
.raw-json {
  max-height: 360px;
}
</style>
