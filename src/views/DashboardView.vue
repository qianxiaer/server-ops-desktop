<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { Activity, AlertTriangle, RefreshCw, Server, Terminal, WifiOff } from 'lucide-vue-next'
import type { AlertEvent, MetricSample, NodeRuntimeState, ServerConfig } from '../api/tauri'
import { api } from '../api/tauri'
import MetricRing from '../components/MetricRing.vue'
import SparklineChart from '../components/SparklineChart.vue'
import { formatBytes, formatSpeed, formatTime, formatUptime, statusLabel } from '../utils/format'

const props = defineProps<{
  servers: ServerConfig[]
  runtimes: Record<number, NodeRuntimeState>
  events: AlertEvent[]
}>()

const emit = defineEmits<{
  (e: 'navigate', tab: 'servers' | 'alerts' | 'ops'): void
  (e: 'refresh-one', serverId: number): void
  (e: 'open-terminal', serverId: number): void
}>()

const selectedId = ref<number | null>(null)
const history = ref<MetricSample[]>([])
const loadingHistory = ref(false)

watch(
  () => props.servers,
  (list) => {
    if (list.length > 0 && (!selectedId.value || !list.some((s) => s.id === selectedId.value))) {
      selectedId.value = list[0].id
    }
  },
  { immediate: true }
)

async function loadHistory(serverId: number) {
  loadingHistory.value = true
  try {
    history.value = await api.getMetricHistory(serverId, 60)
  } catch {
    history.value = []
  } finally {
    loadingHistory.value = false
  }
}

watch(
  selectedId,
  (id) => {
    if (id) loadHistory(id)
  },
  { immediate: true }
)

// 当实时采样更新且对应当前选中节点时，追加进曲线
watch(
  () => (selectedId.value ? props.runtimes[selectedId.value]?.latestSample?.ts : undefined),
  () => {
    const id = selectedId.value
    if (!id) return
    const latest = props.runtimes[id]?.latestSample
    if (!latest) return
    const lastTs = history.value.length > 0 ? history.value[history.value.length - 1].ts : 0
    if (latest.ts > lastTs) {
      history.value = [...history.value.slice(-59), latest]
    }
  }
)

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

const activeServer = computed(() => props.servers.find((s) => s.id === selectedId.value) ?? null)
const activeRuntime = computed(() =>
  selectedId.value ? props.runtimes[selectedId.value] ?? null : null
)
const activeSample = computed(() => activeRuntime.value?.latestSample ?? null)

const cpuPoints = computed(() =>
  history.value
    .filter((s) => s.online)
    .map((s) => ({ label: formatTime(s.ts), v1: s.cpuPct }))
)
const memPoints = computed(() =>
  history.value
    .filter((s) => s.online)
    .map((s) => ({ label: formatTime(s.ts), v1: s.memPct }))
)
const netPoints = computed(() =>
  history.value
    .filter((s) => s.online)
    .map((s) => ({
      label: formatTime(s.ts),
      v1: Number((s.netRxBps / 1024).toFixed(1)),
      v2: Number((s.netTxBps / 1024).toFixed(1)),
    }))
)

async function resetFingerprint(id: number) {
  await api.resetServerFingerprint(id)
  emit('refresh-one', id)
}
</script>

<template>
  <div class="dash-page">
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

    <div v-else class="dash-main">
      <aside class="card node-list">
        <div class="panel-head">
          <span>节点列表</span>
          <span class="badge badge-muted">{{ servers.length }}</span>
        </div>
        <div class="node-items">
          <button
            v-for="srv in servers"
            :key="srv.id"
            class="node-row"
            :class="{ active: srv.id === selectedId }"
            @click="selectedId = srv.id"
          >
            <div class="node-row-top">
              <span class="node-name">{{ srv.name }}</span>
              <span class="badge" :class="statusLabel(runtimes[srv.id]?.status || 'idle').cls">
                {{ statusLabel(runtimes[srv.id]?.status || 'idle').text }}
              </span>
            </div>
            <div class="node-row-sub mono">
              <span>{{ srv.host }}:{{ srv.port }}</span>
              <span v-if="runtimes[srv.id]?.latestSample?.online" class="tabular">
                CPU {{ runtimes[srv.id]?.latestSample?.cpuPct.toFixed(0) }}%
              </span>
            </div>
          </button>
        </div>
      </aside>

      <section v-if="activeServer" class="detail-col">
        <div class="card detail-header">
          <div>
            <div class="detail-title-row">
              <h2>{{ activeServer.name }}</h2>
              <span class="badge" :class="statusLabel(activeRuntime?.status || 'idle').cls">
                {{ statusLabel(activeRuntime?.status || 'idle').text }}
              </span>
              <span v-if="activeServer.osInfo" class="badge badge-muted">{{ activeServer.osInfo }}</span>
            </div>
            <div class="detail-meta mono">
              {{ activeServer.username }}@{{ activeServer.host }}:{{ activeServer.port }} · 采集周期
              {{ activeServer.pollIntervalSec }}s · 在线时长
              {{ formatUptime(activeSample?.uptimeSec || 0) }}
            </div>
          </div>
          <div class="header-actions">
            <button class="btn btn-primary" @click="emit('open-terminal', activeServer.id)">
              <Terminal :size="14" /> 打开终端
            </button>
            <button class="btn" @click="emit('refresh-one', activeServer.id)">
              <RefreshCw :size="14" /> 立即采集 / 重连
            </button>
            <button class="btn" @click="emit('navigate', 'ops')">打开运维面板</button>
          </div>
        </div>

        <div
          v-if="activeRuntime && activeRuntime.status !== 'online' && activeRuntime.lastError"
          class="card error-banner"
        >
          <div class="err-left">
            <AlertTriangle v-if="activeRuntime.status === 'fingerprint_mismatch'" :size="18" />
            <WifiOff v-else :size="18" />
            <div>
              <div class="err-title">连接异常说明</div>
              <div class="err-msg">{{ activeRuntime.lastError }}</div>
            </div>
          </div>
          <button
            v-if="activeRuntime.status === 'fingerprint_mismatch'"
            class="btn btn-danger btn-sm"
            @click="resetFingerprint(activeServer.id)"
          >
            信任新指纹并重连
          </button>
        </div>

        <div class="rings-grid">
          <div class="card ring-box">
            <MetricRing
              :value="activeSample?.cpuPct || 0"
              label="CPU 使用率"
              :sub-label="`负载 ${activeSample?.load1m?.toFixed(2) ?? '0.00'} / ${activeSample?.load5m?.toFixed(2) ?? '0.00'}`"
            />
          </div>
          <div class="card ring-box">
            <MetricRing
              :value="activeSample?.memPct || 0"
              label="内存占用"
              :sub-label="`${formatBytes(activeSample?.memUsedBytes || 0)} / ${formatBytes(activeSample?.memTotalBytes || 0)}`"
            />
          </div>
          <div class="card ring-box">
            <MetricRing
              :value="activeSample?.diskMaxPct || 0"
              label="最高磁盘占用"
              :sub-label="`${activeSample?.disks?.length || 0} 个挂载分区`"
            />
          </div>
          <div class="card net-box">
            <div class="net-title">
              <Activity :size="14" style="color: var(--accent)" /> 实时网卡速率
            </div>
            <div class="net-vals tabular">
              <div><span class="dot dot-rx" /> 下行 {{ formatSpeed(activeSample?.netRxBps || 0) }}</div>
              <div><span class="dot dot-tx" /> 上行 {{ formatSpeed(activeSample?.netTxBps || 0) }}</div>
            </div>
          </div>
        </div>

        <div class="charts-grid">
          <div class="card chart-card">
            <div class="chart-head">
              <span>CPU 使用率趋势</span>
              <span class="tabular" style="color: var(--accent)">
                {{ (activeSample?.cpuPct || 0).toFixed(1) }}%
              </span>
            </div>
            <SparklineChart :points="cpuPoints" :max-y="100" color="#2f81f7" legend1="CPU" unit="%" />
          </div>
          <div class="card chart-card">
            <div class="chart-head">
              <span>内存使用率趋势</span>
              <span class="tabular" style="color: var(--warn)">
                {{ (activeSample?.memPct || 0).toFixed(1) }}%
              </span>
            </div>
            <SparklineChart :points="memPoints" :max-y="100" color="#d29922" legend1="内存" unit="%" />
          </div>
          <div class="card chart-card chart-wide">
            <div class="chart-head">
              <span>网络吞吐趋势 (KB/s)</span>
              <span class="tabular" style="color: var(--text-secondary)">
                RX {{ formatSpeed(activeSample?.netRxBps || 0) }} · TX {{ formatSpeed(activeSample?.netTxBps || 0) }}
              </span>
            </div>
            <SparklineChart
              :points="netPoints"
              color="#2f81f7"
              color2="#3fb950"
              legend1="下行"
              legend2="上行"
              unit=" KB/s"
            />
          </div>
        </div>

        <div class="card disk-card">
          <div class="panel-head">
            <span>磁盘分区容量</span>
            <span v-if="loadingHistory" class="badge badge-muted">加载历史中...</span>
          </div>
          <div v-if="!activeSample || activeSample.disks.length === 0" class="empty-disks">
            暂无磁盘分区采样数据
          </div>
          <div v-else class="disk-list">
            <div v-for="d in activeSample.disks" :key="d.mount" class="disk-row">
              <div class="disk-meta">
                <span class="mono">{{ d.mount }}</span>
                <span class="text-muted">{{ d.filesystem }}</span>
                <span class="tabular">
                  {{ formatBytes(d.usedBytes) }} / {{ formatBytes(d.totalBytes) }} ({{ d.usedPct.toFixed(1) }}%)
                </span>
              </div>
              <div class="progress-track">
                <div
                  class="progress-fill"
                  :style="{
                    width: `${Math.min(100, d.usedPct)}%`,
                    background: d.usedPct >= 85 ? 'var(--danger)' : d.usedPct >= 70 ? 'var(--warn)' : 'var(--accent)',
                  }"
                />
              </div>
            </div>
          </div>
        </div>
      </section>
    </div>
  </div>
</template>

<style scoped>
.dash-page {
  display: flex;
  flex-direction: column;
  gap: 14px;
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
.empty-box {
  padding: 48px 24px;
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
.dash-main {
  display: grid;
  grid-template-columns: 260px 1fr;
  gap: 14px;
  align-items: start;
}
.node-list {
  padding: 12px;
}
.panel-head {
  display: flex;
  justify-content: space-between;
  align-items: center;
  font-weight: 600;
  margin-bottom: 10px;
}
.node-items {
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.node-row {
  width: 100%;
  text-align: left;
  background: transparent;
  border: 1px solid transparent;
  border-radius: var(--radius-md);
  padding: 9px 10px;
  color: var(--text-primary);
  transition: background 150ms ease, border-color 150ms ease;
}
.node-row:hover {
  background: var(--bg-hover);
}
.node-row.active {
  background: var(--accent-soft);
  border-color: rgba(47, 129, 247, 0.45);
}
.node-row-top {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 6px;
}
.node-name {
  font-weight: 600;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.node-row-sub {
  display: flex;
  justify-content: space-between;
  font-size: 11.5px;
  color: var(--text-secondary);
  margin-top: 4px;
}
.detail-col {
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.detail-header {
  padding: 14px 16px;
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 12px;
  flex-wrap: wrap;
}
.detail-title-row {
  display: flex;
  align-items: center;
  gap: 8px;
}
.detail-title-row h2 {
  margin: 0;
  font-size: 17px;
}
.detail-meta {
  font-size: 12px;
  color: var(--text-secondary);
  margin-top: 4px;
}
.header-actions {
  display: flex;
  gap: 8px;
}
.error-banner {
  padding: 12px 14px;
  border-color: rgba(248, 81, 73, 0.45);
  background: rgba(248, 81, 73, 0.08);
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 12px;
}
.err-left {
  display: flex;
  align-items: flex-start;
  gap: 10px;
  color: var(--danger);
}
.err-title {
  font-weight: 600;
}
.err-msg {
  font-size: 12px;
  color: var(--text-primary);
  margin-top: 2px;
}
.rings-grid {
  display: grid;
  grid-template-columns: repeat(4, 1fr);
  gap: 12px;
}
.ring-box,
.net-box {
  padding: 14px;
}
.net-title {
  display: flex;
  align-items: center;
  gap: 6px;
  font-weight: 600;
  margin-bottom: 10px;
}
.net-vals {
  display: flex;
  flex-direction: column;
  gap: 6px;
  font-size: 12.5px;
}
.dot {
  display: inline-block;
  width: 8px;
  height: 8px;
  border-radius: 50%;
  margin-right: 4px;
}
.dot-rx {
  background: var(--accent);
}
.dot-tx {
  background: var(--ok);
}
.charts-grid {
  display: grid;
  grid-template-columns: repeat(2, 1fr);
  gap: 12px;
}
.chart-wide {
  grid-column: span 2;
}
.chart-card {
  padding: 12px 14px;
}
.chart-head {
  display: flex;
  justify-content: space-between;
  font-size: 12.5px;
  font-weight: 600;
  margin-bottom: 6px;
}
.disk-card {
  padding: 14px 16px;
}
.empty-disks {
  color: var(--text-secondary);
  padding: 8px 0;
}
.disk-list {
  display: flex;
  flex-direction: column;
  gap: 10px;
}
.disk-meta {
  display: flex;
  justify-content: space-between;
  gap: 10px;
  font-size: 12px;
  margin-bottom: 4px;
}
.text-muted {
  color: var(--text-muted);
}
.progress-track {
  height: 7px;
  background: var(--bg-hover);
  border-radius: 999px;
  overflow: hidden;
}
.progress-fill {
  height: 100%;
  border-radius: 999px;
  transition: width 300ms ease;
}
</style>
