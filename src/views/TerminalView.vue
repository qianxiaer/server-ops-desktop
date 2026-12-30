<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue'
import { Terminal } from '@xterm/xterm'
import { FitAddon } from '@xterm/addon-fit'
import '@xterm/xterm/css/xterm.css'
import { readText, writeText } from '@tauri-apps/plugin-clipboard-manager'
import {
  ClipboardPaste,
  Copy,
  Eraser,
  Minus,
  Plus,
  RefreshCw,
  RotateCcw,
  Terminal as TerminalIcon,
  X,
  Zap,
} from 'lucide-vue-next'
import type { QuickCommand, ServerConfig } from '../api/tauri'
import { api, isTauriEnv, subscribeTerminalEvents } from '../api/tauri'
import ContextMenu, { type ContextMenuItem } from '../components/ContextMenu.vue'
import { copyToClipboard } from '../utils/clipboard'

const props = defineProps<{
  servers: ServerConfig[]
  visible: boolean
  lockedServerId?: number | null
}>()

interface TermTab {
  tabId: string
  sessionId: string | null
  serverId: number
  serverName: string
  host: string
  username: string
  title: string
  status: 'connecting' | 'connected' | 'closed' | 'error'
  errorMsg: string
  initialDir?: string
  initialCommand?: string
}

interface TermInstance {
  term: Terminal
  fitAddon: FitAddon
  el: HTMLElement
  observer: ResizeObserver
  lastCols: number
  lastRows: number
}

const tabs = ref<TermTab[]>([])
const activeTabId = ref<string | null>(null)
const selectedServerId = ref<number | null>(null)
const fontSize = ref(14)
const copySelectAuto = ref(false)
const quickCommands = ref<QuickCommand[]>([])
const selectedQuickCmdId = ref<number | ''>('')
const quickExecMode = ref<'paste' | 'run'>('paste')
const toastMsg = ref('')
const skipMultilineConfirm = ref(false)

const pasteModal = ref<{
  open: boolean
  tabId: string
  text: string
  lineCount: number
  dontAskSession: boolean
}>({
  open: false,
  tabId: '',
  text: '',
  lineCount: 1,
  dontAskSession: false,
})

const instances = new Map<string, TermInstance>()
const containerRefs = new Map<string, HTMLElement>()
let unlisteners: Array<() => void> = []
let tabSeq = 1
let toastTimer: number | null = null
let resizeTimer: number | null = null

const visibleTabs = computed(() =>
  props.lockedServerId ? tabs.value.filter((t) => t.serverId === props.lockedServerId) : tabs.value
)
const activeTab = computed(() => visibleTabs.value.find((t) => t.tabId === activeTabId.value) ?? null)

watch(
  () => [props.servers, props.lockedServerId] as const,
  ([list, locked]) => {
    if (locked && list.some((s) => s.id === locked)) {
      selectedServerId.value = locked
      const matching = tabs.value.filter((t) => t.serverId === locked)
      if (matching.length > 0) {
        if (!matching.some((t) => t.tabId === activeTabId.value)) {
          activeTabId.value = matching[matching.length - 1].tabId
        }
      } else {
        activeTabId.value = null
      }
      return
    }
    if (list.length > 0 && (!selectedServerId.value || !list.some((s) => s.id === selectedServerId.value))) {
      selectedServerId.value = list[0].id
    }
  },
  { immediate: true }
)

watch(
  () => props.visible,
  (isVis) => {
    if (isVis && activeTabId.value) {
      nextTick(() => {
        fitActiveTerminal()
        instances.get(activeTabId.value!)?.term.focus()
      })
    }
  }
)

watch(activeTabId, (id) => {
  if (!id || !props.visible) return
  nextTick(() => {
    fitActiveTerminal()
    instances.get(id)?.term.focus()
  })
})

function showToast(msg: string) {
  toastMsg.value = msg
  if (toastTimer) window.clearTimeout(toastTimer)
  toastTimer = window.setTimeout(() => {
    toastMsg.value = ''
  }, 2200)
}

function setContainerRef(tabId: string, el: unknown) {
  if (el instanceof HTMLElement) {
    containerRefs.set(tabId, el)
  } else {
    containerRefs.delete(tabId)
  }
}

function base64ToUint8Array(b64: string): Uint8Array {
  const bin = atob(b64)
  const len = bin.length
  const bytes = new Uint8Array(len)
  for (let i = 0; i < len; i++) {
    bytes[i] = bin.charCodeAt(i)
  }
  return bytes
}

async function readClipboardSafe(): Promise<string> {
  if (isTauriEnv()) {
    try {
      const txt = await readText()
      if (typeof txt === 'string') return txt
    } catch {
      // fall through
    }
  }
  if (navigator.clipboard?.readText) {
    return await navigator.clipboard.readText()
  }
  throw new Error('当前环境无法读取系统剪贴板')
}

async function writeClipboardSafe(text: string): Promise<void> {
  if (!text) return
  if (isTauriEnv()) {
    try {
      await writeText(text)
      return
    } catch {
      // fall through
    }
  }
  if (navigator.clipboard?.writeText) {
    await navigator.clipboard.writeText(text)
    return
  }
  throw new Error('当前环境无法写入系统剪贴板')
}

function normalizePasteText(raw: string): string {
  return raw.replace(/\r\n/g, '\n')
}

function sendPasteNow(tabId: string, text: string) {
  const inst = instances.get(tabId)
  const tab = tabs.value.find((t) => t.tabId === tabId)
  if (!inst || !tab || tab.status !== 'connected') {
    showToast('当前终端未连接，无法粘贴')
    return
  }
  if (!text) return
  inst.term.paste(text)
  inst.term.focus()
}

function processPasteText(tabId: string, rawText: string) {
  const normalized = normalizePasteText(rawText)
  if (!normalized) {
    showToast('剪贴板为空或无纯文本')
    return
  }
  const tab = tabs.value.find((t) => t.tabId === tabId)
  if (!tab || tab.status !== 'connected') {
    showToast('请先等待终端连接成功后再粘贴')
    return
  }

  const hasLineBreak = normalized.includes('\n') || normalized.includes('\r')
  if (hasLineBreak && !skipMultilineConfirm.value) {
    const lines = normalized.split(/\r?\n/)
    pasteModal.value = {
      open: true,
      tabId,
      text: normalized,
      lineCount: lines.length,
      dontAskSession: false,
    }
    return
  }

  sendPasteNow(tabId, normalized)
}

async function handlePasteClick(tabId?: string) {
  const targetId = tabId || activeTabId.value
  if (!targetId) return
  try {
    const text = await readClipboardSafe()
    processPasteText(targetId, text)
  } catch (err) {
    showToast(err instanceof Error ? err.message : '读取剪贴板失败')
  }
}

async function handleCopySelection(tabId?: string) {
  const targetId = tabId || activeTabId.value
  if (!targetId) return
  const inst = instances.get(targetId)
  if (!inst) return
  const sel = inst.term.getSelection()
  if (!sel) {
    showToast('请先在终端中鼠标划选要复制的文本')
    return
  }
  try {
    await writeClipboardSafe(sel)
    inst.term.clearSelection()
    showToast('已复制选中内容')
  } catch (err) {
    showToast(err instanceof Error ? err.message : '复制失败')
  }
}

function confirmPasteModal(stripTrailingEnter: boolean) {
  const m = pasteModal.value
  if (m.dontAskSession) {
    skipMultilineConfirm.value = true
  }
  let payload = normalizePasteText(m.text)
  if (stripTrailingEnter) {
    payload = payload.replace(/[\r\n]+$/, '')
  }
  pasteModal.value.open = false
  if (payload) {
    sendPasteNow(m.tabId, payload)
  }
}

function handleNativePaste(tabId: string, ev: ClipboardEvent) {
  const text = ev.clipboardData?.getData('text') ?? ''
  if (text) {
    processPasteText(tabId, text)
  } else {
    void handlePasteClick(tabId)
  }
}

async function handleContextMenu(tabId: string) {
  const inst = instances.get(tabId)
  if (!inst) return
  if (inst.term.hasSelection()) {
    await handleCopySelection(tabId)
    inst.term.focus()
  } else {
    await handlePasteClick(tabId)
  }
}

function createTerminalInstance(tab: TermTab) {
  const el = containerRefs.get(tab.tabId)
  if (!el) return

  const term = new Terminal({
    fontSize: fontSize.value,
    fontFamily: '"Cascadia Code", "JetBrains Mono", Consolas, "Microsoft YaHei", monospace',
    cursorBlink: true,
    cursorStyle: 'block',
    scrollback: 5000,
    convertEol: false,
    allowProposedApi: false,
    theme: {
      background: '#0d1117',
      foreground: '#e6edf3',
      cursor: '#2f81f7',
      cursorAccent: '#0d1117',
      selectionBackground: 'rgba(47, 129, 247, 0.35)',
      black: '#484f58',
      red: '#ff7b72',
      green: '#3fb950',
      yellow: '#d29922',
      blue: '#58a6ff',
      magenta: '#bc8cff',
      cyan: '#39c5cf',
      white: '#b1bac4',
      brightBlack: '#6e7681',
      brightRed: '#ffa198',
      brightGreen: '#56d364',
      brightYellow: '#e3b341',
      brightBlue: '#79c0ff',
      brightMagenta: '#d2a8ff',
      brightCyan: '#56d4dd',
      brightWhite: '#f0f6fc',
    },
  })

  const fitAddon = new FitAddon()
  term.loadAddon(fitAddon)
  term.open(el)

  // Ctrl+V / Ctrl+Shift+V 粘贴；智能 Ctrl+C（有选中则复制，无选中发送 ^C 中断）
  term.attachCustomKeyEventHandler((ev: KeyboardEvent) => {
    if (ev.type !== 'keydown') return true
    const key = ev.key.toLowerCase()

    if ((ev.ctrlKey || ev.metaKey) && key === 'v') {
      ev.preventDefault()
      void handlePasteClick(tab.tabId)
      return false
    }

    if ((ev.ctrlKey || ev.metaKey) && key === 'c') {
      if (ev.shiftKey || term.hasSelection()) {
        ev.preventDefault()
        void handleCopySelection(tab.tabId)
        return false
      }
      return true
    }

    return true
  })

  term.onData((data) => {
    const current = tabs.value.find((t) => t.tabId === tab.tabId)
    if (!current?.sessionId || current.status !== 'connected') return
    void api.termWrite(current.sessionId, data).catch(() => {
      // ignore closed write race
    })
  })

  term.onSelectionChange(() => {
    if (!copySelectAuto.value) return
    const sel = term.getSelection()
    if (sel) {
      void writeClipboardSafe(sel).then(() => showToast('选中已自动复制')).catch(() => {})
    }
  })

  const observer = new ResizeObserver(() => {
    if (resizeTimer) window.clearTimeout(resizeTimer)
    resizeTimer = window.setTimeout(() => {
      if (props.visible && activeTabId.value === tab.tabId) {
        fitSingleInstance(tab.tabId)
      }
    }, 60)
  })
  observer.observe(el)

  instances.set(tab.tabId, {
    term,
    fitAddon,
    el,
    observer,
    lastCols: 0,
    lastRows: 0,
  })
}

function fitSingleInstance(tabId: string) {
  const inst = instances.get(tabId)
  if (!inst) return
  if (inst.el.clientWidth < 40 || inst.el.clientHeight < 40) return
  try {
    inst.fitAddon.fit()
  } catch {
    return
  }
  const cols = inst.term.cols
  const rows = inst.term.rows
  if (cols !== inst.lastCols || rows !== inst.lastRows) {
    inst.lastCols = cols
    inst.lastRows = rows
    const tab = tabs.value.find((t) => t.tabId === tabId)
    if (tab?.sessionId && tab.status === 'connected') {
      void api.termResize(tab.sessionId, cols, rows).catch(() => {})
    }
  }
}

function fitActiveTerminal() {
  if (!activeTabId.value) return
  fitSingleInstance(activeTabId.value)
}

async function connectTabSession(tab: TermTab) {
  const inst = instances.get(tab.tabId)
  if (!inst) return

  if (tab.sessionId) {
    try {
      await api.termClose(tab.sessionId)
    } catch {
      // ignore
    }
    tab.sessionId = null
  }

  tab.status = 'connecting'
  tab.errorMsg = ''
  fitSingleInstance(tab.tabId)

  const cols = Math.max(inst.term.cols || 100, 40)
  const rows = Math.max(inst.term.rows || 30, 12)
  inst.term.writeln(`\x1b[38;5;39m[ServerOps]\x1b[0m 正在连接 ${tab.username}@${tab.host}...`)

  try {
    const res = await api.termOpen(tab.serverId, cols, rows, tab.initialDir ?? null)
    // 检查用户是否在连接期间关闭了该标签
    if (!tabs.value.some((t) => t.tabId === tab.tabId)) {
      void api.termClose(res.sessionId)
      return
    }
    tab.sessionId = res.sessionId
    tab.status = 'connected'
    inst.lastCols = cols
    inst.lastRows = rows
    if (tab.initialCommand) {
      void api.termWrite(res.sessionId, `${tab.initialCommand}\r`).catch(() => {})
    }
    nextTick(() => {
      fitSingleInstance(tab.tabId)
      inst.term.focus()
    })
  } catch (err) {
    const msg = err instanceof Error ? err.message : String(err)
    tab.status = 'error'
    tab.errorMsg = msg
    inst.term.writeln(`\r\n\x1b[31m[连接失败] ${msg}\x1b[0m`)
  }
}

async function openTabForServer(
  serverId: number,
  initialDir?: string,
  options?: { command?: string; title?: string }
) {
  const srv = props.servers.find((s) => s.id === serverId)
  if (!srv) {
    showToast('未找到目标服务器配置')
    return
  }
  selectedServerId.value = serverId

  const seq = tabSeq++
  const sameCount = tabs.value.filter((t) => t.serverId === serverId).length
  const suffix = sameCount > 0 ? ` #${sameCount + 1}` : ''
  const tab: TermTab = {
    tabId: `tab-${seq}`,
    sessionId: null,
    serverId: srv.id,
    serverName: srv.name,
    host: srv.host,
    username: srv.username,
    title: options?.title ? `${srv.name} · ${options.title}` : `${srv.name}${suffix}`,
    status: 'connecting',
    errorMsg: '',
    initialDir,
    initialCommand: options?.command,
  }

  tabs.value.push(tab)
  activeTabId.value = tab.tabId

  await nextTick()
  createTerminalInstance(tab)
  await connectTabSession(tab)
}

async function closeTab(tabId: string) {
  const idx = tabs.value.findIndex((t) => t.tabId === tabId)
  if (idx === -1) return
  const tab = tabs.value[idx]

  if (tab.sessionId) {
    const sid = tab.sessionId
    tab.sessionId = null
    void api.termClose(sid).catch(() => {})
  }

  const inst = instances.get(tabId)
  if (inst) {
    inst.observer.disconnect()
    inst.term.dispose()
    instances.delete(tabId)
  }

  tabs.value.splice(idx, 1)
  if (activeTabId.value === tabId) {
    const next = tabs.value[idx] || tabs.value[idx - 1] || null
    activeTabId.value = next ? next.tabId : null
  }
}

function closeOtherTabs(keepTabId: string) {
  const toClose = visibleTabs.value.filter((t) => t.tabId !== keepTabId).map((t) => t.tabId)
  for (const id of toClose) {
    closeTab(id)
  }
  activeTabId.value = keepTabId
}

function closeAllVisibleTabs() {
  const toClose = visibleTabs.value.map((t) => t.tabId)
  for (const id of toClose) {
    closeTab(id)
  }
}

const tabCtxMenu = ref<{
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

function openTabMenu(tab: TermTab, ev: MouseEvent) {
  const addr = `${tab.username}@${tab.host}`
  const hasOthers = visibleTabs.value.length > 1
  tabCtxMenu.value = {
    open: true,
    x: ev.clientX,
    y: ev.clientY,
    title: tab.title,
    subtitle: addr,
    items: [
      {
        label: '新建同服终端',
        icon: Plus,
        action: () => void openTabForServer(tab.serverId),
      },
      {
        label: '重新建立 Shell',
        icon: RotateCcw,
        disabled: tab.status === 'connecting',
        action: () => void connectTabSession(tab),
      },
      {
        label: '清空屏幕',
        icon: Eraser,
        action: () => {
          activeTabId.value = tab.tabId
          clearTerminal()
        },
      },
      { divider: true },
      {
        label: '复制主机连接串',
        icon: Copy,
        action: async () => {
          const ok = await copyToClipboard(addr)
          showToast(ok ? `已复制：${addr}` : '复制失败')
        },
      },
      { divider: true },
      {
        label: '关闭当前标签',
        icon: X,
        action: () => closeTab(tab.tabId),
      },
      {
        label: '关闭其他标签',
        disabled: !hasOthers,
        action: () => closeOtherTabs(tab.tabId),
      },
      {
        label: '关闭全部标签',
        danger: true,
        action: () => closeAllVisibleTabs(),
      },
    ],
  }
}

function clearTerminal() {
  if (!activeTabId.value) return
  const inst = instances.get(activeTabId.value)
  if (!inst) return
  inst.term.clear()
  inst.term.focus()
}

function adjustFontSize(delta: number) {
  const next = Math.min(20, Math.max(11, fontSize.value + delta))
  if (next === fontSize.value) return
  fontSize.value = next
  for (const [tabId, inst] of instances.entries()) {
    inst.term.options.fontSize = next
    if (tabId === activeTabId.value) {
      fitSingleInstance(tabId)
    }
  }
}

async function loadQuickCmds() {
  if (!isTauriEnv()) return
  try {
    quickCommands.value = await api.listQuickCommands()
  } catch {
    // ignore
  }
}

function applyQuickCommand() {
  if (!selectedQuickCmdId.value || !activeTabId.value) return
  const cmd = quickCommands.value.find((c) => c.id === selectedQuickCmdId.value)
  if (!cmd) return
  const tab = tabs.value.find((t) => t.tabId === activeTabId.value)
  if (!tab || tab.status !== 'connected') {
    showToast('当前终端未连接')
    return
  }
  const inst = instances.get(tab.tabId)
  if (!inst) return

  if (quickExecMode.value === 'run' && cmd.requireConfirm) {
    pasteModal.value = {
      open: true,
      tabId: tab.tabId,
      text: `${cmd.command}\n`,
      lineCount: 1,
      dontAskSession: false,
    }
    return
  }

  if (quickExecMode.value === 'run') {
    inst.term.paste(`${cmd.command}\r`)
  } else {
    inst.term.paste(cmd.command)
  }
  inst.term.focus()
}

onMounted(async () => {
  await loadQuickCmds()
  unlisteners = await subscribeTerminalEvents(
    (ev) => {
      const tab = tabs.value.find((t) => t.sessionId === ev.sessionId)
      if (!tab) return
      const inst = instances.get(tab.tabId)
      if (!inst) return
      try {
        const bytes = base64ToUint8Array(ev.dataB64)
        inst.term.write(bytes)
      } catch {
        // ignore decode glitch
      }
    },
    (ev) => {
      const tab = tabs.value.find((t) => t.sessionId === ev.sessionId)
      if (!tab) return
      tab.status = 'closed'
      tab.errorMsg = ev.reason
      tab.sessionId = null
      const inst = instances.get(tab.tabId)
      inst?.term.writeln(`\r\n\x1b[33m[会话结束] ${ev.reason}\x1b[0m`)
    }
  )
})

onUnmounted(() => {
  if (toastTimer) window.clearTimeout(toastTimer)
  if (resizeTimer) window.clearTimeout(resizeTimer)
  for (const fn of unlisteners) fn()
  for (const tab of tabs.value) {
    if (tab.sessionId) {
      void api.termClose(tab.sessionId).catch(() => {})
    }
  }
  for (const inst of instances.values()) {
    inst.observer.disconnect()
    inst.term.dispose()
  }
  instances.clear()
})

defineExpose({
  openTabForServer,
})
</script>

<template>
  <div class="term-page">
    <!-- 顶部工具条 -->
    <div class="card term-toolbar">
      <div class="toolbar-left">
        <select v-if="!lockedServerId" v-model="selectedServerId" class="server-select" title="选择要打开终端的服务器">
          <option v-if="servers.length === 0" :value="null">暂无服务器节点</option>
          <option v-for="s in servers" :key="s.id" :value="s.id">{{ s.name }} ({{ s.host }})</option>
        </select>
        <button
          class="btn btn-primary btn-sm"
          :disabled="!selectedServerId"
          @click="selectedServerId && openTabForServer(selectedServerId)"
        >
          <Plus :size="13" /> 新建终端
        </button>
      </div>

      <div class="toolbar-mid">
        <button
          class="btn btn-sm"
          :disabled="!activeTab || activeTab.status !== 'connected'"
          title="粘贴系统剪贴板中的命令 (Ctrl+V / 右键)"
          @click="handlePasteClick()"
        >
          <ClipboardPaste :size="13" /> 粘贴命令
        </button>
        <button
          class="btn btn-sm"
          :disabled="!activeTab"
          title="复制当前选中文本 (Ctrl+Shift+C)"
          @click="handleCopySelection()"
        >
          <Copy :size="13" /> 复制
        </button>
        <button class="btn btn-sm" :disabled="!activeTab" title="清空当前屏幕" @click="clearTerminal">
          <Eraser :size="13" /> 清屏
        </button>
        <button
          class="btn btn-sm"
          :disabled="!activeTab || activeTab.status === 'connecting'"
          title="重新连接当前终端会话"
          @click="activeTab && connectTabSession(activeTab)"
        >
          <RotateCcw :size="13" /> 重连
        </button>

        <div class="font-ctrl" title="调整终端字号">
          <button class="icon-btn" @click="adjustFontSize(-1)"><Minus :size="12" /></button>
          <span class="tabular mono">{{ fontSize }}px</span>
          <button class="icon-btn" @click="adjustFontSize(1)"><Plus :size="12" /></button>
        </div>

        <label class="auto-copy-toggle" title="鼠标划选文本后自动写入剪贴板">
          <input v-model="copySelectAuto" type="checkbox" />
          <span>划选复制</span>
        </label>
      </div>

      <div class="toolbar-right">
        <select v-model="selectedQuickCmdId" class="quick-select" title="从运维常用命令库插入">
          <option value="">快捷命令...</option>
          <option v-for="c in quickCommands" :key="c.id" :value="c.id">
            [{{ c.category }}] {{ c.name }}
          </option>
        </select>
        <select v-model="quickExecMode" class="mode-select" title="插入方式">
          <option value="paste">仅输入</option>
          <option value="run">回车执行</option>
        </select>
        <button
          class="btn btn-sm"
          :disabled="!selectedQuickCmdId || !activeTab || activeTab.status !== 'connected'"
          @click="applyQuickCommand"
        >
          <Zap :size="13" /> 发送
        </button>
        <button class="icon-btn" title="刷新快捷命令列表" @click="loadQuickCmds">
          <RefreshCw :size="13" />
        </button>
      </div>
    </div>

    <!-- 多标签页切换条 -->
    <div v-if="visibleTabs.length > 0" class="tab-strip">
      <div
        v-for="tab in visibleTabs"
        :key="tab.tabId"
        class="term-tab"
        :class="{ active: tab.tabId === activeTabId }"
        @click="activeTabId = tab.tabId"
        @contextmenu.prevent.stop="openTabMenu(tab, $event)"
      >
        <span
          class="status-dot"
          :class="{
            ok: tab.status === 'connected',
            warn: tab.status === 'connecting',
            bad: tab.status === 'error' || tab.status === 'closed',
          }"
        />
        <span class="tab-title">{{ tab.title }}</span>
        <span class="tab-host mono">{{ tab.host }}</span>
        <button
          class="tab-close"
          title="关闭终端标签"
          @click.stop="closeTab(tab.tabId)"
        >
          <X :size="12" />
        </button>
      </div>
      <div class="strip-hint">
        快捷键：Ctrl+V / Ctrl+Shift+V 粘贴 · 有选区时 Ctrl+C 复制，无选区发送 ^C · 右键智能复制/粘贴
      </div>
    </div>

    <!-- 终端工作区 -->
    <div class="term-stage card">
      <div v-if="toastMsg" class="toast-pill">{{ toastMsg }}</div>

      <div v-if="visibleTabs.length === 0" class="empty-stage">
        <TerminalIcon :size="36" style="color: var(--accent); opacity: 0.9" />
        <h3>交互式 SSH 终端</h3>
        <p class="empty-sub">
          复用已有 SSH 长连接打开全功能 PTY，支持 vim/htop/tail、智能 Ctrl+C/V 与右键粘贴、多行命令安全防误触。
        </p>
        <div v-if="lockedServerId" style="margin-top: 4px">
          <button class="btn btn-primary" @click="openTabForServer(lockedServerId)">
            <Plus :size="14" /> 开启当前服务器终端
          </button>
        </div>
        <div v-else-if="servers.length > 0" class="quick-server-grid">
          <button
            v-for="srv in servers"
            :key="srv.id"
            class="quick-server-card"
            @click="openTabForServer(srv.id)"
          >
            <div class="qs-name">{{ srv.name }}</div>
            <div class="qs-host mono">{{ srv.username }}@{{ srv.host }}:{{ srv.port }}</div>
          </button>
        </div>
        <div v-else class="empty-sub" style="color: var(--warn)">
          请先在「服务器配置」中添加至少一台服务器节点。
        </div>
      </div>

      <div
        v-for="tab in tabs"
        v-show="tab.tabId === activeTabId && (!lockedServerId || tab.serverId === lockedServerId)"
        :key="tab.tabId"
        class="term-viewport-wrap"
      >
        <div v-if="tab.status === 'closed' || tab.status === 'error'" class="reconnect-bar">
          <span>{{ tab.errorMsg || '会话已断开' }}</span>
          <button class="btn btn-primary btn-sm" @click="connectTabSession(tab)">
            <RotateCcw :size="12" /> 重新建立 Shell
          </button>
        </div>
        <div
          :ref="(el) => setContainerRef(tab.tabId, el)"
          class="xterm-host"
          @contextmenu.prevent="handleContextMenu(tab.tabId)"
          @paste.prevent.stop="handleNativePaste(tab.tabId, $event)"
        />
      </div>
    </div>

    <!-- 多行命令粘贴确认弹窗 -->
    <div v-if="pasteModal.open" class="modal-backdrop" @click.self="pasteModal.open = false">
      <div class="card modal-card">
        <div class="modal-head">
          <h3>确认粘贴多行命令</h3>
          <span class="badge badge-warn tabular">共 {{ pasteModal.lineCount }} 行</span>
        </div>
        <p class="modal-desc">
          检测到剪贴板包含换行符，直接粘贴可能触发远端连续执行。可在下方核对或修改后再写入终端：
        </p>
        <textarea v-model="pasteModal.text" class="mono modal-textarea" rows="8" spellcheck="false" />
        <label class="modal-check">
          <input v-model="pasteModal.dontAskSession" type="checkbox" />
          <span>本次软件运行期间不再提示（直接按 Bracketed Paste 粘贴）</span>
        </label>
        <div class="modal-actions">
          <button class="btn btn-sm" @click="pasteModal.open = false">取消</button>
          <button class="btn btn-sm" @click="confirmPasteModal(true)">去掉末尾回车粘贴</button>
          <button class="btn btn-primary btn-sm" @click="confirmPasteModal(false)">按原样粘贴</button>
        </div>
      </div>
    </div>

    <ContextMenu
      :open="tabCtxMenu.open"
      :x="tabCtxMenu.x"
      :y="tabCtxMenu.y"
      :title="tabCtxMenu.title"
      :subtitle="tabCtxMenu.subtitle"
      :items="tabCtxMenu.items"
      @close="tabCtxMenu.open = false"
    />
  </div>
</template>

<style scoped>
.term-page {
  display: flex;
  flex-direction: column;
  height: 100%;
  min-height: 0;
  gap: 8px;
}

.term-toolbar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 8px;
  padding: 8px 12px;
  flex-shrink: 0;
}

.toolbar-left,
.toolbar-mid,
.toolbar-right {
  display: flex;
  align-items: center;
  gap: 6px;
}

.server-select {
  min-width: 195px;
  padding: 5px 8px;
  font-size: 12.5px;
}

.quick-select {
  width: 170px;
  padding: 5px 8px;
  font-size: 12px;
}

.mode-select {
  padding: 5px 8px;
  font-size: 12px;
}

.font-ctrl {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding: 2px 6px;
  background: var(--bg-canvas);
  border: 1px solid var(--border-subtle);
  border-radius: var(--radius-sm);
  font-size: 11.5px;
  color: var(--text-secondary);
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

.icon-btn:hover {
  color: var(--text-primary);
  background: var(--bg-hover);
}

.auto-copy-toggle {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  font-size: 12px;
  color: var(--text-secondary);
  cursor: pointer;
  user-select: none;
  padding: 0 4px;
}

.tab-strip {
  display: flex;
  align-items: center;
  gap: 6px;
  overflow-x: auto;
  padding: 2px 0;
  flex-shrink: 0;
}

.term-tab {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  padding: 6px 10px;
  border-radius: var(--radius-md);
  border: 1px solid var(--border-subtle);
  background: var(--bg-surface);
  color: var(--text-secondary);
  cursor: pointer;
  user-select: none;
  white-space: nowrap;
  transition: background 150ms ease, border-color 150ms ease, color 150ms ease;
}

.term-tab:hover {
  background: var(--bg-hover);
  color: var(--text-primary);
}

.term-tab.active {
  background: var(--accent-soft);
  border-color: rgba(47, 129, 247, 0.45);
  color: var(--text-primary);
}

.status-dot {
  width: 7px;
  height: 7px;
  border-radius: 999px;
  background: var(--text-muted);
}

.status-dot.ok {
  background: var(--ok);
}

.status-dot.warn {
  background: var(--warn);
}

.status-dot.bad {
  background: var(--danger);
}

.tab-title {
  font-size: 12.5px;
  font-weight: 500;
}

.tab-host {
  font-size: 11px;
  color: var(--text-muted);
}

.tab-close {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 18px;
  height: 18px;
  border: none;
  border-radius: 4px;
  background: transparent;
  color: var(--text-muted);
}

.tab-close:hover {
  background: rgba(248, 81, 73, 0.2);
  color: var(--danger);
}

.strip-hint {
  margin-left: auto;
  font-size: 11px;
  color: var(--text-muted);
  white-space: nowrap;
  padding-right: 4px;
}

.term-stage {
  position: relative;
  flex: 1;
  min-height: 0;
  overflow: hidden;
  display: flex;
  flex-direction: column;
  background: #0d1117;
}

.toast-pill {
  position: absolute;
  top: 10px;
  right: 14px;
  z-index: 20;
  padding: 5px 11px;
  border-radius: 999px;
  background: rgba(22, 27, 34, 0.92);
  border: 1px solid var(--accent);
  color: var(--text-primary);
  font-size: 12px;
  pointer-events: none;
}

.empty-stage {
  margin: auto;
  text-align: center;
  max-width: 640px;
  padding: 28px;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 10px;
}

.empty-stage h3 {
  margin: 4px 0 0;
  font-size: 16px;
}

.empty-sub {
  margin: 0;
  color: var(--text-secondary);
  font-size: 12.5px;
}

.quick-server-grid {
  display: flex;
  flex-wrap: wrap;
  justify-content: center;
  gap: 10px;
  margin-top: 8px;
}

.quick-server-card {
  text-align: left;
  padding: 10px 14px;
  border-radius: var(--radius-md);
  border: 1px solid var(--border-subtle);
  background: var(--bg-surface);
  color: var(--text-primary);
  min-width: 190px;
  transition: border-color 150ms ease, background 150ms ease;
}

.quick-server-card:hover {
  border-color: var(--accent);
  background: var(--bg-hover);
}

.qs-name {
  font-weight: 600;
  font-size: 13px;
}

.qs-host {
  font-size: 11.5px;
  color: var(--text-secondary);
  margin-top: 2px;
}

.term-viewport-wrap {
  display: flex;
  flex-direction: column;
  flex: 1;
  min-height: 0;
  padding: 8px 10px;
}

.reconnect-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 6px 10px;
  margin-bottom: 6px;
  border-radius: var(--radius-sm);
  background: var(--warn-soft);
  border: 1px solid rgba(210, 153, 34, 0.4);
  color: var(--text-primary);
  font-size: 12px;
  flex-shrink: 0;
}

.xterm-host {
  flex: 1;
  min-height: 0;
  width: 100%;
  overflow: hidden;
}

.xterm-host :deep(.xterm) {
  height: 100%;
}

.modal-backdrop {
  position: fixed;
  inset: 0;
  background: rgba(0, 0, 0, 0.65);
  display: flex;
  align-items: center;
  justify-content: center;
  z-index: 60;
}

.modal-card {
  width: min(580px, 92vw);
  padding: 18px;
  display: flex;
  flex-direction: column;
  gap: 10px;
}

.modal-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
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

.modal-textarea {
  width: 100%;
  resize: vertical;
  line-height: 1.45;
}

.modal-check {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 12px;
  color: var(--text-secondary);
  cursor: pointer;
}

.modal-actions {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
  margin-top: 4px;
}
</style>
