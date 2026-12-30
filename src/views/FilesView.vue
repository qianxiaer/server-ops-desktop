<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { open, save } from '@tauri-apps/plugin-dialog'
import {
  ArrowUp,
  ClipboardPaste,
  Copy,
  Download,
  Edit3,
  File,
  FilePlus,
  Folder,
  FolderPlus,
  Link2,
  MoreHorizontal,
  RefreshCw,
  Scissors,
  ShieldCheck,
  Terminal,
  Trash2,
  Upload,
  X,
} from 'lucide-vue-next'
import type {
  BatchOpItemResult,
  ConflictStrategy,
  RemoteFileEntry,
  ServerConfig,
  TransferProgress,
} from '../api/tauri'
import { api, isTauriEnv, subscribeFileDrop, subscribeTransferProgress } from '../api/tauri'
import ContextMenu, { menuAnchorFromEvent, type ContextMenuItem } from '../components/ContextMenu.vue'
import { copyToClipboard } from '../utils/clipboard'
import { formatBytes, formatDateTime } from '../utils/format'

const props = defineProps<{
  servers: ServerConfig[]
  visible?: boolean
  initialServerId?: number | null
  initialPath?: string | null
  lockedServerId?: number | null
}>()

const emit = defineEmits<{
  (e: 'open-terminal', serverId: number, initialDir?: string): void
  (e: 'consumed-initial'): void
}>()

let pendingInitialPath = props.initialPath || ''

const targetId = ref<number | null>(null)
const currentPath = ref('')
const pathInput = ref('')
const entries = ref<RemoteFileEntry[]>([])
const selectedPaths = ref<string[]>([])
const loading = ref(false)
const errMsg = ref('')
const noticeMsg = ref('')

const searchKey = ref('')
const showHidden = ref(true)
const sortKey = ref<'name' | 'size' | 'mtime'>('name')
const sortAsc = ref(true)
const conflictStrategy = ref<ConflictStrategy>('rename')

// 剪贴板状态
const clipboard = ref<{
  serverId: number
  mode: 'copy' | 'cut'
  paths: string[]
  sourceDir: string
} | null>(null)

// 传输进度任务列表 & 拖拽状态
const transfers = ref<TransferProgress[]>([])
const isDragOver = ref(false)
const dragPreviewCount = ref(0)
const uploading = ref(false)
let unlistenTransfer: (() => void) | null = null
let unlistenFileDrop: (() => void) | null = null

// 新建/重命名弹窗
const nameModal = ref<{
  open: boolean
  mode: 'mkdir' | 'touch' | 'rename'
  title: string
  value: string
  oldPath: string
}>({
  open: false,
  mode: 'mkdir',
  title: '',
  value: '',
  oldPath: '',
})

// 删除二次确认弹窗
const deleteConfirmModal = ref<{
  open: boolean
  paths: string[]
}>({
  open: false,
  paths: [],
})

watch(
  () => [props.servers, props.lockedServerId] as const,
  ([list, locked]) => {
    if (
      props.initialServerId &&
      list.some((s) => s.id === props.initialServerId) &&
      targetId.value !== props.initialServerId
    ) {
      targetId.value = props.initialServerId
      return
    }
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

const breadcrumbs = computed(() => {
  const p = currentPath.value || '/'
  if (p === '/') return [{ label: '/', path: '/' }]
  const parts = p.split('/').filter(Boolean)
  const items = [{ label: '/', path: '/' }]
  let acc = ''
  for (const part of parts) {
    acc += `/${part}`
    items.push({ label: part, path: acc })
  }
  return items
})

const filteredEntries = computed(() => {
  const q = searchKey.value.trim().toLowerCase()
  const list = entries.value.filter((item) => {
    if (!showHidden.value && item.name.startsWith('.')) return false
    if (q && !item.name.toLowerCase().includes(q)) return false
    return true
  })
  return [...list].sort((a, b) => {
    if (a.isDir !== b.isDir) return a.isDir ? -1 : 1
    let cmp = 0
    if (sortKey.value === 'size') cmp = a.size - b.size
    else if (sortKey.value === 'mtime') cmp = a.mtime - b.mtime
    else cmp = a.name.toLowerCase().localeCompare(b.name.toLowerCase())
    return sortAsc.value ? cmp : -cmp
  })
})

const allSelected = computed(
  () =>
    filteredEntries.value.length > 0 &&
    filteredEntries.value.every((e) => selectedPaths.value.includes(e.path))
)

const selectedEntries = computed(() =>
  entries.value.filter((e) => selectedPaths.value.includes(e.path))
)

const canPasteHere = computed(
  () => !!clipboard.value && clipboard.value.paths.length > 0 && clipboard.value.serverId === targetId.value
)

async function loadDir(path?: string) {
  if (!targetId.value) return
  loading.value = true
  errMsg.value = ''
  try {
    const res = await api.fsListDir(targetId.value, path)
    currentPath.value = res.currentPath
    pathInput.value = res.currentPath
    entries.value = res.entries
    selectedPaths.value = []
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    loading.value = false
  }
}

function consumePendingPath(): string | undefined {
  const p = pendingInitialPath.trim()
  if (p) {
    pendingInitialPath = ''
    emit('consumed-initial')
    return p
  }
  return undefined
}

watch(targetId, (id) => {
  if (id) {
    currentPath.value = ''
    loadDir(consumePendingPath())
  } else {
    entries.value = []
  }
})

function toggleSort(key: 'name' | 'size' | 'mtime') {
  if (sortKey.value === key) {
    sortAsc.value = !sortAsc.value
  } else {
    sortKey.value = key
    sortAsc.value = key === 'name'
  }
}

function toggleSelectAll() {
  if (allSelected.value) {
    selectedPaths.value = []
  } else {
    selectedPaths.value = filteredEntries.value.map((e) => e.path)
  }
}

function toggleSelectRow(path: string) {
  if (selectedPaths.value.includes(path)) {
    selectedPaths.value = selectedPaths.value.filter((p) => p !== path)
  } else {
    selectedPaths.value = [...selectedPaths.value, path]
  }
}

function goParent() {
  const cur = currentPath.value || '/'
  if (cur === '/') return
  const idx = cur.lastIndexOf('/')
  const parent = idx <= 0 ? '/' : cur.slice(0, idx)
  loadDir(parent)
}

function onRowDblClick(item: RemoteFileEntry) {
  if (item.isDir) {
    loadDir(item.path)
  }
}

function openMkdir() {
  nameModal.value = {
    open: true,
    mode: 'mkdir',
    title: '新建文件夹',
    value: '',
    oldPath: '',
  }
}

function openTouch() {
  nameModal.value = {
    open: true,
    mode: 'touch',
    title: '新建空文件',
    value: '',
    oldPath: '',
  }
}

function openRename(item?: RemoteFileEntry) {
  const target = item ?? selectedEntries.value[0]
  if (!target) return
  nameModal.value = {
    open: true,
    mode: 'rename',
    title: `重命名 ${target.name}`,
    value: target.name,
    oldPath: target.path,
  }
}

async function submitNameModal() {
  if (!targetId.value || !nameModal.value.value.trim()) return
  loading.value = true
  errMsg.value = ''
  try {
    const val = nameModal.value.value.trim()
    if (nameModal.value.mode === 'mkdir') {
      await api.fsCreateDir(targetId.value, currentPath.value || '/', val)
      noticeMsg.value = `已新建目录 ${val}`
    } else if (nameModal.value.mode === 'touch') {
      await api.fsCreateFile(targetId.value, currentPath.value || '/', val)
      noticeMsg.value = `已新建文件 ${val}`
    } else {
      await api.fsRename(targetId.value, nameModal.value.oldPath, val)
      noticeMsg.value = `已重命名为 ${val}`
    }
    nameModal.value.open = false
    await loadDir(currentPath.value)
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    loading.value = false
  }
}

function setClipboard(mode: 'copy' | 'cut', paths?: string[]) {
  if (!targetId.value) return
  const picked = paths && paths.length > 0 ? paths : selectedPaths.value
  if (picked.length === 0) return
  clipboard.value = {
    serverId: targetId.value,
    mode,
    paths: [...picked],
    sourceDir: currentPath.value || '/',
  }
  noticeMsg.value = `已${mode === 'copy' ? '复制' : '剪切'} ${picked.length} 项到剪贴板`
}

function summarizeBatch(res: BatchOpItemResult[], verb: string): string {
  const okCount = res.filter((r) => r.ok && !r.skipped).length
  const skipCount = res.filter((r) => r.skipped).length
  const fail = res.filter((r) => !r.ok)
  if (fail.length > 0) {
    return `${verb}完成：成功 ${okCount}，跳过 ${skipCount}，失败 ${fail.length}（${fail[0].message}）`
  }
  return `${verb}完成：成功 ${okCount} 项${skipCount ? `，跳过 ${skipCount} 项` : ''}`
}

async function pasteHere() {
  if (!targetId.value || !canPasteHere.value || !clipboard.value) return
  loading.value = true
  errMsg.value = ''
  try {
    const mode = clipboard.value.mode
    const res = await api.fsPaste(
      targetId.value,
      mode,
      clipboard.value.paths,
      currentPath.value || '/',
      conflictStrategy.value
    )
    noticeMsg.value = summarizeBatch(res, mode === 'copy' ? '复制粘贴' : '剪切移动')
    if (mode === 'cut') {
      clipboard.value = null
    }
    await loadDir(currentPath.value)
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    loading.value = false
  }
}

function requestDelete(paths?: string[]) {
  const picked = paths && paths.length > 0 ? paths : selectedPaths.value
  if (picked.length === 0) return
  deleteConfirmModal.value = {
    open: true,
    paths: [...picked],
  }
}

async function confirmDelete() {
  if (!targetId.value || deleteConfirmModal.value.paths.length === 0) return
  loading.value = true
  errMsg.value = ''
  try {
    const res = await api.fsDelete(targetId.value, deleteConfirmModal.value.paths)
    deleteConfirmModal.value.open = false
    noticeMsg.value = summarizeBatch(res, '删除')
    await loadDir(currentPath.value)
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    loading.value = false
  }
}

async function performUpload(localPaths: string[]) {
  if (!targetId.value) {
    errMsg.value = '请先在右上角选择要上传的目标服务器节点'
    return
  }
  if (localPaths.length === 0) return
  if (uploading.value) {
    noticeMsg.value = '当前有上传任务正在执行，请等待完成后再继续拖入'
    return
  }

  uploading.value = true
  loading.value = true
  errMsg.value = ''
  try {
    const res = await api.fsUploadFiles(
      targetId.value,
      localPaths,
      currentPath.value || '/',
      conflictStrategy.value
    )
    noticeMsg.value = summarizeBatch(res, '上传')
    await loadDir(currentPath.value)
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    uploading.value = false
    loading.value = false
  }
}

async function uploadFiles() {
  if (!targetId.value || !isTauriEnv()) return
  const picked = await open({
    multiple: true,
    title: '选择要上传到当前远程目录的文件',
  })
  if (!picked) return
  const localPaths = Array.isArray(picked) ? picked : [picked]
  await performUpload(localPaths)
}

async function downloadSelected(singleItem?: RemoteFileEntry) {
  if (!targetId.value || !isTauriEnv()) return
  const items = singleItem ? [singleItem] : selectedEntries.value
  const filesOnly = items.filter((i) => !i.isDir)
  if (filesOnly.length === 0) {
    errMsg.value = '请选择至少一个具体文件进行下载（暂不支持直接打包下载文件夹）'
    return
  }

  errMsg.value = ''
  loading.value = true
  try {
    if (filesOnly.length === 1) {
      const f = filesOnly[0]
      const dst = await save({
        defaultPath: f.name,
        title: `下载 ${f.name}`,
      })
      if (!dst) return
      const res = await api.fsDownloadFile(targetId.value, f.path, dst)
      noticeMsg.value = res.ok ? `已下载到 ${res.target}` : `下载失败: ${res.message}`
    } else {
      const dir = await open({
        directory: true,
        multiple: false,
        title: '选择批量下载保存目录',
      })
      if (!dir || Array.isArray(dir)) return
      const res = await api.fsDownloadToDir(
        targetId.value,
        filesOnly.map((f) => f.path),
        dir
      )
      noticeMsg.value = summarizeBatch(res, '批量下载')
    }
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    loading.value = false
  }
}

function openLocation(serverId: number, path?: string) {
  const cleanPath = path?.trim() || ''
  if (targetId.value !== serverId) {
    pendingInitialPath = cleanPath
    targetId.value = serverId
  } else {
    void loadDir(cleanPath || undefined)
  }
}

defineExpose({ openLocation })

watch(
  () => props.visible,
  (vis) => {
    if (vis === false) {
      isDragOver.value = false
      dragPreviewCount.value = 0
    }
  }
)

function handleKeyDown(e: KeyboardEvent) {
  if (props.visible === false) return
  if (nameModal.value.open || deleteConfirmModal.value.open) return
  const tag = (e.target as HTMLElement | null)?.tagName
  if (tag && ['INPUT', 'TEXTAREA', 'SELECT'].includes(tag)) return

  if (e.ctrlKey && e.key.toLowerCase() === 'c') {
    e.preventDefault()
    setClipboard('copy')
  } else if (e.ctrlKey && e.key.toLowerCase() === 'x') {
    e.preventDefault()
    setClipboard('cut')
  } else if (e.ctrlKey && e.key.toLowerCase() === 'v') {
    e.preventDefault()
    pasteHere()
  } else if (e.key === 'F2' && selectedEntries.value.length === 1) {
    e.preventDefault()
    openRename()
  } else if (e.key === 'Delete' && selectedPaths.value.length > 0) {
    e.preventDefault()
    requestDelete()
  } else if (e.key === 'Backspace') {
    e.preventDefault()
    goParent()
  }
}

onMounted(async () => {
  window.addEventListener('keydown', handleKeyDown)
  if (targetId.value) {
    loadDir(consumePendingPath())
  }
  unlistenTransfer = await subscribeTransferProgress((p) => {
    const idx = transfers.value.findIndex((t) => t.taskId === p.taskId)
    if (idx >= 0) {
      const next = [...transfers.value]
      next[idx] = p
      transfers.value = next
    } else {
      transfers.value = [p, ...transfers.value].slice(0, 20)
    }
  })
  unlistenFileDrop = await subscribeFileDrop({
    onEnter: (paths) => {
      if (props.visible === false) return
      isDragOver.value = true
      dragPreviewCount.value = paths.length
    },
    onLeave: () => {
      if (props.visible === false) return
      isDragOver.value = false
      dragPreviewCount.value = 0
    },
    onDrop: (paths) => {
      if (props.visible === false) return
      isDragOver.value = false
      dragPreviewCount.value = 0
      if (paths.length > 0) {
        performUpload(paths)
      }
    },
  })
})

onUnmounted(() => {
  window.removeEventListener('keydown', handleKeyDown)
  if (unlistenTransfer) unlistenTransfer()
  if (unlistenFileDrop) unlistenFileDrop()
})

// 右键菜单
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

function buildFileRowMenu(item: RemoteFileEntry): ContextMenuItem[] {
  const isBatch = selectedPaths.value.length > 1
  const countSuffix = isBatch ? ` (${selectedPaths.value.length})` : ''
  const targetPaths = isBatch ? [...selectedPaths.value] : [item.path]
  const canRename = selectedPaths.value.length <= 1
  const hasFiles = isBatch ? selectedEntries.value.some((e) => !e.isDir) : !item.isDir

  const menu: ContextMenuItem[] = []
  if (item.isDir && !isBatch) {
    menu.push({
      label: '打开目录',
      icon: Folder,
      action: () => loadDir(item.path),
    })
  }
  if (hasFiles) {
    menu.push({
      label: isBatch ? '批量下载' : '下载',
      icon: Download,
      action: () => downloadSelected(isBatch ? undefined : item),
    })
  }
  if (menu.length > 0) menu.push({ divider: true })

  menu.push(
    {
      label: `复制${countSuffix}`,
      icon: Copy,
      shortcut: 'Ctrl+C',
      action: () => setClipboard('copy', targetPaths),
    },
    {
      label: `剪切${countSuffix}`,
      icon: Scissors,
      shortcut: 'Ctrl+X',
      action: () => setClipboard('cut', targetPaths),
    },
    {
      label: '重命名',
      icon: Edit3,
      shortcut: 'F2',
      disabled: !canRename,
      action: () => openRename(item),
    },
    {
      label: '复制完整路径',
      icon: Copy,
      action: async () => {
        const ok = await copyToClipboard(item.path)
        noticeMsg.value = ok ? `已复制路径：${item.path}` : '复制路径失败'
      },
    },
    {
      label: '在此目录打开终端',
      icon: Terminal,
      disabled: !targetId.value,
      action: () => {
        if (!targetId.value) return
        emit('open-terminal', targetId.value, item.isDir ? item.path : currentPath.value || undefined)
      },
    },
    { divider: true },
    {
      label: `删除${countSuffix}`,
      icon: Trash2,
      shortcut: 'Del',
      danger: true,
      action: () => requestDelete(targetPaths),
    }
  )
  return menu
}

function openFileRowMenu(item: RemoteFileEntry, ev: MouseEvent, fromButton = false) {
  if (!selectedPaths.value.includes(item.path)) {
    selectedPaths.value = [item.path]
  }
  const pos = fromButton ? menuAnchorFromEvent(ev) : { x: ev.clientX, y: ev.clientY }
  const isBatch = selectedPaths.value.length > 1
  ctxMenu.value = {
    open: true,
    x: pos.x,
    y: pos.y,
    title: isBatch ? `已选 ${selectedPaths.value.length} 项` : item.name,
    items: buildFileRowMenu(item),
  }
}

function openBlankAreaMenu(ev: MouseEvent) {
  if (!targetId.value) return
  ctxMenu.value = {
    open: true,
    x: ev.clientX,
    y: ev.clientY,
    title: currentPath.value || '/',
    items: [
      {
        label: '粘贴到此目录',
        icon: ClipboardPaste,
        shortcut: 'Ctrl+V',
        disabled: !canPasteHere.value || loading.value,
        action: () => pasteHere(),
      },
      { divider: true },
      { label: '新建文件夹', icon: FolderPlus, action: openMkdir },
      { label: '新建文件', icon: FilePlus, action: openTouch },
      { label: '上传文件', icon: Upload, action: uploadFiles },
      { divider: true },
      {
        label: '在此目录打开终端',
        icon: Terminal,
        action: () => targetId.value && emit('open-terminal', targetId.value, currentPath.value || undefined),
      },
      { label: '刷新目录', icon: RefreshCw, action: () => loadDir(currentPath.value) },
    ],
  }
}
</script>

<template>
  <div class="files-page">
    <div class="toolbar">
      <div>
        <h2 class="page-title">远程文件管理 (SFTP)</h2>
        <div class="page-sub">
          <ShieldCheck :size="13" style="color: var(--ok); vertical-align: -2px" />
          复用已有 SSH 长连接传输，支持直接将本地文件或文件夹拖拽到此窗口上传；已启用宝塔安全护栏。
        </div>
      </div>
      <div class="controls">
        <select v-if="!lockedServerId" v-model="targetId" style="min-width: 220px">
          <option v-if="servers.length === 0" :value="null">暂无可选节点</option>
          <option v-for="s in servers" :key="s.id" :value="s.id">{{ s.name }} ({{ s.host }})</option>
        </select>
        <select v-model="conflictStrategy" title="同名冲突策略">
          <option value="rename">冲突：自动副本命名</option>
          <option value="skip">冲突：跳过同名</option>
          <option value="overwrite">冲突：覆盖同名</option>
        </select>
      </div>
    </div>

    <!-- 路径导航条 -->
    <div class="card nav-bar">
      <div class="nav-btns">
        <button class="btn btn-sm" :disabled="!targetId || loading || currentPath === '/'" @click="goParent">
          <ArrowUp :size="13" /> 上级
        </button>
        <button class="btn btn-sm" :disabled="!targetId || loading" @click="loadDir(currentPath)">
          <RefreshCw :size="13" /> 刷新
        </button>
      </div>
      <div class="crumbs">
        <button
          v-for="(c, i) in breadcrumbs"
          :key="c.path"
          class="crumb-btn mono"
          @click="loadDir(c.path)"
        >
          {{ c.label }}<span v-if="i > 0 && i < breadcrumbs.length - 1" class="crumb-sep">/</span>
        </button>
      </div>
      <div class="path-go">
        <input
          v-model="pathInput"
          class="mono"
          placeholder="/www/wwwroot"
          style="width: 230px"
          @keyup.enter="loadDir(pathInput)"
        />
        <button class="btn btn-sm" :disabled="!targetId || loading" @click="loadDir(pathInput)">跳转</button>
      </div>
    </div>

    <!-- 快捷目录 & 批量工具栏 -->
    <div class="card action-bar">
      <div class="action-group">
        <button class="btn btn-primary btn-sm" :disabled="!targetId || loading" @click="uploadFiles">
          <Upload :size="13" /> 上传文件
        </button>
        <button class="btn btn-sm" :disabled="!targetId || loading" @click="openMkdir">
          <FolderPlus :size="13" /> 新建文件夹
        </button>
        <button class="btn btn-sm" :disabled="!targetId || loading" @click="openTouch">
          <FilePlus :size="13" /> 新建文件
        </button>
        <button
          class="btn btn-sm"
          :disabled="!targetId"
          title="在当前远程目录中打开交互式 SSH 终端"
          @click="targetId && emit('open-terminal', targetId, currentPath || undefined)"
        >
          <Terminal :size="13" /> 在此目录打开终端
        </button>
        <button
          class="btn btn-sm"
          :disabled="!targetId || loading || selectedPaths.length === 0"
          @click="downloadSelected()"
        >
          <Download :size="13" /> 下载
        </button>
        <button
          class="btn btn-sm"
          :disabled="!targetId || selectedPaths.length === 0"
          @click="setClipboard('copy')"
        >
          <Copy :size="13" /> 复制
        </button>
        <button
          class="btn btn-sm"
          :disabled="!targetId || selectedPaths.length === 0"
          @click="setClipboard('cut')"
        >
          <Scissors :size="13" /> 剪切
        </button>
        <button class="btn btn-sm" :disabled="!canPasteHere || loading" @click="pasteHere">
          <ClipboardPaste :size="13" /> 粘贴
        </button>
        <button
          class="btn btn-sm"
          :disabled="!targetId || loading || selectedEntries.length !== 1"
          @click="openRename()"
        >
          <Edit3 :size="13" /> 重命名
        </button>
        <button
          class="btn btn-sm btn-danger"
          :disabled="!targetId || loading || selectedPaths.length === 0"
          @click="requestDelete()"
        >
          <Trash2 :size="13" /> 删除 ({{ selectedPaths.length }})
        </button>
      </div>

      <div class="action-group">
        <span class="quick-links">
          <button
            v-for="p in ['/', '/root', '/www/wwwroot', '/etc', '/var/log']"
            :key="p"
            class="btn btn-sm"
            :disabled="!targetId || loading"
            @click="loadDir(p)"
          >
            {{ p }}
          </button>
        </span>
        <label class="chk">
          <input v-model="showHidden" type="checkbox" />
          <span>隐藏文件</span>
        </label>
        <input v-model="searchKey" placeholder="过滤当前目录..." style="width: 150px" />
      </div>
    </div>

    <!-- 剪贴板状态条 -->
    <div v-if="clipboard" class="card clip-banner">
      <div>
        <strong>{{ clipboard.mode === 'copy' ? '已复制' : '已剪切' }} {{ clipboard.paths.length }} 项</strong>
        <span class="mono sub" style="margin-left: 8px">来源：{{ clipboard.sourceDir }}</span>
        <span v-if="clipboard.serverId !== targetId" class="badge badge-warn" style="margin-left: 8px">
          剪贴板来自其他节点，不支持跨机直接粘贴
        </span>
      </div>
      <div class="row-actions">
        <button v-if="canPasteHere" class="btn btn-primary btn-sm" :disabled="loading" @click="pasteHere">
          <ClipboardPaste :size="12" /> 粘贴到此目录
        </button>
        <button class="btn btn-sm" @click="clipboard = null"><X :size="12" /> 清空</button>
      </div>
    </div>

    <div v-if="noticeMsg" class="card banner-info">
      <span>{{ noticeMsg }}</span>
      <button class="btn btn-sm" @click="noticeMsg = ''">关闭</button>
    </div>
    <div v-if="errMsg" class="card err-banner">
      <span>{{ errMsg }}</span>
      <button class="btn btn-sm" @click="errMsg = ''">关闭</button>
    </div>

    <!-- 文件表格 -->
    <div class="card table-card" @contextmenu.prevent="openBlankAreaMenu($event)">
      <table class="tbl">
        <thead>
          <tr>
            <th style="width: 36px">
              <input type="checkbox" :checked="allSelected" @change="toggleSelectAll" />
            </th>
            <th class="sortable" @click="toggleSort('name')">
              名称 {{ sortKey === 'name' ? (sortAsc ? '↑' : '↓') : '' }}
            </th>
            <th class="sortable" style="width: 110px" @click="toggleSort('size')">
              大小 {{ sortKey === 'size' ? (sortAsc ? '↑' : '↓') : '' }}
            </th>
            <th style="width: 150px">权限</th>
            <th class="sortable" style="width: 140px" @click="toggleSort('mtime')">
              修改时间 {{ sortKey === 'mtime' ? (sortAsc ? '↑' : '↓') : '' }}
            </th>
            <th style="text-align: right; width: 118px">操作</th>
          </tr>
        </thead>
        <tbody>
          <tr v-if="!targetId">
            <td colspan="6" class="empty-cell">请先在右上角选择或添加一台服务器。</td>
          </tr>
          <tr v-else-if="filteredEntries.length === 0">
            <td colspan="6" class="empty-cell">
              {{ loading ? '正在通过 SFTP 读取目录...' : '当前目录为空，可直接拖拽本地文件或文件夹到此窗口上传' }}
            </td>
          </tr>
          <tr
            v-for="item in filteredEntries"
            :key="item.path"
            :class="{ selected: selectedPaths.includes(item.path) }"
            @dblclick="onRowDblClick(item)"
            @contextmenu.prevent.stop="openFileRowMenu(item, $event)"
          >
            <td>
              <input
                type="checkbox"
                :checked="selectedPaths.includes(item.path)"
                @change="toggleSelectRow(item.path)"
              />
            </td>
            <td>
              <div class="name-cell" @click="item.isDir ? loadDir(item.path) : toggleSelectRow(item.path)">
                <Folder v-if="item.isDir" :size="15" style="color: var(--accent); flex-shrink: 0" />
                <Link2 v-else-if="item.isSymlink" :size="15" style="color: var(--warn); flex-shrink: 0" />
                <File v-else :size="15" style="color: var(--text-secondary); flex-shrink: 0" />
                <span :class="{ 'dir-link': item.isDir }">{{ item.name }}</span>
              </div>
            </td>
            <td class="tabular sub">{{ item.isDir ? '-' : formatBytes(item.size) }}</td>
            <td class="mono sub">{{ item.permissions }} ({{ item.modeOctal }})</td>
            <td class="tabular sub">{{ formatDateTime(item.mtime) }}</td>
            <td style="text-align: right">
              <div class="row-actions">
                <button
                  v-if="item.isDir"
                  class="btn btn-sm"
                  title="打开目录"
                  @click="loadDir(item.path)"
                >
                  打开
                </button>
                <button
                  v-else
                  class="btn btn-sm"
                  title="下载文件"
                  @click="downloadSelected(item)"
                >
                  <Download :size="12" />
                </button>
                <button
                  class="btn btn-sm"
                  title="更多操作（或右键点击行）"
                  @click.stop="openFileRowMenu(item, $event, true)"
                >
                  <MoreHorizontal :size="13" />
                </button>
              </div>
            </td>
          </tr>
        </tbody>
      </table>
    </div>

    <!-- 传输进度面板 -->
    <div v-if="transfers.length > 0" class="card transfer-panel">
      <div class="panel-head">
        <span>文件传输队列 ({{ transfers.length }})</span>
        <button class="btn btn-sm" @click="transfers = transfers.filter((t) => t.status === 'running')">
          清除已完成
        </button>
      </div>
      <div class="transfer-list">
        <div v-for="t in transfers" :key="t.taskId" class="transfer-row">
          <div class="transfer-meta">
            <span class="badge" :class="t.direction === 'upload' ? 'badge-muted' : 'badge-ok'">
              {{ t.direction === 'upload' ? '上传' : '下载' }}
            </span>
            <strong class="mono">{{ t.fileName }}</strong>
            <span class="tabular sub">
              {{ formatBytes(t.transferredBytes) }} / {{ formatBytes(t.totalBytes) }}
            </span>
            <span
              class="badge"
              :class="
                t.status === 'done'
                  ? 'badge-ok'
                  : t.status === 'error'
                  ? 'badge-danger'
                  : t.status === 'skipped'
                  ? 'badge-warn'
                  : 'badge-muted'
              "
            >
              {{
                t.status === 'done'
                  ? '完成'
                  : t.status === 'error'
                  ? `失败: ${t.error}`
                  : t.status === 'skipped'
                  ? '已跳过'
                  : '传输中'
              }}
            </span>
          </div>
          <div class="progress-track">
            <div
              class="progress-fill"
              :style="{
                width: `${t.totalBytes > 0 ? Math.min(100, (t.transferredBytes / t.totalBytes) * 100) : t.status === 'done' ? 100 : 0}%`,
                background: t.status === 'error' ? 'var(--danger)' : t.status === 'done' ? 'var(--ok)' : 'var(--accent)',
              }"
            />
          </div>
        </div>
      </div>
    </div>

    <!-- 拖拽上传高亮浮层 -->
    <div v-if="isDragOver" class="drop-overlay">
      <div class="drop-box">
        <Upload :size="38" style="color: var(--accent)" />
        <div class="drop-title">
          松开鼠标上传 {{ dragPreviewCount > 0 ? `${dragPreviewCount} 项` : '' }}到当前目录
        </div>
        <div class="drop-target mono">
          {{ servers.find((s) => s.id === targetId)?.name || '未选择节点' }} : {{ currentPath || '/' }}
        </div>
        <div class="drop-hint">
          支持单个/批量文件与整套文件夹递归上传 · 冲突策略：{{
            conflictStrategy === 'overwrite'
              ? '覆盖同名'
              : conflictStrategy === 'skip'
              ? '跳过同名'
              : '自动副本命名'
          }}
        </div>
      </div>
    </div>

    <!-- 新建/重命名弹窗 -->
    <div v-if="nameModal.open" class="modal-mask" @click.self="nameModal.open = false">
      <div class="card modal-box" style="max-width: 440px">
        <div class="modal-head">
          <h3>{{ nameModal.title }}</h3>
          <button class="btn btn-sm" @click="nameModal.open = false">关闭</button>
        </div>
        <div class="modal-body">
          <label class="col-lbl">
            <span>名称</span>
            <input
              v-model="nameModal.value"
              class="mono"
              autofocus
              placeholder="输入文件或文件夹名称"
              @keyup.enter="submitNameModal"
            />
          </label>
        </div>
        <div class="modal-foot">
          <button class="btn" @click="nameModal.open = false">取消</button>
          <button class="btn btn-primary" :disabled="!nameModal.value.trim() || loading" @click="submitNameModal">
            确定
          </button>
        </div>
      </div>
    </div>

    <!-- 删除二次确认弹窗 -->
    <div v-if="deleteConfirmModal.open" class="modal-mask" @click.self="deleteConfirmModal.open = false">
      <div class="card modal-box" style="max-width: 520px">
        <div class="modal-head">
          <h3>确认删除以下 {{ deleteConfirmModal.paths.length }} 项？</h3>
          <button class="btn btn-sm" @click="deleteConfirmModal.open = false">关闭</button>
        </div>
        <div class="modal-body">
          <div class="sub">删除后不可恢复（目录将递归删除）：</div>
          <pre class="del-list mono">{{ deleteConfirmModal.paths.join('\n') }}</pre>
        </div>
        <div class="modal-foot">
          <button class="btn" @click="deleteConfirmModal.open = false">取消</button>
          <button class="btn btn-danger" :disabled="loading" @click="confirmDelete">确认永久删除</button>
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
.files-page {
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.drop-overlay {
  position: fixed;
  inset: 14px 14px 14px 218px;
  background: rgba(13, 17, 23, 0.84);
  border: 2px dashed var(--accent);
  border-radius: var(--radius-lg);
  z-index: 60;
  display: flex;
  align-items: center;
  justify-content: center;
  pointer-events: none;
  backdrop-filter: blur(3px);
}
.drop-box {
  display: flex;
  flex-direction: column;
  align-items: center;
  text-align: center;
  gap: 8px;
  padding: 28px 36px;
  border-radius: var(--radius-lg);
  background: var(--bg-surface);
  border: 1px solid rgba(47, 129, 247, 0.4);
}
.drop-title {
  font-size: 16px;
  font-weight: 600;
}
.drop-target {
  font-size: 12.5px;
  color: var(--accent);
}
.drop-hint {
  font-size: 12px;
  color: var(--text-secondary);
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
.controls {
  display: flex;
  gap: 8px;
  flex-wrap: wrap;
}
.nav-bar {
  padding: 10px 12px;
  display: flex;
  align-items: center;
  gap: 10px;
  flex-wrap: wrap;
}
.nav-btns,
.path-go {
  display: flex;
  gap: 6px;
  align-items: center;
}
.crumbs {
  flex: 1;
  min-width: 180px;
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 2px;
  padding: 4px 8px;
  background: var(--bg-canvas);
  border: 1px solid var(--border-subtle);
  border-radius: var(--radius-sm);
}
.crumb-btn {
  border: none;
  background: transparent;
  color: var(--text-primary);
  padding: 2px 4px;
  border-radius: 4px;
  font-size: 12.5px;
}
.crumb-btn:hover {
  background: var(--bg-hover);
  color: var(--accent);
}
.crumb-sep {
  color: var(--text-muted);
  margin-left: 4px;
}
.action-bar {
  padding: 10px 12px;
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 10px;
  flex-wrap: wrap;
}
.action-group {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.quick-links {
  display: inline-flex;
  gap: 4px;
}
.chk {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: 12px;
  color: var(--text-secondary);
  cursor: pointer;
}
.clip-banner {
  padding: 9px 14px;
  border-color: rgba(210, 153, 34, 0.45);
  background: var(--warn-soft);
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 10px;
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
  padding: 9px 12px;
  border-bottom: 1px solid var(--border-subtle);
  text-align: left;
}
.tbl th {
  font-size: 12px;
  color: var(--text-secondary);
}
.tbl th.sortable {
  cursor: pointer;
  user-select: none;
}
.tbl tr:last-child td {
  border-bottom: none;
}
.tbl tr.selected {
  background: var(--accent-soft);
}
.name-cell {
  display: flex;
  align-items: center;
  gap: 8px;
  cursor: pointer;
}
.dir-link {
  font-weight: 600;
}
.dir-link:hover {
  color: var(--accent);
}
.sub {
  font-size: 12px;
  color: var(--text-secondary);
}
.row-actions {
  display: inline-flex;
  gap: 5px;
}
.empty-cell {
  text-align: center;
  color: var(--text-secondary);
  padding: 34px !important;
}
.transfer-panel {
  padding: 12px 14px;
}
.panel-head {
  display: flex;
  justify-content: space-between;
  align-items: center;
  font-weight: 600;
  margin-bottom: 8px;
}
.transfer-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
  max-height: 180px;
  overflow-y: auto;
}
.transfer-row {
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.transfer-meta {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 12px;
}
.progress-track {
  height: 5px;
  background: var(--bg-hover);
  border-radius: 999px;
  overflow: hidden;
}
.progress-fill {
  height: 100%;
  transition: width 150ms ease;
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
.del-list {
  margin: 0;
  padding: 10px;
  background: #0a0d12;
  border: 1px solid var(--border-subtle);
  border-radius: var(--radius-sm);
  max-height: 180px;
  overflow: auto;
  font-size: 12px;
}
</style>
