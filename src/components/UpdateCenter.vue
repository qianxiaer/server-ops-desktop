<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from 'vue'
import { Download, RefreshCw, X } from 'lucide-vue-next'
import type {
  DownloadedUpdateInfo,
  UpdateCheckResult,
  UpdateProgressEvent,
} from '../api/tauri'
import { api, isTauriEnv, subscribeUpdateProgress } from '../api/tauri'

const inTauri = isTauriEnv()
const checking = ref(false)
const result = ref<UpdateCheckResult | null>(null)
const bannerDismissed = ref(false)
const modalOpen = ref(false)
const notice = ref('')
const error = ref('')
const downloading = ref(false)
const cancelled = ref(false)
const progress = ref<UpdateProgressEvent | null>(null)
const downloaded = ref<DownloadedUpdateInfo | null>(null)
const applying = ref(false)
let unlisten: (() => void) | null = null

const showBanner = computed(
  () => !!result.value?.hasUpdate && !bannerDismissed.value && !modalOpen.value
)
const asset = computed(() => result.value?.preferredAsset ?? null)
const canDownload = computed(
  () =>
    !!asset.value &&
    !!result.value?.sha256sumsUrl &&
    !downloading.value &&
    !downloaded.value &&
    !applying.value
)

function formatBytes(n: number): string {
  if (!n) return '未知大小'
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(0)} KB`
  return `${(n / 1024 / 1024).toFixed(1)} MB`
}

function formatSpeed(bps: number): string {
  if (!bps) return ''
  return ` · ${formatBytes(bps)}/s`
}

const stageText = computed(() => {
  if (applying.value) {
    return asset.value?.kind === 'installer' ? '正在启动安装程序…' : '正在重启更新…'
  }
  switch (progress.value?.stage) {
    case 'fetching_sums':
      return '正在获取校验清单…'
    case 'downloading':
      return `正在下载 ${formatBytes(progress.value.downloaded)} / ${formatBytes(progress.value.total)}${formatSpeed(progress.value.speedBps)}`
    case 'verifying':
      return '正在校验 SHA-256 与版本号…'
    case 'ready':
      return '下载完成，校验通过'
    default:
      return ''
  }
})

/** manual=true 为用户点「检查更新」：无新版/失败都要给反馈；启动静默检查只在有新版时出横幅。 */
async function check(manual: boolean) {
  if (!inTauri || checking.value || downloading.value || applying.value) return
  checking.value = true
  if (manual) {
    error.value = ''
    notice.value = ''
  }
  try {
    const r = await api.checkForUpdates()
    result.value = r
    if (!r.hasUpdate || (downloaded.value && downloaded.value.targetVersion !== r.latestVersion)) {
      downloaded.value = null
      progress.value = null
    } else if (manual && !downloaded.value) {
      progress.value = null
    }
    if (r.hasUpdate) {
      bannerDismissed.value = false
      if (manual) modalOpen.value = true
    } else if (manual) {
      notice.value = `已是最新版本（v${r.currentVersion}）`
      modalOpen.value = true
    }
  } catch (e) {
    if (manual) {
      error.value = e instanceof Error ? e.message : String(e)
      modalOpen.value = true
    }
    // 静默检查失败不打扰用户
  } finally {
    checking.value = false
  }
}

async function startDownload() {
  const r = result.value
  const a = asset.value
  if (!r || !a || !r.sha256sumsUrl || downloading.value || applying.value) return
  error.value = ''
  cancelled.value = false
  downloading.value = true
  progress.value = null
  let info: DownloadedUpdateInfo | null = null
  try {
    info = await api.downloadUpdate({
      targetVersion: r.latestVersion,
      assetName: a.name,
      assetKind: a.kind,
      downloadUrl: a.downloadUrl,
      expectedSha256: a.sha256 ?? null,
      sha256sumsUrl: r.sha256sumsUrl,
      expectedSize: a.size,
    })
    downloaded.value = info
  } catch (e) {
    error.value = e instanceof Error ? e.message : String(e)
  } finally {
    downloading.value = false
  }
  if (info && !cancelled.value && !r.isDevBuild) {
    await applyAndRestart()
  }
}

async function cancelDownload() {
  cancelled.value = true
  await api.cancelUpdateDownload().catch(() => undefined)
}

async function applyAndRestart() {
  if (!downloaded.value || applying.value) return
  applying.value = true
  error.value = ''
  try {
    // 只回传后端下载会话 ID，路径/版本/摘要全由后端会话决定
    await api.applyUpdateAndRestart(downloaded.value.sessionId)
  } catch (e) {
    error.value = e instanceof Error ? e.message : String(e)
    applying.value = false
  }
}

function closeModal() {
  if (downloading.value || applying.value) return
  modalOpen.value = false
}

onMounted(async () => {
  unlisten = await subscribeUpdateProgress((p) => {
    progress.value = p
  })
  // 启动后静默检查一次（延迟几秒，不抢首屏与监控轮询）
  if (inTauri) {
    setTimeout(() => void check(false), 4000)
  }
})

onUnmounted(() => {
  unlisten?.()
})

defineExpose({ check, checking })
</script>

<template>
  <!-- 有新版横幅 -->
  <div v-if="showBanner" class="update-banner">
    <Download :size="15" />
    <span>
      发现新版本 <strong>v{{ result?.latestVersion }}</strong>
      （当前 v{{ result?.currentVersion }}）
    </span>
    <button class="banner-btn primary" @click="modalOpen = true">查看并更新</button>
    <button class="banner-btn" @click="bannerDismissed = true">稍后</button>
  </div>

  <!-- 更新弹窗 -->
  <div v-if="modalOpen" class="modal-mask" @click.self="closeModal">
    <div class="modal">
      <div class="modal-head">
        <span class="modal-title">检查更新</span>
        <button class="icon-btn" :disabled="downloading || applying" @click="closeModal">
          <X :size="16" />
        </button>
      </div>

      <div v-if="notice" class="notice ok">{{ notice }}</div>
      <div v-if="error" class="notice danger">{{ error }}</div>

      <template v-if="result?.hasUpdate">
        <div class="ver-line">
          当前 v{{ result.currentVersion }} → 新版
          <strong>v{{ result.latestVersion }}</strong>
          <span v-if="result.isDevBuild" class="dev-tag">开发构建不可热替换</span>
        </div>
        <div v-if="asset" class="asset-line">
          {{ asset.name }}（{{ formatBytes(asset.size) }}，{{
            asset.kind === 'installer' ? '安装包' : '便携版热替换'
          }}）
        </div>
        <div v-if="!result.canHotSwap && result.writableReason" class="hint">
          当前目录不可写，无法热替换：{{ result.writableReason }}
        </div>
        <pre v-if="result.notes" class="notes">{{ result.notes }}</pre>

        <div v-if="downloading || progress" class="progress-wrap">
          <div class="progress-bar">
            <div
              class="progress-fill"
              :style="{ width: `${Math.min(100, progress?.percent ?? 0)}%` }"
            />
          </div>
          <div class="hint">{{ stageText }}</div>
        </div>

        <div class="modal-foot">
          <button v-if="downloading" class="btn" @click="cancelDownload">取消下载</button>
          <button
            v-else-if="!downloaded"
            class="btn primary"
            :disabled="!canDownload"
            @click="startDownload"
          >
            <Download v-if="result.isDevBuild || asset?.kind === 'installer'" :size="14" />
            <RefreshCw v-else :size="14" />
            {{
              result.isDevBuild
                ? '下载更新'
                : asset?.kind === 'installer'
                  ? '下载并启动安装'
                  : '一键更新并重启'
            }}
          </button>
          <button
            v-else
            class="btn primary"
            :disabled="applying || result.isDevBuild"
            @click="applyAndRestart"
          >
            <RefreshCw :size="14" :class="{ spinning: applying }" />
            {{
              applying
                ? asset?.kind === 'installer'
                  ? '正在启动安装程序…'
                  : '正在重启更新…'
                : asset?.kind === 'installer'
                  ? '启动安装程序并退出'
                  : '立即重启更新'
            }}
          </button>
          <button class="btn" :disabled="downloading || applying" @click="closeModal">
            稍后再说
          </button>
        </div>
      </template>

      <div v-else class="modal-foot">
        <button class="btn" @click="closeModal">关闭</button>
      </div>
    </div>
  </div>
</template>

<style scoped>
.update-banner {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 9px 14px;
  margin-bottom: 14px;
  border: 1px solid rgba(47, 129, 247, 0.45);
  background: var(--accent-soft);
  border-radius: var(--radius-md);
  font-size: 13px;
}
.banner-btn {
  padding: 4px 12px;
  border-radius: var(--radius-sm);
  border: 1px solid var(--border-strong);
  background: var(--bg-elevated);
  color: var(--text-primary);
  font-size: 12.5px;
  cursor: pointer;
}
.banner-btn.primary {
  background: var(--accent);
  border-color: var(--accent);
  color: #fff;
  margin-left: auto;
}
.modal-mask {
  position: fixed;
  inset: 0;
  background: rgba(0, 0, 0, 0.55);
  display: flex;
  align-items: center;
  justify-content: center;
  z-index: 100;
}
.modal {
  width: min(520px, calc(100vw - 48px));
  max-height: calc(100vh - 80px);
  overflow-y: auto;
  background: var(--bg-surface);
  border: 1px solid var(--border-strong);
  border-radius: var(--radius-lg);
  padding: 18px 20px;
}
.modal-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  margin-bottom: 12px;
}
.modal-title {
  font-size: 15px;
  font-weight: 700;
}
.icon-btn {
  border: none;
  background: transparent;
  color: var(--text-secondary);
  cursor: pointer;
  padding: 4px;
}
.notice {
  padding: 9px 12px;
  border-radius: var(--radius-md);
  margin-bottom: 12px;
  font-size: 13px;
  word-break: break-word;
}
.notice.ok {
  background: var(--ok-soft);
  color: var(--ok);
}
.notice.danger {
  background: var(--danger-soft);
  color: var(--danger);
}
.ver-line {
  font-size: 14px;
  margin-bottom: 6px;
}
.dev-tag {
  margin-left: 8px;
  font-size: 11px;
  color: var(--warn);
}
.asset-line {
  color: var(--text-secondary);
  font-size: 12.5px;
  margin-bottom: 8px;
}
.hint {
  color: var(--text-secondary);
  font-size: 12px;
  margin-top: 6px;
}
.notes {
  white-space: pre-wrap;
  word-break: break-word;
  font-family: var(--font-sans);
  font-size: 12.5px;
  color: var(--text-secondary);
  background: var(--bg-elevated);
  border: 1px solid var(--border-subtle);
  border-radius: var(--radius-md);
  padding: 10px 12px;
  max-height: 220px;
  overflow-y: auto;
}
.progress-wrap {
  margin-top: 12px;
}
.progress-bar {
  height: 8px;
  border-radius: 4px;
  background: var(--bg-hover);
  overflow: hidden;
}
.progress-fill {
  height: 100%;
  background: var(--accent);
  transition: width 150ms ease;
}
.modal-foot {
  display: flex;
  gap: 10px;
  margin-top: 16px;
}
.btn {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 7px 16px;
  border-radius: var(--radius-md);
  border: 1px solid var(--border-strong);
  background: var(--bg-elevated);
  color: var(--text-primary);
  font-size: 13px;
  cursor: pointer;
}
.btn.primary {
  background: var(--accent);
  border-color: var(--accent);
  color: #fff;
}
.btn:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}
.spinning {
  animation: spin 1s linear infinite;
}
@keyframes spin {
  from {
    transform: rotate(0deg);
  }
  to {
    transform: rotate(360deg);
  }
}
</style>
