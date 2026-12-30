<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { Activity, AlertTriangle, RefreshCw, SlidersHorizontal, Tag, Terminal, WifiOff, Wrench } from 'lucide-vue-next'
import type { MetricSample, NodeRuntimeState, ServerConfig } from '../api/tauri'
import { api, isTauriEnv } from '../api/tauri'
import MetricRing from '../components/MetricRing.vue'
import SparklineChart from '../components/SparklineChart.vue'
import { formatBytes, formatSpeed, formatTime, formatUptime, statusLabel } from '../utils/format'

const props = defineProps<{
  server: ServerConfig | null
  runtime: NodeRuntimeState | null
  visible?: boolean
}>()

const emit = defineEmits<{
  (e: 'refresh-one', serverId: number): void
  (e: 'open-terminal', serverId: number): void
  (e: 'open-ops', serverId: number): void
  (e: 'open-menu-config'): void
}>()

const history = ref<MetricSample[]>([])
const loadingHistory = ref(false)

async function loadHistory(serverId: number) {
  if (!isTauriEnv()) return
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
  () => [props.server?.id, props.visible] as const,
  ([id, vis], prev) => {
    const prevId = prev?.[0]
    if (!id) {
      history.value = []
      return
    }
    if (id !== prevId || vis !== false) {
      void loadHistory(id)
    }
  },
  { immediate: true }
)

watch(
  () => props.runtime?.latestSample?.ts,
  () => {
    const id = props.server?.id
    const latest = props.runtime?.latestSample
    if (!id || !latest) return
    const lastTs = history.value.length > 0 ? history.value[history.value.length - 1].ts : 0
    if (latest.ts > lastTs) {
      history.value = [...history.value.slice(-59), latest]
    }
  }
)

const activeSample = computed(() => props.runtime?.latestSample ?? null)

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
  <div v-if="server" class="detail-col">
    <div class="card detail-header">
      <div class="detail-left">
        <div class="detail-title-row">
          <h2>{{ server.name }}</h2>
          <span class="badge" :class="statusLabel(runtime?.status || 'idle').cls">
            {{ statusLabel(runtime?.status || 'idle').text }}
          </span>
          <span v-if="server.osInfo" class="badge badge-muted">{{ server.osInfo }}</span>
          <span v-if="server.groupName" class="badge badge-muted">{{ server.groupName }}</span>
        </div>
        <div class="detail-meta mono">
          {{ server.username }}@{{ server.host }}:{{ server.port }} · 采集周期 {{ server.pollIntervalSec }}s · 在线时长
          {{ formatUptime(activeSample?.uptimeSec || 0) }}
        </div>
        <div v-if="server.tags && server.tags.length > 0" class="detail-tags">
          <span v-for="tag in server.tags" :key="tag" class="tag-pill">
            <Tag :size="10" /> {{ tag }}
          </span>
        </div>
      </div>
      <div class="header-actions">
        <button class="btn btn-primary" @click="emit('open-terminal', server.id)">
          <Terminal :size="14" /> 打开终端
        </button>
        <button class="btn" @click="emit('refresh-one', server.id)">
          <RefreshCw :size="14" /> 立即采集 / 重连
        </button>
        <button class="btn" @click="emit('open-ops', server.id)">
          <Wrench :size="14" /> 运维接管
        </button>
        <button class="btn" @click="emit('open-menu-config')">
          <SlidersHorizontal :size="14" /> 菜单配置
        </button>
      </div>
    </div>

    <div
      v-if="runtime && runtime.status !== 'online' && runtime.lastError"
      class="card error-banner"
    >
      <div class="err-left">
        <AlertTriangle v-if="runtime.status === 'fingerprint_mismatch'" :size="18" />
        <WifiOff v-else :size="18" />
        <div>
          <div class="err-title">连接异常说明</div>
          <div class="err-msg">{{ runtime.lastError }}</div>
        </div>
      </div>
      <button
        v-if="runtime.status === 'fingerprint_mismatch'"
        class="btn btn-danger btn-sm"
        @click="resetFingerprint(server.id)"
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
  </div>
</template>

<style scoped>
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
.detail-left {
  display: flex;
  flex-direction: column;
  gap: 5px;
}
.detail-title-row {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.detail-title-row h2 {
  margin: 0;
  font-size: 17px;
}
.detail-meta {
  font-size: 12px;
  color: var(--text-secondary);
}
.detail-tags {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}
.tag-pill {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding: 2px 8px;
  border-radius: 999px;
  font-size: 11px;
  color: var(--accent);
  background: var(--accent-soft);
  border: 1px solid rgba(47, 129, 247, 0.28);
}
.header-actions {
  display: flex;
  gap: 8px;
  flex-wrap: wrap;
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
.panel-head {
  display: flex;
  justify-content: space-between;
  align-items: center;
  font-weight: 600;
  margin-bottom: 10px;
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
