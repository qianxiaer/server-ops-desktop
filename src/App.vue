<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref, watch, type Component } from 'vue'
import {
  Activity,
  ArrowLeft,
  Bell,
  Box,
  Copy,
  Database,
  FolderOpen,
  KeyRound,
  Layers,
  Network,
  RefreshCw,
  Server,
  Shield,
  SlidersHorizontal,
  Sparkles,
  Terminal,
  Wrench,
  X,
} from 'lucide-vue-next'
import type { AlertEvent, NodeRuntimeState, ServerCapabilityProbe, ServerConfig } from './api/tauri'
import { api, isTauriEnv, subscribeEvents } from './api/tauri'
import {
  ALL_SERVER_MENU_KEYS,
  BASIC_SERVER_MENU_KEYS,
  resolveEnabledMenus,
  SERVER_MENU_ITEMS,
  type ServerMenuKey,
} from './constants/serverMenus'
import DashboardView from './views/DashboardView.vue'
import ServersView from './views/ServersView.vue'
import ServerDetailView from './views/ServerDetailView.vue'
import SshKeysView from './views/SshKeysView.vue'
import FilesView from './views/FilesView.vue'
import TerminalView from './views/TerminalView.vue'
import DockerView from './views/DockerView.vue'
import DatabaseView from './views/DatabaseView.vue'
import RabbitmqView from './views/RabbitmqView.vue'
import PortsView from './views/PortsView.vue'
import AlertsView from './views/AlertsView.vue'
import OpsView from './views/OpsView.vue'
import UpdateCenter from './components/UpdateCenter.vue'
import ContextMenu, { type ContextMenuItem } from './components/ContextMenu.vue'
import { copyToClipboard } from './utils/clipboard'
import { statusLabel } from './utils/format'

type HomeTab = 'dashboard' | 'servers' | 'global_ssh_keys' | 'global_alerts'

const MENU_ICON_MAP: Record<ServerMenuKey, Component> = {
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

const MENU_LABEL_MAP: Record<ServerMenuKey, string> = Object.fromEntries(
  SERVER_MENU_ITEMS.map((m) => [m.key, m.label])
) as Record<ServerMenuKey, string>

const workspaceMode = ref<'home' | 'server'>('home')
const homeTab = ref<HomeTab>('dashboard')
const activeServerId = ref<number | null>(null)
const serverTab = ref<ServerMenuKey>('overview')

const terminalRef = ref<InstanceType<typeof TerminalView> | null>(null)
const filesRef = ref<InstanceType<typeof FilesView> | null>(null)
const fileNavTarget = ref<{ serverId: number; path: string } | null>(null)

const visitedHomeTabs = ref<Record<HomeTab, boolean>>({
  dashboard: true,
  servers: false,
  global_ssh_keys: false,
  global_alerts: false,
})

const visitedServerTabs = ref<Record<ServerMenuKey, boolean>>({
  overview: true,
  terminal: true, // 常驻保持所有后台 PTY 会话不中断
  files: false,
  docker: false,
  database: false,
  rabbitmq: false,
  ports: false,
  ops: false,
  ssh_keys: false,
  alerts: false,
})

watch(
  homeTab,
  (t) => {
    visitedHomeTabs.value[t] = true
  },
  { immediate: true }
)

watch(
  serverTab,
  (t) => {
    visitedServerTabs.value[t] = true
  },
  { immediate: true }
)

const updateCenterRef = ref<InstanceType<typeof UpdateCenter> | null>(null)
const appVersion = ref('')
const servers = ref<ServerConfig[]>([])
const runtimes = ref<Record<number, NodeRuntimeState>>({})
const events = ref<AlertEvent[]>([])
const inTauri = isTauriEnv()
let unlisteners: Array<() => void> = []

const activeServer = computed(
  () => servers.value.find((s) => s.id === activeServerId.value) ?? null
)
const activeRuntime = computed(() =>
  activeServerId.value ? runtimes.value[activeServerId.value] ?? null : null
)
const activeServerMenus = computed<ServerMenuKey[]>(() =>
  resolveEnabledMenus(activeServer.value)
)

watch(
  servers,
  (list) => {
    if (workspaceMode.value === 'server') {
      if (!activeServerId.value || !list.some((s) => s.id === activeServerId.value)) {
        workspaceMode.value = 'home'
        homeTab.value = 'dashboard'
        activeServerId.value = null
      }
    }
  },
  { deep: true }
)

watch(activeServerMenus, (menus) => {
  if (workspaceMode.value === 'server' && !menus.includes(serverTab.value)) {
    serverTab.value = 'overview'
  }
})

function patchLocalServer(updated: ServerConfig) {
  const idx = servers.value.findIndex((s) => s.id === updated.id)
  if (idx !== -1) {
    const next = [...servers.value]
    next[idx] = updated
    servers.value = next
  }
}

async function loadInitial() {
  if (!inTauri) return
  try {
    const [srvList, rtList, evList] = await Promise.all([
      api.listServers(),
      api.getRuntimeStates(),
      api.listAlertEvents(100),
    ])
    servers.value = srvList
    const map: Record<number, NodeRuntimeState> = {}
    for (const r of rtList) {
      map[r.serverId] = r
    }
    runtimes.value = map
    events.value = evList
  } catch {
    // ignore
  }
}

async function refreshServers() {
  if (!inTauri) return
  servers.value = await api.listServers()
  const rtList = await api.getRuntimeStates()
  const map: Record<number, NodeRuntimeState> = {}
  for (const r of rtList) {
    map[r.serverId] = r
  }
  runtimes.value = map
}

async function refreshEvents() {
  if (!inTauri) return
  events.value = await api.listAlertEvents(100)
}

async function pollOne(serverId: number) {
  if (!inTauri) return
  const updated = await api.triggerPollNow(serverId)
  runtimes.value = { ...runtimes.value, [serverId]: updated }
}

async function pollAllServers() {
  if (!inTauri) return
  const targets = servers.value.filter((s) => s.enabled)
  await Promise.allSettled(targets.map((s) => pollOne(s.id)))
}

async function handleReorderServers(orderedIds: number[]) {
  const byId = new Map(servers.value.map((s) => [s.id, s]))
  const prevSnapshot = [...servers.value]
  const optimistic: ServerConfig[] = []
  for (const id of orderedIds) {
    const srv = byId.get(id)
    if (srv) optimistic.push(srv)
  }
  for (const srv of servers.value) {
    if (!orderedIds.includes(srv.id)) optimistic.push(srv)
  }
  servers.value = optimistic
  if (!inTauri) return
  try {
    servers.value = await api.reorderServers(orderedIds)
  } catch {
    servers.value = prevSnapshot
  }
}

async function handleUpdateServerTags(serverId: number, tags: string[]) {
  if (!inTauri) {
    const cur = servers.value.find((s) => s.id === serverId)
    if (cur) patchLocalServer({ ...cur, tags })
    return
  }
  const updated = await api.updateServerTags(serverId, tags)
  patchLocalServer(updated)
}

function enterHome(tab: HomeTab = 'dashboard') {
  workspaceMode.value = 'home'
  homeTab.value = tab
}

function enterServer(serverId: number, targetMenu: ServerMenuKey = 'overview') {
  const srv = servers.value.find((s) => s.id === serverId)
  if (!srv) return
  activeServerId.value = serverId
  workspaceMode.value = 'server'
  const allowed = resolveEnabledMenus(srv)
  serverTab.value = allowed.includes(targetMenu) ? targetMenu : 'overview'
}

function switchActiveServer(ev: Event) {
  const raw = (ev.target as HTMLSelectElement).value
  const id = Number(raw)
  if (!Number.isFinite(id) || id <= 0) return
  enterServer(id, serverTab.value)
}

async function ensureServerMenuEnabled(serverId: number, menuKey: ServerMenuKey) {
  const srv = servers.value.find((s) => s.id === serverId)
  if (!srv) return
  const allowed = resolveEnabledMenus(srv)
  if (allowed.includes(menuKey)) return
  const nextMenus = ALL_SERVER_MENU_KEYS.filter(
    (k) => k === menuKey || allowed.includes(k)
  )
  if (inTauri) {
    try {
      const updated = await api.updateServerMenus(serverId, nextMenus)
      patchLocalServer(updated)
    } catch {
      patchLocalServer({ ...srv, enabledMenus: nextMenus })
    }
  } else {
    patchLocalServer({ ...srv, enabledMenus: nextMenus })
  }
}

async function openTerminal(
  serverId: number,
  initialDir?: string,
  options?: { command?: string; title?: string }
) {
  await ensureServerMenuEnabled(serverId, 'terminal')
  activeServerId.value = serverId
  workspaceMode.value = 'server'
  serverTab.value = 'terminal'
  void nextTick(() => {
    terminalRef.value?.openTabForServer(serverId, initialDir, options)
  })
}

async function openFiles(serverId: number, path: string) {
  await ensureServerMenuEnabled(serverId, 'files')
  const alreadyMounted = visitedServerTabs.value.files
  if (!alreadyMounted) {
    fileNavTarget.value = { serverId, path }
  }
  visitedServerTabs.value.files = true
  activeServerId.value = serverId
  workspaceMode.value = 'server'
  serverTab.value = 'files'
  if (alreadyMounted) {
    void nextTick(() => {
      filesRef.value?.openLocation(serverId, path)
    })
  }
}

// ───────────────────── 单服务器菜单配置弹窗 ─────────────────────

const menuModal = ref<{
  open: boolean
  serverId: number | null
  serverName: string
  selected: ServerMenuKey[]
  probing: boolean
  saving: boolean
  probeResult: ServerCapabilityProbe | null
  error: string
}>({
  open: false,
  serverId: null,
  serverName: '',
  selected: [...ALL_SERVER_MENU_KEYS],
  probing: false,
  saving: false,
  probeResult: null,
  error: '',
})

function openMenuConfigModal(targetServerId?: number) {
  const srv =
    typeof targetServerId === 'number'
      ? servers.value.find((s) => s.id === targetServerId) ?? null
      : activeServer.value
  if (!srv) return
  menuModal.value = {
    open: true,
    serverId: srv.id,
    serverName: srv.name,
    selected: resolveEnabledMenus(srv),
    probing: false,
    saving: false,
    probeResult: null,
    error: '',
  }
}

// ───────────────────── 全局与侧边栏右键菜单 ─────────────────────

const appCtxMenu = ref<{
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

function handleGlobalContextMenu(ev: MouseEvent) {
  if (ev.defaultPrevented) return
  const target = ev.target as HTMLElement | null
  if (target?.closest('input, textarea, [contenteditable="true"]')) {
    return
  }

  const sel = window.getSelection()?.toString().trim()
  if (sel) {
    ev.preventDefault()
    appCtxMenu.value = {
      open: true,
      x: ev.clientX,
      y: ev.clientY,
      title: '文本选区',
      subtitle: sel.length > 36 ? `${sel.slice(0, 36)}...` : sel,
      items: [
        {
          label: '复制选中文本',
          icon: Copy,
          shortcut: 'Ctrl+C',
          action: () => {
            void copyToClipboard(sel)
          },
        },
        {
          label: '清空选区',
          icon: X,
          action: () => {
            window.getSelection()?.removeAllRanges()
          },
        },
      ],
    }
    return
  }

  ev.preventDefault()
  appCtxMenu.value.open = false
}

function openSidebarServerMenu(ev: MouseEvent) {
  const srv = activeServer.value
  if (!srv) return
  const addr = `${srv.username}@${srv.host}:${srv.port}`
  appCtxMenu.value = {
    open: true,
    x: ev.clientX,
    y: ev.clientY,
    title: srv.name,
    subtitle: addr,
    items: [
      {
        label: '立即采集 / 重连',
        icon: RefreshCw,
        action: () => void pollOne(srv.id),
      },
      {
        label: '打开 SSH 终端',
        icon: Terminal,
        action: () => void openTerminal(srv.id),
      },
      {
        label: '配置此服务器菜单',
        icon: SlidersHorizontal,
        action: () => openMenuConfigModal(srv.id),
      },
      { divider: true },
      {
        label: '复制连接地址',
        icon: Copy,
        action: () => {
          void copyToClipboard(addr)
        },
      },
      {
        label: '前往服务器配置',
        icon: Server,
        action: () => enterHome('servers'),
      },
      { divider: true },
      {
        label: '返回监控总览',
        icon: ArrowLeft,
        action: () => enterHome('dashboard'),
      },
    ],
  }
}

function toggleModalMenu(key: ServerMenuKey) {
  if (key === 'overview') return
  if (menuModal.value.selected.includes(key)) {
    menuModal.value.selected = menuModal.value.selected.filter((k) => k !== key)
  } else {
    menuModal.value.selected = ALL_SERVER_MENU_KEYS.filter(
      (k) => k === key || menuModal.value.selected.includes(k)
    )
  }
}

async function probeCapabilitiesInModal() {
  if (!menuModal.value.serverId || !inTauri) return
  menuModal.value.probing = true
  menuModal.value.error = ''
  try {
    const res = await api.probeServerCapabilities(menuModal.value.serverId)
    menuModal.value.probeResult = res
    const recSet = new Set(res.recommendedMenus)
    recSet.add('overview')
    menuModal.value.selected = ALL_SERVER_MENU_KEYS.filter((k) => recSet.has(k))
  } catch (e) {
    menuModal.value.error = `环境探测失败：${String(e)}`
  } finally {
    menuModal.value.probing = false
  }
}

async function saveMenuConfigModal() {
  if (!menuModal.value.serverId) return
  const payload = ALL_SERVER_MENU_KEYS.filter(
    (k) => k === 'overview' || menuModal.value.selected.includes(k)
  )
  menuModal.value.saving = true
  menuModal.value.error = ''
  try {
    if (inTauri) {
      const updated = await api.updateServerMenus(menuModal.value.serverId, payload)
      patchLocalServer(updated)
    } else {
      const cur = servers.value.find((s) => s.id === menuModal.value.serverId)
      if (cur) patchLocalServer({ ...cur, enabledMenus: payload })
    }
    menuModal.value.open = false
  } catch (e) {
    menuModal.value.error = String(e)
  } finally {
    menuModal.value.saving = false
  }
}

onMounted(async () => {
  if (inTauri) {
    api.getAppVersion().then((v) => (appVersion.value = v)).catch(() => undefined)
  }
  await loadInitial()
  unlisteners = await subscribeEvents(
    (state) => {
      runtimes.value = { ...runtimes.value, [state.serverId]: state }
    },
    (ev) => {
      events.value = [ev, ...events.value].slice(0, 100)
    }
  )
})

onUnmounted(() => {
  for (const fn of unlisteners) fn()
})
</script>

<template>
  <div class="app-shell" @contextmenu="handleGlobalContextMenu">
    <aside class="app-sidebar">
      <div class="brand">
        <div class="brand-logo">SO</div>
        <div>
          <div class="brand-name">ServerOps</div>
          <div class="brand-tag">零侵入 SSH 运维</div>
        </div>
      </div>

      <!-- 首页导航：仅监控总览 + 服务器配置 -->
      <nav v-if="workspaceMode === 'home'" class="nav-list">
        <button
          class="nav-btn"
          :class="{ active: homeTab === 'dashboard' }"
          @click="enterHome('dashboard')"
        >
          <Activity :size="16" /> 监控总览
        </button>
        <button
          class="nav-btn"
          :class="{ active: homeTab !== 'dashboard' }"
          @click="enterHome('servers')"
        >
          <Server :size="16" /> 服务器配置
        </button>
      </nav>

      <!-- 单服务器专属侧边栏 -->
      <template v-else-if="activeServer">
        <button class="back-home-btn" @click="enterHome('dashboard')">
          <ArrowLeft :size="14" /> 返回监控总览
        </button>

        <div class="server-context-card" @contextmenu.prevent.stop="openSidebarServerMenu($event)">
          <div class="ctx-top">
            <span class="ctx-name" :title="activeServer.name">{{ activeServer.name }}</span>
            <span class="badge" :class="statusLabel(activeRuntime?.status || 'idle').cls">
              {{ statusLabel(activeRuntime?.status || 'idle').text }}
            </span>
          </div>
          <div class="ctx-host mono">
            {{ activeServer.username }}@{{ activeServer.host }}:{{ activeServer.port }}
          </div>
          <div v-if="activeServer.tags.length > 0" class="ctx-tags">
            <span v-for="t in activeServer.tags" :key="t" class="ctx-tag">{{ t }}</span>
          </div>
          <select
            v-if="servers.length > 1"
            class="ctx-switch"
            :value="activeServer.id"
            title="快速切换服务器"
            @change="switchActiveServer"
          >
            <option v-for="s in servers" :key="s.id" :value="s.id">
              切换：{{ s.name }} ({{ s.host }})
            </option>
          </select>
        </div>

        <nav class="nav-list">
          <button
            v-for="key in activeServerMenus"
            :key="key"
            class="nav-btn"
            :class="{ active: serverTab === key }"
            @click="serverTab = key"
          >
            <component :is="MENU_ICON_MAP[key]" :size="16" />
            <span>{{ MENU_LABEL_MAP[key] }}</span>
          </button>
        </nav>

        <button class="cfg-menu-btn" @click="openMenuConfigModal()">
          <SlidersHorizontal :size="13" />
          <span>配置此服务器菜单</span>
          <span class="menu-cnt tabular">{{ activeServerMenus.length }}/{{ ALL_SERVER_MENU_KEYS.length }}</span>
        </button>
      </template>

      <div class="app-sidebar-foot">
        <button
          v-if="inTauri"
          class="update-btn"
          :disabled="updateCenterRef?.checking"
          @click="updateCenterRef?.check(true)"
        >
          <RefreshCw :size="13" :class="{ spinning: updateCenterRef?.checking }" />
          <span>检查更新</span>
          <span v-if="appVersion" class="app-version">v{{ appVersion }}</span>
        </button>
        <div class="shield-note">
          <Shield :size="13" style="color: var(--ok); flex-shrink: 0" />
          <span>安全策略交由宝塔接管</span>
        </div>
        <div v-if="!inTauri" class="preview-warn">当前为浏览器预览态</div>
      </div>
    </aside>

    <main
      class="main-area"
      :class="{ 'main-area-terminal': workspaceMode === 'server' && serverTab === 'terminal' }"
    >
      <UpdateCenter ref="updateCenterRef" />

      <!-- 首页视图区 -->
      <template v-if="workspaceMode === 'home'">
        <DashboardView
          v-if="visitedHomeTabs.dashboard"
          v-show="homeTab === 'dashboard'"
          :servers="servers"
          :runtimes="runtimes"
          :events="events"
          @enter-server="(id, menu) => enterServer(id, menu ?? 'overview')"
          @navigate="(t) => enterHome(t)"
          @refresh-one="pollOne"
          @refresh-all="pollAllServers"
          @open-terminal="openTerminal"
          @open-menu-config="(id) => openMenuConfigModal(id)"
          @reorder="handleReorderServers"
          @update-tags="handleUpdateServerTags"
        />
        <ServersView
          v-if="visitedHomeTabs.servers"
          v-show="homeTab === 'servers'"
          :servers="servers"
          :runtimes="runtimes"
          @changed="refreshServers"
          @enter-server="(id) => enterServer(id)"
          @open-terminal="openTerminal"
          @open-files="openFiles"
          @navigate="(t) => enterHome(t === 'alerts' ? 'global_alerts' : 'global_ssh_keys')"
        />
        <template v-if="visitedHomeTabs.global_ssh_keys">
          <div v-show="homeTab === 'global_ssh_keys'" class="global-subpage">
            <div class="subpage-crumb">
              <button class="btn btn-sm" @click="enterHome('servers')">
                <ArrowLeft :size="13" /> 返回服务器配置
              </button>
              <span class="crumb-title">全局 SSH 密钥库与安全策略</span>
            </div>
            <SshKeysView
              :servers="servers"
              :runtimes="runtimes"
              :visible="workspaceMode === 'home' && homeTab === 'global_ssh_keys'"
              @changed="refreshServers"
              @navigate="() => enterHome('servers')"
            />
          </div>
        </template>
        <template v-if="visitedHomeTabs.global_alerts">
          <div v-show="homeTab === 'global_alerts'" class="global-subpage">
            <div class="subpage-crumb">
              <button class="btn btn-sm" @click="enterHome('servers')">
                <ArrowLeft :size="13" /> 返回服务器配置
              </button>
              <span class="crumb-title">全局告警规则与通知渠道</span>
            </div>
            <AlertsView
              :servers="servers"
              :events="events"
              @refresh-events="refreshEvents"
            />
          </div>
        </template>
      </template>

      <!-- 单服务器工作区视图区 -->
      <template v-if="workspaceMode === 'server' && activeServerId">
        <ServerDetailView
          v-if="visitedServerTabs.overview"
          v-show="serverTab === 'overview'"
          :server="activeServer"
          :runtime="activeRuntime"
          :visible="workspaceMode === 'server' && serverTab === 'overview'"
          @refresh-one="pollOne"
          @open-terminal="openTerminal"
          @open-ops="() => (serverTab = 'ops')"
          @open-menu-config="openMenuConfigModal"
        />
        <FilesView
          v-if="visitedServerTabs.files"
          v-show="serverTab === 'files'"
          ref="filesRef"
          :servers="servers"
          :locked-server-id="activeServerId"
          :visible="workspaceMode === 'server' && serverTab === 'files'"
          :initial-server-id="fileNavTarget?.serverId ?? null"
          :initial-path="fileNavTarget?.path ?? null"
          @consumed-initial="fileNavTarget = null"
          @open-terminal="openTerminal"
        />
        <DockerView
          v-if="visitedServerTabs.docker"
          v-show="serverTab === 'docker'"
          :servers="servers"
          :locked-server-id="activeServerId"
          :visible="workspaceMode === 'server' && serverTab === 'docker'"
          @open-terminal="openTerminal"
          @open-files="openFiles"
        />
        <DatabaseView
          v-if="visitedServerTabs.database"
          v-show="serverTab === 'database'"
          :servers="servers"
          :locked-server-id="activeServerId"
          :visible="workspaceMode === 'server' && serverTab === 'database'"
          @open-terminal="openTerminal"
          @navigate="() => enterHome('servers')"
        />
        <RabbitmqView
          v-if="visitedServerTabs.rabbitmq"
          v-show="serverTab === 'rabbitmq'"
          :servers="servers"
          :locked-server-id="activeServerId"
          :visible="workspaceMode === 'server' && serverTab === 'rabbitmq'"
          @changed="refreshServers"
          @open-terminal="openTerminal"
          @open-files="openFiles"
          @navigate="(t) => (t === 'docker' ? (serverTab = 'docker') : enterHome('servers'))"
        />
        <PortsView
          v-if="visitedServerTabs.ports"
          v-show="serverTab === 'ports'"
          :servers="servers"
          :locked-server-id="activeServerId"
          :visible="workspaceMode === 'server' && serverTab === 'ports'"
        />
        <OpsView
          v-if="visitedServerTabs.ops"
          v-show="serverTab === 'ops'"
          :servers="servers"
          :locked-server-id="activeServerId"
          :visible="workspaceMode === 'server' && serverTab === 'ops'"
          @navigate="() => (serverTab = 'docker')"
        />
        <SshKeysView
          v-if="visitedServerTabs.ssh_keys"
          v-show="serverTab === 'ssh_keys'"
          :servers="servers"
          :runtimes="runtimes"
          :locked-server-id="activeServerId"
          :visible="workspaceMode === 'server' && serverTab === 'ssh_keys'"
          @changed="refreshServers"
          @navigate="() => enterHome('servers')"
        />
        <AlertsView
          v-if="visitedServerTabs.alerts"
          v-show="serverTab === 'alerts'"
          :servers="servers"
          :events="events"
          :locked-server-id="activeServerId"
          @refresh-events="refreshEvents"
        />
      </template>

      <!-- TerminalView 始终挂载，保留全部后台 SSH PTY 会话 -->
      <TerminalView
        v-show="workspaceMode === 'server' && serverTab === 'terminal'"
        ref="terminalRef"
        :servers="servers"
        :locked-server-id="workspaceMode === 'server' ? activeServerId : null"
        :visible="workspaceMode === 'server' && serverTab === 'terminal'"
      />
    </main>

    <!-- 配置此服务器专属菜单弹窗 -->
    <div v-if="menuModal.open" class="modal-mask" @click.self="menuModal.open = false">
      <div class="card menu-modal-box">
        <div class="menu-modal-head">
          <div>
            <h3>配置服务器专属菜单 · {{ menuModal.serverName }}</h3>
            <div class="menu-modal-sub">按这台服务器实际安装的组件勾选展示菜单，不同服务器互不影响。</div>
          </div>
          <button class="btn btn-sm" @click="menuModal.open = false">
            <X :size="14" />
          </button>
        </div>

        <div class="menu-modal-tools">
          <button
            class="btn btn-primary btn-sm"
            :disabled="menuModal.probing"
            @click="probeCapabilitiesInModal"
          >
            <Sparkles :size="13" />
            {{ menuModal.probing ? '正在探测远端环境...' : '一键探测远端环境' }}
          </button>
          <button class="btn btn-sm" @click="menuModal.selected = [...ALL_SERVER_MENU_KEYS]">全选</button>
          <button class="btn btn-sm" @click="menuModal.selected = [...BASIC_SERVER_MENU_KEYS]">仅基础运维</button>
        </div>

        <div v-if="menuModal.probeResult" class="probe-banner">
          {{ menuModal.probeResult.summary }}
        </div>
        <div v-if="menuModal.error" class="probe-err">{{ menuModal.error }}</div>

        <div class="menu-opt-list">
          <label
            v-for="item in SERVER_MENU_ITEMS"
            :key="item.key"
            class="menu-opt-row"
            :class="{ checked: item.required || menuModal.selected.includes(item.key), locked: item.required }"
          >
            <input
              type="checkbox"
              :checked="item.required || menuModal.selected.includes(item.key)"
              :disabled="item.required"
              @change="toggleModalMenu(item.key)"
            />
            <component :is="MENU_ICON_MAP[item.key]" :size="15" class="menu-opt-icon" />
            <div class="menu-opt-text">
              <div class="menu-opt-title">
                <span>{{ item.label }}</span>
                <span v-if="item.required" class="badge badge-muted">默认必选</span>
              </div>
              <div class="menu-opt-desc">{{ item.description }}</div>
            </div>
          </label>
        </div>

        <div class="menu-modal-foot">
          <button class="btn" @click="menuModal.open = false">取消</button>
          <button class="btn btn-primary" :disabled="menuModal.saving" @click="saveMenuConfigModal">
            {{ menuModal.saving ? '保存中...' : '保存菜单配置' }}
          </button>
        </div>
      </div>
    </div>

    <ContextMenu
      :open="appCtxMenu.open"
      :x="appCtxMenu.x"
      :y="appCtxMenu.y"
      :title="appCtxMenu.title"
      :subtitle="appCtxMenu.subtitle"
      :items="appCtxMenu.items"
      @close="appCtxMenu.open = false"
    />
  </div>
</template>

<style scoped>
.app-shell {
  display: grid;
  grid-template-columns: 216px 1fr;
  height: 100vh;
  overflow: hidden;
}
.app-sidebar {
  background: var(--bg-surface);
  border-right: 1px solid var(--border-subtle);
  display: flex;
  flex-direction: column;
  padding: 16px 12px;
  gap: 8px;
  min-height: 0;
}
.brand {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 4px 6px 14px;
  border-bottom: 1px solid var(--border-subtle);
  margin-bottom: 4px;
}
.brand-logo {
  width: 32px;
  height: 32px;
  border-radius: 8px;
  background: var(--accent-soft);
  border: 1px solid rgba(47, 129, 247, 0.45);
  color: var(--accent);
  font-weight: 700;
  display: flex;
  align-items: center;
  justify-content: center;
}
.brand-name {
  font-weight: 700;
  font-size: 14.5px;
  color: var(--text-primary);
}
.brand-tag {
  font-size: 11px;
  color: var(--text-secondary);
}
.back-home-btn {
  display: flex;
  align-items: center;
  gap: 7px;
  width: 100%;
  padding: 7px 10px;
  border-radius: var(--radius-md);
  border: 1px solid var(--border-subtle);
  background: var(--bg-elevated);
  color: var(--text-secondary);
  font-size: 12.5px;
  font-weight: 500;
  transition: background 150ms ease, color 150ms ease;
}
.back-home-btn:hover {
  background: var(--bg-hover);
  color: var(--text-primary);
}
.server-context-card {
  padding: 10px;
  border-radius: var(--radius-md);
  background: var(--bg-elevated);
  border: 1px solid var(--border-subtle);
  display: flex;
  flex-direction: column;
  gap: 5px;
}
.ctx-top {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
}
.ctx-name {
  font-weight: 600;
  font-size: 13px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.ctx-host {
  font-size: 11px;
  color: var(--text-secondary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.ctx-tags {
  display: flex;
  flex-wrap: wrap;
  gap: 4px;
}
.ctx-tag {
  font-size: 10.5px;
  padding: 0 6px;
  border-radius: 999px;
  color: var(--accent);
  background: var(--accent-soft);
}
.ctx-switch {
  width: 100%;
  margin-top: 2px;
  padding: 4px 6px;
  font-size: 11.5px;
}
.nav-list {
  display: flex;
  flex-direction: column;
  gap: 4px;
  flex: 1;
  overflow-y: auto;
  min-height: 0;
}
.nav-btn {
  display: flex;
  align-items: center;
  gap: 9px;
  width: 100%;
  padding: 9px 11px;
  border-radius: var(--radius-md);
  border: 1px solid transparent;
  background: transparent;
  color: var(--text-secondary);
  font-size: 13px;
  font-weight: 500;
  text-align: left;
  transition: background 150ms ease, color 150ms ease;
}
.nav-btn:hover {
  background: var(--bg-hover);
  color: var(--text-primary);
}
.nav-btn.active {
  background: var(--accent-soft);
  border-color: rgba(47, 129, 247, 0.35);
  color: var(--text-primary);
}
.cfg-menu-btn {
  display: flex;
  align-items: center;
  gap: 7px;
  width: 100%;
  padding: 7px 10px;
  border-radius: var(--radius-md);
  border: 1px dashed var(--border-strong);
  background: transparent;
  color: var(--text-secondary);
  font-size: 12px;
  transition: background 150ms ease, color 150ms ease, border-color 150ms ease;
}
.cfg-menu-btn:hover {
  background: var(--bg-hover);
  border-color: var(--accent);
  color: var(--text-primary);
}
.menu-cnt {
  margin-left: auto;
  font-size: 11px;
  color: var(--text-muted);
}
.app-sidebar-foot {
  padding-top: 10px;
  border-top: 1px solid var(--border-subtle);
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.shield-note {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 11.5px;
  color: var(--text-secondary);
}
.update-btn {
  display: flex;
  align-items: center;
  gap: 7px;
  width: 100%;
  padding: 7px 11px;
  border-radius: var(--radius-md);
  border: 1px solid var(--border-subtle);
  background: transparent;
  color: var(--text-secondary);
  font-size: 12.5px;
  cursor: pointer;
}
.update-btn:hover:not(:disabled) {
  background: var(--bg-hover);
  color: var(--text-primary);
}
.update-btn:disabled {
  opacity: 0.6;
  cursor: default;
}
.app-version {
  margin-left: auto;
  font-size: 11px;
  color: var(--text-muted);
}
.spinning {
  animation: spin 1s linear infinite;
}
@keyframes spin {
  to {
    transform: rotate(360deg);
  }
}
.preview-warn {
  font-size: 11px;
  color: var(--warn);
}
.main-area {
  overflow-y: auto;
  padding: 18px 22px;
}
.main-area-terminal {
  overflow: hidden;
  padding: 12px 14px;
  display: flex;
  flex-direction: column;
}
.global-subpage {
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.subpage-crumb {
  display: flex;
  align-items: center;
  gap: 10px;
}
.crumb-title {
  font-size: 13px;
  color: var(--text-secondary);
}
.modal-mask {
  position: fixed;
  inset: 0;
  background: rgba(0, 0, 0, 0.58);
  display: flex;
  align-items: center;
  justify-content: center;
  z-index: 850;
  padding: 18px;
}
.menu-modal-box {
  width: 100%;
  max-width: 640px;
  max-height: 88vh;
  padding: 18px 20px;
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.menu-modal-head {
  display: flex;
  justify-content: space-between;
  align-items: flex-start;
  gap: 10px;
}
.menu-modal-head h3 {
  margin: 0;
  font-size: 16px;
}
.menu-modal-sub {
  font-size: 12px;
  color: var(--text-secondary);
  margin-top: 3px;
}
.menu-modal-tools {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.probe-banner {
  padding: 8px 12px;
  border-radius: var(--radius-sm);
  background: var(--ok-soft);
  border: 1px solid rgba(63, 185, 80, 0.35);
  color: var(--ok);
  font-size: 12px;
}
.probe-err {
  padding: 8px 12px;
  border-radius: var(--radius-sm);
  background: var(--danger-soft);
  border: 1px solid rgba(248, 81, 73, 0.35);
  color: var(--danger);
  font-size: 12px;
}
.menu-opt-list {
  display: grid;
  grid-template-columns: repeat(2, 1fr);
  gap: 8px;
  overflow-y: auto;
  padding-right: 4px;
}
.menu-opt-row {
  display: flex;
  align-items: flex-start;
  gap: 9px;
  padding: 10px 11px;
  border-radius: var(--radius-md);
  border: 1px solid var(--border-subtle);
  background: var(--bg-elevated);
  cursor: pointer;
  transition: border-color 150ms ease, background 150ms ease;
}
.menu-opt-row:hover:not(.locked) {
  border-color: var(--border-strong);
}
.menu-opt-row.checked {
  border-color: rgba(47, 129, 247, 0.45);
  background: var(--accent-soft);
}
.menu-opt-row.locked {
  opacity: 0.82;
  cursor: default;
}
.menu-opt-icon {
  color: var(--accent);
  margin-top: 2px;
  flex-shrink: 0;
}
.menu-opt-text {
  min-width: 0;
}
.menu-opt-title {
  display: flex;
  align-items: center;
  gap: 6px;
  font-weight: 600;
  font-size: 12.5px;
}
.menu-opt-desc {
  font-size: 11.5px;
  color: var(--text-secondary);
  margin-top: 2px;
}
.menu-modal-foot {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
  padding-top: 10px;
  border-top: 1px solid var(--border-subtle);
}
</style>
