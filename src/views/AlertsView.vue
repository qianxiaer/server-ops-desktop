<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { Bell, Copy, Edit3, Plus, Power, RefreshCw, Send, Trash2 } from 'lucide-vue-next'
import type { AlertChannel, AlertChannelInput, AlertEvent, AlertRule, AlertRuleInput, ServerConfig } from '../api/tauri'
import { api } from '../api/tauri'
import ContextMenu, { type ContextMenuItem } from '../components/ContextMenu.vue'
import { copyToClipboard } from '../utils/clipboard'
import { formatDateTime } from '../utils/format'

const props = defineProps<{
  servers: ServerConfig[]
  events: AlertEvent[]
  lockedServerId?: number | null
}>()

const emit = defineEmits<{
  (e: 'refresh-events'): void
}>()

const subTab = ref<'rules' | 'channels' | 'history'>('rules')
const onlyCurrentServer = ref(true)
const rules = ref<AlertRule[]>([])
const channels = ref<AlertChannel[]>([])
const toastMsg = ref('')

const visibleRules = computed(() => {
  if (!props.lockedServerId || !onlyCurrentServer.value) return rules.value
  return rules.value.filter((r) => r.serverId === null || r.serverId === props.lockedServerId)
})

const visibleEvents = computed(() => {
  if (!props.lockedServerId || !onlyCurrentServer.value) return props.events
  return props.events.filter((e) => e.serverId === props.lockedServerId)
})

const showRuleModal = ref(false)
const ruleForm = ref<AlertRuleInput>({
  id: null,
  serverId: null,
  name: '',
  metricType: 'cpu',
  threshold: 85,
  consecutiveHits: 3,
  cooldownSec: 900,
  channelIds: [],
  notifyRecovery: true,
  autoHealEnabled: false,
  autoHealCmd: '',
  enabled: true,
})

const showChModal = ref(false)
const chForm = ref<AlertChannelInput>({
  id: null,
  name: '',
  channelType: 'feishu',
  config: { webhookUrl: '', provider: 'serverchan', host: '', port: 465, username: '', from: '', to: '' },
  secret: '',
  enabled: true,
})

async function loadAll() {
  try {
    const [r, c] = await Promise.all([api.listAlertRules(), api.listAlertChannels()])
    rules.value = r
    channels.value = c
  } catch {
    // 非 Tauri 环境忽略
  }
}

onMounted(loadAll)

function openAddRule() {
  ruleForm.value = {
    id: null,
    serverId: props.lockedServerId ?? null,
    name: '',
    metricType: 'cpu',
    threshold: 85,
    consecutiveHits: 3,
    cooldownSec: 900,
    channelIds: channels.value.length > 0 ? [channels.value[0].id] : [],
    notifyRecovery: true,
    autoHealEnabled: false,
    autoHealCmd: '',
    enabled: true,
  }
  showRuleModal.value = true
}

function openEditRule(r: AlertRule) {
  ruleForm.value = {
    id: r.id,
    serverId: r.serverId,
    name: r.name,
    metricType: r.metricType,
    threshold: r.threshold,
    consecutiveHits: r.consecutiveHits,
    cooldownSec: r.cooldownSec,
    channelIds: [...r.channelIds],
    notifyRecovery: r.notifyRecovery,
    autoHealEnabled: r.autoHealEnabled,
    autoHealCmd: r.autoHealCmd,
    enabled: r.enabled,
  }
  showRuleModal.value = true
}

async function saveRule() {
  try {
    await api.saveAlertRule(ruleForm.value)
    showRuleModal.value = false
    toastMsg.value = '告警规则已保存'
    await loadAll()
  } catch (e) {
    toastMsg.value = `保存失败: ${e}`
  }
}

async function removeRule(id: number) {
  await api.deleteAlertRule(id)
  await loadAll()
}

function openAddCh() {
  chForm.value = {
    id: null,
    name: '',
    channelType: 'feishu',
    config: { webhookUrl: '', provider: 'serverchan', host: '', port: 465, username: '', from: '', to: '' },
    secret: '',
    enabled: true,
  }
  showChModal.value = true
}

function openEditCh(c: AlertChannel) {
  chForm.value = {
    id: c.id,
    name: c.name,
    channelType: c.channelType,
    config: { ...c.config },
    secret: '',
    enabled: c.enabled,
  }
  showChModal.value = true
}

async function saveCh() {
  try {
    await api.saveAlertChannel({
      ...chForm.value,
      secret: chForm.value.secret ? chForm.value.secret : null,
    })
    showChModal.value = false
    toastMsg.value = '通知渠道已保存'
    await loadAll()
  } catch (e) {
    toastMsg.value = `保存失败: ${e}`
  }
}

async function removeCh(id: number) {
  await api.deleteAlertChannel(id)
  await loadAll()
}

async function testCh(c: AlertChannel) {
  try {
    const res = await api.testAlertChannel(c.id)
    toastMsg.value = `${c.name}: ${res}`
  } catch (e) {
    toastMsg.value = `${c.name} 发送失败: ${e}`
  }
}

function metricText(t: string) {
  const map: Record<string, string> = {
    cpu: 'CPU 使用率 ≥',
    mem: '内存使用率 ≥',
    disk: '最大磁盘占用 ≥',
    offline: '节点离线',
  }
  return map[t] || t
}

function chTypeText(t: string) {
  const map: Record<string, string> = {
    desktop: 'Windows 桌面弹窗',
    feishu: '飞书机器人',
    wecom: '企业微信机器人',
    serverchan: '微信推送 (Server酱/PushPlus)',
    webhook: '通用 Webhook',
    smtp: 'SMTP 邮件',
  }
  return map[t] || t
}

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

async function toggleRuleEnabled(r: AlertRule) {
  try {
    await api.saveAlertRule({
      id: r.id,
      serverId: r.serverId,
      name: r.name,
      metricType: r.metricType,
      threshold: r.threshold,
      consecutiveHits: r.consecutiveHits,
      cooldownSec: r.cooldownSec,
      channelIds: [...r.channelIds],
      notifyRecovery: r.notifyRecovery,
      autoHealEnabled: r.autoHealEnabled,
      autoHealCmd: r.autoHealCmd,
      enabled: !r.enabled,
    })
    toastMsg.value = `${r.name} 已${r.enabled ? '停用' : '启用'}`
    await loadAll()
  } catch (e) {
    toastMsg.value = `操作失败: ${e}`
  }
}

function openRuleMenu(r: AlertRule, ev: MouseEvent) {
  ctxMenu.value = {
    open: true,
    x: ev.clientX,
    y: ev.clientY,
    title: r.name,
    subtitle: `${metricText(r.metricType)}${r.metricType === 'offline' ? '' : ` ${r.threshold}%`}`,
    items: [
      { label: '编辑规则', icon: Edit3, action: () => openEditRule(r) },
      {
        label: r.enabled ? '停用规则' : '启用规则',
        icon: Power,
        action: () => void toggleRuleEnabled(r),
      },
      { divider: true },
      {
        label: '删除规则',
        icon: Trash2,
        danger: true,
        action: () => void removeRule(r.id),
      },
    ],
  }
}

function openChannelMenu(c: AlertChannel, ev: MouseEvent) {
  ctxMenu.value = {
    open: true,
    x: ev.clientX,
    y: ev.clientY,
    title: c.name,
    subtitle: chTypeText(c.channelType),
    items: [
      { label: '测试推送', icon: Send, action: () => void testCh(c) },
      { label: '编辑渠道', icon: Edit3, action: () => openEditCh(c) },
      { divider: true },
      {
        label: '删除渠道',
        icon: Trash2,
        danger: true,
        action: () => void removeCh(c.id),
      },
    ],
  }
}

function openEventMenu(evItem: AlertEvent, ev: MouseEvent) {
  const detail = `[${evItem.serverName}] ${evItem.ruleName}: ${evItem.message}`
  ctxMenu.value = {
    open: true,
    x: ev.clientX,
    y: ev.clientY,
    title: evItem.serverName,
    subtitle: evItem.ruleName,
    items: [
      {
        label: '复制告警详情',
        icon: Copy,
        action: async () => {
          const ok = await copyToClipboard(detail)
          toastMsg.value = ok ? '已复制告警详情' : '复制失败'
        },
      },
      {
        label: '刷新告警流水',
        icon: RefreshCw,
        action: () => emit('refresh-events'),
      },
    ],
  }
}
</script>

<template>
  <div class="alerts-page">
    <div class="toolbar">
      <div>
        <h2 class="page-title">自动告警与受控自愈</h2>
        <div class="page-sub">支持连续命中防抖、冷却静默、恢复通知以及多渠道推送。</div>
      </div>
      <div class="tabs">
        <button class="btn" :class="{ 'btn-primary': subTab === 'rules' }" @click="subTab = 'rules'">
          告警规则 ({{ visibleRules.length }})
        </button>
        <button class="btn" :class="{ 'btn-primary': subTab === 'channels' }" @click="subTab = 'channels'">
          通知渠道 ({{ channels.length }})
        </button>
        <button
          class="btn"
          :class="{ 'btn-primary': subTab === 'history' }"
          @click="subTab = 'history'; emit('refresh-events')"
        >
          告警历史 ({{ visibleEvents.length }})
        </button>
      </div>
    </div>

    <div v-if="toastMsg" class="card banner-info">
      <span>{{ toastMsg }}</span>
      <button class="btn btn-sm" @click="toastMsg = ''">关闭</button>
    </div>

    <!-- 规则列表 -->
    <div v-if="subTab === 'rules'" class="card panel">
      <div class="panel-head">
        <span>监控规则列表</span>
        <div class="row-actions">
          <button
            v-if="lockedServerId"
            class="btn btn-sm"
            @click="onlyCurrentServer = !onlyCurrentServer"
          >
            {{ onlyCurrentServer ? '仅看当前节点（含全局）' : '显示全部节点' }}
          </button>
          <button class="btn btn-primary btn-sm" @click="openAddRule"><Plus :size="13" /> 新建规则</button>
        </div>
      </div>
      <table class="tbl">
        <thead>
          <tr>
            <th>规则名称</th>
            <th>作用节点</th>
            <th>触发条件</th>
            <th>防抖 / 冷却</th>
            <th>自愈动作</th>
            <th>状态</th>
            <th style="text-align: right">操作</th>
          </tr>
        </thead>
        <tbody>
          <tr v-if="visibleRules.length === 0">
            <td colspan="7" class="empty-cell">暂无告警规则，点击右上角「新建规则」。</td>
          </tr>
          <tr v-for="r in visibleRules" :key="r.id" @contextmenu.prevent.stop="openRuleMenu(r, $event)">
            <td><strong>{{ r.name }}</strong></td>
            <td>{{ r.serverId ? servers.find((s) => s.id === r.serverId)?.name || `#${r.serverId}` : '全部节点' }}</td>
            <td class="tabular">
              {{ metricText(r.metricType) }} {{ r.metricType === 'offline' ? '' : `${r.threshold}%` }}
            </td>
            <td class="tabular">连续 {{ r.consecutiveHits }} 次 / 冷却 {{ r.cooldownSec }}s</td>
            <td class="mono">{{ r.autoHealEnabled && r.autoHealCmd ? r.autoHealCmd : '未开启' }}</td>
            <td>
              <span class="badge" :class="r.enabled ? 'badge-ok' : 'badge-muted'">
                {{ r.enabled ? '启用' : '停用' }}
              </span>
            </td>
            <td style="text-align: right">
              <div class="row-actions">
                <button class="btn btn-sm" @click="openEditRule(r)">编辑</button>
                <button class="btn btn-sm btn-danger" @click="removeRule(r.id)"><Trash2 :size="12" /></button>
              </div>
            </td>
          </tr>
        </tbody>
      </table>
    </div>

    <!-- 渠道列表 -->
    <div v-if="subTab === 'channels'" class="card panel">
      <div class="panel-head">
        <span>通知渠道配置</span>
        <button class="btn btn-primary btn-sm" @click="openAddCh"><Plus :size="13" /> 添加渠道</button>
      </div>
      <table class="tbl">
        <thead>
          <tr>
            <th>渠道名称</th>
            <th>类型</th>
            <th>凭据</th>
            <th>状态</th>
            <th style="text-align: right">操作</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="c in channels" :key="c.id" @contextmenu.prevent.stop="openChannelMenu(c, $event)">
            <td><strong>{{ c.name }}</strong></td>
            <td>{{ chTypeText(c.channelType) }}</td>
            <td>{{ c.hasSecret ? '已加密保存密钥' : '-' }}</td>
            <td>
              <span class="badge" :class="c.enabled ? 'badge-ok' : 'badge-muted'">
                {{ c.enabled ? '启用' : '停用' }}
              </span>
            </td>
            <td style="text-align: right">
              <div class="row-actions">
                <button class="btn btn-sm" @click="testCh(c)"><Send :size="12" /> 测试推送</button>
                <button class="btn btn-sm" @click="openEditCh(c)">编辑</button>
                <button class="btn btn-sm btn-danger" @click="removeCh(c.id)"><Trash2 :size="12" /></button>
              </div>
            </td>
          </tr>
        </tbody>
      </table>
    </div>

    <!-- 告警历史 -->
    <div v-if="subTab === 'history'" class="card panel">
      <div class="panel-head">
        <span><Bell :size="14" style="vertical-align: -2px" /> 近期告警触发与恢复流水</span>
        <div class="row-actions">
          <button
            v-if="lockedServerId"
            class="btn btn-sm"
            @click="onlyCurrentServer = !onlyCurrentServer"
          >
            {{ onlyCurrentServer ? '仅看当前节点' : '显示全部节点' }}
          </button>
          <button class="btn btn-sm" @click="emit('refresh-events')">刷新</button>
        </div>
      </div>
      <table class="tbl">
        <thead>
          <tr>
            <th>时间</th>
            <th>状态</th>
            <th>节点 / 规则</th>
            <th>详情</th>
            <th>推送结果</th>
            <th>自愈输出</th>
          </tr>
        </thead>
        <tbody>
          <tr v-if="visibleEvents.length === 0">
            <td colspan="6" class="empty-cell">暂无告警历史记录。</td>
          </tr>
          <tr v-for="evItem in visibleEvents" :key="evItem.id" @contextmenu.prevent.stop="openEventMenu(evItem, $event)">
            <td class="tabular">{{ formatDateTime(evItem.triggeredAt) }}</td>
            <td>
              <span class="badge" :class="evItem.state === 'firing' ? 'badge-danger' : 'badge-ok'">
                {{ evItem.state === 'firing' ? '告警中' : '已恢复' }}
              </span>
            </td>
            <td>
              <div><strong>{{ evItem.serverName }}</strong></div>
              <div class="sub">{{ evItem.ruleName }}</div>
            </td>
            <td>{{ evItem.message }}</td>
            <td class="sub">{{ evItem.notifiedStatus }}</td>
            <td class="mono sub">{{ evItem.autoHealOutput || '-' }}</td>
          </tr>
        </tbody>
      </table>
    </div>

    <!-- 规则弹窗 -->
    <div v-if="showRuleModal" class="modal-mask" @click.self="showRuleModal = false">
      <div class="card modal-box">
        <div class="modal-head">
          <h3>{{ ruleForm.id ? '编辑告警规则' : '新建告警规则' }}</h3>
          <button class="btn btn-sm" @click="showRuleModal = false">关闭</button>
        </div>
        <div class="modal-body">
          <div class="form-grid">
            <label>
              <span>规则名称 *</span>
              <input v-model="ruleForm.name" placeholder="例如：CPU 过载告警" />
            </label>
            <label>
              <span>监控范围</span>
              <select v-model="ruleForm.serverId">
                <option :value="null">全部启用节点</option>
                <option v-for="s in servers" :key="s.id" :value="s.id">{{ s.name }}</option>
              </select>
            </label>
            <label>
              <span>监控指标</span>
              <select v-model="ruleForm.metricType">
                <option value="cpu">CPU 使用率 (%)</option>
                <option value="mem">内存使用率 (%)</option>
                <option value="disk">最高磁盘占比 (%)</option>
                <option value="offline">节点离线</option>
              </select>
            </label>
            <label>
              <span>触发阈值 (%)</span>
              <input
                v-model.number="ruleForm.threshold"
                type="number"
                :disabled="ruleForm.metricType === 'offline'"
              />
            </label>
            <label>
              <span>连续命中次数</span>
              <input v-model.number="ruleForm.consecutiveHits" type="number" min="1" max="20" />
            </label>
            <label>
              <span>冷却静默期 (秒)</span>
              <input v-model.number="ruleForm.cooldownSec" type="number" min="30" max="86400" />
            </label>
          </div>
          <div>
            <div class="lbl">关联通知渠道</div>
            <div class="chk-list">
              <label v-for="c in channels" :key="c.id" class="chk">
                <input v-model="ruleForm.channelIds" type="checkbox" :value="c.id" />
                <span>{{ c.name }}</span>
              </label>
            </div>
          </div>
          <div class="chk-list">
            <label class="chk">
              <input v-model="ruleForm.notifyRecovery" type="checkbox" />
              <span>恢复正常后发送恢复通知</span>
            </label>
            <label class="chk">
              <input v-model="ruleForm.enabled" type="checkbox" />
              <span>启用该规则</span>
            </label>
          </div>
          <div class="heal-box">
            <label class="chk">
              <input v-model="ruleForm.autoHealEnabled" type="checkbox" />
              <span>开启告警联动自愈命令（谨慎开启，受宝塔安全护栏校验）</span>
            </label>
            <input
              v-if="ruleForm.autoHealEnabled"
              v-model="ruleForm.autoHealCmd"
              class="mono"
              placeholder="例如：systemctl restart php-fpm-82"
              style="width: 100%; margin-top: 8px"
            />
          </div>
        </div>
        <div class="modal-foot">
          <button class="btn" @click="showRuleModal = false">取消</button>
          <button class="btn btn-primary" @click="saveRule">保存规则</button>
        </div>
      </div>
    </div>

    <!-- 渠道弹窗 -->
    <div v-if="showChModal" class="modal-mask" @click.self="showChModal = false">
      <div class="card modal-box">
        <div class="modal-head">
          <h3>{{ chForm.id ? '编辑通知渠道' : '添加通知渠道' }}</h3>
          <button class="btn btn-sm" @click="showChModal = false">关闭</button>
        </div>
        <div class="modal-body">
          <div class="form-grid">
            <label>
              <span>渠道名称 *</span>
              <input v-model="chForm.name" placeholder="例如：运维飞书群" />
            </label>
            <label>
              <span>渠道类型</span>
              <select v-model="chForm.channelType">
                <option value="feishu">飞书机器人 Webhook</option>
                <option value="wecom">企业微信机器人 Webhook</option>
                <option value="serverchan">微信推送 (Server酱 / PushPlus)</option>
                <option value="webhook">通用 HTTP Webhook</option>
                <option value="smtp">SMTP 邮件</option>
                <option value="desktop">Windows 桌面弹窗</option>
              </select>
            </label>
          </div>

          <template v-if="['feishu', 'wecom', 'webhook'].includes(chForm.channelType)">
            <label class="col-lbl">
              <span>Webhook URL *</span>
              <input v-model="(chForm.config as any).webhookUrl" placeholder="https://open.feishu.cn/open-apis/bot/v2/hook/..." />
            </label>
            <label v-if="chForm.channelType !== 'wecom'" class="col-lbl">
              <span>{{ chForm.channelType === 'feishu' ? '加签密钥 Secret (可选)' : 'Bearer Token (可选)' }}</span>
              <input v-model="chForm.secret" type="password" placeholder="留空表示不更新或不使用签名" />
            </label>
          </template>

          <template v-if="chForm.channelType === 'serverchan'">
            <div class="form-grid">
              <label>
                <span>推送服务商</span>
                <select v-model="(chForm.config as any).provider">
                  <option value="serverchan">Server酱 (Turbo)</option>
                  <option value="pushplus">PushPlus</option>
                </select>
              </label>
              <label>
                <span>SendKey / Token *</span>
                <input v-model="chForm.secret" type="password" placeholder="输入 SendKey 或 Token" />
              </label>
            </div>
          </template>

          <template v-if="chForm.channelType === 'smtp'">
            <div class="form-grid">
              <label><span>SMTP 主机</span><input v-model="(chForm.config as any).host" placeholder="smtp.qq.com" /></label>
              <label><span>端口 (465 SSL / 587 STARTTLS)</span><input v-model.number="(chForm.config as any).port" type="number" /></label>
              <label><span>邮箱账号</span><input v-model="(chForm.config as any).username" placeholder="user@qq.com" /></label>
              <label><span>授权码 / 密码</span><input v-model="chForm.secret" type="password" /></label>
              <label><span>发件人 (From)</span><input v-model="(chForm.config as any).from" placeholder="user@qq.com" /></label>
              <label><span>收件人 (To)</span><input v-model="(chForm.config as any).to" placeholder="admin@example.com" /></label>
            </div>
          </template>

          <label class="chk">
            <input v-model="chForm.enabled" type="checkbox" />
            <span>启用该通知渠道</span>
          </label>
        </div>
        <div class="modal-foot">
          <button class="btn" @click="showChModal = false">取消</button>
          <button class="btn btn-primary" @click="saveCh">保存渠道</button>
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
.alerts-page {
  display: flex;
  flex-direction: column;
  gap: 14px;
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
.tabs {
  display: flex;
  gap: 8px;
}
.banner-info {
  padding: 10px 14px;
  border-color: rgba(47, 129, 247, 0.4);
  background: var(--accent-soft);
  display: flex;
  justify-content: space-between;
  align-items: center;
}
.panel {
  overflow-x: auto;
}
.panel-head {
  padding: 12px 16px;
  border-bottom: 1px solid var(--border-subtle);
  display: flex;
  justify-content: space-between;
  align-items: center;
  font-weight: 600;
}
.tbl {
  width: 100%;
  border-collapse: collapse;
}
.tbl th,
.tbl td {
  padding: 10px 14px;
  border-bottom: 1px solid var(--border-subtle);
  text-align: left;
}
.tbl th {
  font-size: 12px;
  color: var(--text-secondary);
}
.tbl tr:last-child td {
  border-bottom: none;
}
.sub {
  font-size: 11.5px;
  color: var(--text-secondary);
}
.row-actions {
  display: inline-flex;
  gap: 6px;
}
.empty-cell {
  text-align: center;
  color: var(--text-secondary);
  padding: 32px !important;
}
.modal-mask {
  position: fixed;
  inset: 0;
  background: rgba(0, 0, 0, 0.62);
  display: flex;
  align-items: center;
  justify-content: center;
  z-index: 40;
  padding: 20px;
}
.modal-box {
  width: 100%;
  max-width: 620px;
  max-height: 90vh;
  display: flex;
  flex-direction: column;
}
.modal-head {
  padding: 14px 18px;
  border-bottom: 1px solid var(--border-subtle);
  display: flex;
  justify-content: space-between;
  align-items: center;
}
.modal-head h3 {
  margin: 0;
}
.modal-body {
  padding: 16px 18px;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.modal-foot {
  padding: 12px 18px;
  border-top: 1px solid var(--border-subtle);
  display: flex;
  justify-content: flex-end;
  gap: 8px;
}
.form-grid {
  display: grid;
  grid-template-columns: repeat(2, 1fr);
  gap: 10px;
}
.form-grid label,
.col-lbl {
  display: flex;
  flex-direction: column;
  gap: 5px;
  font-size: 12px;
  color: var(--text-secondary);
}
.lbl {
  font-size: 12px;
  color: var(--text-secondary);
  margin-bottom: 6px;
}
.chk-list {
  display: flex;
  flex-wrap: wrap;
  gap: 14px;
}
.chk {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  cursor: pointer;
}
.heal-box {
  padding: 10px 12px;
  border-radius: var(--radius-md);
  background: var(--bg-elevated);
  border: 1px solid var(--border-subtle);
}
</style>
