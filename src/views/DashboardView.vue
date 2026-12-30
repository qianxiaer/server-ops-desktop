<script setup lang="ts">
import { computed, onUnmounted, ref, watch, type Component } from 'vue'
import {
  Activity,
  AlertTriangle,
  ArrowDown,
  ArrowDownToLine,
  ArrowRight,
  ArrowUp,
  ArrowUpDown,
  ArrowUpToLine,
  Bell,
  Box,
  Compass,
  Copy,
  Database,
  FolderOpen,
  GripVertical,
  KeyRound,
  Layers,
  LayoutGrid,
  List,
  Network,
  Plus,
  RefreshCw,
  RotateCcw,
  Search,
  Server,
  ShieldAlert,
  SlidersHorizontal,
  Tag,
  Terminal,
  WifiOff,
  Wrench,
  X,
} from 'lucide-vue-next'
import type { AlertEvent, NodeRuntimeState, ServerConfig } from '../api/tauri'
import { api } from '../api/tauri'
import ContextMenu, { type ContextMenuItem } from '../components/ContextMenu.vue'
import { resolveEnabledMenus, SERVER_MENU_ITEMS, type ServerMenuKey } from '../constants/serverMenus'
import { copyToClipboard } from '../utils/clipboard'
import { formatBytes, formatSpeed, formatUptime, statusLabel } from '../utils/format'

const props = defineProps<{
  servers: ServerConfig[]
  runtimes: Record<number, NodeRuntimeState>
  events: AlertEvent[]
}>()

const emit = defineEmits<{
  (e: 'enter-server', serverId: number, menu?: ServerMenuKey): void
  (e: 'navigate', tab: 'servers'): void
  (e: 'refresh-one', serverId: number): void
  (e: 'refresh-all'): void
  (e: 'open-terminal', serverId: number): void
  (e: 'open-menu-config', serverId: number): void
  (e: 'reorder', orderedIds: number[]): void
  (e: 'update-tags', serverId: number, tags: string[]): void
}>()

const VIEW_STORAGE_KEY = 'serverops:dashViewMode'
const savedMode = typeof window !== 'undefined' ? window.localStorage.getItem(VIEW_STORAGE_KEY) : null
const viewMode = ref<'cards' | 'list'>(savedMode === 'list' ? 'list' : 'cards')

const searchKey = ref('')
const statusFilter = ref<'all' | 'online' | 'issue'>('all')
const selectedTags = ref<string[]>([])
const liveAnnouncement = ref('')

// 本地有序列表（用于拖拽预览的即时 FLIP 动画）
const orderedServers = ref<ServerConfig[]>([])
const itemRefs = new Map<number, HTMLElement>()

function setItemRef(id: number, el: unknown) {
  if (el instanceof HTMLElement) {
    itemRefs.set(id, el)
  } else {
    itemRefs.delete(id)
  }
}

const ctxMenuMode = ref<'card' | 'blank'>('blank')

function setViewMode(mode: 'cards' | 'list') {
  if (viewMode.value === mode) return
  const apply = () => {
    viewMode.value = mode
    if (typeof window !== 'undefined') {
      window.localStorage.setItem(VIEW_STORAGE_KEY, mode)
    }
    if (ctxMenu.value.open && ctxMenuMode.value === 'blank') {
      ctxMenu.value.items = buildBlankMenuItems()
    }
  }
  const reduced =
    typeof window !== 'undefined' &&
    window.matchMedia?.('(prefers-reduced-motion: reduce)').matches
  const doc = document as Document & { startViewTransition?: (cb: () => void) => unknown }
  if (!reduced && typeof doc.startViewTransition === 'function') {
    doc.startViewTransition(apply)
  } else {
    apply()
  }
}

// 标签汇总与计数
const allTags = computed(() => {
  const map = new Map<string, number>()
  for (const srv of props.servers) {
    for (const t of srv.tags ?? []) {
      const clean = t.trim()
      if (!clean) continue
      map.set(clean, (map.get(clean) ?? 0) + 1)
    }
  }
  return Array.from(map.entries())
    .map(([name, count]) => ({ name, count }))
    .sort((a, b) => b.count - a.count || a.name.localeCompare(b.name))
})

function toggleTagFilter(tag: string) {
  if (selectedTags.value.includes(tag)) {
    selectedTags.value = selectedTags.value.filter((t) => t !== tag)
  } else {
    selectedTags.value = [...selectedTags.value, tag]
  }
}

const isFiltering = computed(
  () =>
    searchKey.value.trim().length > 0 ||
    statusFilter.value !== 'all' ||
    selectedTags.value.length > 0
)

const canDrag = computed(() => !isFiltering.value && orderedServers.value.length > 1)

const filteredServers = computed(() => {
  const q = searchKey.value.trim().toLowerCase()
  return orderedServers.value.filter((srv) => {
    const rt = props.runtimes[srv.id]
    const st = rt?.status ?? 'idle'
    if (statusFilter.value === 'online' && st !== 'online') return false
    if (statusFilter.value === 'issue' && (!srv.enabled || st === 'online' || st === 'idle')) {
      return false
    }
    if (selectedTags.value.length > 0) {
      const srvTags = srv.tags ?? []
      if (!selectedTags.value.every((t) => srvTags.includes(t))) return false
    }
    if (!q) return true
    return (
      srv.name.toLowerCase().includes(q) ||
      srv.host.toLowerCase().includes(q) ||
      srv.groupName.toLowerCase().includes(q) ||
      srv.remark.toLowerCase().includes(q) ||
      srv.osInfo.toLowerCase().includes(q) ||
      (srv.tags ?? []).some((t) => t.toLowerCase().includes(q))
    )
  })
})

const onlineCount = computed(() =>
  props.servers.filter((s) => props.runtimes[s.id]?.status === 'online').length
)
const issueCount = computed(() =>
  props.servers.filter((s) => {
    const st = props.runtimes[s.id]?.status
    return s.enabled && st && st !== 'online' && st !== 'idle'
  }).length
)
const activeAlertsCount = computed(
  () => props.events.filter((e) => e.state === 'firing').slice(0, 20).length
)

// ───────────────────── 拖拽排序 + FLIP 动画 ─────────────────────

const dragState = ref<{
  active: boolean
  serverId: number | null
  pointerId: number | null
  startX: number
  startY: number
  dx: number
  dy: number
  originLeft: number
  originTop: number
  width: number
  height: number
  snapshot: ServerConfig[]
} | null>(null)

let rafId = 0
let lastPointerX = 0
let lastPointerY = 0

watch(
  () => props.servers,
  (list) => {
    if (!dragState.value?.active) {
      orderedServers.value = [...list]
    }
  },
  { immediate: true, deep: true }
)

const draggedServer = computed(() => {
  const id = dragState.value?.serverId
  if (!id) return null
  return orderedServers.value.find((s) => s.id === id) ?? null
})

function getLayoutRect(el: HTMLElement) {
  const parent = el.offsetParent as HTMLElement | null
  if (!parent) {
    const r = el.getBoundingClientRect()
    return { left: r.left, top: r.top, right: r.right, bottom: r.bottom, width: r.width, height: r.height }
  }
  const pr = parent.getBoundingClientRect()
  const left = pr.left + parent.clientLeft + el.offsetLeft - parent.scrollLeft
  const top = pr.top + parent.clientTop + el.offsetTop - parent.scrollTop
  const width = el.offsetWidth
  const height = el.offsetHeight
  return { left, top, right: left + width, bottom: top + height, width, height }
}

function findDropIndex(clientX: number, clientY: number, draggedId: number): number {
  const list = orderedServers.value
  const currentIdx = list.findIndex((s) => s.id === draggedId)
  if (currentIdx === -1) return -1

  if (viewMode.value === 'list') {
    let targetIdx = 0
    for (let i = 0; i < list.length; i++) {
      const item = list[i]
      if (item.id === draggedId) continue
      const el = itemRefs.get(item.id)
      if (!el) continue
      const rect = getLayoutRect(el)
      const midY = rect.top + rect.height / 2
      if (midY < clientY) {
        targetIdx += 1
      }
    }
    return targetIdx
  }

  // 卡片网格：先检查指针是否仍在当前占位槽内，防止 FLIP 动画期间边界抖动
  const curEl = itemRefs.get(draggedId)
  if (curEl) {
    const curRect = getLayoutRect(curEl)
    if (
      clientX >= curRect.left &&
      clientX <= curRect.right &&
      clientY >= curRect.top &&
      clientY <= curRect.bottom
    ) {
      return currentIdx
    }
  }

  for (let i = 0; i < list.length; i++) {
    const item = list[i]
    if (item.id === draggedId) continue
    const el = itemRefs.get(item.id)
    if (!el) continue
    const r = getLayoutRect(el)
    if (clientX >= r.left && clientX <= r.right && clientY >= r.top && clientY <= r.bottom) {
      return i
    }
  }

  let bestIdx = currentIdx
  let bestDist = Infinity
  for (let i = 0; i < list.length; i++) {
    const el = itemRefs.get(list[i].id)
    if (!el) continue
    const r = getLayoutRect(el)
    const cx = r.left + r.width / 2
    const cy = r.top + r.height / 2
    const dist = Math.hypot(clientX - cx, clientY - cy)
    if (dist < bestDist) {
      bestDist = dist
      bestIdx = i
    }
  }
  return bestIdx
}

function moveItemInLocalList(fromIdx: number, toIdx: number) {
  if (fromIdx === toIdx || fromIdx < 0 || toIdx < 0) return
  const next = [...orderedServers.value]
  const [moved] = next.splice(fromIdx, 1)
  next.splice(toIdx, 0, moved)
  orderedServers.value = next
}

function onHandlePointerDown(srv: ServerConfig, ev: PointerEvent) {
  if (ev.button !== 0 || !canDrag.value) return
  ev.preventDefault()
  ev.stopPropagation()

  const el = itemRefs.get(srv.id)
  if (!el) return
  const rect = el.getBoundingClientRect()

  dragState.value = {
    active: false,
    serverId: srv.id,
    pointerId: ev.pointerId,
    startX: ev.clientX,
    startY: ev.clientY,
    dx: 0,
    dy: 0,
    originLeft: rect.left,
    originTop: rect.top,
    width: rect.width,
    height: rect.height,
    snapshot: [...orderedServers.value],
  }
  lastPointerX = ev.clientX
  lastPointerY = ev.clientY

  window.addEventListener('pointermove', onWindowPointerMove, { passive: true })
  window.addEventListener('pointerup', onWindowPointerUp)
  window.addEventListener('pointercancel', onWindowPointerCancel)
  window.addEventListener('keydown', onWindowKeyDown)
}

function onWindowPointerMove(ev: PointerEvent) {
  const st = dragState.value
  if (!st || ev.pointerId !== st.pointerId) return
  lastPointerX = ev.clientX
  lastPointerY = ev.clientY
  const dx = ev.clientX - st.startX
  const dy = ev.clientY - st.startY
  if (!st.active) {
    if (Math.hypot(dx, dy) < 5) return
    st.active = true
    document.body.classList.add('is-reordering-servers')
  }
  st.dx = dx
  st.dy = dy

  if (!rafId) {
    rafId = window.requestAnimationFrame(() => {
      rafId = 0
      const cur = dragState.value
      if (!cur || !cur.active || !cur.serverId) return
      const fromIdx = orderedServers.value.findIndex((s) => s.id === cur.serverId)
      const toIdx = findDropIndex(lastPointerX, lastPointerY, cur.serverId)
      if (toIdx !== -1 && toIdx !== fromIdx) {
        moveItemInLocalList(fromIdx, toIdx)
      }
    })
  }
}

function cleanupDragListeners() {
  if (rafId) {
    window.cancelAnimationFrame(rafId)
    rafId = 0
  }
  document.body.classList.remove('is-reordering-servers')
  window.removeEventListener('pointermove', onWindowPointerMove)
  window.removeEventListener('pointerup', onWindowPointerUp)
  window.removeEventListener('pointercancel', onWindowPointerCancel)
  window.removeEventListener('keydown', onWindowKeyDown)
}

function finishDrag(commit: boolean) {
  const st = dragState.value
  cleanupDragListeners()
  dragState.value = null
  if (!st) return
  if (!commit) {
    orderedServers.value = st.snapshot
    liveAnnouncement.value = '已取消节点排序'
    return
  }
  if (!st.active) return
  const oldIds = st.snapshot.map((s) => s.id)
  const newIds = orderedServers.value.map((s) => s.id)
  const changed = oldIds.some((id, i) => id !== newIds[i])
  if (changed) {
    const movedName = st.snapshot.find((s) => s.id === st.serverId)?.name ?? '节点'
    const newPos = newIds.indexOf(st.serverId!) + 1
    liveAnnouncement.value = `${movedName} 已移动至第 ${newPos} 位`
    emit('reorder', newIds)
  }
}

function onWindowPointerUp(ev: PointerEvent) {
  if (dragState.value && ev.pointerId === dragState.value.pointerId) {
    finishDrag(true)
  }
}

function onWindowPointerCancel(ev: PointerEvent) {
  if (dragState.value && ev.pointerId === dragState.value.pointerId) {
    finishDrag(false)
  }
}

function onWindowKeyDown(ev: KeyboardEvent) {
  if (ev.key === 'Escape' && dragState.value) {
    ev.preventDefault()
    finishDrag(false)
  }
}

function onHandleKeyDown(srv: ServerConfig, ev: KeyboardEvent) {
  if (!canDrag.value || !ev.altKey) return
  const isPrev = ev.key === 'ArrowUp' || ev.key === 'ArrowLeft'
  const isNext = ev.key === 'ArrowDown' || ev.key === 'ArrowRight'
  if (!isPrev && !isNext) return
  ev.preventDefault()
  ev.stopPropagation()

  const idx = orderedServers.value.findIndex((s) => s.id === srv.id)
  if (idx === -1) return
  const nextIdx = isPrev ? idx - 1 : idx + 1
  if (nextIdx < 0 || nextIdx >= orderedServers.value.length) return
  moveItemInLocalList(idx, nextIdx)
  liveAnnouncement.value = `${srv.name} 已移动至第 ${nextIdx + 1} 位`
  emit('reorder', orderedServers.value.map((s) => s.id))
}

onUnmounted(() => {
  cleanupDragListeners()
})

// ───────────────────── 快捷标签编辑弹窗 ─────────────────────

const tagModal = ref<{
  open: boolean
  serverId: number | null
  serverName: string
  tags: string[]
  draftInput: string
}>({
  open: false,
  serverId: null,
  serverName: '',
  tags: [],
  draftInput: '',
})

function openTagModal(srv: ServerConfig, ev?: MouseEvent) {
  ev?.stopPropagation()
  tagModal.value = {
    open: true,
    serverId: srv.id,
    serverName: srv.name,
    tags: [...(srv.tags ?? [])],
    draftInput: '',
  }
}

function addDraftTag(raw?: string) {
  const val = (raw ?? tagModal.value.draftInput).replace(/[,，]/g, '').trim().slice(0, 24)
  if (!val) return
  if (!tagModal.value.tags.some((t) => t.toLowerCase() === val.toLowerCase())) {
    if (tagModal.value.tags.length < 12) {
      tagModal.value.tags.push(val)
    }
  }
  if (!raw) tagModal.value.draftInput = ''
}

function removeDraftTag(tag: string) {
  tagModal.value.tags = tagModal.value.tags.filter((t) => t !== tag)
}

function saveTagModal() {
  if (!tagModal.value.serverId) return
  if (tagModal.value.draftInput.trim()) {
    addDraftTag()
  }
  emit('update-tags', tagModal.value.serverId, [...tagModal.value.tags])
  tagModal.value.open = false
}

async function resetFingerprint(id: number, ev: MouseEvent) {
  ev.stopPropagation()
  await api.resetServerFingerprint(id)
  emit('refresh-one', id)
}

// ───────────────────── 右键菜单（卡片/列表行 & 空白区） ─────────────────────

const MENU_ICONS: Record<ServerMenuKey, Component> = {
  overview: Activity,
  terminal: Terminal,
  files: FolderOpen,
  docker: Box,
  database: Database,
  rabbitmq: Layers,
  ports: Network,
  ops: Wrench,
  ssh_keys: KeyRound,
  alerts: Bell,
}
const MENU_LABELS: Record<ServerMenuKey, string> = Object.fromEntries(
  SERVER_MENU_ITEMS.map((m) => [m.key, m.label])
) as Record<ServerMenuKey, string>

const noticeMsg = ref('')
let noticeTimer: number | null = null
function showNotice(msg: string) {
  noticeMsg.value = msg
  if (noticeTimer !== null) window.clearTimeout(noticeTimer)
  noticeTimer = window.setTimeout(() => {
    noticeMsg.value = ''
  }, 3000)
}

onUnmounted(() => {
  if (noticeTimer !== null) window.clearTimeout(noticeTimer)
})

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

function moveServerToIndex(serverId: number, targetIdx: number) {
  const fromIdx = orderedServers.value.findIndex((s) => s.id === serverId)
  if (fromIdx === -1 || targetIdx < 0 || targetIdx >= orderedServers.value.length || fromIdx === targetIdx) {
    return
  }
  moveItemInLocalList(fromIdx, targetIdx)
  emit('reorder', orderedServers.value.map((s) => s.id))
}

function openServerCardMenu(srv: ServerConfig, ev: MouseEvent) {
  if (dragState.value?.active) return
  const idx = orderedServers.value.findIndex((s) => s.id === srv.id)
  const lastIdx = orderedServers.value.length - 1
  const addr = `${srv.username}@${srv.host}:${srv.port}`
  const enabledMenus = resolveEnabledMenus(srv)

  const moduleChildren: ContextMenuItem[] = enabledMenus.map((key) => ({
    key: `jump-${key}`,
    label: MENU_LABELS[key],
    icon: MENU_ICONS[key],
    action: () => emit('enter-server', srv.id, key),
  }))

  const orderChildren: ContextMenuItem[] = [
    {
      label: '移到顶部',
      icon: ArrowUpToLine,
      disabled: idx <= 0,
      action: () => moveServerToIndex(srv.id, 0),
    },
    {
      label: '上移一位',
      icon: ArrowUp,
      shortcut: 'Alt+↑',
      disabled: idx <= 0,
      action: () => moveServerToIndex(srv.id, idx - 1),
    },
    {
      label: '下移一位',
      icon: ArrowDown,
      shortcut: 'Alt+↓',
      disabled: idx < 0 || idx >= lastIdx,
      action: () => moveServerToIndex(srv.id, idx + 1),
    },
    {
      label: '移到底部',
      icon: ArrowDownToLine,
      disabled: idx < 0 || idx >= lastIdx,
      action: () => moveServerToIndex(srv.id, lastIdx),
    },
  ]

  const items: ContextMenuItem[] = [
    {
      label: '进入服务器管理',
      icon: ArrowRight,
      action: () => emit('enter-server', srv.id, 'overview'),
    },
    {
      label: '立即采集 / 重连',
      icon: RefreshCw,
      action: () => emit('refresh-one', srv.id),
    },
    {
      label: '直达模块',
      icon: Compass,
      badge: `${enabledMenus.length}`,
      children: moduleChildren,
    },
    { divider: true },
    {
      label: '编辑标签',
      icon: Tag,
      action: () => openTagModal(srv),
    },
    {
      label: '配置此服务器菜单',
      icon: SlidersHorizontal,
      action: () => emit('open-menu-config', srv.id),
    },
    {
      label: '调整顺序',
      icon: ArrowUpDown,
      disabled: !canDrag.value,
      description: !canDrag.value ? '清空筛选后可用' : undefined,
      children: orderChildren,
    },
    { divider: true },
    {
      label: '复制连接地址',
      icon: Copy,
      action: async () => {
        const ok = await copyToClipboard(addr)
        showNotice(ok ? `已复制地址：${addr}` : '复制失败，请手动复制')
      },
    },
  ]

  if (srv.hostFingerprint) {
    items.push({
      label: '重置主机指纹',
      icon: ShieldAlert,
      danger: true,
      action: async () => {
        if (!confirm(`确定重置「${srv.name}」的 TOFU 主机指纹吗？`)) return
        await api.resetServerFingerprint(srv.id)
        emit('refresh-one', srv.id)
        showNotice(`已重置「${srv.name}」的主机指纹`)
      },
    })
  }

  ctxMenuMode.value = 'card'
  ctxMenu.value = {
    open: true,
    x: ev.clientX,
    y: ev.clientY,
    title: srv.name,
    subtitle: addr,
    items,
  }
}

function buildBlankMenuItems(): ContextMenuItem[] {
  return [
    { section: '视图模式' },
    {
      label: '卡片视图',
      icon: LayoutGrid,
      checked: viewMode.value === 'cards',
      keepOpen: true,
      action: () => setViewMode('cards'),
    },
    {
      label: '列表视图',
      icon: List,
      checked: viewMode.value === 'list',
      keepOpen: true,
      action: () => setViewMode('list'),
    },
    { divider: true },
    {
      label: '重置全部筛选',
      icon: RotateCcw,
      disabled: !isFiltering.value,
      action: () => {
        searchKey.value = ''
        statusFilter.value = 'all'
        selectedTags.value = []
      },
    },
    {
      label: '刷新全部节点',
      icon: RefreshCw,
      disabled: props.servers.length === 0,
      action: () => {
        emit('refresh-all')
        showNotice('已触发全部在线节点采集刷新')
      },
    },
    { divider: true },
    {
      label: '前往添加服务器',
      icon: Plus,
      action: () => emit('navigate', 'servers'),
    },
  ]
}

function openBlankMenu(ev: MouseEvent) {
  if (dragState.value?.active) return
  ctxMenuMode.value = 'blank'
  ctxMenu.value = {
    open: true,
    x: ev.clientX,
    y: ev.clientY,
    title: '监控总览',
    subtitle: `共 ${props.servers.length} 台服务器`,
    items: buildBlankMenuItems(),
  }
}

function barColor(pct: number): string {
  if (pct >= 85) return 'var(--danger)'
  if (pct >= 70) return 'var(--warn)'
  return 'var(--accent)'
}
</script>

<template>
  <div class="dash-page" @contextmenu.prevent="openBlankMenu($event)">
    <p class="visually-hidden" role="status">{{ liveAnnouncement }}</p>
    <div v-if="noticeMsg" class="card dash-notice">{{ noticeMsg }}</div>

    <div class="kpi-grid">
      <div class="card kpi-item">
        <div class="kpi-label">托管节点总数</div>
        <div class="kpi-val tabular">{{ servers.length }}</div>
      </div>
      <div class="card kpi-item">
        <div class="kpi-label">在线节点</div>
        <div class="kpi-val tabular" style="color: var(--ok)">{{ onlineCount }}</div>
      </div>
      <div class="card kpi-item">
        <div class="kpi-label">连接异常 / 重连中</div>
        <div class="kpi-val tabular" :style="{ color: issueCount ? 'var(--danger)' : 'var(--text-primary)' }">
          {{ issueCount }}
        </div>
      </div>
      <div class="card kpi-item">
        <div class="kpi-label">近期触发告警</div>
        <div class="kpi-val tabular" :style="{ color: activeAlertsCount ? 'var(--warn)' : 'var(--text-primary)' }">
          {{ activeAlertsCount }}
        </div>
      </div>
    </div>

    <div v-if="servers.length === 0" class="card empty-box">
      <Server :size="36" style="color: var(--text-muted)" />
      <div class="empty-title">还没有添加服务器节点</div>
      <div class="empty-desc">
        本工具通过 SSH 零侵入采集 Linux 状态，不触碰宝塔防火墙与面板文件。先去添加一台服务器或一键导入本地 ~/.ssh/config。
      </div>
      <button class="btn btn-primary" @click="emit('navigate', 'servers')">前往配置服务器</button>
    </div>

    <template v-else>
      <div class="card control-bar">
        <div class="control-left">
          <div class="search-box">
            <Search :size="14" />
            <input v-model="searchKey" placeholder="搜索节点名、IP、分组或标签..." />
            <button v-if="searchKey" class="clear-btn" title="清空搜索" @click="searchKey = ''">
              <X :size="12" />
            </button>
          </div>
          <div class="seg-group">
            <button class="seg-btn" :class="{ active: statusFilter === 'all' }" @click="statusFilter = 'all'">
              全部 ({{ servers.length }})
            </button>
            <button class="seg-btn" :class="{ active: statusFilter === 'online' }" @click="statusFilter = 'online'">
              在线 ({{ onlineCount }})
            </button>
            <button class="seg-btn" :class="{ active: statusFilter === 'issue' }" @click="statusFilter = 'issue'">
              异常 ({{ issueCount }})
            </button>
          </div>
        </div>

        <div class="control-right">
          <span v-if="isFiltering && servers.length > 1" class="drag-hint">
            清空筛选后可拖拽排序
          </span>
          <span v-else-if="servers.length > 1" class="drag-hint">
            拖拽左侧手柄可调整顺序（Alt+方向键）
          </span>
          <div class="seg-group" role="group" aria-label="视图切换">
            <button
              class="seg-btn"
              :class="{ active: viewMode === 'cards' }"
              title="卡片视图"
              @click="setViewMode('cards')"
            >
              <LayoutGrid :size="14" /> 卡片
            </button>
            <button
              class="seg-btn"
              :class="{ active: viewMode === 'list' }"
              title="列表视图"
              @click="setViewMode('list')"
            >
              <List :size="14" /> 列表
            </button>
          </div>
        </div>
      </div>

      <div v-if="allTags.length > 0" class="card tag-filter-bar">
        <div class="tag-filter-label">
          <Tag :size="13" /> 标签筛选
        </div>
        <div class="tag-filter-list">
          <button
            v-for="item in allTags"
            :key="item.name"
            class="tag-chip"
            :class="{ active: selectedTags.includes(item.name) }"
            @click="toggleTagFilter(item.name)"
          >
            <span>{{ item.name }}</span>
            <span class="tag-cnt tabular">{{ item.count }}</span>
          </button>
          <button
            v-if="selectedTags.length > 0"
            class="btn btn-sm"
            @click="selectedTags = []"
          >
            清空标签
          </button>
        </div>
      </div>

      <div v-if="filteredServers.length === 0" class="card empty-filter">
        <div>没有符合当前筛选条件的服务器节点</div>
        <button
          class="btn btn-sm"
          @click="searchKey = ''; statusFilter = 'all'; selectedTags = []"
        >
          重置筛选条件
        </button>
      </div>

      <!-- 卡片视图 -->
      <TransitionGroup
        v-else-if="viewMode === 'cards'"
        name="srv-reorder"
        tag="div"
        class="cards-grid"
      >
        <div
          v-for="srv in filteredServers"
          :key="srv.id"
          :ref="(el) => setItemRef(srv.id, el)"
          class="card srv-card"
          :class="{
            'is-drag-placeholder': dragState?.active && dragState.serverId === srv.id,
          }"
          @click="emit('enter-server', srv.id)"
          @contextmenu.prevent.stop="openServerCardMenu(srv, $event)"
        >
          <div class="srv-card-head">
            <div class="srv-card-title-wrap">
              <button
                class="drag-handle"
                type="button"
                :disabled="!canDrag"
                :title="canDrag ? '按住拖拽排序，或聚焦后按 Alt+方向键' : '请先清空搜索/筛选再排序'"
                :aria-label="`调整 ${srv.name} 顺序`"
                @pointerdown="onHandlePointerDown(srv, $event)"
                @keydown="onHandleKeyDown(srv, $event)"
                @click.stop
              >
                <GripVertical :size="15" />
              </button>
              <div class="srv-title-meta">
                <div class="srv-name-row">
                  <span class="srv-name">{{ srv.name }}</span>
                  <span class="badge" :class="statusLabel(runtimes[srv.id]?.status || 'idle').cls">
                    {{ statusLabel(runtimes[srv.id]?.status || 'idle').text }}
                  </span>
                </div>
                <div class="srv-host mono">
                  {{ srv.username }}@{{ srv.host }}:{{ srv.port }}
                  <span v-if="srv.osInfo"> · {{ srv.osInfo }}</span>
                </div>
              </div>
            </div>
            <button
              class="btn btn-sm enter-btn"
              title="进入服务器工作区"
              @click.stop="emit('enter-server', srv.id)"
            >
              进入 <ArrowRight :size="12" />
            </button>
          </div>

          <div class="srv-tags-row" @click.stop>
            <span v-for="t in srv.tags" :key="t" class="tag-pill">{{ t }}</span>
            <button class="tag-add-btn" title="编辑服务器标签" @click="openTagModal(srv, $event)">
              <Plus :size="11" /> 标签
            </button>
          </div>

          <div
            v-if="runtimes[srv.id] && runtimes[srv.id].status !== 'online' && runtimes[srv.id].lastError"
            class="card-err-box"
            @click.stop
          >
            <div class="card-err-text">
              <AlertTriangle v-if="runtimes[srv.id].status === 'fingerprint_mismatch'" :size="13" />
              <WifiOff v-else :size="13" />
              <span>{{ runtimes[srv.id].lastError }}</span>
            </div>
            <button
              v-if="runtimes[srv.id].status === 'fingerprint_mismatch'"
              class="btn btn-danger btn-sm"
              @click="resetFingerprint(srv.id, $event)"
            >
              信任指纹
            </button>
          </div>

          <div class="metrics-bars">
            <div class="metric-line">
              <div class="metric-label">
                <span>CPU</span>
                <span class="tabular mono">
                  {{
                    runtimes[srv.id]?.latestSample?.online
                      ? `${runtimes[srv.id].latestSample!.cpuPct.toFixed(1)}%`
                      : '--'
                  }}
                </span>
              </div>
              <div class="bar-track">
                <div
                  class="bar-fill"
                  :style="{
                    width: `${Math.min(100, runtimes[srv.id]?.latestSample?.cpuPct || 0)}%`,
                    background: barColor(runtimes[srv.id]?.latestSample?.cpuPct || 0),
                  }"
                />
              </div>
            </div>
            <div class="metric-line">
              <div class="metric-label">
                <span>内存</span>
                <span class="tabular mono">
                  {{
                    runtimes[srv.id]?.latestSample?.online
                      ? `${runtimes[srv.id].latestSample!.memPct.toFixed(1)}%`
                      : '--'
                  }}
                </span>
              </div>
              <div class="bar-track">
                <div
                  class="bar-fill"
                  :style="{
                    width: `${Math.min(100, runtimes[srv.id]?.latestSample?.memPct || 0)}%`,
                    background: barColor(runtimes[srv.id]?.latestSample?.memPct || 0),
                  }"
                />
              </div>
            </div>
            <div class="metric-line">
              <div class="metric-label">
                <span>磁盘</span>
                <span class="tabular mono">
                  {{
                    runtimes[srv.id]?.latestSample?.online
                      ? `${runtimes[srv.id].latestSample!.diskMaxPct.toFixed(1)}%`
                      : '--'
                  }}
                </span>
              </div>
              <div class="bar-track">
                <div
                  class="bar-fill"
                  :style="{
                    width: `${Math.min(100, runtimes[srv.id]?.latestSample?.diskMaxPct || 0)}%`,
                    background: barColor(runtimes[srv.id]?.latestSample?.diskMaxPct || 0),
                  }"
                />
              </div>
            </div>
          </div>

          <div class="srv-card-foot">
            <div class="net-mini mono tabular">
              <Activity :size="12" style="color: var(--accent)" />
              <span v-if="runtimes[srv.id]?.latestSample?.online">
                ↓{{ formatSpeed(runtimes[srv.id].latestSample!.netRxBps) }} · ↑{{
                  formatSpeed(runtimes[srv.id].latestSample!.netTxBps)
                }}
                · 在线 {{ formatUptime(runtimes[srv.id].latestSample!.uptimeSec) }}
              </span>
              <span v-else>{{ srv.groupName }} · 暂未采集到实时指标</span>
            </div>
            <div class="quick-btns" @click.stop>
              <button
                class="btn btn-sm"
                title="打开 SSH 终端"
                @click="emit('open-terminal', srv.id)"
              >
                <Terminal :size="12" />
              </button>
              <button
                class="btn btn-sm"
                title="立即采集 / 重连"
                @click="emit('refresh-one', srv.id)"
              >
                <RefreshCw :size="12" />
              </button>
            </div>
          </div>
        </div>
      </TransitionGroup>

      <!-- 列表视图 -->
      <div v-else class="card list-wrap">
        <div class="list-head-row">
          <span />
          <span>服务器 / 地址</span>
          <span>标签</span>
          <span>状态</span>
          <span>CPU</span>
          <span>内存</span>
          <span>磁盘</span>
          <span>网络 / 在线</span>
          <span style="text-align: right">操作</span>
        </div>
        <TransitionGroup name="srv-reorder" tag="div" class="list-body">
          <div
            v-for="srv in filteredServers"
            :key="srv.id"
            :ref="(el) => setItemRef(srv.id, el)"
            class="srv-list-row"
            :class="{
              'is-drag-placeholder': dragState?.active && dragState.serverId === srv.id,
            }"
            @click="emit('enter-server', srv.id)"
            @contextmenu.prevent.stop="openServerCardMenu(srv, $event)"
          >
            <button
              class="drag-handle"
              type="button"
              :disabled="!canDrag"
              :title="canDrag ? '按住拖拽排序，或聚焦后按 Alt+方向键' : '请先清空搜索/筛选再排序'"
              :aria-label="`调整 ${srv.name} 顺序`"
              @pointerdown="onHandlePointerDown(srv, $event)"
              @keydown="onHandleKeyDown(srv, $event)"
              @click.stop
            >
              <GripVertical :size="15" />
            </button>

            <div class="list-name-col">
              <div class="srv-name">{{ srv.name }}</div>
              <div class="srv-host mono">
                {{ srv.username }}@{{ srv.host }}:{{ srv.port }}
              </div>
            </div>

            <div class="list-tags-col" @click.stop>
              <span v-for="t in srv.tags" :key="t" class="tag-pill">{{ t }}</span>
              <button class="tag-add-btn" title="编辑标签" @click="openTagModal(srv, $event)">
                <Plus :size="11" />
              </button>
            </div>

            <div>
              <span class="badge" :class="statusLabel(runtimes[srv.id]?.status || 'idle').cls">
                {{ statusLabel(runtimes[srv.id]?.status || 'idle').text }}
              </span>
            </div>

            <div class="list-metric-col tabular">
              <span>
                {{
                  runtimes[srv.id]?.latestSample?.online
                    ? `${runtimes[srv.id].latestSample!.cpuPct.toFixed(0)}%`
                    : '--'
                }}
              </span>
              <div class="bar-track">
                <div
                  class="bar-fill"
                  :style="{
                    width: `${Math.min(100, runtimes[srv.id]?.latestSample?.cpuPct || 0)}%`,
                    background: barColor(runtimes[srv.id]?.latestSample?.cpuPct || 0),
                  }"
                />
              </div>
            </div>

            <div class="list-metric-col tabular">
              <span>
                {{
                  runtimes[srv.id]?.latestSample?.online
                    ? `${runtimes[srv.id].latestSample!.memPct.toFixed(0)}%`
                    : '--'
                }}
              </span>
              <div class="bar-track">
                <div
                  class="bar-fill"
                  :style="{
                    width: `${Math.min(100, runtimes[srv.id]?.latestSample?.memPct || 0)}%`,
                    background: barColor(runtimes[srv.id]?.latestSample?.memPct || 0),
                  }"
                />
              </div>
            </div>

            <div class="list-metric-col tabular">
              <span>
                {{
                  runtimes[srv.id]?.latestSample?.online
                    ? `${runtimes[srv.id].latestSample!.diskMaxPct.toFixed(0)}%`
                    : '--'
                }}
              </span>
              <div class="bar-track">
                <div
                  class="bar-fill"
                  :style="{
                    width: `${Math.min(100, runtimes[srv.id]?.latestSample?.diskMaxPct || 0)}%`,
                    background: barColor(runtimes[srv.id]?.latestSample?.diskMaxPct || 0),
                  }"
                />
              </div>
            </div>

            <div class="list-net-col mono tabular">
              <template v-if="runtimes[srv.id]?.latestSample?.online">
                <div>
                  ↓{{ formatSpeed(runtimes[srv.id].latestSample!.netRxBps) }} · ↑{{
                    formatSpeed(runtimes[srv.id].latestSample!.netTxBps)
                  }}
                </div>
                <div class="srv-host">
                  {{ formatBytes(runtimes[srv.id].latestSample!.memUsedBytes) }} /
                  {{ formatUptime(runtimes[srv.id].latestSample!.uptimeSec) }}
                </div>
              </template>
              <span v-else class="srv-host">--</span>
            </div>

            <div class="list-actions-col" @click.stop>
              <button
                class="btn btn-sm"
                title="终端"
                @click="emit('open-terminal', srv.id)"
              >
                <Terminal :size="12" />
              </button>
              <button
                class="btn btn-sm"
                title="立即采集"
                @click="emit('refresh-one', srv.id)"
              >
                <RefreshCw :size="12" />
              </button>
              <button
                class="btn btn-primary btn-sm"
                @click="emit('enter-server', srv.id)"
              >
                进入
              </button>
            </div>
          </div>
        </TransitionGroup>
      </div>
    </template>

    <!-- 拖拽中的跟随预览浮层 -->
    <div
      v-if="dragState?.active && draggedServer"
      class="card drag-floating-preview"
      :style="{
        left: `${dragState.originLeft}px`,
        top: `${dragState.originTop}px`,
        width: `${dragState.width}px`,
        height: `${dragState.height}px`,
        transform: `translate3d(${dragState.dx}px, ${dragState.dy}px, 0) scale(1.02)`,
      }"
    >
      <div class="preview-inner">
        <GripVertical :size="15" style="color: var(--accent)" />
        <div class="preview-info">
          <div class="srv-name">{{ draggedServer.name }}</div>
          <div class="srv-host mono">
            {{ draggedServer.username }}@{{ draggedServer.host }}:{{ draggedServer.port }}
          </div>
        </div>
        <span class="badge" :class="statusLabel(runtimes[draggedServer.id]?.status || 'idle').cls">
          {{ statusLabel(runtimes[draggedServer.id]?.status || 'idle').text }}
        </span>
      </div>
    </div>

    <!-- 快捷标签编辑弹窗 -->
    <div v-if="tagModal.open" class="modal-mask" @click.self="tagModal.open = false">
      <div class="card modal-box">
        <div class="modal-head">
          <h3>编辑服务器标签 · {{ tagModal.serverName }}</h3>
          <button class="btn btn-sm" @click="tagModal.open = false">
            <X :size="14" />
          </button>
        </div>
        <div class="modal-body">
          <div class="tag-input-row">
            <input
              v-model="tagModal.draftInput"
              placeholder="输入标签名后按回车添加（如：生产、宝塔、华东）"
              @keydown.enter.prevent="addDraftTag()"
              @keydown.,.prevent="addDraftTag()"
            />
            <button class="btn" type="button" @click="addDraftTag()">添加</button>
          </div>
          <div class="draft-tags-box">
            <span v-if="tagModal.tags.length === 0" class="srv-host">暂无标签，请在上方添加</span>
            <span v-for="t in tagModal.tags" :key="t" class="tag-pill tag-pill-edit">
              {{ t }}
              <button type="button" class="tag-rm-btn" @click="removeDraftTag(t)">
                <X :size="10" />
              </button>
            </span>
          </div>
          <div v-if="allTags.length > 0" class="suggest-tags">
            <div class="srv-host" style="margin-bottom: 6px">已有常用标签（点击快速选用）：</div>
            <div class="tag-filter-list">
              <button
                v-for="item in allTags"
                :key="item.name"
                type="button"
                class="tag-chip"
                :class="{ active: tagModal.tags.includes(item.name) }"
                @click="addDraftTag(item.name)"
              >
                + {{ item.name }}
              </button>
            </div>
          </div>
        </div>
        <div class="modal-foot">
          <button class="btn" @click="tagModal.open = false">取消</button>
          <button class="btn btn-primary" @click="saveTagModal">保存标签</button>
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
.dash-notice {
  padding: 8px 12px;
  border-color: rgba(63, 185, 80, 0.35);
  background: var(--ok-soft);
  color: var(--ok);
  font-size: 12.5px;
}
.visually-hidden {
  position: absolute;
  width: 1px;
  height: 1px;
  overflow: hidden;
  clip-path: inset(50%);
  white-space: nowrap;
}
.dash-page {
  display: flex;
  flex-direction: column;
  gap: 14px;
  min-height: 100%;
}
.kpi-grid {
  display: grid;
  grid-template-columns: repeat(4, 1fr);
  gap: 12px;
}
.kpi-item {
  padding: 14px 16px;
}
.kpi-label {
  font-size: 12px;
  color: var(--text-secondary);
}
.kpi-val {
  font-size: 24px;
  font-weight: 700;
  margin-top: 4px;
}
.empty-box,
.empty-filter {
  padding: 44px 24px;
  display: flex;
  flex-direction: column;
  align-items: center;
  text-align: center;
  gap: 10px;
}
.empty-title {
  font-size: 16px;
  font-weight: 600;
}
.empty-desc {
  max-width: 480px;
  color: var(--text-secondary);
}
.control-bar {
  padding: 10px 14px;
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 12px;
  flex-wrap: wrap;
}
.control-left,
.control-right {
  display: flex;
  align-items: center;
  gap: 10px;
  flex-wrap: wrap;
}
.search-box {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 0 10px;
  background: var(--bg-canvas);
  border: 1px solid var(--border-subtle);
  border-radius: var(--radius-sm);
  min-width: 240px;
}
.search-box input {
  border: none;
  background: transparent;
  padding: 6px 2px;
  flex: 1;
}
.clear-btn {
  border: none;
  background: transparent;
  color: var(--text-muted);
  padding: 2px;
  display: inline-flex;
  align-items: center;
}
.clear-btn:hover {
  color: var(--text-primary);
}
.seg-group {
  display: inline-flex;
  background: var(--bg-canvas);
  border: 1px solid var(--border-subtle);
  border-radius: var(--radius-sm);
  padding: 2px;
  gap: 2px;
}
.seg-btn {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding: 5px 10px;
  border: none;
  border-radius: 4px;
  background: transparent;
  color: var(--text-secondary);
  font-size: 12px;
  font-weight: 500;
  transition: background 150ms ease, color 150ms ease;
}
.seg-btn:hover {
  color: var(--text-primary);
}
.seg-btn.active {
  background: var(--accent-soft);
  color: var(--accent);
}
.drag-hint {
  font-size: 11.5px;
  color: var(--text-muted);
}
.tag-filter-bar {
  padding: 9px 14px;
  display: flex;
  align-items: center;
  gap: 10px;
  flex-wrap: wrap;
}
.tag-filter-label {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: 12px;
  font-weight: 600;
  color: var(--text-secondary);
}
.tag-filter-list {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.tag-chip {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding: 3px 9px;
  border-radius: 999px;
  border: 1px solid var(--border-subtle);
  background: var(--bg-elevated);
  color: var(--text-secondary);
  font-size: 11.5px;
  transition: background 150ms ease, border-color 150ms ease, color 150ms ease;
}
.tag-chip:hover {
  border-color: var(--border-strong);
  color: var(--text-primary);
}
.tag-chip.active {
  background: var(--accent-soft);
  border-color: rgba(47, 129, 247, 0.45);
  color: var(--accent);
}
.tag-cnt {
  font-size: 10.5px;
  opacity: 0.75;
}

/* 卡片网格 */
.cards-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(330px, 1fr));
  gap: 12px;
  position: relative;
}
.srv-card {
  padding: 14px 16px;
  display: flex;
  flex-direction: column;
  gap: 11px;
  cursor: pointer;
  transition: border-color 160ms ease, background 160ms ease, box-shadow 160ms ease;
}
.srv-card:hover {
  border-color: rgba(47, 129, 247, 0.45);
  background: var(--bg-elevated);
}
.srv-card-head {
  display: flex;
  justify-content: space-between;
  align-items: flex-start;
  gap: 10px;
}
.srv-card-title-wrap {
  display: flex;
  align-items: flex-start;
  gap: 8px;
  min-width: 0;
  flex: 1;
}
.srv-title-meta {
  min-width: 0;
  flex: 1;
}
.srv-name-row {
  display: flex;
  align-items: center;
  gap: 7px;
  flex-wrap: wrap;
}
.srv-name {
  font-weight: 600;
  font-size: 14px;
  color: var(--text-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.srv-host {
  font-size: 11.5px;
  color: var(--text-secondary);
  margin-top: 2px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.enter-btn {
  flex-shrink: 0;
}
.srv-tags-row {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
  min-height: 22px;
}
.tag-pill {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding: 1px 8px;
  border-radius: 999px;
  font-size: 11px;
  color: var(--accent);
  background: var(--accent-soft);
  border: 1px solid rgba(47, 129, 247, 0.25);
}
.tag-add-btn {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  padding: 1px 7px;
  border-radius: 999px;
  border: 1px dashed var(--border-strong);
  background: transparent;
  color: var(--text-muted);
  font-size: 11px;
  transition: color 150ms ease, border-color 150ms ease;
}
.tag-add-btn:hover {
  color: var(--text-primary);
  border-color: var(--accent);
}
.card-err-box {
  padding: 7px 10px;
  border-radius: var(--radius-sm);
  border: 1px solid rgba(248, 81, 73, 0.4);
  background: rgba(248, 81, 73, 0.08);
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 8px;
}
.card-err-text {
  display: flex;
  align-items: center;
  gap: 6px;
  color: var(--danger);
  font-size: 11.5px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.metrics-bars {
  display: grid;
  grid-template-columns: repeat(3, 1fr);
  gap: 10px;
}
.metric-line {
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.metric-label {
  display: flex;
  justify-content: space-between;
  font-size: 11.5px;
  color: var(--text-secondary);
}
.bar-track {
  height: 6px;
  background: var(--bg-hover);
  border-radius: 999px;
  overflow: hidden;
}
.bar-fill {
  height: 100%;
  border-radius: 999px;
  transition: width 260ms ease;
}
.srv-card-foot {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 8px;
  padding-top: 8px;
  border-top: 1px solid var(--border-subtle);
}
.net-mini {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 11.5px;
  color: var(--text-secondary);
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.quick-btns {
  display: flex;
  gap: 5px;
  flex-shrink: 0;
}

/* 列表视图 */
.list-wrap {
  overflow: hidden;
}
.list-head-row,
.srv-list-row {
  display: grid;
  grid-template-columns: 28px minmax(170px, 1.4fr) minmax(110px, 1fr) 88px 72px 72px 72px minmax(140px, 1fr) 128px;
  align-items: center;
  gap: 10px;
  padding: 10px 14px;
}
.list-head-row {
  font-size: 11.5px;
  font-weight: 600;
  color: var(--text-secondary);
  background: var(--bg-elevated);
  border-bottom: 1px solid var(--border-subtle);
}
.list-body {
  display: flex;
  flex-direction: column;
  position: relative;
}
.srv-list-row {
  border-bottom: 1px solid var(--border-subtle);
  cursor: pointer;
  transition: background 150ms ease;
}
.srv-list-row:last-child {
  border-bottom: none;
}
.srv-list-row:hover {
  background: var(--bg-hover);
}
.list-name-col,
.list-net-col {
  min-width: 0;
}
.list-tags-col {
  display: flex;
  align-items: center;
  gap: 4px;
  flex-wrap: wrap;
}
.list-metric-col {
  display: flex;
  flex-direction: column;
  gap: 4px;
  font-size: 12px;
}
.list-net-col {
  font-size: 11.5px;
}
.list-actions-col {
  display: flex;
  justify-content: flex-end;
  gap: 5px;
}

/* 拖拽手柄与 FLIP 动画 */
.drag-handle {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 24px;
  height: 26px;
  padding: 0;
  border: 1px solid transparent;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--text-muted);
  cursor: grab;
  touch-action: none;
  -webkit-user-select: none;
  user-select: none;
  flex-shrink: 0;
  transition: color 150ms ease, background 150ms ease;
}
.drag-handle:hover:not(:disabled),
.drag-handle:focus-visible:not(:disabled) {
  color: var(--text-primary);
  background: var(--bg-hover);
}
.drag-handle:disabled {
  opacity: 0.35;
  cursor: not-allowed;
}
.is-drag-placeholder {
  opacity: 0.28;
  border: 1.5px dashed var(--accent) !important;
  background: var(--accent-soft) !important;
}
.drag-floating-preview {
  position: fixed;
  z-index: 900;
  pointer-events: none;
  margin: 0;
  padding: 12px 14px;
  border-color: var(--accent);
  background: var(--bg-elevated);
  box-shadow: 0 18px 40px rgba(0, 0, 0, 0.45);
  display: flex;
  align-items: center;
  will-change: transform;
}
.preview-inner {
  display: flex;
  align-items: center;
  gap: 10px;
  width: 100%;
}
.preview-info {
  flex: 1;
  min-width: 0;
}

/* Vue TransitionGroup FLIP 位移动效 */
.srv-reorder-move {
  transition: transform 240ms cubic-bezier(0.22, 1, 0.36, 1);
}

@media (prefers-reduced-motion: reduce) {
  .srv-reorder-move {
    transition: none;
  }
  .drag-floating-preview {
    transform: none !important;
  }
}

/* 标签编辑弹窗 */
.modal-mask {
  position: fixed;
  inset: 0;
  background: rgba(0, 0, 0, 0.55);
  display: flex;
  align-items: center;
  justify-content: center;
  z-index: 800;
  padding: 16px;
}
.modal-box {
  width: 100%;
  max-width: 460px;
  padding: 16px 18px;
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.modal-head {
  display: flex;
  justify-content: space-between;
  align-items: center;
}
.modal-head h3 {
  margin: 0;
  font-size: 15px;
}
.modal-body {
  display: flex;
  flex-direction: column;
  gap: 10px;
}
.tag-input-row {
  display: flex;
  gap: 8px;
}
.tag-input-row input {
  flex: 1;
}
.draft-tags-box {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  min-height: 30px;
  padding: 8px;
  border-radius: var(--radius-sm);
  background: var(--bg-canvas);
  border: 1px solid var(--border-subtle);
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
  opacity: 0.75;
}
.tag-rm-btn:hover {
  opacity: 1;
}
.modal-foot {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
  padding-top: 6px;
  border-top: 1px solid var(--border-subtle);
}
</style>

<style>
body.is-reordering-servers,
body.is-reordering-servers * {
  cursor: grabbing !important;
  user-select: none !important;
  -webkit-user-select: none !important;
}
</style>
