<script setup lang="ts">
import { nextTick, onMounted, onUnmounted, ref, watch } from 'vue'
import { Activity, Bell, Box, Database, FolderOpen, GitBranch, KeyRound, Layers, Network, RefreshCw, Server, Shield, Terminal, Wrench } from 'lucide-vue-next'
import type { AlertEvent, NodeRuntimeState, ServerConfig } from './api/tauri'
import { api, isTauriEnv, subscribeEvents } from './api/tauri'
import DashboardView from './views/DashboardView.vue'
import ServersView from './views/ServersView.vue'
import SshKeysView from './views/SshKeysView.vue'
import FilesView from './views/FilesView.vue'
import TerminalView from './views/TerminalView.vue'
import DockerView from './views/DockerView.vue'
import DatabaseView from './views/DatabaseView.vue'
import GiteaView from './views/GiteaView.vue'
import RabbitmqView from './views/RabbitmqView.vue'
import PortsView from './views/PortsView.vue'
import AlertsView from './views/AlertsView.vue'
import OpsView from './views/OpsView.vue'
import UpdateCenter from './components/UpdateCenter.vue'

type NavTab = 'dashboard' | 'servers' | 'ssh_keys' | 'files' | 'terminal' | 'docker' | 'database' | 'gitea' | 'rabbitmq' | 'ports' | 'alerts' | 'ops'

const activeTab = ref<NavTab>('dashboard')
const terminalRef = ref<InstanceType<typeof TerminalView> | null>(null)
const filesRef = ref<InstanceType<typeof FilesView> | null>(null)
const fileNavTarget = ref<{ serverId: number; path: string } | null>(null)
const visitedTabs = ref<Record<NavTab, boolean>>({
  dashboard: true,
  servers: false,
  ssh_keys: false,
  files: false,
  terminal: true,
  docker: false,
  database: false,
  gitea: false,
  rabbitmq: false,
  ports: false,
  alerts: false,
  ops: false,
})

watch(
  activeTab,
  (tab) => {
    visitedTabs.value[tab] = true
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

function openTerminal(
  serverId: number,
  initialDir?: string,
  options?: { command?: string; title?: string }
) {
  activeTab.value = 'terminal'
  void nextTick(() => {
    terminalRef.value?.openTabForServer(serverId, initialDir, options)
  })
}

function openFiles(serverId: number, path: string) {
  const alreadyMounted = visitedTabs.value.files
  if (!alreadyMounted) {
    fileNavTarget.value = { serverId, path }
  }
  visitedTabs.value.files = true
  activeTab.value = 'files'
  if (alreadyMounted) {
    void nextTick(() => {
      filesRef.value?.openLocation(serverId, path)
    })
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
  <div class="app-shell">
    <aside class="sidebar">
      <div class="brand">
        <div class="brand-logo">SO</div>
        <div>
          <div class="brand-name">ServerOps</div>
          <div class="brand-tag">零侵入 SSH 运维</div>
        </div>
      </div>

      <nav class="nav-list">
        <button class="nav-btn" :class="{ active: activeTab === 'dashboard' }" @click="activeTab = 'dashboard'">
          <Activity :size="16" /> 监控总览
        </button>
        <button class="nav-btn" :class="{ active: activeTab === 'servers' }" @click="activeTab = 'servers'">
          <Server :size="16" /> 服务器配置
        </button>
        <button class="nav-btn" :class="{ active: activeTab === 'ssh_keys' }" @click="activeTab = 'ssh_keys'">
          <KeyRound :size="16" /> SSH 密钥
        </button>
        <button class="nav-btn" :class="{ active: activeTab === 'files' }" @click="activeTab = 'files'">
          <FolderOpen :size="16" /> 文件管理
        </button>
        <button class="nav-btn" :class="{ active: activeTab === 'terminal' }" @click="activeTab = 'terminal'">
          <Terminal :size="16" /> SSH 终端
        </button>
        <button class="nav-btn" :class="{ active: activeTab === 'docker' }" @click="activeTab = 'docker'">
          <Box :size="16" /> Docker 管理
        </button>
        <button class="nav-btn" :class="{ active: activeTab === 'database' }" @click="activeTab = 'database'">
          <Database :size="16" /> 数据库管理
        </button>
        <button class="nav-btn" :class="{ active: activeTab === 'gitea' }" @click="activeTab = 'gitea'">
          <GitBranch :size="16" /> Gitea 管理
        </button>
        <button class="nav-btn" :class="{ active: activeTab === 'rabbitmq' }" @click="activeTab = 'rabbitmq'">
          <Layers :size="16" /> RabbitMQ 管理
        </button>
        <button class="nav-btn" :class="{ active: activeTab === 'ports' }" @click="activeTab = 'ports'">
          <Network :size="16" /> 端口管理
        </button>
        <button class="nav-btn" :class="{ active: activeTab === 'alerts' }" @click="activeTab = 'alerts'">
          <Bell :size="16" /> 自动告警
        </button>
        <button class="nav-btn" :class="{ active: activeTab === 'ops' }" @click="activeTab = 'ops'">
          <Wrench :size="16" /> 运维接管
        </button>
      </nav>

      <div class="sidebar-foot">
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

    <main class="main-area" :class="{ 'main-area-terminal': activeTab === 'terminal' }">
      <UpdateCenter ref="updateCenterRef" />
      <DashboardView
        v-if="visitedTabs.dashboard"
        v-show="activeTab === 'dashboard'"
        :servers="servers"
        :runtimes="runtimes"
        :events="events"
        @navigate="(t) => (activeTab = t)"
        @refresh-one="pollOne"
        @open-terminal="openTerminal"
      />
      <ServersView
        v-if="visitedTabs.servers"
        v-show="activeTab === 'servers'"
        :servers="servers"
        :runtimes="runtimes"
        @changed="refreshServers"
        @open-terminal="openTerminal"
        @open-files="openFiles"
        @navigate="(t) => (activeTab = t)"
      />
      <SshKeysView
        v-if="visitedTabs.ssh_keys"
        v-show="activeTab === 'ssh_keys'"
        :servers="servers"
        :runtimes="runtimes"
        :visible="activeTab === 'ssh_keys'"
        @changed="refreshServers"
        @navigate="(t) => (activeTab = t)"
      />
      <FilesView
        v-if="visitedTabs.files"
        v-show="activeTab === 'files'"
        ref="filesRef"
        :servers="servers"
        :visible="activeTab === 'files'"
        :initial-server-id="fileNavTarget?.serverId ?? null"
        :initial-path="fileNavTarget?.path ?? null"
        @consumed-initial="fileNavTarget = null"
        @open-terminal="openTerminal"
      />
      <DatabaseView
        v-if="visitedTabs.database"
        v-show="activeTab === 'database'"
        :servers="servers"
        :visible="activeTab === 'database'"
        @open-terminal="openTerminal"
        @navigate="(t) => (activeTab = t)"
      />
      <GiteaView
        v-if="visitedTabs.gitea"
        v-show="activeTab === 'gitea'"
        :servers="servers"
        :visible="activeTab === 'gitea'"
        @changed="refreshServers"
        @open-terminal="openTerminal"
        @open-files="openFiles"
        @navigate="(t) => (activeTab = t)"
      />
      <RabbitmqView
        v-if="visitedTabs.rabbitmq"
        v-show="activeTab === 'rabbitmq'"
        :servers="servers"
        :visible="activeTab === 'rabbitmq'"
        @changed="refreshServers"
        @open-terminal="openTerminal"
        @open-files="openFiles"
        @navigate="(t) => (activeTab = t)"
      />
      <PortsView
        v-if="visitedTabs.ports"
        v-show="activeTab === 'ports'"
        :servers="servers"
        :visible="activeTab === 'ports'"
      />
      <AlertsView
        v-if="visitedTabs.alerts"
        v-show="activeTab === 'alerts'"
        :servers="servers"
        :events="events"
        @refresh-events="refreshEvents"
      />
      <OpsView
        v-if="visitedTabs.ops"
        v-show="activeTab === 'ops'"
        :servers="servers"
        :visible="activeTab === 'ops'"
        @navigate="(t) => (activeTab = t)"
      />
      <DockerView
        v-if="visitedTabs.docker"
        v-show="activeTab === 'docker'"
        :servers="servers"
        :visible="activeTab === 'docker'"
        @open-terminal="openTerminal"
        @open-files="openFiles"
      />
      <TerminalView
        v-show="activeTab === 'terminal'"
        ref="terminalRef"
        :servers="servers"
        :visible="activeTab === 'terminal'"
      />
    </main>
  </div>
</template>

<style scoped>
.app-shell {
  display: grid;
  grid-template-columns: 204px 1fr;
  height: 100vh;
  overflow: hidden;
}
.sidebar {
  background: var(--bg-surface);
  border-right: 1px solid var(--border-subtle);
  display: flex;
  flex-direction: column;
  padding: 16px 12px;
}
.brand {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 4px 6px 16px;
  border-bottom: 1px solid var(--border-subtle);
  margin-bottom: 14px;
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
}
.brand-tag {
  font-size: 11px;
  color: var(--text-secondary);
}
.nav-list {
  display: flex;
  flex-direction: column;
  gap: 4px;
  flex: 1;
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
.sidebar-foot {
  padding-top: 12px;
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
</style>
