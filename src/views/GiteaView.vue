<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { save } from '@tauri-apps/plugin-dialog'
import {
  Archive,
  Check,
  ChevronDown,
  Clock,
  Copy,
  Download,
  Edit3,
  FolderGit2,
  FolderOpen,
  GitBranch,
  Globe,
  HeartPulse,
  KeyRound,
  Lock,
  Play,
  Plus,
  RefreshCw,
  RotateCw,
  ScrollText,
  Search,
  Settings,
  Shield,
  Square,
  Terminal,
  Trash2,
  Unlock,
  Users,
  X,
} from 'lucide-vue-next'
import type {
  GiteaAccount,
  GiteaBackupItem,
  GiteaCronTask,
  GiteaDetectionResult,
  GiteaHttpsStatus,
  GiteaOrgItem,
  GiteaRepoItem,
  GiteaTestResult,
  GiteaUserItem,
  ServerConfig,
} from '../api/tauri'
import { api, isTauriEnv } from '../api/tauri'
import { copyToClipboard } from '../utils/clipboard'
import { formatBytes } from '../utils/format'

const props = defineProps<{
  servers: ServerConfig[]
  visible?: boolean
}>()

const emit = defineEmits<{
  (e: 'changed'): void
  (e: 'open-terminal', serverId: number, initialDir?: string, options?: { command?: string; title?: string }): void
  (e: 'open-files', serverId: number, path: string): void
  (e: 'navigate', tab: 'servers'): void
}>()

type SubTab = 'overview' | 'repos' | 'users' | 'backup' | 'https'

const targetId = ref<number | null>(null)
const subTab = ref<SubTab>('overview')
const loading = ref(false)
const busy = ref(false)
const errMsg = ref('')
const noticeMsg = ref('')
let noticeTimer: number | null = null

const detection = ref<GiteaDetectionResult | null>(null)
const accounts = ref<GiteaAccount[]>([])
const showAccountDropdown = ref(false)
const accountDropdownRef = ref<HTMLElement | null>(null)
const tokenUser = ref<GiteaUserItem | null>(null)
const tokenUserErr = ref('')
const cronTasks = ref<GiteaCronTask[]>([])
const cronError = ref('')

const accountModal = ref({
  open: false,
  editId: null as number | null,
  label: '',
  token: '',
  setActive: true,
  saving: false,
  error: '',
})

// 仓库
const repos = ref<GiteaRepoItem[]>([])
const repoSearch = ref('')
const repoFilter = ref<'all' | 'owner' | 'org' | 'collaborator' | 'private' | 'public' | 'mirror' | 'archived'>('all')
const createRepoModal = ref({
  open: false,
  ownerOrg: '',
  name: '',
  description: '',
  private: true,
  autoInit: true,
  defaultBranch: 'main',
  gitignores: '',
  license: '',
})
const editRepoModal = ref({
  open: false,
  item: null as GiteaRepoItem | null,
  description: '',
  private: true,
  archived: false,
})
const deleteRepoModal = ref({
  open: false,
  item: null as GiteaRepoItem | null,
  confirmName: '',
})

// 用户与组织
const userSection = ref<'users' | 'orgs'>('users')
const users = ref<GiteaUserItem[]>([])
const userMode = ref<'api' | 'cli'>('api')
const userHint = ref('')
const orgs = ref<GiteaOrgItem[]>([])
const orgsLoading = ref(false)
const createUserModal = ref({
  open: false,
  username: '',
  email: '',
  password: '',
  fullName: '',
  isAdmin: false,
  mustChangePassword: false,
  useCli: false,
})
const pwdModal = ref({
  open: false,
  username: '',
  newPassword: '',
  useCli: false,
})
const createOrgModal = ref({
  open: false,
  username: '',
  fullName: '',
  description: '',
  visibility: 'public' as 'public' | 'limited' | 'private',
})

// 备份与体检
const backupDir = ref('/www/backup/gitea')
const backups = ref<GiteaBackupItem[]>([])
const doctorOutput = ref('')
const doctorExit = ref<number | null>(null)

// 域名与 HTTPS 证书
const httpsStatus = ref<GiteaHttpsStatus | null>(null)
const httpsForm = ref({
  domain: '',
  email: '',
  upstreamPort: 3000,
  clientMaxBodyMb: 512,
  updateGiteaIni: true,
  forceRenew: false,
})
const httpsLogs = ref('')

// 日志弹窗
const logModal = ref({
  open: false,
  lines: 200,
  filter: '',
  text: '',
  loading: false,
})

// API 快捷配置弹窗
const configModal = ref({
  open: false,
  giteaEnabled: true,
  giteaUrl: 'http://127.0.0.1:3000',
  giteaViaSshTunnel: true,
  giteaDeployHint: '',
  giteaToken: '',
  testing: false,
  saving: false,
  testResult: null as GiteaTestResult | null,
})

const currentServer = computed(() => props.servers.find((s) => s.id === targetId.value) ?? null)
const activeAccount = computed(() => accounts.value.find((a) => a.isActive) ?? accounts.value[0] ?? null)
const apiReady = computed(
  () =>
    Boolean(currentServer.value?.giteaUrl?.trim()) &&
    (Boolean(currentServer.value?.hasSavedGiteaToken) || accounts.value.some((a) => a.hasToken))
)

const filteredRepos = computed(() => {
  const q = repoSearch.value.trim().toLowerCase()
  return repos.value.filter((r) => {
    if (repoFilter.value === 'owner' && r.relation !== 'owner') return false
    if (repoFilter.value === 'org' && r.relation !== 'org') return false
    if (repoFilter.value === 'collaborator' && r.relation !== 'collaborator') return false
    if (repoFilter.value === 'private' && !r.private) return false
    if (repoFilter.value === 'public' && r.private) return false
    if (repoFilter.value === 'mirror' && !r.mirror) return false
    if (repoFilter.value === 'archived' && !r.archived) return false
    if (!q) return true
    return (
      r.fullName.toLowerCase().includes(q) ||
      r.description.toLowerCase().includes(q)
    )
  })
})

function repoRelationBadge(r: GiteaRepoItem): { label: string; cls: string; title: string } | null {
  const perm = r.canAdmin ? '管理' : r.canPush ? '读写' : r.canPull ? '只读' : ''
  switch (r.relation) {
    case 'owner':
      return {
        label: '自有',
        cls: 'badge-owner',
        title: '当前账号拥有的仓库',
      }
    case 'org':
      return {
        label: perm ? `组织 · ${perm}` : '组织',
        cls: 'badge-org',
        title: `所属组织 @${r.owner}${perm ? `（权限：${perm}）` : ''}`,
      }
    case 'collaborator':
      return {
        label: perm ? `协作者 · ${perm}` : '协作者',
        cls: 'badge-collab',
        title: `由 @${r.owner} 共享，当前账号为协作者${perm ? `（权限：${perm}）` : ''}`,
      }
    case 'other':
      return {
        label: '其他用户',
        cls: 'badge-muted',
        title: `归属 @${r.owner}（管理员全局视图）`,
      }
    case 'public':
      return {
        label: '公开可见',
        cls: 'badge-muted',
        title: `归属 @${r.owner} 的公开仓库`,
      }
    default:
      return null
  }
}

function showNotice(msg: string) {
  noticeMsg.value = msg
  if (noticeTimer !== null) window.clearTimeout(noticeTimer)
  noticeTimer = window.setTimeout(() => {
    noticeMsg.value = ''
  }, 4500)
}

watch(
  () => props.servers,
  (list) => {
    if (list.length > 0 && (!targetId.value || !list.some((s) => s.id === targetId.value))) {
      targetId.value = list[0].id
    }
  },
  { immediate: true }
)

watch(
  [targetId, () => props.visible],
  ([sid, vis]) => {
    if (sid && vis !== false && isTauriEnv()) {
      void loadOverview()
    }
  },
  { immediate: true }
)

watch(subTab, (tab) => {
  if (!targetId.value || !isTauriEnv()) return
  if (tab === 'repos' && apiReady.value) void loadRepos()
  if (tab === 'users') void loadUsersAndOrgs()
  if (tab === 'backup') void loadBackups()
  if (tab === 'https') void loadHttpsStatus()
})

async function loadAccounts() {
  if (!targetId.value || !isTauriEnv()) {
    accounts.value = []
    return
  }
  try {
    accounts.value = await api.giteaListAccounts(targetId.value)
  } catch {
    accounts.value = []
  }
}

async function loadTokenUser() {
  if (!targetId.value || !isTauriEnv() || !apiReady.value) {
    tokenUser.value = null
    tokenUserErr.value = ''
    return
  }
  try {
    tokenUser.value = await api.giteaCurrentUser(targetId.value)
    tokenUserErr.value = ''
  } catch (e) {
    tokenUser.value = null
    tokenUserErr.value = String(e)
  }
}

async function reloadActiveAccountViews() {
  orgs.value = []
  await loadTokenUser()
  if (subTab.value === 'overview') {
    if (apiReady.value) {
      try {
        cronTasks.value = await api.giteaListCron(targetId.value!)
        cronError.value = ''
      } catch (e) {
        cronTasks.value = []
        cronError.value = String(e)
      }
    } else {
      cronTasks.value = []
    }
  } else if (subTab.value === 'repos') {
    repos.value = []
    if (apiReady.value) await loadRepos()
  } else if (subTab.value === 'users') {
    users.value = []
    orgs.value = []
    await loadUsersAndOrgs()
  }
}

async function handleSwitchAccount(acc: GiteaAccount) {
  if (!targetId.value) return
  showAccountDropdown.value = false
  if (acc.isActive) return
  busy.value = true
  errMsg.value = ''
  try {
    accounts.value = await api.giteaSwitchAccount(targetId.value, acc.id)
    emit('changed')
    await reloadActiveAccountViews()
    showNotice(`已切换 Gitea 账号至 @${acc.username}（${acc.isAdmin ? '管理员' : '普通成员'}）`)
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

function openAccountModal(editAcc?: GiteaAccount) {
  showAccountDropdown.value = false
  accountModal.value = {
    open: true,
    editId: editAcc?.id ?? null,
    label: editAcc?.label ?? '',
    token: '',
    setActive: editAcc ? editAcc.isActive : true,
    saving: false,
    error: '',
  }
}

function resetAccountForm() {
  accountModal.value.editId = null
  accountModal.value.label = ''
  accountModal.value.token = ''
  accountModal.value.setActive = true
  accountModal.value.error = ''
}

async function submitSaveAccount() {
  if (!targetId.value) return
  accountModal.value.saving = true
  accountModal.value.error = ''
  try {
    const saved = await api.giteaSaveAccount({
      id: accountModal.value.editId,
      serverId: targetId.value,
      label: accountModal.value.label,
      token: accountModal.value.token ? accountModal.value.token : null,
      setActive: accountModal.value.setActive,
    })
    await loadAccounts()
    emit('changed')
    resetAccountForm()
    showNotice(`已保存账号 @${saved.username}（${saved.isAdmin ? '管理员' : '普通成员'}）`)
    await reloadActiveAccountViews()
  } catch (e) {
    accountModal.value.error = String(e)
  } finally {
    accountModal.value.saving = false
  }
}

async function removeSavedAccount(acc: GiteaAccount) {
  if (!targetId.value) return
  if (!confirm(`确定删除已保存账号 @${acc.username} 吗？`)) return
  busy.value = true
  accountModal.value.error = ''
  try {
    accounts.value = await api.giteaDeleteAccount(targetId.value, acc.id)
    emit('changed')
    await reloadActiveAccountViews()
    showNotice(`已移除账号 @${acc.username}`)
  } catch (e) {
    accountModal.value.error = String(e)
  } finally {
    busy.value = false
  }
}

function onGlobalClick(e: MouseEvent) {
  if (!showAccountDropdown.value) return
  const el = accountDropdownRef.value
  if (el && !el.contains(e.target as Node)) {
    showAccountDropdown.value = false
  }
}

onMounted(() => {
  window.addEventListener('click', onGlobalClick)
})

onUnmounted(() => {
  window.removeEventListener('click', onGlobalClick)
})

async function loadOverview() {
  if (!targetId.value || !isTauriEnv()) return
  loading.value = true
  errMsg.value = ''
  cronError.value = ''
  try {
    await loadAccounts()
    const [detRes] = await Promise.all([
      api.giteaDetect(targetId.value),
      loadTokenUser(),
    ])
    detection.value = detRes
    if (apiReady.value) {
      try {
        cronTasks.value = await api.giteaListCron(targetId.value)
      } catch (e) {
        cronTasks.value = []
        cronError.value = String(e)
      }
    } else {
      cronTasks.value = []
    }
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    loading.value = false
  }
}

async function runServiceAction(action: 'start' | 'stop' | 'restart') {
  if (!targetId.value) return
  const label = action === 'start' ? '启动' : action === 'stop' ? '停止' : '重启'
  if (action !== 'start' && !confirm(`确定要${label}当前服务器上的 Gitea 服务吗？`)) return
  busy.value = true
  errMsg.value = ''
  try {
    await api.giteaServiceAction(targetId.value, action)
    showNotice(`已执行${label} Gitea 服务`)
    await loadOverview()
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

async function openLogsModal() {
  if (!targetId.value) return
  logModal.value.open = true
  await refreshLogs()
}

async function refreshLogs() {
  if (!targetId.value) return
  logModal.value.loading = true
  try {
    logModal.value.text =
      (await api.giteaLogs(targetId.value, logModal.value.lines, logModal.value.filter)) || '(暂无日志输出)'
  } catch (e) {
    logModal.value.text = `读取日志失败: ${String(e)}`
  } finally {
    logModal.value.loading = false
  }
}

function openGiteaFiles() {
  if (!targetId.value) return
  const path = detection.value?.hostDataDir || detection.value?.repoDir || '/'
  emit('open-files', targetId.value, path)
}

function openGiteaTerminal() {
  if (!targetId.value) return
  const det = detection.value
  if (det?.deployMode === 'docker' && det.containerName) {
    emit('open-terminal', targetId.value, det.hostDataDir || undefined, {
      command: `docker exec -it ${det.containerName} sh`,
      title: `Gitea容器(${det.containerName})`,
    })
  } else {
    emit('open-terminal', targetId.value, det?.hostDataDir || undefined, {
      title: 'Gitea 运维终端',
    })
  }
}

function openConfigModal() {
  const srv = currentServer.value
  if (!srv) return
  configModal.value = {
    open: true,
    giteaEnabled: srv.giteaEnabled || true,
    giteaUrl: srv.giteaUrl || detection.value?.suggestedUrl || 'http://127.0.0.1:3000',
    giteaViaSshTunnel: srv.giteaViaSshTunnel ?? true,
    giteaDeployHint: srv.giteaDeployHint || '',
    giteaToken: '',
    testing: false,
    saving: false,
    testResult: null,
  }
}

function applySuggestedUrl() {
  if (detection.value?.suggestedUrl) {
    configModal.value.giteaUrl = detection.value.suggestedUrl
    configModal.value.giteaViaSshTunnel = true
  }
}

async function testQuickConfig() {
  if (!targetId.value) return
  configModal.value.testing = true
  configModal.value.testResult = null
  try {
    configModal.value.testResult = await api.giteaTestConnection(
      targetId.value,
      configModal.value.giteaUrl,
      configModal.value.giteaViaSshTunnel,
      configModal.value.giteaToken ? configModal.value.giteaToken : null
    )
  } catch (e) {
    configModal.value.testResult = {
      ok: false,
      message: String(e),
      version: '',
      username: '',
      fullName: '',
      email: '',
      isAdmin: false,
      latencyMs: 0,
    }
  } finally {
    configModal.value.testing = false
  }
}

async function saveQuickConfig() {
  if (!targetId.value) return
  configModal.value.saving = true
  errMsg.value = ''
  try {
    await api.giteaSaveQuickConfig({
      serverId: targetId.value,
      giteaEnabled: configModal.value.giteaEnabled,
      giteaUrl: configModal.value.giteaUrl,
      giteaViaSshTunnel: configModal.value.giteaViaSshTunnel,
      giteaDeployHint: configModal.value.giteaDeployHint,
      giteaToken: configModal.value.giteaToken ? configModal.value.giteaToken : null,
    })
    configModal.value.open = false
    emit('changed')
    showNotice('Gitea 接管配置已保存')
    await loadOverview()
    if (subTab.value === 'repos') await loadRepos()
    if (subTab.value === 'users') await loadUsersAndOrgs()
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    configModal.value.saving = false
  }
}

async function triggerCron(task: GiteaCronTask) {
  if (!targetId.value) return
  busy.value = true
  errMsg.value = ''
  try {
    const msg = await api.giteaRunCron(targetId.value, task.name)
    showNotice(msg)
    cronTasks.value = await api.giteaListCron(targetId.value)
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

// ───────── 仓库管理 ─────────

async function loadRepos() {
  if (!targetId.value || !apiReady.value) return
  loading.value = true
  errMsg.value = ''
  try {
    repos.value = await api.giteaListRepos(targetId.value, repoSearch.value, 150)
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    loading.value = false
  }
}

async function openCreateRepoModal() {
  createRepoModal.value = {
    open: true,
    ownerOrg: '',
    name: '',
    description: '',
    private: true,
    autoInit: true,
    defaultBranch: 'main',
    gitignores: '',
    license: '',
  }
  if (!targetId.value || !apiReady.value) return
  orgsLoading.value = true
  try {
    orgs.value = await api.giteaListOrgs(targetId.value)
  } catch {
    // 组织列表拉取失败不阻塞个人仓库创建
  } finally {
    orgsLoading.value = false
  }
}

async function submitCreateRepo() {
  if (!targetId.value) return
  busy.value = true
  errMsg.value = ''
  try {
    const created = await api.giteaCreateRepo({
      serverId: targetId.value,
      ownerOrg: createRepoModal.value.ownerOrg,
      name: createRepoModal.value.name,
      description: createRepoModal.value.description,
      private: createRepoModal.value.private,
      autoInit: createRepoModal.value.autoInit,
      defaultBranch: createRepoModal.value.defaultBranch,
      gitignores: createRepoModal.value.gitignores,
      license: createRepoModal.value.license,
    })
    createRepoModal.value.open = false
    showNotice(`已创建仓库 ${created.fullName}`)
    await loadRepos()
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

function openEditRepo(r: GiteaRepoItem) {
  editRepoModal.value = {
    open: true,
    item: r,
    description: r.description,
    private: r.private,
    archived: r.archived,
  }
}

async function submitEditRepo() {
  if (!targetId.value || !editRepoModal.value.item) return
  const r = editRepoModal.value.item
  busy.value = true
  errMsg.value = ''
  try {
    await api.giteaUpdateRepo({
      serverId: targetId.value,
      owner: r.owner,
      repo: r.name,
      description: editRepoModal.value.description,
      private: editRepoModal.value.private,
      archived: editRepoModal.value.archived,
    })
    editRepoModal.value.open = false
    showNotice(`已更新仓库 ${r.fullName}`)
    await loadRepos()
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

async function syncMirror(r: GiteaRepoItem) {
  if (!targetId.value) return
  busy.value = true
  errMsg.value = ''
  try {
    const msg = await api.giteaSyncMirror(targetId.value, r.owner, r.name)
    showNotice(msg)
    await loadRepos()
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

function openDeleteRepo(r: GiteaRepoItem) {
  deleteRepoModal.value = { open: true, item: r, confirmName: '' }
}

async function confirmDeleteRepo() {
  if (!targetId.value || !deleteRepoModal.value.item) return
  const r = deleteRepoModal.value.item
  if (deleteRepoModal.value.confirmName.trim() !== r.fullName) return
  busy.value = true
  errMsg.value = ''
  try {
    const msg = await api.giteaDeleteRepo(targetId.value, r.owner, r.name)
    deleteRepoModal.value.open = false
    showNotice(msg)
    await loadRepos()
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

async function copyText(text: string, label: string) {
  if (!text) return
  const ok = await copyToClipboard(text)
  showNotice(ok ? `已复制${label}` : '复制失败')
}

// ───────── 用户与组织 ─────────

async function loadUsersAndOrgs(forceCli = false) {
  if (!targetId.value) return
  loading.value = true
  errMsg.value = ''
  userHint.value = ''
  const sid = targetId.value
  try {
    const orgPromise = apiReady.value
      ? api.giteaListOrgs(sid).catch((e) => {
          errMsg.value = String(e)
          return [] as GiteaOrgItem[]
        })
      : Promise.resolve([] as GiteaOrgItem[])

    let loadedViaApi = false
    if (!forceCli && apiReady.value) {
      try {
        users.value = await api.giteaListUsers(sid)
        userMode.value = 'api'
        loadedViaApi = true
      } catch (e) {
        userHint.value = `API 管理受限（${String(e)}），已自动切换 SSH CLI 应急模式`
      }
    } else if (!apiReady.value) {
      userHint.value = '当前未配置管理员 API Token，使用 SSH CLI 应急管理（支持查看、建用户、重置密码）'
    }

    if (!loadedViaApi) {
      users.value = await api.giteaCliListUsers(sid)
      userMode.value = 'cli'
    }
    orgs.value = await orgPromise
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    loading.value = false
  }
}

function openCreateUserModal() {
  createUserModal.value = {
    open: true,
    username: '',
    email: '',
    password: '',
    fullName: '',
    isAdmin: false,
    mustChangePassword: false,
    useCli: userMode.value === 'cli',
  }
}

async function submitCreateUser() {
  if (!targetId.value) return
  busy.value = true
  errMsg.value = ''
  try {
    const msg = await api.giteaCreateUser(
      {
        serverId: targetId.value,
        username: createUserModal.value.username,
        email: createUserModal.value.email,
        password: createUserModal.value.password,
        fullName: createUserModal.value.fullName,
        isAdmin: createUserModal.value.isAdmin,
        mustChangePassword: createUserModal.value.mustChangePassword,
      },
      createUserModal.value.useCli
    )
    createUserModal.value.open = false
    showNotice(msg)
    await loadUsersAndOrgs(userMode.value === 'cli')
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

function openPwdModal(u: GiteaUserItem) {
  pwdModal.value = {
    open: true,
    username: u.login,
    newPassword: '',
    useCli: userMode.value === 'cli' || u.source === 'cli',
  }
}

async function submitResetPwd() {
  if (!targetId.value) return
  busy.value = true
  errMsg.value = ''
  try {
    if (pwdModal.value.useCli) {
      const msg = await api.giteaCliChangePassword(
        targetId.value,
        pwdModal.value.username,
        pwdModal.value.newPassword
      )
      showNotice(msg)
    } else {
      await api.giteaUpdateUser({
        serverId: targetId.value,
        username: pwdModal.value.username,
        password: pwdModal.value.newPassword,
      })
      showNotice(`已更新用户 ${pwdModal.value.username} 的密码`)
    }
    pwdModal.value.open = false
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

async function toggleUserFlag(u: GiteaUserItem, field: 'active' | 'isAdmin') {
  if (!targetId.value || userMode.value !== 'api') return
  busy.value = true
  errMsg.value = ''
  try {
    await api.giteaUpdateUser({
      serverId: targetId.value,
      username: u.login,
      active: field === 'active' ? !u.active : null,
      isAdmin: field === 'isAdmin' ? !u.isAdmin : null,
    })
    showNotice(`已更新用户 ${u.login}`)
    await loadUsersAndOrgs()
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

async function removeUser(u: GiteaUserItem) {
  if (!targetId.value || userMode.value !== 'api') return
  if (!confirm(`确定删除用户 ${u.login} 吗？（若该用户仍有仓库需先迁移或清理）`)) return
  busy.value = true
  errMsg.value = ''
  try {
    const msg = await api.giteaDeleteUser(targetId.value, u.login, false)
    showNotice(msg)
    await loadUsersAndOrgs()
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

async function submitCreateOrg() {
  if (!targetId.value) return
  busy.value = true
  errMsg.value = ''
  try {
    const org = await api.giteaCreateOrg(
      targetId.value,
      createOrgModal.value.username,
      createOrgModal.value.fullName,
      createOrgModal.value.description,
      createOrgModal.value.visibility
    )
    createOrgModal.value.open = false
    showNotice(`已创建组织 ${org.username}`)
    orgs.value = await api.giteaListOrgs(targetId.value)
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

// ───────── 备份与体检 ─────────

async function loadBackups() {
  if (!targetId.value) return
  loading.value = true
  errMsg.value = ''
  try {
    const res = await api.giteaListBackups(targetId.value, backupDir.value)
    backupDir.value = res.backupDir
    backups.value = res.items
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    loading.value = false
  }
}

async function runCreateBackup() {
  if (!targetId.value) return
  busy.value = true
  errMsg.value = ''
  try {
    const item = await api.giteaCreateBackup(targetId.value, backupDir.value)
    showNotice(`在线备份完成：${item.filename} (${formatBytes(item.sizeBytes)})`)
    await loadBackups()
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

async function downloadBackup(item: GiteaBackupItem) {
  if (!targetId.value || !isTauriEnv()) return
  const dest = await save({
    title: '保存 Gitea 备份到本地',
    defaultPath: item.filename,
  })
  if (!dest) return
  busy.value = true
  errMsg.value = ''
  try {
    const res = await api.fsDownloadFile(targetId.value, item.fullPath, dest)
    if (res.ok) {
      showNotice(`已下载至 ${dest}`)
    } else {
      errMsg.value = res.message
    }
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

async function removeBackup(item: GiteaBackupItem) {
  if (!targetId.value) return
  if (!confirm(`确定删除远端备份文件 ${item.filename} 吗？`)) return
  busy.value = true
  errMsg.value = ''
  try {
    const msg = await api.giteaDeleteBackup(targetId.value, item.filename, backupDir.value)
    showNotice(msg)
    await loadBackups()
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

async function runDoctorCheck() {
  if (!targetId.value) return
  busy.value = true
  errMsg.value = ''
  try {
    const res = await api.giteaDoctor(targetId.value)
    doctorExit.value = res.exitCode
    doctorOutput.value = res.stdout || res.stderr || '(无输出)'
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

// ───────── 域名与 HTTPS 证书 ─────────

async function loadHttpsStatus() {
  if (!targetId.value || !isTauriEnv()) return
  loading.value = true
  errMsg.value = ''
  try {
    const domInput = httpsForm.value.domain.trim()
    const isIp = /^\d{1,3}(\.\d{1,3}){3}$/.test(domInput)
    const st = await api.giteaHttpsStatus(
      targetId.value,
      domInput && !isIp ? domInput : null
    )
    httpsStatus.value = st
    if (isIp || (!domInput && st.domain)) {
      httpsForm.value.domain = st.domain
    }
    if (st.giteaHttpPort > 0) {
      httpsForm.value.upstreamPort = st.giteaHttpPort
    }
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    loading.value = false
  }
}

async function runRestoreNginxBackup() {
  if (!targetId.value) return
  busy.value = true
  errMsg.value = ''
  try {
    const msg = await api.giteaRestoreNginxBackup(targetId.value)
    showNotice(msg)
    await loadHttpsStatus()
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

async function runSetupHttps() {
  if (!targetId.value) return
  const dom = httpsForm.value.domain.trim()
  if (!dom) {
    errMsg.value = '请输入二级域名，例如 git.askzhao.site'
    return
  }
  if (/^\d{1,3}(\.\d{1,3}){3}$/.test(dom)) {
    errMsg.value = '不能填写 IP 地址（如 43.180.203.248），请填写真实二级域名，例如 git.askzhao.site'
    return
  }
  busy.value = true
  errMsg.value = ''
  httpsLogs.value = ''
  try {
    const res = await api.giteaSetupHttps({
      serverId: targetId.value,
      domain: dom,
      email: httpsForm.value.email,
      upstreamPort: httpsForm.value.upstreamPort || 3000,
      clientMaxBodyMb: httpsForm.value.clientMaxBodyMb || 512,
      updateGiteaIni: httpsForm.value.updateGiteaIni,
      forceRenew: httpsForm.value.forceRenew,
    })
    httpsLogs.value = res.logs
    if (!res.ok) {
      errMsg.value = res.error || '配置或签发失败，请检查下方执行日志'
    } else {
      showNotice(`已配置 ${res.httpsUrl} 反代与 HTTPS 证书`)
    }
    await Promise.all([loadHttpsStatus(), loadOverview()])
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}

async function runRenewHttps() {
  if (!targetId.value) return
  const dom = httpsForm.value.domain.trim() || httpsStatus.value?.domain || ''
  if (!dom) {
    errMsg.value = '请先填写域名'
    return
  }
  busy.value = true
  errMsg.value = ''
  try {
    const res = await api.giteaRenewHttps(targetId.value, dom)
    httpsLogs.value = res.logs
    showNotice(`证书续期完成：${res.certNotAfter || dom}`)
    await loadHttpsStatus()
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <div class="gt-page">
    <div class="toolbar">
      <div>
        <h2 class="page-title">Gitea 服务接管</h2>
        <div class="page-sub">
          双通道零侵入：通过 SSH 接管容器/Systemd 服务、备份与紧急密码重置；配置 Access Token 后通过隧道解锁仓库、用户与 Cron 管理。
        </div>
      </div>
      <div class="toolbar-actions">
        <select v-model="targetId" class="srv-select">
          <option v-if="servers.length === 0" :value="null">请先添加服务器</option>
          <option v-for="s in servers" :key="s.id" :value="s.id">
            {{ s.name }} ({{ s.host }})
          </option>
        </select>
        <button class="btn" :disabled="!targetId || loading" @click="openAccountModal()">
          <Users :size="14" /> 账号管理 ({{ accounts.length }})
        </button>
        <button class="btn" :disabled="!targetId || loading" @click="openConfigModal">
          <Settings :size="14" /> API 配置
        </button>
        <button class="btn btn-primary" :disabled="!targetId || loading" @click="loadOverview">
          <RefreshCw :size="14" /> {{ loading ? '探测中...' : '重新探测' }}
        </button>
      </div>
    </div>

    <div v-if="errMsg" class="card err-banner">
      <span>{{ errMsg }}</span>
      <button class="btn btn-sm" @click="errMsg = ''">关闭</button>
    </div>
    <div v-if="noticeMsg" class="card ok-banner">
      <span>{{ noticeMsg }}</span>
    </div>

    <div class="subtab-bar">
      <button class="subtab" :class="{ active: subTab === 'overview' }" @click="subTab = 'overview'">
        <GitBranch :size="14" /> 概览与运维
      </button>
      <button class="subtab" :class="{ active: subTab === 'repos' }" @click="subTab = 'repos'">
        <FolderGit2 :size="14" /> 仓库管理
      </button>
      <button class="subtab" :class="{ active: subTab === 'users' }" @click="subTab = 'users'">
        <Users :size="14" /> 用户与组织
      </button>
      <button class="subtab" :class="{ active: subTab === 'backup' }" @click="subTab = 'backup'">
        <Archive :size="14" /> 备份与体检
      </button>
      <button class="subtab" :class="{ active: subTab === 'https' }" @click="subTab = 'https'">
        <Globe :size="14" /> 域名与 HTTPS
      </button>
      <div ref="accountDropdownRef" class="token-pill-wrap">
        <button
          v-if="activeAccount || (apiReady && tokenUser)"
          class="token-pill token-pill-ok"
          type="button"
          :title="`点击切换账号或添加新账号`"
          @click.stop="showAccountDropdown = !showAccountDropdown"
        >
          <KeyRound :size="12" />
          <span class="mono">当前账号：@{{ tokenUser?.login || activeAccount?.username }}</span>
          <span v-if="tokenUser?.email || activeAccount?.email" class="muted-sm">({{ tokenUser?.email || activeAccount?.email }})</span>
          <span class="badge" :class="(tokenUser?.isAdmin ?? activeAccount?.isAdmin) ? 'badge-warn' : 'badge-muted'">
            {{ (tokenUser?.isAdmin ?? activeAccount?.isAdmin) ? '管理员' : '普通成员' }}
          </span>
          <ChevronDown :size="12" />
        </button>
        <button
          v-else-if="apiReady && tokenUserErr"
          class="token-pill token-pill-err"
          type="button"
          :title="tokenUserErr"
          @click.stop="showAccountDropdown = !showAccountDropdown"
        >
          <KeyRound :size="12" />
          <span>Token 校验失败（点击管理）</span>
          <ChevronDown :size="12" />
        </button>
        <button
          v-else
          class="token-pill"
          type="button"
          @click="openAccountModal()"
        >
          <KeyRound :size="12" />
          <span>未绑定账号（点击添加）</span>
        </button>

        <div v-if="showAccountDropdown" class="card acct-dropdown" @click.stop>
          <div class="acct-drop-head">切换 Gitea 账号</div>
          <div v-if="accounts.length === 0" class="muted-sm" style="padding: 8px 10px">暂无多账号记录</div>
          <button
            v-for="acc in accounts"
            :key="acc.id"
            class="acct-drop-item"
            :class="{ active: acc.isActive }"
            type="button"
            @click="handleSwitchAccount(acc)"
          >
            <div style="text-align: left">
              <div class="mono">
                <strong>@{{ acc.username }}</strong>
                <span v-if="acc.label" class="muted-sm"> · {{ acc.label }}</span>
              </div>
              <div v-if="acc.email" class="muted-sm">{{ acc.email }}</div>
            </div>
            <div class="tag-row">
              <span class="badge" :class="acc.isAdmin ? 'badge-warn' : 'badge-muted'">
                {{ acc.isAdmin ? '管理员' : '普通' }}
              </span>
              <Check v-if="acc.isActive" :size="13" style="color: var(--ok)" />
            </div>
          </button>
          <div class="acct-drop-foot">
            <button class="btn btn-sm btn-primary" style="width: 100%" type="button" @click="openAccountModal()">
              <Plus :size="12" /> 添加 / 管理账号 (如 admin)
            </button>
          </div>
        </div>
      </div>
    </div>

    <!-- Tab 1: 概览与运维 -->
    <div v-if="subTab === 'overview'" class="tab-body">
      <div v-if="!targetId" class="card empty-box">
        请先在「服务器配置」中添加服务器节点。
        <button class="btn btn-primary btn-sm" style="margin-left: 10px" @click="emit('navigate', 'servers')">前往配置</button>
      </div>
      <template v-else-if="detection">
        <div v-if="!detection.detected" class="card empty-box">
          <div>{{ detection.notes || '未检测到 Gitea 实例' }}</div>
          <div style="margin-top: 10px; display: flex; justify-content: center; gap: 8px">
            <button class="btn btn-sm" @click="openConfigModal">填写容器名/服务名提示</button>
            <button class="btn btn-sm btn-primary" @click="loadOverview">重新探测</button>
          </div>
        </div>

        <template v-else>
          <div class="stat-grid">
            <div class="card stat-card">
              <div class="stat-label">运行状态</div>
              <div class="stat-val-row">
                <span class="badge" :class="detection.running ? 'badge-ok' : 'badge-warn'">
                  {{ detection.running ? '运行中' : '已停止' }}
                </span>
                <span class="mono muted-sm">{{ detection.statusText }}</span>
              </div>
            </div>
            <div class="card stat-card">
              <div class="stat-label">部署方式</div>
              <div class="stat-val">
                {{ detection.deployMode === 'docker' ? 'Docker 容器' : 'Systemd 原生' }}
              </div>
              <div class="muted-sm mono">
                {{ detection.deployMode === 'docker' ? detection.containerName : detection.serviceUnit }}
              </div>
            </div>
            <div class="card stat-card">
              <div class="stat-label">Gitea 版本</div>
              <div class="stat-val mono">{{ detection.version || '未知' }}</div>
              <div class="muted-sm">运行用户：{{ detection.runUser || 'git' }}</div>
            </div>
            <div class="card stat-card">
              <div class="stat-label">内部端口 / 磁盘占用</div>
              <div class="stat-val tabular">{{ detection.httpPort || '-' }}</div>
              <div class="muted-sm">数据目录：{{ detection.repoDiskUsage || '未知' }}</div>
            </div>
          </div>

          <div class="card action-bar">
            <div class="action-left">
              <button class="btn btn-sm" :disabled="busy || detection.running" @click="runServiceAction('start')">
                <Play :size="13" /> 启动
              </button>
              <button class="btn btn-sm" :disabled="busy" @click="runServiceAction('restart')">
                <RotateCw :size="13" /> 重启
              </button>
              <button class="btn btn-sm btn-danger" :disabled="busy || !detection.running" @click="runServiceAction('stop')">
                <Square :size="13" /> 停止
              </button>
              <button class="btn btn-sm" :disabled="busy" @click="openLogsModal">
                <ScrollText :size="13" /> 实时日志
              </button>
            </div>
            <div class="action-right">
              <button class="btn btn-sm" @click="openGiteaFiles">
                <FolderOpen :size="13" /> 数据目录
              </button>
              <button class="btn btn-sm" @click="openGiteaTerminal">
                <Terminal :size="13" /> 进入终端
              </button>
              <button class="btn btn-sm" @click="subTab = 'https'">
                <Globe :size="13" /> 配置 HTTPS 域名
              </button>
              <button
                v-if="!apiReady && detection.suggestedUrl"
                class="btn btn-sm btn-primary"
                @click="openConfigModal"
              >
                <KeyRound :size="13" /> 绑定 Token 解锁仓库/用户管理
              </button>
            </div>
          </div>

          <div class="two-col">
            <div class="card panel">
              <div class="panel-head">
                <strong>核心配置摘要（app.ini 已自动脱敏）</strong>
                <span class="mono muted-sm">{{ detection.appIniPath }}</span>
              </div>
              <div class="kv-grid">
                <div><span class="kv-k">ROOT_URL</span><span class="mono">{{ detection.config.rootUrl || '-' }}</span></div>
                <div><span class="kv-k">DOMAIN / PORT</span><span class="mono">{{ detection.config.domain || '-' }} : {{ detection.config.httpPort || detection.httpPort }}</span></div>
                <div><span class="kv-k">数据库引擎</span><span class="mono">{{ detection.config.dbType || '-' }}</span></div>
                <div><span class="kv-k">SSH 端口</span><span class="mono">{{ detection.config.sshPort || '-' }}</span></div>
                <div><span class="kv-k">关闭注册</span><span class="mono">{{ detection.config.disableRegistration || '未设置' }}</span></div>
                <div><span class="kv-k">LFS 大文件</span><span class="mono">{{ detection.config.lfsEnabled || '未设置' }}</span></div>
                <div><span class="kv-k">宿主机数据目录</span><span class="mono">{{ detection.hostDataDir || '-' }}</span></div>
                <div><span class="kv-k">仓库存储路径</span><span class="mono">{{ detection.repoDir || detection.config.repoRoot || '-' }}</span></div>
              </div>
            </div>

            <div class="card panel">
              <div class="panel-head">
                <strong><Clock :size="14" style="vertical-align: -2px" /> Gitea 内部 Cron 维护任务</strong>
                <span v-if="!apiReady" class="muted-sm">需配置管理员 Token</span>
              </div>
              <div v-if="!apiReady" class="empty-cell">
                绑定管理员 Access Token 后可查看并手动触发 GC、镜像同步、无效仓库清理等任务。
              </div>
              <div v-else-if="cronError" class="empty-cell" style="color: var(--warn)">
                {{ cronError }}
              </div>
              <div v-else class="cron-list">
                <div v-for="t in cronTasks" :key="t.name" class="cron-row">
                  <div>
                    <div class="mono"><strong>{{ t.name }}</strong></div>
                    <div class="muted-sm mono">调度: {{ t.schedule }} · 已执行 {{ t.execTimes }} 次</div>
                  </div>
                  <button class="btn btn-sm" :disabled="busy" @click="triggerCron(t)">立即执行</button>
                </div>
                <div v-if="cronTasks.length === 0" class="empty-cell">暂无 Cron 任务数据</div>
              </div>
            </div>
          </div>
        </template>
      </template>
    </div>

    <!-- Tab 2: 仓库管理 -->
    <div v-if="subTab === 'repos'" class="tab-body">
      <div v-if="!apiReady" class="card empty-box">
        <div>仓库管理需要连接 Gitea REST API（支持通过 SSH 本地回环隧道安全穿透，无需公网暴露端口）。</div>
        <button class="btn btn-primary" style="margin-top: 12px" @click="openConfigModal">
          <KeyRound :size="14" /> 配置 Gitea URL 与 Access Token
        </button>
      </div>
      <template v-else>
        <div class="card sub-toolbar">
          <div class="search-box">
            <Search :size="14" />
            <input v-model="repoSearch" placeholder="搜索仓库名或描述..." @keyup.enter="loadRepos" />
          </div>
          <select v-model="repoFilter" class="filter-select">
            <option value="all">全部仓库</option>
            <option value="owner">我的仓库</option>
            <option value="org">组织仓库</option>
            <option value="collaborator">协作仓库</option>
            <option value="private">仅私有</option>
            <option value="public">仅公开</option>
            <option value="mirror">镜像仓库</option>
            <option value="archived">已归档</option>
          </select>
          <button class="btn btn-sm" :disabled="loading" @click="loadRepos">
            <RefreshCw :size="13" /> 刷新
          </button>
          <button class="btn btn-primary btn-sm" @click="openCreateRepoModal">
            <Plus :size="13" /> 新建仓库
          </button>
        </div>

        <div class="card table-card">
          <table class="data-table">
            <thead>
              <tr>
                <th>仓库名称</th>
                <th>属性</th>
                <th>默认分支</th>
                <th>大小</th>
                <th>克隆地址</th>
                <th style="text-align: right">操作</th>
              </tr>
            </thead>
            <tbody>
              <tr v-if="filteredRepos.length === 0">
                <td colspan="6" class="empty-cell">{{ loading ? '加载仓库列表中...' : '暂无匹配仓库' }}</td>
              </tr>
              <tr v-for="r in filteredRepos" :key="r.id">
                <td>
                  <div class="repo-name-row">
                    <strong class="mono">{{ r.fullName }}</strong>
                    <span
                      v-if="repoRelationBadge(r)"
                      class="badge"
                      :class="repoRelationBadge(r)!.cls"
                      :title="repoRelationBadge(r)!.title"
                    >
                      {{ repoRelationBadge(r)!.label }}
                    </span>
                  </div>
                  <div class="muted-sm">{{ r.description || '暂无描述' }}</div>
                </td>
                <td>
                  <div class="tag-row">
                    <span class="badge" :class="r.private ? 'badge-warn' : 'badge-ok'">
                      <Lock v-if="r.private" :size="11" />
                      <Unlock v-else :size="11" />
                      {{ r.private ? '私有' : '公开' }}
                    </span>
                    <span v-if="r.mirror" class="badge badge-muted">镜像</span>
                    <span v-if="r.archived" class="badge badge-muted">归档</span>
                    <span v-if="r.empty" class="badge badge-muted">空仓</span>
                  </div>
                </td>
                <td class="mono">{{ r.defaultBranch || '-' }}</td>
                <td class="tabular">{{ formatBytes(r.sizeKb * 1024) }}</td>
                <td>
                  <div class="tag-row">
                    <button v-if="r.cloneUrl" class="btn btn-sm" @click="copyText(r.cloneUrl, 'HTTPS 克隆地址')">
                      <Copy :size="11" /> HTTP
                    </button>
                    <button v-if="r.sshUrl" class="btn btn-sm" @click="copyText(r.sshUrl, 'SSH 克隆地址')">
                      <Copy :size="11" /> SSH
                    </button>
                  </div>
                </td>
                <td style="text-align: right">
                  <div class="row-actions">
                    <button v-if="r.mirror" class="btn btn-sm" :disabled="busy" @click="syncMirror(r)">同步镜像</button>
                    <button class="btn btn-sm" @click="openEditRepo(r)"><Edit3 :size="12" /> 编辑</button>
                    <button class="btn btn-sm btn-danger" @click="openDeleteRepo(r)"><Trash2 :size="12" /></button>
                  </div>
                </td>
              </tr>
            </tbody>
          </table>
        </div>
      </template>
    </div>

    <!-- Tab 3: 用户与组织 -->
    <div v-if="subTab === 'users'" class="tab-body">
      <div class="card sub-toolbar">
        <div class="tag-row">
          <button
            class="btn btn-sm"
            :class="{ 'btn-primary': userSection === 'users' }"
            @click="userSection = 'users'"
          >
            用户管理 ({{ users.length }})
          </button>
          <button
            v-if="apiReady"
            class="btn btn-sm"
            :class="{ 'btn-primary': userSection === 'orgs' }"
            @click="userSection = 'orgs'"
          >
            组织管理 ({{ orgs.length }})
          </button>
          <span class="badge badge-muted">
            {{ userMode === 'api' ? 'API 管理员模式' : 'SSH CLI 应急模式' }}
          </span>
        </div>
        <div class="tag-row">
          <button class="btn btn-sm" :disabled="loading" @click="loadUsersAndOrgs(false)">
            <RefreshCw :size="13" /> 刷新
          </button>
          <button
            v-if="userSection === 'users'"
            class="btn btn-primary btn-sm"
            @click="openCreateUserModal"
          >
            <Plus :size="13" /> 新建用户
          </button>
          <button
            v-else
            class="btn btn-primary btn-sm"
            @click="createOrgModal.open = true"
          >
            <Plus :size="13" /> 新建组织
          </button>
        </div>
      </div>

      <div v-if="userHint" class="card hint-banner">{{ userHint }}</div>

      <div v-if="userSection === 'users'" class="card table-card">
        <table class="data-table">
          <thead>
            <tr>
              <th>ID / 用户名</th>
              <th>邮箱</th>
              <th>角色</th>
              <th>状态</th>
              <th style="text-align: right">操作</th>
            </tr>
          </thead>
          <tbody>
            <tr v-if="users.length === 0">
              <td colspan="5" class="empty-cell">{{ loading ? '加载用户中...' : '暂无用户数据' }}</td>
            </tr>
            <tr v-for="u in users" :key="u.login">
              <td>
                <div class="tag-row">
                  <strong class="mono">#{{ u.id }} {{ u.login }}</strong>
                  <span v-if="tokenUser && tokenUser.login === u.login" class="badge badge-ok">当前 Token</span>
                </div>
                <div v-if="u.fullName" class="muted-sm">{{ u.fullName }}</div>
              </td>
              <td class="mono">{{ u.email || '-' }}</td>
              <td>
                <span class="badge" :class="u.isAdmin ? 'badge-warn' : 'badge-muted'">
                  <Shield v-if="u.isAdmin" :size="11" />
                  {{ u.isAdmin ? '管理员' : '普通成员' }}
                </span>
              </td>
              <td>
                <span class="badge" :class="u.active && !u.prohibitLogin ? 'badge-ok' : 'badge-warn'">
                  {{ u.prohibitLogin ? '禁止登录' : u.active ? '正常' : '未激活' }}
                </span>
              </td>
              <td style="text-align: right">
                <div class="row-actions">
                  <button class="btn btn-sm" @click="openPwdModal(u)"><KeyRound :size="12" /> 改密</button>
                  <template v-if="userMode === 'api'">
                    <button class="btn btn-sm" :disabled="busy" @click="toggleUserFlag(u, 'isAdmin')">
                      {{ u.isAdmin ? '取消管理' : '设为管理' }}
                    </button>
                    <button class="btn btn-sm" :disabled="busy" @click="toggleUserFlag(u, 'active')">
                      {{ u.active ? '禁用' : '启用' }}
                    </button>
                    <button class="btn btn-sm btn-danger" :disabled="busy" @click="removeUser(u)">
                      <Trash2 :size="12" />
                    </button>
                  </template>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>

      <div v-else class="card table-card">
        <table class="data-table">
          <thead>
            <tr>
              <th>组织标识</th>
              <th>名称</th>
              <th>可见性</th>
              <th>描述</th>
            </tr>
          </thead>
          <tbody>
            <tr v-if="orgs.length === 0">
              <td colspan="4" class="empty-cell">暂无组织数据</td>
            </tr>
            <tr v-for="o in orgs" :key="o.id">
              <td class="mono"><strong>{{ o.username }}</strong></td>
              <td>{{ o.fullName || '-' }}</td>
              <td><span class="badge badge-muted">{{ o.visibility || 'public' }}</span></td>
              <td class="muted-sm">{{ o.description || '-' }}</td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>

    <!-- Tab 4: 备份与体检 -->
    <div v-if="subTab === 'backup'" class="tab-body">
      <div class="card sub-toolbar">
        <div class="tag-row" style="flex: 1">
          <span class="muted-sm">远端备份目录：</span>
          <input v-model="backupDir" class="mono" style="min-width: 260px" />
          <button class="btn btn-sm" :disabled="loading" @click="loadBackups">
            <RefreshCw :size="13" /> 刷新列表
          </button>
        </div>
        <div class="tag-row">
          <button class="btn btn-sm" :disabled="busy" @click="runDoctorCheck">
            <HeartPulse :size="13" /> 运行 gitea doctor 体检
          </button>
          <button class="btn btn-primary btn-sm" :disabled="busy" @click="runCreateBackup">
            <Archive :size="13" /> {{ busy ? '执行中...' : '立即在线备份 (gitea dump)' }}
          </button>
        </div>
      </div>

      <div class="card table-card">
        <table class="data-table">
          <thead>
            <tr>
              <th>备份文件名</th>
              <th>大小</th>
              <th>创建时间</th>
              <th style="text-align: right">操作</th>
            </tr>
          </thead>
          <tbody>
            <tr v-if="backups.length === 0">
              <td colspan="4" class="empty-cell">{{ loading ? '扫描备份目录中...' : '当前目录暂无 Gitea 备份文件' }}</td>
            </tr>
            <tr v-for="b in backups" :key="b.fullPath">
              <td class="mono">{{ b.filename }}</td>
              <td class="tabular">{{ formatBytes(b.sizeBytes) }}</td>
              <td class="mono">{{ b.mtime }}</td>
              <td style="text-align: right">
                <div class="row-actions">
                  <button class="btn btn-sm" :disabled="busy" @click="downloadBackup(b)">
                    <Download :size="12" /> 下载到本地
                  </button>
                  <button class="btn btn-sm btn-danger" :disabled="busy" @click="removeBackup(b)">
                    <Trash2 :size="12" />
                  </button>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>

      <div v-if="doctorOutput" class="card panel">
        <div class="panel-head">
          <strong>gitea doctor check 体检输出 (exit={{ doctorExit }})</strong>
          <button class="btn btn-sm" @click="doctorOutput = ''">清除</button>
        </div>
        <pre class="log-pre">{{ doctorOutput }}</pre>
      </div>
    </div>

    <!-- Tab 5: 域名与 HTTPS 证书 -->
    <div v-if="subTab === 'https'" class="tab-body">
      <div v-if="httpsStatus?.pendingIpBackup" class="card hint-banner">
        <span>检测到之前因 IP 误填产生的 Nginx 备份：<span class="mono">{{ httpsStatus.pendingIpBackup }}</span>（建议先一键恢复原 IP 站点的 Nginx 配置）</span>
        <button class="btn btn-primary btn-sm" :disabled="busy" @click="runRestoreNginxBackup">
          一键恢复原 IP Nginx 配置
        </button>
      </div>

      <div v-if="httpsStatus" class="stat-grid">
        <div class="card stat-card">
          <div class="stat-label">80 / 443 端口与 Nginx</div>
          <div class="stat-val-row">
            <span class="badge" :class="httpsStatus.nginxDetected ? 'badge-ok' : 'badge-warn'">
              {{ httpsStatus.nginxDetected ? 'Nginx 已就绪' : '未检测到 Nginx' }}
            </span>
          </div>
          <div class="muted-sm mono">{{ httpsStatus.nginxVhostDir || '未找到 vhost 目录' }}</div>
        </div>
        <div class="card stat-card">
          <div class="stat-label">HTTPS 证书状态</div>
          <div class="stat-val-row">
            <span
              class="badge"
              :class="
                !httpsStatus.certExists
                  ? 'badge-muted'
                  : (httpsStatus.daysRemaining ?? 99) > 30
                    ? 'badge-ok'
                    : 'badge-warn'
              "
            >
              {{
                !httpsStatus.certExists
                  ? '未签发'
                  : httpsStatus.daysRemaining !== null
                    ? `剩余 ${httpsStatus.daysRemaining} 天`
                    : '已签发'
              }}
            </span>
          </div>
          <div class="muted-sm mono">{{ httpsStatus.certNotAfter || httpsStatus.certPath || '-' }}</div>
        </div>
        <div class="card stat-card">
          <div class="stat-label">ACME 自动续期工具</div>
          <div class="stat-val">{{ httpsStatus.acmeInstalled ? 'acme.sh 已安装' : '将自动安装 acme.sh' }}</div>
          <div class="muted-sm mono">{{ httpsStatus.acmeBin || 'Let\'s Encrypt HTTP-01' }}</div>
        </div>
        <div class="card stat-card">
          <div class="stat-label">Gitea 当前 ROOT_URL</div>
          <div class="stat-val mono" style="font-size: 13px; word-break: break-all">{{ httpsStatus.giteaRootUrl || '-' }}</div>
          <div class="muted-sm mono">上游端口: {{ httpsStatus.giteaHttpPort }} · DNS: {{ httpsStatus.dnsResolvedIps || '待解析' }}</div>
          <div v-if="httpsStatus.upstreamProbe" class="muted-sm mono" style="color: var(--ok)">
            探测响应: {{ httpsStatus.upstreamProbe }}
          </div>
        </div>
      </div>

      <div class="card panel">
        <div class="panel-head">
          <strong>复用现有 Nginx 自动配置反向代理与 Let's Encrypt 证书</strong>
          <div class="tag-row">
            <button class="btn btn-sm" :disabled="loading || busy" @click="loadHttpsStatus">
              <RefreshCw :size="13" /> 刷新状态
            </button>
            <button
              v-if="httpsForm.domain.trim()"
              class="btn btn-sm"
              @click="copyText(`https://${httpsForm.domain.trim()}/`, 'HTTPS 地址')"
            >
              <Copy :size="13" /> 复制 HTTPS 地址
            </button>
          </div>
        </div>

        <div class="form-grid">
          <label>
            <span>二级域名 *（请勿填 IP 地址）</span>
            <input v-model="httpsForm.domain" class="mono" placeholder="git.askzhao.site" />
          </label>
          <label>
            <span>证书到期通知邮箱（可选）</span>
            <input v-model="httpsForm.email" placeholder="留空默认 admin@域名" />
          </label>
        </div>

        <div class="form-grid">
          <label>
            <span>Gitea 本地端口</span>
            <input v-model.number="httpsForm.upstreamPort" type="number" min="1" max="65535" class="mono" />
          </label>
          <label>
            <span>Git HTTP 最大上传体 (MB)</span>
            <input v-model.number="httpsForm.clientMaxBodyMb" type="number" min="10" max="4096" class="mono" />
          </label>
        </div>

        <div class="tag-row">
          <label class="chk">
            <input v-model="httpsForm.updateGiteaIni" type="checkbox" />
            <span>同步更新 Gitea <span class="mono">app.ini</span>（DOMAIN / ROOT_URL 改为 https）并自动重启 Gitea</span>
          </label>
          <label class="chk">
            <input v-model="httpsForm.forceRenew" type="checkbox" />
            <span>强制重新签发证书</span>
          </label>
        </div>

        <div class="tag-row" style="justify-content: flex-end; padding-top: 4px">
          <button
            v-if="httpsStatus?.certExists"
            class="btn"
            :disabled="busy || loading"
            @click="runRenewHttps"
          >
            立即续期证书
          </button>
          <button
            class="btn btn-primary"
            :disabled="busy || loading || !httpsForm.domain.trim()"
            @click="runSetupHttps"
          >
            {{ busy ? '正在配置与签发中...' : '一键配置 Nginx 反代并签发 HTTPS 证书' }}
          </button>
        </div>
      </div>

      <div v-if="httpsLogs" class="card panel">
        <div class="panel-head">
          <strong>执行日志</strong>
          <button class="btn btn-sm" @click="httpsLogs = ''">清除</button>
        </div>
        <pre class="log-pre">{{ httpsLogs }}</pre>
      </div>
    </div>

    <!-- 弹窗：Gitea 多账号管理与切换 -->
    <div v-if="accountModal.open" class="modal-mask" @click.self="accountModal.open = false">
      <div class="card modal-box modal-wide">
        <div class="modal-head">
          <h3>Gitea 账号管理与一键切换</h3>
          <button class="btn btn-sm" @click="accountModal.open = false"><X :size="14" /></button>
        </div>
        <div class="modal-body">
          <div class="panel-head" style="padding-bottom: 6px">
            <strong>已保存账号 ({{ accounts.length }})</strong>
            <span class="muted-sm">支持同时保存普通账号与 admin 管理员 Token，点击即可一键切换视角</span>
          </div>

          <div v-if="accounts.length === 0" class="empty-cell" style="padding: 12px">
            当前暂无已保存账号，请在下方添加（例如先加一个 admin 管理员账号）。
          </div>
          <div v-else class="acct-list">
            <div v-for="acc in accounts" :key="acc.id" class="acct-card" :class="{ 'acct-active': acc.isActive }">
              <div>
                <div class="tag-row">
                  <strong class="mono">@{{ acc.username }}</strong>
                  <span v-if="acc.label" class="muted-sm">· {{ acc.label }}</span>
                  <span class="badge" :class="acc.isAdmin ? 'badge-warn' : 'badge-muted'">
                    {{ acc.isAdmin ? '管理员' : '普通成员' }}
                  </span>
                  <span v-if="acc.isActive" class="badge badge-ok">当前使用中</span>
                </div>
                <div class="muted-sm mono">
                  {{ acc.email || '未设置邮箱' }} {{ acc.fullName ? `· ${acc.fullName}` : '' }}
                </div>
              </div>
              <div class="tag-row">
                <button v-if="!acc.isActive" class="btn btn-sm btn-primary" :disabled="busy" @click="handleSwitchAccount(acc)">
                  切换使用
                </button>
                <button class="btn btn-sm" :disabled="busy" @click="openAccountModal(acc)">编辑</button>
                <button class="btn btn-sm btn-danger" :disabled="busy" @click="removeSavedAccount(acc)">
                  <Trash2 :size="12" />
                </button>
              </div>
            </div>
          </div>

          <div class="panel" style="background: var(--bg-elevated); margin-top: 4px">
            <div class="panel-head">
              <strong>{{ accountModal.editId ? '编辑已保存账号' : '添加 Gitea 账号（自动校验并识别用户名与管理员权限）' }}</strong>
              <button v-if="accountModal.editId" class="btn btn-sm" type="button" @click="resetAccountForm">
                改为新增
              </button>
            </div>
            <div class="form-grid">
              <label>
                <span>账号备注（可选）</span>
                <input v-model="accountModal.label" placeholder="例如：admin 管理员 / qianxiaer 常用号" />
              </label>
              <label>
                <span>Access Token {{ accountModal.editId ? '（留空保持原 Token）' : '*' }}</span>
                <input
                  v-model="accountModal.token"
                  type="password"
                  placeholder="在目标账号的 Gitea 设置 -> 应用 -> 生成 Token"
                />
              </label>
            </div>
            <div class="tag-row" style="justify-content: space-between">
              <label class="chk">
                <input v-model="accountModal.setActive" type="checkbox" />
                <span>保存后立即切换为当前使用账号</span>
              </label>
              <button
                class="btn btn-primary btn-sm"
                :disabled="accountModal.saving || (!accountModal.editId && !accountModal.token.trim())"
                @click="submitSaveAccount"
              >
                {{ accountModal.saving ? '校验并保存中...' : accountModal.editId ? '更新账号' : '校验并添加账号' }}
              </button>
            </div>
            <div v-if="accountModal.error" class="test-box test-fail">{{ accountModal.error }}</div>
          </div>
        </div>
      </div>
    </div>

    <!-- 弹窗：API 快捷配置 -->
    <div v-if="configModal.open" class="modal-mask" @click.self="configModal.open = false">
      <div class="card modal-box">
        <div class="modal-head">
          <h3>配置 Gitea 接管参数</h3>
          <button class="btn btn-sm" @click="configModal.open = false"><X :size="14" /></button>
        </div>
        <div class="modal-body">
          <div v-if="currentServer?.hasSavedGiteaToken && tokenUser" class="test-box test-ok">
            <div>
              <strong>当前已保存 Token 账号：</strong>
              <span class="mono">#{{ tokenUser.id }} @{{ tokenUser.login }}</span>
              <span v-if="tokenUser.fullName">（{{ tokenUser.fullName }}）</span>
            </div>
            <div class="mono">
              邮箱：{{ tokenUser.email || '未设置' }} · 权限：{{ tokenUser.isAdmin ? '管理员' : '普通成员' }}
            </div>
          </div>
          <div v-else-if="currentServer?.hasSavedGiteaToken && tokenUserErr" class="test-box test-fail">
            <div><strong>当前已保存 Token 暂不可用：</strong>{{ tokenUserErr }}</div>
          </div>
          <div class="tag-row" style="justify-content: space-between">
            <span class="muted-sm">如需同时保存普通号与 admin 并切换，推荐使用多账号管理：</span>
            <button class="btn btn-sm" type="button" @click="configModal.open = false; openAccountModal()">
              <Users :size="12" /> 打开账号管理 ({{ accounts.length }})
            </button>
          </div>
          <div class="form-grid">
            <label>
              <span>Gitea 访问地址</span>
              <input v-model="configModal.giteaUrl" class="mono" placeholder="http://127.0.0.1:3000" />
            </label>
            <label>
              <span>Access Token</span>
              <input
                v-model="configModal.giteaToken"
                type="password"
                :placeholder="currentServer?.hasSavedGiteaToken ? '已保存（留空保持不变）' : '在 Gitea 个人设置 -> 应用 中生成'"
              />
            </label>
          </div>
          <div class="form-grid">
            <label>
              <span>部署提示（可选，留空自动探测）</span>
              <input v-model="configModal.giteaDeployHint" class="mono" placeholder="如容器名 gitea 或服务名 gitea.service" />
            </label>
            <div style="display: flex; align-items: flex-end; gap: 8px; padding-bottom: 4px">
              <button
                v-if="detection?.suggestedUrl"
                class="btn btn-sm"
                type="button"
                @click="applySuggestedUrl"
              >
                填入探测地址 ({{ detection.suggestedUrl }})
              </button>
            </div>
          </div>
          <label class="chk">
            <input v-model="configModal.giteaViaSshTunnel" type="checkbox" />
            <span>通过 SSH 本地回环隧道调用（推荐，无需公网暴露 Gitea 端口）</span>
          </label>
          <div v-if="configModal.testResult" class="test-box" :class="configModal.testResult.ok ? 'test-ok' : 'test-fail'">
            <div><strong>{{ configModal.testResult.ok ? 'Gitea API 连通成功' : 'Gitea API 连通失败' }}</strong></div>
            <div>{{ configModal.testResult.message }}</div>
          </div>
        </div>
        <div class="modal-foot">
          <button class="btn" :disabled="configModal.testing" @click="testQuickConfig">
            {{ configModal.testing ? '测试中...' : '测试 API 连通' }}
          </button>
          <div class="tag-row">
            <button class="btn" @click="configModal.open = false">取消</button>
            <button class="btn btn-primary" :disabled="configModal.saving" @click="saveQuickConfig">
              {{ configModal.saving ? '保存中...' : '保存配置' }}
            </button>
          </div>
        </div>
      </div>
    </div>

    <!-- 弹窗：实时日志 -->
    <div v-if="logModal.open" class="modal-mask" @click.self="logModal.open = false">
      <div class="card modal-box modal-wide">
        <div class="modal-head">
          <h3>Gitea 服务日志</h3>
          <button class="btn btn-sm" @click="logModal.open = false"><X :size="14" /></button>
        </div>
        <div class="modal-body">
          <div class="tag-row">
            <select v-model.number="logModal.lines">
              <option :value="100">最近 100 行</option>
              <option :value="200">最近 200 行</option>
              <option :value="500">最近 500 行</option>
              <option :value="1000">最近 1000 行</option>
            </select>
            <input v-model="logModal.filter" placeholder="关键字过滤..." style="flex: 1" @keyup.enter="refreshLogs" />
            <button class="btn btn-sm btn-primary" :disabled="logModal.loading" @click="refreshLogs">
              {{ logModal.loading ? '读取中...' : '刷新日志' }}
            </button>
          </div>
          <pre class="log-pre">{{ logModal.text }}</pre>
        </div>
      </div>
    </div>

    <!-- 弹窗：新建仓库 -->
    <div v-if="createRepoModal.open" class="modal-mask" @click.self="createRepoModal.open = false">
      <div class="card modal-box">
        <div class="modal-head">
          <h3>新建 Git 仓库</h3>
          <button class="btn btn-sm" @click="createRepoModal.open = false"><X :size="14" /></button>
        </div>
        <div class="modal-body">
          <div class="form-grid">
            <label>
              <span>仓库名称 *</span>
              <input v-model="createRepoModal.name" class="mono" placeholder="my-project" />
            </label>
            <label>
              <span>所属组织{{ orgsLoading ? '（加载中...）' : '' }}</span>
              <select v-model="createRepoModal.ownerOrg" :disabled="orgsLoading">
                <option value="">
                  个人账号（@{{ tokenUser?.login || activeAccount?.username || '当前账号' }}）
                </option>
                <option v-for="o in orgs" :key="o.username" :value="o.username">
                  {{ o.username }}{{ o.fullName ? ` (${o.fullName})` : '' }}
                </option>
              </select>
            </label>
          </div>
          <label class="col-label">
            <span>仓库描述</span>
            <input v-model="createRepoModal.description" placeholder="项目用途说明" />
          </label>
          <div class="form-grid">
            <label>
              <span>默认分支</span>
              <input v-model="createRepoModal.defaultBranch" class="mono" placeholder="main" />
            </label>
            <label>
              <span>License（可选）</span>
              <input v-model="createRepoModal.license" class="mono" placeholder="MIT / Apache-2.0" />
            </label>
          </div>
          <div class="tag-row">
            <label class="chk"><input v-model="createRepoModal.private" type="checkbox" /> <span>私有仓库</span></label>
            <label class="chk"><input v-model="createRepoModal.autoInit" type="checkbox" /> <span>自动初始化 README</span></label>
          </div>
        </div>
        <div class="modal-foot">
          <span />
          <div class="tag-row">
            <button class="btn" @click="createRepoModal.open = false">取消</button>
            <button class="btn btn-primary" :disabled="busy || !createRepoModal.name.trim()" @click="submitCreateRepo">
              创建仓库
            </button>
          </div>
        </div>
      </div>
    </div>

    <!-- 弹窗：编辑仓库 -->
    <div v-if="editRepoModal.open" class="modal-mask" @click.self="editRepoModal.open = false">
      <div class="card modal-box">
        <div class="modal-head">
          <h3>编辑仓库 {{ editRepoModal.item?.fullName }}</h3>
          <button class="btn btn-sm" @click="editRepoModal.open = false"><X :size="14" /></button>
        </div>
        <div class="modal-body">
          <label class="col-label">
            <span>仓库描述</span>
            <input v-model="editRepoModal.description" />
          </label>
          <div class="tag-row">
            <label class="chk"><input v-model="editRepoModal.private" type="checkbox" /> <span>私有仓库</span></label>
            <label class="chk"><input v-model="editRepoModal.archived" type="checkbox" /> <span>归档（只读）</span></label>
          </div>
        </div>
        <div class="modal-foot">
          <span />
          <div class="tag-row">
            <button class="btn" @click="editRepoModal.open = false">取消</button>
            <button class="btn btn-primary" :disabled="busy" @click="submitEditRepo">保存修改</button>
          </div>
        </div>
      </div>
    </div>

    <!-- 弹窗：删除仓库二次核对 -->
    <div v-if="deleteRepoModal.open" class="modal-mask" @click.self="deleteRepoModal.open = false">
      <div class="card modal-box">
        <div class="modal-head">
          <h3>高危操作：删除仓库</h3>
          <button class="btn btn-sm" @click="deleteRepoModal.open = false"><X :size="14" /></button>
        </div>
        <div class="modal-body">
          <div>删除仓库不可恢复！请输入完整仓库名 <strong class="mono">{{ deleteRepoModal.item?.fullName }}</strong> 确认：</div>
          <input v-model="deleteRepoModal.confirmName" class="mono" placeholder="owner/repo" />
        </div>
        <div class="modal-foot">
          <span />
          <div class="tag-row">
            <button class="btn" @click="deleteRepoModal.open = false">取消</button>
            <button
              class="btn btn-danger"
              :disabled="busy || deleteRepoModal.confirmName.trim() !== deleteRepoModal.item?.fullName"
              @click="confirmDeleteRepo"
            >
              确认永久删除
            </button>
          </div>
        </div>
      </div>
    </div>

    <!-- 弹窗：新建用户 -->
    <div v-if="createUserModal.open" class="modal-mask" @click.self="createUserModal.open = false">
      <div class="card modal-box">
        <div class="modal-head">
          <h3>新建 Gitea 用户 ({{ createUserModal.useCli ? 'SSH CLI' : 'API' }})</h3>
          <button class="btn btn-sm" @click="createUserModal.open = false"><X :size="14" /></button>
        </div>
        <div class="modal-body">
          <div class="form-grid">
            <label>
              <span>用户名 *</span>
              <input v-model="createUserModal.username" class="mono" placeholder="dev01" />
            </label>
            <label>
              <span>邮箱 *</span>
              <input v-model="createUserModal.email" placeholder="dev01@example.com" />
            </label>
          </div>
          <div class="form-grid">
            <label>
              <span>初始密码 *（不少于 6 位）</span>
              <input v-model="createUserModal.password" type="password" />
            </label>
            <label>
              <span>显示名称</span>
              <input v-model="createUserModal.fullName" placeholder="可选" />
            </label>
          </div>
          <div class="tag-row">
            <label class="chk"><input v-model="createUserModal.isAdmin" type="checkbox" /> <span>设为管理员</span></label>
            <label class="chk"><input v-model="createUserModal.mustChangePassword" type="checkbox" /> <span>首次登录强制改密</span></label>
          </div>
        </div>
        <div class="modal-foot">
          <span />
          <div class="tag-row">
            <button class="btn" @click="createUserModal.open = false">取消</button>
            <button class="btn btn-primary" :disabled="busy" @click="submitCreateUser">创建用户</button>
          </div>
        </div>
      </div>
    </div>

    <!-- 弹窗：重置用户密码 -->
    <div v-if="pwdModal.open" class="modal-mask" @click.self="pwdModal.open = false">
      <div class="card modal-box">
        <div class="modal-head">
          <h3>重置密码：{{ pwdModal.username }}</h3>
          <button class="btn btn-sm" @click="pwdModal.open = false"><X :size="14" /></button>
        </div>
        <div class="modal-body">
          <label class="col-label">
            <span>新密码（6 ~ 128 位）</span>
            <input v-model="pwdModal.newPassword" type="password" placeholder="输入新密码" />
          </label>
        </div>
        <div class="modal-foot">
          <span />
          <div class="tag-row">
            <button class="btn" @click="pwdModal.open = false">取消</button>
            <button class="btn btn-primary" :disabled="busy || pwdModal.newPassword.length < 6" @click="submitResetPwd">
              确认重置
            </button>
          </div>
        </div>
      </div>
    </div>

    <!-- 弹窗：新建组织 -->
    <div v-if="createOrgModal.open" class="modal-mask" @click.self="createOrgModal.open = false">
      <div class="card modal-box">
        <div class="modal-head">
          <h3>新建组织</h3>
          <button class="btn btn-sm" @click="createOrgModal.open = false"><X :size="14" /></button>
        </div>
        <div class="modal-body">
          <div class="form-grid">
            <label>
              <span>组织标识 *</span>
              <input v-model="createOrgModal.username" class="mono" placeholder="backend-team" />
            </label>
            <label>
              <span>组织显示名称</span>
              <input v-model="createOrgModal.fullName" placeholder="后端研发组" />
            </label>
          </div>
          <label class="col-label">
            <span>可见性</span>
            <select v-model="createOrgModal.visibility">
              <option value="public">公开 (public)</option>
              <option value="limited">仅登录可见 (limited)</option>
              <option value="private">私有 (private)</option>
            </select>
          </label>
          <label class="col-label">
            <span>描述</span>
            <input v-model="createOrgModal.description" placeholder="可选" />
          </label>
        </div>
        <div class="modal-foot">
          <span />
          <div class="tag-row">
            <button class="btn" @click="createOrgModal.open = false">取消</button>
            <button class="btn btn-primary" :disabled="busy || !createOrgModal.username.trim()" @click="submitCreateOrg">
              创建组织
            </button>
          </div>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.gt-page {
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
  margin-top: 2px;
}
.toolbar-actions {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.srv-select {
  min-width: 210px;
}
.err-banner,
.ok-banner,
.hint-banner {
  padding: 10px 14px;
  display: flex;
  justify-content: space-between;
  align-items: center;
  font-size: 12.5px;
}
.err-banner {
  background: var(--danger-soft);
  border-color: rgba(248, 81, 73, 0.4);
  color: var(--danger);
}
.ok-banner {
  background: var(--ok-soft);
  border-color: rgba(63, 185, 80, 0.4);
  color: var(--ok);
}
.hint-banner {
  background: var(--warn-soft);
  border-color: rgba(210, 153, 34, 0.4);
  color: var(--warn);
}
.subtab-bar {
  display: flex;
  align-items: center;
  gap: 6px;
  border-bottom: 1px solid var(--border-subtle);
  padding-bottom: 8px;
  flex-wrap: wrap;
}
.token-pill-wrap {
  margin-left: auto;
  position: relative;
}
.acct-dropdown {
  position: absolute;
  right: 0;
  top: calc(100% + 6px);
  width: 300px;
  z-index: 45;
  padding: 6px;
  display: flex;
  flex-direction: column;
  gap: 4px;
  box-shadow: 0 10px 28px rgba(0, 0, 0, 0.45);
}
.acct-drop-head {
  font-size: 11.5px;
  color: var(--text-secondary);
  padding: 4px 8px;
  border-bottom: 1px solid var(--border-subtle);
}
.acct-drop-item {
  width: 100%;
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 8px;
  padding: 8px;
  border-radius: var(--radius-sm);
  border: 1px solid transparent;
  background: transparent;
  color: var(--text-primary);
}
.acct-drop-item:hover {
  background: var(--bg-hover);
}
.acct-drop-item.active {
  background: var(--accent-soft);
  border-color: rgba(47, 129, 247, 0.35);
}
.acct-drop-foot {
  padding-top: 4px;
  border-top: 1px solid var(--border-subtle);
}
.acct-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.acct-card {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 10px;
  padding: 10px 12px;
  border-radius: var(--radius-md);
  border: 1px solid var(--border-subtle);
  background: var(--bg-elevated);
}
.acct-card.acct-active {
  border-color: rgba(63, 185, 80, 0.45);
  background: var(--ok-soft);
}
.token-pill {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 4px 10px;
  border-radius: 999px;
  border: 1px solid var(--border-subtle);
  background: var(--bg-elevated);
  color: var(--text-secondary);
  font-size: 12px;
}
.token-pill:hover {
  border-color: var(--border-strong);
  color: var(--text-primary);
}
.token-pill-ok {
  border-color: rgba(63, 185, 80, 0.35);
  background: var(--ok-soft);
  color: var(--text-primary);
}
.token-pill-err {
  border-color: rgba(248, 81, 73, 0.4);
  background: var(--danger-soft);
  color: var(--danger);
}
.subtab {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 6px 12px;
  border-radius: var(--radius-sm);
  border: 1px solid transparent;
  background: transparent;
  color: var(--text-secondary);
  font-size: 13px;
}
.subtab:hover {
  background: var(--bg-elevated);
  color: var(--text-primary);
}
.subtab.active {
  background: var(--accent-soft);
  color: var(--accent);
  border-color: rgba(47, 129, 247, 0.35);
}
.tab-body {
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.stat-grid {
  display: grid;
  grid-template-columns: repeat(4, 1fr);
  gap: 12px;
}
.stat-card {
  padding: 14px;
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.stat-label {
  font-size: 12px;
  color: var(--text-secondary);
}
.stat-val {
  font-size: 16px;
  font-weight: 600;
}
.stat-val-row {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.muted-sm {
  font-size: 11.5px;
  color: var(--text-secondary);
  word-break: break-all;
}
.action-bar {
  padding: 10px 14px;
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 10px;
  flex-wrap: wrap;
}
.action-left,
.action-right,
.tag-row,
.row-actions {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.row-actions {
  justify-content: flex-end;
}
.two-col {
  display: grid;
  grid-template-columns: 1.15fr 1fr;
  gap: 12px;
}
.panel {
  padding: 14px;
  display: flex;
  flex-direction: column;
  gap: 10px;
}
.panel-head {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 8px;
  padding-bottom: 8px;
  border-bottom: 1px solid var(--border-subtle);
}
.kv-grid {
  display: grid;
  grid-template-columns: repeat(2, 1fr);
  gap: 10px;
}
.kv-grid > div {
  display: flex;
  flex-direction: column;
  gap: 2px;
  font-size: 12.5px;
}
.kv-k {
  font-size: 11px;
  color: var(--text-secondary);
}
.cron-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
  max-height: 280px;
  overflow-y: auto;
}
.cron-row {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 10px;
  padding: 8px 10px;
  border-radius: var(--radius-sm);
  background: var(--bg-elevated);
}
.sub-toolbar {
  padding: 10px 14px;
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 10px;
  flex-wrap: wrap;
}
.search-box {
  display: flex;
  align-items: center;
  gap: 6px;
  flex: 1;
  min-width: 220px;
}
.search-box input {
  flex: 1;
}
.filter-select {
  min-width: 120px;
}
.table-card {
  overflow-x: auto;
}
.data-table {
  width: 100%;
  border-collapse: collapse;
}
.data-table th,
.data-table td {
  padding: 10px 14px;
  text-align: left;
  border-bottom: 1px solid var(--border-subtle);
  vertical-align: middle;
}
.data-table th {
  font-size: 12px;
  color: var(--text-secondary);
  font-weight: 500;
}
.empty-box {
  padding: 28px;
  text-align: center;
  color: var(--text-secondary);
}
.empty-cell {
  padding: 22px;
  text-align: center;
  color: var(--text-secondary);
}
.log-pre {
  margin: 0;
  padding: 12px;
  border-radius: var(--radius-md);
  background: var(--bg-canvas);
  border: 1px solid var(--border-subtle);
  font-family: var(--font-mono);
  font-size: 12px;
  line-height: 1.5;
  max-height: 440px;
  overflow: auto;
  white-space: pre-wrap;
  word-break: break-all;
}
.modal-mask {
  position: fixed;
  inset: 0;
  background: rgba(0, 0, 0, 0.58);
  display: flex;
  align-items: center;
  justify-content: center;
  z-index: 60;
  padding: 20px;
}
.modal-box {
  width: 560px;
  max-width: 100%;
  max-height: 88vh;
  display: flex;
  flex-direction: column;
}
.modal-wide {
  width: 820px;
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
  font-size: 15px;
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
  justify-content: space-between;
  align-items: center;
}
.form-grid {
  display: grid;
  grid-template-columns: repeat(2, 1fr);
  gap: 10px;
}
.form-grid label,
.col-label {
  display: flex;
  flex-direction: column;
  gap: 5px;
  font-size: 12px;
  color: var(--text-secondary);
}
.chk {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  cursor: pointer;
  color: var(--text-primary);
}
.test-box {
  padding: 10px 12px;
  border-radius: var(--radius-md);
  font-size: 12px;
  display: flex;
  flex-direction: column;
  gap: 3px;
}
.test-ok {
  background: var(--ok-soft);
  border: 1px solid rgba(63, 185, 80, 0.4);
}
.test-fail {
  background: var(--danger-soft);
  border: 1px solid rgba(248, 81, 73, 0.4);
}
.repo-name-row {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.badge-owner {
  color: #58a6ff;
  background: rgba(56, 139, 253, 0.14);
}
.badge-org {
  color: #3fb950;
  background: rgba(63, 185, 80, 0.14);
}
.badge-collab {
  color: #d2a8ff;
  background: rgba(163, 113, 247, 0.16);
}
</style>
