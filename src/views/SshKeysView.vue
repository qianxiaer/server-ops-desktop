<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { open, save } from '@tauri-apps/plugin-dialog'
import {
  AlertTriangle,
  CheckCircle2,
  Copy,
  Download,
  Edit3,
  FolderSearch,
  KeyRound,
  Lock,
  MoreHorizontal,
  Plus,
  RefreshCw,
  Send,
  Server,
  ShieldAlert,
  ShieldCheck,
  Trash2,
  Upload,
} from 'lucide-vue-next'
import type {
  LocalSshKeyCandidate,
  NodeRuntimeState,
  RemoteAuthorizedKeyItem,
  RemoteAuthorizedKeysResult,
  RemoteKeyGenerateInput,
  RemoteKeyPairItem,
  RemoteKeyPairsResult,
  RemoteUserInfo,
  ServerConfig,
  SshKeyDeployServerResult,
  SshKeyGenerateInput,
  SshKeyImportInput,
  SshKeyItem,
  SshdPolicyUpdateResult,
  SshdSecurityStatus,
} from '../api/tauri'
import { api, isTauriEnv } from '../api/tauri'
import ContextMenu, { menuAnchorFromEvent, type ContextMenuItem } from '../components/ContextMenu.vue'
import { copyToClipboard } from '../utils/clipboard'
import { formatDateTime, statusLabel } from '../utils/format'

const props = defineProps<{
  servers: ServerConfig[]
  runtimes: Record<number, NodeRuntimeState>
  visible?: boolean
  lockedServerId?: number | null
}>()

const emit = defineEmits<{
  (e: 'changed'): void
  (e: 'navigate', tab: 'servers'): void
}>()

type SubTab = 'vault' | 'remote' | 'security'
const subTab = ref<SubTab>('vault')
const inTauri = isTauriEnv()

const noticeMsg = ref('')
const noticeKind = ref<'info' | 'ok' | 'danger'>('info')
const errMsg = ref('')

function showNotice(msg: string, kind: 'info' | 'ok' | 'danger' = 'info') {
  noticeMsg.value = msg
  noticeKind.value = kind
}

// ───────────────────── 1. 本地密钥库 ─────────────────────

const keys = ref<SshKeyItem[]>([])
const loadingKeys = ref(false)
const keySearch = ref('')
const algFilter = ref('all')

async function loadKeys() {
  if (!inTauri) return
  loadingKeys.value = true
  errMsg.value = ''
  try {
    keys.value = await api.sshKeyList()
  } catch (e) {
    errMsg.value = String(e)
  } finally {
    loadingKeys.value = false
  }
}

const legacyKeyServers = computed(() =>
  props.servers.filter((s) => s.authType === 'key' && !s.sshKeyId && !!s.keyPath?.trim())
)
const localScanHintCount = ref(0)
const importingLegacy = ref(false)

async function probeLocalScanHint() {
  if (!inTauri || keys.value.length > 0) {
    localScanHintCount.value = 0
    return
  }
  try {
    const list = await api.sshKeyScanLocal()
    localScanHintCount.value = list.filter((c) => !c.alreadyImported && !c.parseError).length
  } catch {
    localScanHintCount.value = 0
  }
}

async function importLegacyKeys() {
  if (!inTauri) return
  importingLegacy.value = true
  try {
    const res = await api.sshKeyImportLegacyServerKeys()
    await loadKeys()
    emit('changed')
    const summary = `旧配置纳管完成：新增 ${res.importedCount} 把密钥，自动绑定 ${res.boundCount} 台服务器${res.skippedCount > 0 ? `，跳过 ${res.skippedCount} 台` : ''}`
    showNotice(
      res.skippedCount > 0 ? `${summary}（${res.messages.join('；')}）` : summary,
      res.skippedCount > 0 ? 'info' : 'ok'
    )
  } catch (e) {
    showNotice(`旧配置纳管失败：${String(e)}`, 'danger')
  } finally {
    importingLegacy.value = false
  }
}

const tofuRecordedCount = computed(() => props.servers.filter((s) => !!s.hostFingerprint).length)
const remoteKeypairCountText = computed(() =>
  remoteKeyPairs.value ? String(remoteKeyPairs.value.items.length) : '-'
)
const remoteAuthorizedCountText = computed(() =>
  remoteData.value ? String(remoteData.value.items.filter((i) => i.valid).length) : '-'
)

const filteredKeys = computed(() => {
  const q = keySearch.value.trim().toLowerCase()
  return keys.value.filter((k) => {
    if (algFilter.value !== 'all' && !k.algorithm.startsWith(algFilter.value)) return false
    if (q) {
      const hay = `${k.name} ${k.groupName} ${k.remark} ${k.comment} ${k.fingerprint} ${k.algorithm}`.toLowerCase()
      if (!hay.includes(q)) return false
    }
    return true
  })
})

function algLabel(k: { algorithm: string; keyBits: number }): string {
  const a = (k.algorithm || 'unknown').toUpperCase()
  if (k.algorithm === 'rsa' && k.keyBits) return `RSA-${k.keyBits}`
  if (k.algorithm === 'ed25519') return 'Ed25519'
  if (k.algorithm === 'ecdsa-p256') return 'ECDSA P-256'
  if (k.algorithm === 'ecdsa-p384') return 'ECDSA P-384'
  return k.keyBits ? `${a} ${k.keyBits}` : a
}

async function copyText(text: string, label: string) {
  const ok = await copyToClipboard(text)
  showNotice(ok ? `已复制${label}` : `复制${label}失败`, ok ? 'ok' : 'danger')
}

// 生成密钥弹窗
const showGenModal = ref(false)
const generating = ref(false)
const genResult = ref<SshKeyItem | null>(null)
const genError = ref('')
const genForm = ref<SshKeyGenerateInput>({
  name: '',
  groupName: '默认分组',
  remark: '',
  algorithm: 'ed25519',
  comment: '',
  passphrase: '',
  rememberPassphrase: true,
  saveToLocalSsh: false,
  localFilename: '',
})

function openGenModal() {
  genForm.value = {
    name: '',
    groupName: '默认分组',
    remark: '',
    algorithm: 'ed25519',
    comment: '',
    passphrase: '',
    rememberPassphrase: true,
    saveToLocalSsh: false,
    localFilename: '',
  }
  genResult.value = null
  genError.value = ''
  showGenModal.value = true
}

async function submitGenerate() {
  genError.value = ''
  if (!genForm.value.name.trim()) {
    genError.value = '请输入密钥名称'
    return
  }
  generating.value = true
  try {
    const created = await api.sshKeyGenerate({
      ...genForm.value,
      passphrase: genForm.value.passphrase ? genForm.value.passphrase : null,
    })
    genResult.value = created
    await loadKeys()
    showNotice(`已生成密钥「${created.name}」`, 'ok')
  } catch (e) {
    genError.value = String(e)
  } finally {
    generating.value = false
  }
}

function deployFromGenResult() {
  if (!genResult.value) return
  const k = genResult.value
  showGenModal.value = false
  openDeployModal(k)
}

// 导入密钥弹窗
const showImportModal = ref(false)
const importing = ref(false)
const importError = ref('')
const importInputMode = ref<'file' | 'paste'>('file')
const importForm = ref<SshKeyImportInput>({
  name: '',
  groupName: '默认分组',
  remark: '',
  storageMode: 'vault',
  filePath: '',
  privateKeyPem: '',
  passphrase: '',
  rememberPassphrase: true,
})

function openImportModal() {
  importInputMode.value = 'file'
  importForm.value = {
    name: '',
    groupName: '默认分组',
    remark: '',
    storageMode: 'vault',
    filePath: '',
    privateKeyPem: '',
    passphrase: '',
    rememberPassphrase: true,
  }
  importError.value = ''
  showImportModal.value = true
}

async function pickImportFile() {
  if (!inTauri) return
  const picked = await open({ multiple: false, title: '选择 SSH 私钥文件' })
  if (typeof picked === 'string') {
    importForm.value.filePath = picked
    if (!importForm.value.name.trim()) {
      const parts = picked.split(/[\\/]/)
      importForm.value.name = parts[parts.length - 1] || 'imported-key'
    }
  }
}

async function submitImport() {
  importError.value = ''
  if (!importForm.value.name.trim()) {
    importError.value = '请输入密钥名称'
    return
  }
  if (importInputMode.value === 'file' && !importForm.value.filePath.trim()) {
    importError.value = '请选择本地私钥文件'
    return
  }
  if (importInputMode.value === 'paste' && !importForm.value.privateKeyPem.trim()) {
    importError.value = '请粘贴私钥 PEM 内容'
    return
  }
  importing.value = true
  try {
    const created = await api.sshKeyImport({
      ...importForm.value,
      storageMode: importInputMode.value === 'paste' ? 'vault' : importForm.value.storageMode,
      filePath: importInputMode.value === 'file' ? importForm.value.filePath : '',
      privateKeyPem: importInputMode.value === 'paste' ? importForm.value.privateKeyPem : '',
      passphrase: importForm.value.passphrase ? importForm.value.passphrase : null,
    })
    showImportModal.value = false
    await loadKeys()
    showNotice(`已导入密钥「${created.name}」`, 'ok')
  } catch (e) {
    importError.value = String(e)
  } finally {
    importing.value = false
  }
}

// 扫描本机 ~/.ssh/ 弹窗
const showScanModal = ref(false)
const scanning = ref(false)
const scanCandidates = ref<LocalSshKeyCandidate[]>([])
const scanSelected = ref<string[]>([])
const scanStorageMode = ref<'vault' | 'file'>('vault')
const scanPassphrase = ref('')
const scanImporting = ref(false)
const scanError = ref('')

async function openScanModal() {
  showScanModal.value = true
  scanning.value = true
  scanError.value = ''
  scanCandidates.value = []
  scanSelected.value = []
  scanPassphrase.value = ''
  try {
    const list = await api.sshKeyScanLocal()
    scanCandidates.value = list
    scanSelected.value = list
      .filter((c) => !c.alreadyImported && !c.parseError)
      .map((c) => c.filePath)
  } catch (e) {
    scanError.value = String(e)
  } finally {
    scanning.value = false
  }
}

async function confirmScanImport() {
  scanError.value = ''
  const picked = scanCandidates.value.filter((c) => scanSelected.value.includes(c.filePath))
  if (picked.length === 0) return
  scanImporting.value = true
  let okCount = 0
  const errs: string[] = []
  for (const c of picked) {
    try {
      await api.sshKeyImport({
        name: c.filename,
        groupName: '本机导入',
        remark: `从 ~/.ssh/${c.filename} 扫描导入`,
        storageMode: scanStorageMode.value,
        filePath: c.filePath,
        privateKeyPem: '',
        passphrase: scanPassphrase.value ? scanPassphrase.value : null,
        rememberPassphrase: true,
      })
      okCount++
    } catch (e) {
      errs.push(`${c.filename}: ${String(e)}`)
    }
  }
  scanImporting.value = false
  await loadKeys()
  if (errs.length === 0) {
    showScanModal.value = false
    showNotice(`成功导入 ${okCount} 把本机 SSH 密钥`, 'ok')
  } else {
    scanError.value = `成功 ${okCount} 把，失败 ${errs.length} 把：${errs.join('；')}`
  }
}

// 详情 / 编辑 / 口令管理弹窗
const showDetailModal = ref(false)
const detailKey = ref<SshKeyItem | null>(null)
const editForm = ref({
  name: '',
  groupName: '默认分组',
  remark: '',
  filePath: '',
  passphrase: '',
  rememberPassphrase: true,
  clearSavedPassphrase: false,
})
const passChangeForm = ref({
  oldPassphrase: '',
  newPassphrase: '',
  rememberPassphrase: true,
})
const detailSaving = ref(false)
const detailMsg = ref('')
const detailErr = ref('')

function openDetailModal(k: SshKeyItem) {
  detailKey.value = k
  editForm.value = {
    name: k.name,
    groupName: k.groupName,
    remark: k.remark,
    filePath: k.filePath,
    passphrase: '',
    rememberPassphrase: true,
    clearSavedPassphrase: false,
  }
  passChangeForm.value = {
    oldPassphrase: '',
    newPassphrase: '',
    rememberPassphrase: true,
  }
  detailMsg.value = ''
  detailErr.value = ''
  showDetailModal.value = true
}

async function saveKeyMeta() {
  if (!detailKey.value) return
  detailSaving.value = true
  detailErr.value = ''
  detailMsg.value = ''
  try {
    const updated = await api.sshKeyUpdate({
      id: detailKey.value.id,
      name: editForm.value.name,
      groupName: editForm.value.groupName,
      remark: editForm.value.remark,
      filePath: detailKey.value.storageMode === 'file' ? editForm.value.filePath : null,
      passphrase: editForm.value.passphrase ? editForm.value.passphrase : null,
      rememberPassphrase: editForm.value.rememberPassphrase,
      clearSavedPassphrase: editForm.value.clearSavedPassphrase,
    })
    detailKey.value = updated
    editForm.value.passphrase = ''
    editForm.value.clearSavedPassphrase = false
    await loadKeys()
    emit('changed')
    detailMsg.value = '已保存密钥信息'
  } catch (e) {
    detailErr.value = String(e)
  } finally {
    detailSaving.value = false
  }
}

async function submitChangePassphrase() {
  if (!detailKey.value) return
  detailSaving.value = true
  detailErr.value = ''
  detailMsg.value = ''
  try {
    const updated = await api.sshKeyChangePassphrase({
      id: detailKey.value.id,
      oldPassphrase: passChangeForm.value.oldPassphrase ? passChangeForm.value.oldPassphrase : null,
      newPassphrase: passChangeForm.value.newPassphrase ? passChangeForm.value.newPassphrase : null,
      rememberPassphrase: passChangeForm.value.rememberPassphrase,
    })
    detailKey.value = updated
    passChangeForm.value.oldPassphrase = ''
    passChangeForm.value.newPassphrase = ''
    await loadKeys()
    detailMsg.value = updated.hasPassphrase ? '私钥口令已更新并重新加密保存' : '已移除私钥保护口令'
  } catch (e) {
    detailErr.value = String(e)
  } finally {
    detailSaving.value = false
  }
}

async function verifyKey(k: SshKeyItem) {
  try {
    await api.sshKeyVerifyPassphrase(k.id, null)
    showNotice(`密钥「${k.name}」私钥格式与口令校验通过`, 'ok')
  } catch (e) {
    showNotice(`密钥「${k.name}」校验失败：${String(e)}`, 'danger')
  }
}

async function exportKeyFile(k: SshKeyItem, includePublic: boolean) {
  if (!inTauri) return
  if (
    !confirm(
      `确定将密钥「${k.name}」的私钥明文/密文 PEM 导出到本机文件吗？请妥善保管导出文件并避免上传至公开仓库。`
    )
  ) {
    return
  }
  const dest = await save({
    defaultPath: k.name.replace(/[^\w.-]/g, '_'),
    title: '导出 SSH 私钥',
  })
  if (!dest) return
  try {
    const msg = await api.sshKeyExportPrivate(k.id, dest, includePublic)
    showNotice(msg, 'ok')
  } catch (e) {
    showNotice(String(e), 'danger')
  }
}

// 删除确认弹窗
const deleteModal = ref<{ open: boolean; key: SshKeyItem | null; busy: boolean; error: string }>({
  open: false,
  key: null,
  busy: false,
  error: '',
})

function openDeleteModal(k: SshKeyItem) {
  deleteModal.value = { open: true, key: k, busy: false, error: '' }
}

async function confirmDeleteKey() {
  const k = deleteModal.value.key
  if (!k) return
  deleteModal.value.busy = true
  deleteModal.value.error = ''
  try {
    const unbind = k.boundServerIds.length > 0
    await api.sshKeyDelete(k.id, unbind)
    deleteModal.value.open = false
    await loadKeys()
    emit('changed')
    showNotice(`已删除密钥「${k.name}」`, 'ok')
  } catch (e) {
    deleteModal.value.error = String(e)
  } finally {
    deleteModal.value.busy = false
  }
}

// 批量分发弹窗
const showDeployModal = ref(false)
const deployKey = ref<SshKeyItem | null>(null)
const deployServerIds = ref<number[]>([])
const deployRemoteUser = ref('')
const deployOptions = ref('')
const deploySwitchAfter = ref(true)
const deploying = ref(false)
const deployResults = ref<SshKeyDeployServerResult[]>([])
const deployError = ref('')

function openDeployModal(k: SshKeyItem) {
  deployKey.value = k
  deployServerIds.value = []
  deployRemoteUser.value = ''
  deployOptions.value = ''
  deploySwitchAfter.value = true
  deployResults.value = []
  deployError.value = ''
  showDeployModal.value = true
}

function toggleAllDeployServers() {
  if (deployServerIds.value.length === props.servers.length) {
    deployServerIds.value = []
  } else {
    deployServerIds.value = props.servers.map((s) => s.id)
  }
}

async function submitDeploy() {
  if (!deployKey.value || deployServerIds.value.length === 0) return
  deploying.value = true
  deployError.value = ''
  deployResults.value = []
  try {
    deployResults.value = await api.sshKeyDeployToServers({
      keyId: deployKey.value.id,
      serverIds: deployServerIds.value,
      remoteUser: deployRemoteUser.value.trim(),
      options: deployOptions.value.trim(),
      switchAuthAfterVerify: deploySwitchAfter.value,
    })
    await loadKeys()
    emit('changed')
  } catch (e) {
    deployError.value = String(e)
  } finally {
    deploying.value = false
  }
}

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

function openKeyMenu(k: SshKeyItem, ev: MouseEvent, fromButton = false) {
  const pos = fromButton ? menuAnchorFromEvent(ev) : { x: ev.clientX, y: ev.clientY }
  const items: ContextMenuItem[] = [
    { label: '复制公钥', icon: Copy, action: () => copyText(k.publicKey, '公钥') },
    { label: '复制 SHA256 指纹', icon: Copy, action: () => copyText(k.fingerprint, '指纹') },
    { label: '分发到服务器...', icon: Send, action: () => openDeployModal(k) },
    { divider: true },
    { label: '详情 / 编辑 / 口令管理', icon: Edit3, action: () => openDetailModal(k) },
    { label: '验证私钥与口令', icon: ShieldCheck, action: () => verifyKey(k) },
    { label: '导出私钥（含 .pub）', icon: Download, action: () => exportKeyFile(k, true) },
    { divider: true },
    { label: '删除密钥', icon: Trash2, danger: true, action: () => openDeleteModal(k) },
  ]
  ctxMenu.value = { open: true, x: pos.x, y: pos.y, title: k.name, items }
}

// ───────────────────── 2. 服务器密钥管理（已有密钥对 + 授权公钥） ─────────────────────

const remoteServerId = ref<number | null>(null)
const remoteUsers = ref<RemoteUserInfo[]>([])
const remoteUsername = ref('')
const remoteLoading = ref(false)
const remoteError = ref('')
const remotePairsError = ref('')
const remoteData = ref<RemoteAuthorizedKeysResult | null>(null)
const remoteKeyPairs = ref<RemoteKeyPairsResult | null>(null)
const fixingPerms = ref(false)
const fixingPairName = ref('')
let didAutoInitRemote = false

watch(
  () => [props.servers, props.lockedServerId] as const,
  ([list, locked], prev) => {
    const prevLocked = prev?.[1]
    if (locked && list.some((s) => s.id === locked)) {
      if (remoteServerId.value !== locked) remoteServerId.value = locked
      if (secServerId.value !== locked) secServerId.value = locked
      if (!prevLocked && !didAutoInitRemote) {
        didAutoInitRemote = true
        subTab.value = 'remote'
      }
      return
    }
    if (list.length > 0 && (!remoteServerId.value || !list.some((s) => s.id === remoteServerId.value))) {
      remoteServerId.value = list[0].id
    }
    if (list.length > 0 && (!secServerId.value || !list.some((s) => s.id === secServerId.value))) {
      secServerId.value = list[0].id
    }
    if (!didAutoInitRemote && list.length > 0 && !loadingKeys.value && keys.value.length === 0) {
      didAutoInitRemote = true
      subTab.value = 'remote'
      void loadRemoteUsersAndKeys(true)
    }
  },
  { immediate: true }
)

async function refreshRemoteAll() {
  if (!inTauri || !remoteServerId.value) return
  const sid = remoteServerId.value
  const uname = remoteUsername.value
  remoteLoading.value = true
  remoteError.value = ''
  remotePairsError.value = ''
  try {
    const [pairsRes, akRes] = await Promise.allSettled([
      api.sshKeyListRemoteKeypairs(sid, uname),
      api.sshKeyListRemoteAuthorized(sid, uname),
    ])
    if (pairsRes.status === 'fulfilled') {
      remoteKeyPairs.value = pairsRes.value
    } else {
      remoteKeyPairs.value = null
      remotePairsError.value = String(pairsRes.reason)
    }
    if (akRes.status === 'fulfilled') {
      remoteData.value = akRes.value
    } else {
      remoteData.value = null
      remoteError.value = String(akRes.reason)
    }
  } finally {
    remoteLoading.value = false
  }
}

async function loadRemoteUsersAndKeys(resetUser = false) {
  if (!inTauri || !remoteServerId.value) return
  remoteLoading.value = true
  remoteError.value = ''
  remotePairsError.value = ''
  try {
    const users = await api.sshKeyListRemoteUsers(remoteServerId.value)
    remoteUsers.value = users
    if (resetUser || !remoteUsername.value) {
      const login = users.find((u) => u.isLoginUser)
      remoteUsername.value = login ? login.username : users[0]?.username || ''
    }
  } catch (e) {
    remoteError.value = String(e)
  }
  await refreshRemoteAll()
}

async function refreshRemoteAuthorized() {
  await refreshRemoteAll()
}

watch(remoteServerId, () => {
  if (subTab.value === 'remote') {
    void loadRemoteUsersAndKeys(true)
  } else {
    remoteData.value = null
    remoteKeyPairs.value = null
  }
})

watch(subTab, (tab) => {
  if (tab === 'remote' && remoteServerId.value && !remoteData.value && !remoteKeyPairs.value) {
    void loadRemoteUsersAndKeys(true)
  }
  if (tab === 'vault' && keys.value.length === 0) {
    void probeLocalScanHint()
  }
  if (tab === 'security' && secServerId.value && !sshdStatus.value) {
    void loadSshdStatus()
  }
})

// 修复远端私钥权限
async function fixRemotePairPerm(item: RemoteKeyPairItem) {
  if (!remoteServerId.value) return
  fixingPairName.value = item.name
  remotePairsError.value = ''
  try {
    const msg = await api.sshKeyFixRemoteKeypairPerm(
      remoteServerId.value,
      remoteUsername.value,
      item.name
    )
    showNotice(msg, 'ok')
    await refreshRemoteAll()
  } catch (e) {
    remotePairsError.value = String(e)
  } finally {
    fixingPairName.value = ''
  }
}

// 在远端服务器生成新密钥对弹窗
const showRemoteGenModal = ref(false)
const remoteGenBusy = ref(false)
const remoteGenError = ref('')
const remoteGenForm = ref<Omit<RemoteKeyGenerateInput, 'serverId' | 'username'>>({
  filename: 'id_ed25519',
  algorithm: 'ed25519',
  comment: '',
  passphrase: '',
})

function openRemoteGenModal() {
  const srv = props.servers.find((s) => s.id === remoteServerId.value)
  remoteGenForm.value = {
    filename: remoteKeyPairs.value?.items.some((i) => i.name === 'id_ed25519')
      ? 'id_ed25519_ops'
      : 'id_ed25519',
    algorithm: 'ed25519',
    comment: srv ? `${remoteUsername.value || srv.username}@${srv.name}` : '',
    passphrase: '',
  }
  remoteGenError.value = ''
  showRemoteGenModal.value = true
}

async function submitRemoteGen() {
  if (!remoteServerId.value) return
  remoteGenError.value = ''
  if (!remoteGenForm.value.filename.trim()) {
    remoteGenError.value = '请输入密钥文件名'
    return
  }
  remoteGenBusy.value = true
  try {
    const created = await api.sshKeyGenerateRemoteKeypair({
      serverId: remoteServerId.value,
      username: remoteUsername.value,
      filename: remoteGenForm.value.filename.trim(),
      algorithm: remoteGenForm.value.algorithm,
      comment: remoteGenForm.value.comment.trim(),
      passphrase: remoteGenForm.value.passphrase ? remoteGenForm.value.passphrase : null,
    })
    showRemoteGenModal.value = false
    showNotice(`已在服务器生成密钥 ${created.privatePath}（${created.fingerprint}）`, 'ok')
    await refreshRemoteAll()
  } catch (e) {
    remoteGenError.value = String(e)
  } finally {
    remoteGenBusy.value = false
  }
}

// 拉取远端私钥入本地密钥库弹窗
const showPullModal = ref(false)
const pullTarget = ref<RemoteKeyPairItem | null>(null)
const pullBusy = ref(false)
const pullError = ref('')
const pullForm = ref({
  name: '',
  groupName: '服务器拉取',
  remark: '',
  passphrase: '',
  rememberPassphrase: true,
})

function openPullModal(item: RemoteKeyPairItem) {
  const srv = props.servers.find((s) => s.id === remoteServerId.value)
  pullTarget.value = item
  pullForm.value = {
    name: srv ? `${srv.name}-${item.name}` : item.name,
    groupName: '服务器拉取',
    remark: '',
    passphrase: '',
    rememberPassphrase: true,
  }
  pullError.value = ''
  showPullModal.value = true
}

async function submitPull() {
  if (!remoteServerId.value || !pullTarget.value) return
  pullError.value = ''
  if (!pullForm.value.name.trim()) {
    pullError.value = '请输入本地保存名称'
    return
  }
  pullBusy.value = true
  try {
    const imported = await api.sshKeyImportRemoteKeypair({
      serverId: remoteServerId.value,
      username: remoteUsername.value,
      filename: pullTarget.value.name,
      name: pullForm.value.name.trim(),
      groupName: pullForm.value.groupName.trim(),
      remark: pullForm.value.remark.trim(),
      passphrase: pullForm.value.passphrase ? pullForm.value.passphrase : null,
      rememberPassphrase: pullForm.value.rememberPassphrase,
    })
    showPullModal.value = false
    await loadKeys()
    await refreshRemoteAll()
    showNotice(`已将远端私钥加密拉取到本地密钥库「${imported.name}」`, 'ok')
  } catch (e) {
    pullError.value = String(e)
  } finally {
    pullBusy.value = false
  }
}

// 删除远端密钥文件弹窗
const deleteRemoteModal = ref<{
  open: boolean
  item: RemoteKeyPairItem | null
  deletePublic: boolean
  busy: boolean
  error: string
}>({ open: false, item: null, deletePublic: true, busy: false, error: '' })

function openDeleteRemoteModal(item: RemoteKeyPairItem) {
  deleteRemoteModal.value = {
    open: true,
    item,
    deletePublic: item.hasPublic,
    busy: false,
    error: '',
  }
}

async function confirmDeleteRemote() {
  if (!remoteServerId.value || !deleteRemoteModal.value.item) return
  deleteRemoteModal.value.busy = true
  deleteRemoteModal.value.error = ''
  try {
    const msg = await api.sshKeyDeleteRemoteKeypair(
      remoteServerId.value,
      remoteUsername.value,
      deleteRemoteModal.value.item.name,
      deleteRemoteModal.value.deletePublic
    )
    deleteRemoteModal.value.open = false
    showNotice(msg, 'ok')
    await refreshRemoteAll()
  } catch (e) {
    deleteRemoteModal.value.error = String(e)
  } finally {
    deleteRemoteModal.value.busy = false
  }
}

async function fixPerms() {
  if (!remoteServerId.value) return
  fixingPerms.value = true
  remoteError.value = ''
  try {
    const msg = await api.sshKeyFixRemotePerms(remoteServerId.value, remoteUsername.value)
    showNotice(msg, 'ok')
    await refreshRemoteAuthorized()
  } catch (e) {
    remoteError.value = String(e)
  } finally {
    fixingPerms.value = false
  }
}

// 授权新公钥弹窗
const showAddAkModal = ref(false)
const addAkMode = ref<'local' | 'paste'>('local')
const addAkLocalKeyId = ref<number | null>(null)
const addAkPublicText = ref('')
const addAkOptions = ref('')
const addAkBusy = ref(false)
const addAkError = ref('')

function openAddAkModal(mode: 'local' | 'paste') {
  addAkMode.value = mode
  addAkLocalKeyId.value = keys.value[0]?.id ?? null
  addAkPublicText.value = ''
  addAkOptions.value = ''
  addAkError.value = ''
  showAddAkModal.value = true
}

async function submitAddAk() {
  if (!remoteServerId.value) return
  addAkError.value = ''
  let pub = ''
  if (addAkMode.value === 'local') {
    const k = keys.value.find((item) => item.id === addAkLocalKeyId.value)
    if (!k) {
      addAkError.value = '请选择本地密钥'
      return
    }
    pub = k.publicKey
  } else {
    pub = addAkPublicText.value.trim()
    if (!pub) {
      addAkError.value = '请粘贴 OpenSSH 公钥内容'
      return
    }
  }
  addAkBusy.value = true
  try {
    const [, msg] = await api.sshKeyAddRemoteAuthorized(
      remoteServerId.value,
      remoteUsername.value,
      pub,
      addAkOptions.value
    )
    showAddAkModal.value = false
    showNotice(msg, 'ok')
    await refreshRemoteAuthorized()
  } catch (e) {
    addAkError.value = String(e)
  } finally {
    addAkBusy.value = false
  }
}

// 撤销远端公钥确认弹窗
const revokeModal = ref<{
  open: boolean
  item: RemoteAuthorizedKeyItem | null
  busy: boolean
  error: string
}>({ open: false, item: null, busy: false, error: '' })

const isLastValidAk = computed(() => {
  const validCount = remoteData.value?.items.filter((i) => i.valid).length ?? 0
  return validCount <= 1
})

function openRevokeModal(item: RemoteAuthorizedKeyItem) {
  revokeModal.value = { open: true, item, busy: false, error: '' }
}

async function confirmRevoke() {
  if (!remoteServerId.value || !revokeModal.value.item) return
  revokeModal.value.busy = true
  revokeModal.value.error = ''
  try {
    const msg = await api.sshKeyRemoveRemoteAuthorized(
      remoteServerId.value,
      remoteUsername.value,
      revokeModal.value.item.lineNo,
      revokeModal.value.item.fingerprint
    )
    revokeModal.value.open = false
    showNotice(msg, 'ok')
    await refreshRemoteAuthorized()
  } catch (e) {
    revokeModal.value.error = String(e)
  } finally {
    revokeModal.value.busy = false
  }
}

// ───────────────────── 3. 主机指纹与 SSHD 安全巡检 ─────────────────────

const secServerId = ref<number | null>(null)
const sshdStatus = ref<SshdSecurityStatus | null>(null)
const sshdLoading = ref(false)
const sshdError = ref('')
const sshdPolicyResult = ref<SshdPolicyUpdateResult | null>(null)
const sshdBusy = ref(false)

async function resetFingerprint(srv: ServerConfig) {
  if (!confirm(`确定清除「${srv.name}」的 TOFU 主机指纹吗？下次连接时将重新记录。`)) return
  await api.resetServerFingerprint(srv.id)
  emit('changed')
  showNotice(`已重置「${srv.name}」的主机指纹`, 'ok')
}

async function loadSshdStatus() {
  if (!inTauri || !secServerId.value) return
  sshdLoading.value = true
  sshdError.value = ''
  sshdPolicyResult.value = null
  try {
    sshdStatus.value = await api.sshKeyInspectSshd(secServerId.value)
  } catch (e) {
    sshdError.value = String(e)
    sshdStatus.value = null
  } finally {
    sshdLoading.value = false
  }
}

watch(secServerId, () => {
  if (subTab.value === 'security') {
    void loadSshdStatus()
  }
})

async function applySshdChange(
  label: string,
  payload: {
    pubkeyAuthentication?: boolean | null
    passwordAuthentication?: boolean | null
    permitRootLogin?: 'yes' | 'prohibit-password' | 'no' | null
  }
) {
  if (!secServerId.value) return
  if (
    !confirm(
      `确定在当前服务器执行「${label}」吗？\n\n系统会自动备份原配置、执行 sshd -t 语法校验（失败自动回滚）后平滑 reload sshd。`
    )
  ) {
    return
  }
  sshdBusy.value = true
  sshdError.value = ''
  sshdPolicyResult.value = null
  try {
    const res = await api.sshKeyUpdateSshdPolicy({
      serverId: secServerId.value,
      ...payload,
    })
    sshdPolicyResult.value = res
    showNotice(res.message, res.ok ? 'ok' : 'danger')
    if (res.ok) {
      await loadSshdStatus()
    }
  } catch (e) {
    sshdError.value = String(e)
  } finally {
    sshdBusy.value = false
  }
}

onMounted(async () => {
  await loadKeys()
  if (keys.value.length === 0 && props.servers.length > 0) {
    didAutoInitRemote = true
    subTab.value = 'remote'
    void loadRemoteUsersAndKeys(true)
  } else {
    void probeLocalScanHint()
  }
})
</script>

<template>
  <div class="sshk-page">
    <div class="toolbar">
      <div>
        <h2 class="page-title">SSH 密钥管理</h2>
        <div class="page-sub">
          统一查看管理服务器已有密钥对（~/.ssh/）、授权登录公钥（authorized_keys）、本地加密密钥库（AES-256-GCM）及 SSHD 安全策略。
        </div>
      </div>
    </div>

    <div class="kpi-grid">
      <button type="button" class="card kpi-item kpi-clickable" @click="subTab = 'remote'">
        <div class="kpi-label">服务器已有密钥对</div>
        <div class="kpi-val tabular" style="color: var(--accent)">{{ remoteKeypairCountText }}</div>
      </button>
      <button type="button" class="card kpi-item kpi-clickable" @click="subTab = 'remote'">
        <div class="kpi-label">服务器授权公钥</div>
        <div class="kpi-val tabular" style="color: var(--ok)">{{ remoteAuthorizedCountText }}</div>
      </button>
      <button type="button" class="card kpi-item kpi-clickable" @click="subTab = 'vault'">
        <div class="kpi-label">本地密钥库</div>
        <div class="kpi-val tabular">{{ keys.length }}</div>
      </button>
      <button type="button" class="card kpi-item kpi-clickable" @click="subTab = 'security'">
        <div class="kpi-label">已记录指纹主机</div>
        <div class="kpi-val tabular">{{ tofuRecordedCount }} / {{ servers.length }}</div>
      </button>
    </div>

    <div class="primary-tabs card">
      <button
        type="button"
        class="ptab-btn"
        :class="{ active: subTab === 'remote' }"
        @click="subTab = 'remote'"
      >
        <Server :size="15" />
        <span>服务器密钥管理</span>
        <span v-if="remoteKeyPairs || remoteData" class="ptab-badge tabular">
          {{ (remoteKeyPairs?.items.length ?? 0) + (remoteData?.items.filter((i) => i.valid).length ?? 0) }}
        </span>
      </button>
      <button
        type="button"
        class="ptab-btn"
        :class="{ active: subTab === 'vault' }"
        @click="subTab = 'vault'"
      >
        <KeyRound :size="15" />
        <span>本地密钥库</span>
        <span class="ptab-badge tabular">{{ keys.length }}</span>
      </button>
      <button
        type="button"
        class="ptab-btn"
        :class="{ active: subTab === 'security' }"
        @click="subTab = 'security'"
      >
        <ShieldCheck :size="15" />
        <span>主机指纹与 SSHD 安全</span>
        <span class="ptab-badge tabular">{{ tofuRecordedCount }}/{{ servers.length }}</span>
      </button>
    </div>

    <div
      v-if="noticeMsg"
      class="card banner"
      :class="noticeKind === 'ok' ? 'banner-ok' : noticeKind === 'danger' ? 'banner-danger' : 'banner-info'"
    >
      <span>{{ noticeMsg }}</span>
      <button class="btn btn-sm" @click="noticeMsg = ''">关闭</button>
    </div>

    <div v-if="errMsg" class="card banner banner-danger">
      <span>{{ errMsg }}</span>
      <button class="btn btn-sm" @click="errMsg = ''">关闭</button>
    </div>

    <!-- ═══════════════ 子页签 1：本地密钥库 ═══════════════ -->
    <template v-if="subTab === 'vault'">
      <div v-if="legacyKeyServers.length > 0" class="card banner banner-info">
        <span>
          检测到 <strong>{{ legacyKeyServers.length }}</strong> 台服务器仍使用旧版本机私钥路径：
          {{ legacyKeyServers.slice(0, 3).map((s) => s.name).join('、') }}{{ legacyKeyServers.length > 3 ? '...' : '' }}，可一键纳管入库并自动绑定。
        </span>
        <button class="btn btn-sm btn-primary" :disabled="importingLegacy" @click="importLegacyKeys">
          {{ importingLegacy ? '纳管中...' : '一键纳管并关联' }}
        </button>
      </div>
      <div v-if="keys.length === 0 && localScanHintCount > 0" class="card banner banner-ok">
        <span>
          本机 <code>~/.ssh/</code> 目录下发现 <strong>{{ localScanHintCount }}</strong> 把可导入的私钥文件，点击右侧按钮一键扫描入库。
        </span>
        <button class="btn btn-sm btn-primary" @click="openScanModal">
          <FolderSearch :size="13" /> 一键打开扫描导入
        </button>
      </div>
      <div class="sub-toolbar">
        <div class="filter-group">
          <input v-model="keySearch" placeholder="搜索名称 / 分组 / 注释 / 指纹..." style="min-width: 240px" />
          <select v-model="algFilter">
            <option value="all">全部算法</option>
            <option value="ed25519">Ed25519</option>
            <option value="rsa">RSA</option>
            <option value="ecdsa">ECDSA</option>
          </select>
        </div>
        <div class="action-group">
          <button class="btn" @click="loadKeys" :disabled="loadingKeys">
            <RefreshCw :size="14" /> 刷新
          </button>
          <button class="btn" @click="openScanModal">
            <FolderSearch :size="14" /> 扫描 ~/.ssh
          </button>
          <button class="btn" @click="openImportModal">
            <Upload :size="14" /> 导入密钥
          </button>
          <button class="btn btn-primary" @click="openGenModal">
            <Plus :size="14" /> 生成新密钥
          </button>
        </div>
      </div>

      <div class="card table-card">
        <table class="data-table">
          <thead>
            <tr>
              <th>名称 / 分组</th>
              <th>算法</th>
              <th>存储方式</th>
              <th>口令保护</th>
              <th>SHA256 指纹</th>
              <th>关联服务器</th>
              <th style="text-align: right">操作</th>
            </tr>
          </thead>
          <tbody>
            <tr v-if="filteredKeys.length === 0">
              <td colspan="7" class="empty-cell">
                {{ loadingKeys ? '加载密钥库中...' : '暂无密钥。点击「生成新密钥」「导入密钥」或「扫描 ~/.ssh」开始管理。' }}
              </td>
            </tr>
            <tr v-for="k in filteredKeys" :key="k.id" @contextmenu.prevent="openKeyMenu(k, $event)">
              <td>
                <div class="item-title">{{ k.name }}</div>
                <div class="item-sub">
                  {{ k.groupName }}<span v-if="k.comment"> · {{ k.comment }}</span>
                </div>
              </td>
              <td>
                <span class="badge badge-muted mono">{{ algLabel(k) }}</span>
              </td>
              <td>
                <span class="badge" :class="k.storageMode === 'vault' ? 'badge-ok' : 'badge-warn'">
                  {{ k.storageMode === 'vault' ? '托管加密' : '本机文件' }}
                </span>
              </td>
              <td>
                <span v-if="!k.hasPassphrase" class="badge badge-muted">无口令</span>
                <span v-else-if="k.hasSavedPassphrase" class="badge badge-ok">
                  <Lock :size="11" /> 已加密 · 已记住
                </span>
                <span v-else class="badge badge-warn">
                  <Lock :size="11" /> 已加密 · 未存口令
                </span>
              </td>
              <td class="mono fp-cell">
                <button class="fp-btn" :title="`点击复制：${k.fingerprint}`" @click="copyText(k.fingerprint, '指纹')">
                  {{ k.fingerprint ? `${k.fingerprint.slice(0, 26)}...` : '-' }}
                </button>
              </td>
              <td>
                <span v-if="k.boundServerNames.length === 0" class="item-sub">未绑定</span>
                <span v-else class="badge badge-muted" :title="k.boundServerNames.join('、')">
                  {{ k.boundServerNames.length }} 台：{{ k.boundServerNames.slice(0, 2).join('、') }}
                  {{ k.boundServerNames.length > 2 ? '...' : '' }}
                </span>
              </td>
              <td style="text-align: right">
                <div class="row-actions">
                  <button class="btn btn-sm" @click="copyText(k.publicKey, '公钥')">
                    <Copy :size="12" /> 公钥
                  </button>
                  <button class="btn btn-sm" @click="openDeployModal(k)">
                    <Send :size="12" /> 分发
                  </button>
                  <button class="btn btn-sm" title="更多操作" @click.stop="openKeyMenu(k, $event, true)">
                    <MoreHorizontal :size="13" />
                  </button>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </template>

    <!-- ═══════════════ 子页签 2：服务器密钥管理（已有密钥对 + 授权公钥） ═══════════════ -->
    <template v-else-if="subTab === 'remote'">
      <div class="sub-toolbar">
        <div class="filter-group">
          <select v-if="!lockedServerId" v-model="remoteServerId" style="min-width: 220px">
            <option v-if="servers.length === 0" :value="null">暂无服务器</option>
            <option v-for="s in servers" :key="s.id" :value="s.id">{{ s.name }} ({{ s.username }}@{{ s.host }})</option>
          </select>
          <select v-model="remoteUsername" style="min-width: 160px" @change="refreshRemoteAll">
            <option v-if="remoteUsers.length === 0" value="">当前登录用户</option>
            <option v-for="u in remoteUsers" :key="u.username" :value="u.username">
              {{ u.username }}{{ u.isLoginUser ? ' (当前登录)' : '' }}{{ u.hasAuthorizedKeys ? ' · 有授权公钥' : '' }}
            </option>
          </select>
          <button class="btn" :disabled="remoteLoading || !remoteServerId" @click="refreshRemoteAll">
            <RefreshCw :size="14" /> {{ remoteLoading ? '扫描中...' : '刷新扫描' }}
          </button>
        </div>
        <div class="action-group">
          <button class="btn" :disabled="!remoteServerId" @click="openRemoteGenModal">
            <Plus :size="14" /> 在服务器生成密钥
          </button>
        </div>
      </div>

      <!-- 区块 A：服务器 ~/.ssh/ 已有密钥对 -->
      <div class="card section-card">
        <div class="section-head">
          <div>
            <h3>服务器已有密钥对（{{ remoteKeyPairs?.sshDir || '~/.ssh' }}）</h3>
            <div class="item-sub">
              扫描服务器自身已存在的 SSH 私钥/公钥文件（常用于服务器拉取 Git 仓库或免密连接其他主机）。
              <span v-if="remoteKeyPairs?.sshDirMode" class="mono">
                · .ssh={{ remoteKeyPairs.sshDirMode }}({{ remoteKeyPairs.sshDirOwner }})
              </span>
            </div>
          </div>
          <span v-if="remoteKeyPairs" class="badge badge-muted tabular">
            共 {{ remoteKeyPairs.items.length }} 组
          </span>
        </div>

        <div v-if="remotePairsError" class="test-box test-fail">{{ remotePairsError }}</div>

        <table class="data-table">
          <thead>
            <tr>
              <th>文件名 / 路径</th>
              <th>算法</th>
              <th>文件完整度</th>
              <th>加密与权限</th>
              <th>SHA256 指纹</th>
              <th>注释 / 本地库</th>
              <th style="text-align: right">操作</th>
            </tr>
          </thead>
          <tbody>
            <tr v-if="!remoteKeyPairs || remoteKeyPairs.items.length === 0">
              <td colspan="7" class="empty-cell">
                {{
                  remoteLoading
                    ? '正在扫描服务器 ~/.ssh/ 目录...'
                    : servers.length === 0
                      ? '暂无服务器节点，请先前往「服务器配置」添加'
                      : '该用户 ~/.ssh/ 目录下暂未发现密钥文件，可点击右上角「在服务器生成密钥」'
                }}
              </td>
            </tr>
            <tr v-for="kp in remoteKeyPairs?.items || []" :key="kp.name">
              <td>
                <div class="item-title mono">{{ kp.name }}</div>
                <div class="item-sub mono">
                  {{ kp.hasPrivate ? kp.privatePath : kp.publicPath }}
                </div>
              </td>
              <td>
                <span v-if="kp.algorithm" class="badge badge-muted mono">{{ algLabel(kp) }}</span>
                <span v-else class="badge badge-warn">待解密/异常</span>
              </td>
              <td>
                <span v-if="kp.hasPrivate && kp.hasPublic" class="badge badge-ok">成对 (私钥 + 公钥)</span>
                <span v-else-if="kp.hasPrivate" class="badge badge-warn">仅私钥</span>
                <span v-else class="badge badge-muted">仅公钥 (.pub)</span>
              </td>
              <td>
                <div class="pair-badges">
                  <span v-if="kp.isEncrypted" class="badge badge-warn">
                    <Lock :size="10" /> 口令保护
                  </span>
                  <span v-if="kp.hasPrivate && kp.permsOk" class="badge badge-ok mono">
                    {{ kp.privateMode || '600' }}
                  </span>
                  <span v-else-if="kp.hasPrivate && !kp.permsOk" class="badge badge-danger" :title="kp.permsWarning">
                    权限 {{ kp.privateMode }} 过宽
                  </span>
                  <button
                    v-if="kp.hasPrivate && !kp.permsOk"
                    class="btn btn-sm"
                    :disabled="fixingPairName === kp.name"
                    @click="fixRemotePairPerm(kp)"
                  >
                    {{ fixingPairName === kp.name ? '修复中...' : '修复 600' }}
                  </button>
                </div>
              </td>
              <td class="mono fp-cell">
                <button
                  v-if="kp.fingerprint"
                  class="fp-btn"
                  :title="`点击复制：${kp.fingerprint}`"
                  @click="copyText(kp.fingerprint, '指纹')"
                >
                  {{ kp.fingerprint.slice(0, 24) }}...
                </button>
                <span v-else class="item-sub" :title="kp.parseError">
                  {{ kp.parseError ? kp.parseError.slice(0, 22) : '-' }}
                </span>
              </td>
              <td>
                <div v-if="kp.comment" class="item-sub">{{ kp.comment }}</div>
                <span v-if="kp.matchedLocalKeyName" class="badge badge-ok" style="margin-top: 2px">
                  已入库：{{ kp.matchedLocalKeyName }}
                </span>
                <span v-else-if="!kp.comment" class="item-sub">-</span>
              </td>
              <td style="text-align: right">
                <div class="row-actions">
                  <button
                    v-if="kp.publicKey"
                    class="btn btn-sm"
                    @click="copyText(kp.publicKey, '服务器公钥')"
                  >
                    <Copy :size="12" /> 公钥
                  </button>
                  <button
                    v-if="kp.hasPrivate && !kp.matchedLocalKeyId"
                    class="btn btn-sm"
                    title="加密拉取到本地密钥库"
                    @click="openPullModal(kp)"
                  >
                    <Download :size="12" /> 拉取入库
                  </button>
                  <button
                    class="btn btn-sm btn-danger"
                    title="删除远端密钥文件"
                    @click="openDeleteRemoteModal(kp)"
                  >
                    <Trash2 :size="12" />
                  </button>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>

      <!-- 区块 B：服务器 authorized_keys 授权登录公钥 -->
      <div class="card section-card">
        <div class="section-head">
          <div>
            <h3>服务器授权登录公钥（authorized_keys）</h3>
            <div class="item-sub">允许通过 SSH 密钥登录该用户的客户端公钥列表。</div>
          </div>
          <div class="action-group">
            <button class="btn btn-sm" :disabled="!remoteServerId" @click="openAddAkModal('local')">
              <KeyRound :size="13" /> 从本地密钥库授权
            </button>
            <button class="btn btn-sm btn-primary" :disabled="!remoteServerId" @click="openAddAkModal('paste')">
              <Plus :size="13" /> 粘贴第三方公钥
            </button>
          </div>
        </div>

        <div v-if="remoteError" class="test-box test-fail">{{ remoteError }}</div>

        <div v-if="remoteData" class="card perms-bar" :class="remoteData.permsOk ? 'perms-ok' : 'perms-warn'">
          <div class="perms-info">
            <CheckCircle2 v-if="remoteData.permsOk" :size="15" style="color: var(--ok); flex-shrink: 0" />
            <AlertTriangle v-else :size="15" style="color: var(--warn); flex-shrink: 0" />
            <div>
              <div class="mono" style="font-size: 12px">
                {{ remoteData.authKeysPath }}
                <span v-if="remoteData.sshDirMode"> · .ssh={{ remoteData.sshDirMode }}({{ remoteData.sshDirOwner }})</span>
                <span v-if="remoteData.authKeysMode"> · authorized_keys={{ remoteData.authKeysMode }}({{ remoteData.authKeysOwner }})</span>
              </div>
              <div v-if="!remoteData.permsOk" class="item-sub" style="color: var(--warn)">
                {{ remoteData.permsWarning }}
              </div>
            </div>
          </div>
          <button v-if="!remoteData.permsOk" class="btn btn-sm" :disabled="fixingPerms" @click="fixPerms">
            {{ fixingPerms ? '修复中...' : '一键修复权限 (700/600)' }}
          </button>
        </div>

        <table class="data-table">
          <thead>
            <tr>
              <th style="width: 56px">行号</th>
              <th>算法</th>
              <th>SHA256 指纹</th>
              <th>注释</th>
              <th>限制选项</th>
              <th>本地库关联</th>
              <th style="text-align: right">操作</th>
            </tr>
          </thead>
          <tbody>
            <tr v-if="!remoteData || remoteData.items.length === 0">
              <td colspan="7" class="empty-cell">
                {{ remoteLoading ? '读取远端 authorized_keys 中...' : '当前用户暂未配置任何授权公钥' }}
              </td>
            </tr>
            <tr v-for="it in remoteData?.items || []" :key="`${it.lineNo}-${it.fingerprint}`">
              <td class="mono tabular item-sub">#{{ it.lineNo }}</td>
              <td>
                <span v-if="it.valid" class="badge badge-muted mono">{{ algLabel(it) }}</span>
                <span v-else class="badge badge-danger">格式异常</span>
              </td>
              <td class="mono fp-cell">
                <button
                  v-if="it.fingerprint"
                  class="fp-btn"
                  @click="copyText(it.fingerprint, '指纹')"
                >
                  {{ it.fingerprint.slice(0, 26) }}...
                </button>
                <span v-else class="item-sub">{{ it.rawLine.slice(0, 28) }}...</span>
              </td>
              <td>{{ it.comment || '-' }}</td>
              <td class="mono item-sub" style="max-width: 180px; overflow: hidden; text-overflow: ellipsis">
                {{ it.options || '-' }}
              </td>
              <td>
                <span v-if="it.isCurrentServerKey" class="badge badge-ok" style="margin-right: 4px">
                  当前连接密钥
                </span>
                <span v-if="it.matchedLocalKeyName" class="badge badge-muted">
                  {{ it.matchedLocalKeyName }}
                </span>
                <span v-else-if="!it.isCurrentServerKey" class="item-sub">外部公钥</span>
              </td>
              <td style="text-align: right">
                <div class="row-actions">
                  <button v-if="it.valid" class="btn btn-sm" @click="copyText(it.publicKey, '公钥')">
                    复制
                  </button>
                  <button class="btn btn-sm btn-danger" @click="openRevokeModal(it)">撤销</button>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </template>

    <!-- ═══════════════ 子页签 3：主机指纹与 SSHD 安全 ═══════════════ -->
    <template v-else>
      <div class="card section-card">
        <div class="section-head">
          <h3>TOFU 主机公钥指纹总览</h3>
          <button class="btn btn-sm" @click="emit('navigate', 'servers')">前往服务器配置</button>
        </div>
        <table class="data-table">
          <thead>
            <tr>
              <th>节点名称</th>
              <th>连接地址</th>
              <th>当前认证</th>
              <th>主机指纹 (SHA256)</th>
              <th>状态</th>
              <th style="text-align: right">操作</th>
            </tr>
          </thead>
          <tbody>
            <tr v-if="servers.length === 0">
              <td colspan="6" class="empty-cell">暂无服务器节点</td>
            </tr>
            <tr v-for="srv in servers" :key="srv.id">
              <td>
                <div class="item-title">{{ srv.name }}</div>
                <div class="item-sub">{{ srv.groupName }}</div>
              </td>
              <td class="mono">{{ srv.username }}@{{ srv.host }}:{{ srv.port }}</td>
              <td>
                <span class="badge badge-muted">
                  {{ srv.authType === 'key' ? (srv.sshKeyName ? `密钥 · ${srv.sshKeyName}` : '私钥文件') : '密码' }}
                </span>
              </td>
              <td class="mono fp-cell">
                <button
                  v-if="srv.hostFingerprint"
                  class="fp-btn"
                  @click="copyText(srv.hostFingerprint, '主机指纹')"
                >
                  {{ srv.hostFingerprint.slice(0, 30) }}...
                </button>
                <span v-else class="item-sub">首次连接自动记录</span>
              </td>
              <td>
                <span class="badge" :class="statusLabel(runtimes[srv.id]?.status || 'idle').cls">
                  {{ statusLabel(runtimes[srv.id]?.status || 'idle').text }}
                </span>
              </td>
              <td style="text-align: right">
                <button
                  class="btn btn-sm"
                  :disabled="!srv.hostFingerprint"
                  @click="resetFingerprint(srv)"
                >
                  重置指纹
                </button>
              </td>
            </tr>
          </tbody>
        </table>
      </div>

      <div class="card section-card">
        <div class="section-head">
          <h3>远端 sshd 安全巡检与受控加固</h3>
          <div class="filter-group">
            <select v-if="!lockedServerId" v-model="secServerId" style="min-width: 210px">
              <option v-if="servers.length === 0" :value="null">暂无服务器</option>
              <option v-for="s in servers" :key="s.id" :value="s.id">{{ s.name }} ({{ s.username }}@{{ s.host }})</option>
            </select>
            <button class="btn btn-sm btn-primary" :disabled="sshdLoading || !secServerId" @click="loadSshdStatus">
              <RefreshCw :size="13" /> {{ sshdLoading ? '巡检中...' : '一键巡检' }}
            </button>
          </div>
        </div>

        <div v-if="sshdError" class="test-box test-fail">{{ sshdError }}</div>

        <div v-if="sshdPolicyResult" class="test-box" :class="sshdPolicyResult.ok ? 'test-ok' : 'test-fail'">
          <div><strong>{{ sshdPolicyResult.ok ? '策略修改已生效' : '策略修改失败/已回滚' }}</strong></div>
          <div>{{ sshdPolicyResult.message }}</div>
          <div class="mono item-sub">目标配置：{{ sshdPolicyResult.configPath }} · 备份：{{ sshdPolicyResult.backupPath }}</div>
          <div v-if="sshdPolicyResult.sshdTestOutput" class="mono item-sub">{{ sshdPolicyResult.sshdTestOutput }}</div>
        </div>

        <template v-if="sshdStatus">
          <div v-if="!sshdStatus.canEdit" class="banner banner-info" style="border-radius: var(--radius-md); padding: 9px 12px">
            <span>{{ sshdStatus.editBlockReason }}</span>
          </div>

          <div class="sshd-grid">
            <div class="sshd-kv">
              <span class="item-sub">监听端口 (Port)</span>
              <strong class="mono">{{ sshdStatus.port }}</strong>
            </div>
            <div class="sshd-kv">
              <span class="item-sub">公钥认证 (PubkeyAuthentication)</span>
              <strong class="mono" :style="{ color: sshdStatus.pubkeyAuthentication === 'yes' ? 'var(--ok)' : 'var(--danger)' }">
                {{ sshdStatus.pubkeyAuthentication }}
              </strong>
            </div>
            <div class="sshd-kv">
              <span class="item-sub">密码登录 (PasswordAuthentication)</span>
              <strong class="mono" :style="{ color: sshdStatus.passwordAuthentication === 'no' ? 'var(--ok)' : 'var(--warn)' }">
                {{ sshdStatus.passwordAuthentication }}
              </strong>
            </div>
            <div class="sshd-kv">
              <span class="item-sub">Root 登录 (PermitRootLogin)</span>
              <strong class="mono" :style="{ color: sshdStatus.permitRootLogin === 'yes' ? 'var(--warn)' : 'var(--ok)' }">
                {{ sshdStatus.permitRootLogin }}
              </strong>
            </div>
            <div class="sshd-kv">
              <span class="item-sub">TCP 转发 (AllowTcpForwarding)</span>
              <strong class="mono">{{ sshdStatus.allowTcpForwarding }}</strong>
            </div>
            <div class="sshd-kv">
              <span class="item-sub">当前用户有效授权公钥</span>
              <strong class="tabular">{{ sshdStatus.authorizedKeysCount }} 把</strong>
            </div>
          </div>

          <div class="item-sub mono">
            配置来源：{{ sshdStatus.source }} · Drop-in 目录模式：{{ sshdStatus.usesDropinDir ? '是 (写入 01-serverops-ssh.conf 优先覆盖)' : '否 (直改 sshd_config)' }}
          </div>

          <div class="findings-list">
            <div
              v-for="(f, idx) in sshdStatus.findings"
              :key="idx"
              class="finding-item"
              :class="`finding-${f.level}`"
            >
              <ShieldCheck v-if="f.level === 'ok'" :size="15" style="color: var(--ok); flex-shrink: 0" />
              <ShieldAlert v-else :size="15" :style="{ color: f.level === 'danger' ? 'var(--danger)' : 'var(--warn)', flexShrink: 0 }" />
              <div>
                <div class="item-title">{{ f.title }}</div>
                <div class="item-sub">{{ f.detail }}</div>
              </div>
            </div>
          </div>

          <div v-if="sshdStatus.canEdit" class="policy-actions">
            <button
              v-if="sshdStatus.pubkeyAuthentication !== 'yes'"
              class="btn btn-sm btn-primary"
              :disabled="sshdBusy"
              @click="applySshdChange('开启 PubkeyAuthentication', { pubkeyAuthentication: true })"
            >
              开启公钥认证
            </button>
            <button
              v-if="sshdStatus.passwordAuthentication !== 'no'"
              class="btn btn-sm btn-danger"
              :disabled="sshdBusy || !sshdStatus.serverUsingKeyAuth || sshdStatus.authorizedKeysCount === 0"
              :title="
                !sshdStatus.serverUsingKeyAuth || sshdStatus.authorizedKeysCount === 0
                  ? '需先切换本节点为密钥认证且远端至少有 1 把有效授权公钥'
                  : '实测握手通过后禁用密码登录'
              "
              @click="applySshdChange('禁用密码登录 (PasswordAuthentication no)', { passwordAuthentication: false })"
            >
              禁用密码登录
            </button>
            <button
              v-else
              class="btn btn-sm"
              :disabled="sshdBusy"
              @click="applySshdChange('恢复密码登录 (PasswordAuthentication yes)', { passwordAuthentication: true })"
            >
              恢复密码登录
            </button>
            <button
              v-if="sshdStatus.permitRootLogin === 'yes'"
              class="btn btn-sm"
              :disabled="sshdBusy || !sshdStatus.serverUsingKeyAuth || sshdStatus.authorizedKeysCount === 0"
              @click="applySshdChange('限制 Root 仅允许密钥登录 (prohibit-password)', { permitRootLogin: 'prohibit-password' })"
            >
              Root 改为仅密钥登录
            </button>
          </div>
        </template>
      </div>
    </template>

    <!-- ═══════════════ 弹窗：生成密钥 ═══════════════ -->
    <div v-if="showGenModal" class="modal-mask" @click.self="showGenModal = false">
      <div class="card modal-box">
        <div class="modal-head">
          <h3>生成 SSH 密钥对</h3>
          <button class="btn btn-sm" @click="showGenModal = false">关闭</button>
        </div>
        <div class="modal-body">
          <template v-if="!genResult">
            <div class="form-grid">
              <label>
                <span>密钥名称 *</span>
                <input v-model="genForm.name" placeholder="例如：prod-ops-main" />
              </label>
              <label>
                <span>分组</span>
                <input v-model="genForm.groupName" placeholder="生产 / 个人 / CI" />
              </label>
              <label>
                <span>算法与位数</span>
                <select v-model="genForm.algorithm">
                  <option value="ed25519">Ed25519（推荐，高安全且短小）</option>
                  <option value="rsa-4096">RSA 4096（兼容性强）</option>
                  <option value="rsa-2048">RSA 2048</option>
                  <option value="ecdsa-p256">ECDSA P-256</option>
                  <option value="ecdsa-p384">ECDSA P-384</option>
                </select>
              </label>
              <label>
                <span>注释 (Comment)</span>
                <input v-model="genForm.comment" placeholder="留空自动使用 名称@serverops" />
              </label>
            </div>
            <div class="form-grid">
              <label>
                <span>保护口令 Passphrase（可选）</span>
                <input v-model="genForm.passphrase" type="password" placeholder="留空则生成无口令密钥" />
              </label>
              <label>
                <span>备注</span>
                <input v-model="genForm.remark" placeholder="用途说明" />
              </label>
            </div>
            <div class="checks-col">
              <label class="chk">
                <input v-model="genForm.rememberPassphrase" type="checkbox" />
                <span>记住口令（加密写入 Windows 凭据管理器，便于自动监控重连）</span>
              </label>
              <label class="chk">
                <input v-model="genForm.saveToLocalSsh" type="checkbox" />
                <span>同时保存一份到本机 ~/.ssh/ 目录（不覆盖同名文件）</span>
              </label>
            </div>
            <label v-if="genForm.saveToLocalSsh" class="form-full">
              <span>本机文件名（可选）</span>
              <input v-model="genForm.localFilename" class="mono" placeholder="留空自动命名为 id_名称" />
            </label>
            <div v-if="genError" class="err-line">{{ genError }}</div>
          </template>
          <template v-else>
            <div class="test-box test-ok">
              <div><strong>密钥「{{ genResult.name }}」生成成功！</strong></div>
              <div class="mono">算法：{{ algLabel(genResult) }} · 指纹：{{ genResult.fingerprint }}</div>
              <div v-if="genResult.filePath" class="mono item-sub">已同步保存：{{ genResult.filePath }}</div>
            </div>
            <label class="form-full">
              <span>OpenSSH 公钥（可复制到服务器 authorized_keys 或 Git 平台）</span>
              <textarea :value="genResult.publicKey" readonly rows="4" class="mono" />
            </label>
          </template>
        </div>
        <div class="modal-foot">
          <template v-if="!genResult">
            <span class="item-sub">RSA-4096 生成约需 1-3 秒，请勿重复点击</span>
            <div class="row-actions">
              <button class="btn" @click="showGenModal = false">取消</button>
              <button class="btn btn-primary" :disabled="generating" @click="submitGenerate">
                {{ generating ? '生成中...' : '立即生成' }}
              </button>
            </div>
          </template>
          <template v-else>
            <button class="btn" @click="copyText(genResult.publicKey, '公钥')">
              <Copy :size="13" /> 复制公钥
            </button>
            <button class="btn btn-primary" @click="deployFromGenResult">
              <Send :size="13" /> 立即分发到服务器
            </button>
          </template>
        </div>
      </div>
    </div>

    <!-- ═══════════════ 弹窗：导入密钥 ═══════════════ -->
    <div v-if="showImportModal" class="modal-mask" @click.self="showImportModal = false">
      <div class="card modal-box">
        <div class="modal-head">
          <h3>导入 SSH 私钥</h3>
          <button class="btn btn-sm" @click="showImportModal = false">关闭</button>
        </div>
        <div class="modal-body">
          <div class="key-mode-switch">
            <button
              class="btn btn-sm"
              :class="{ 'btn-primary': importInputMode === 'file' }"
              @click="importInputMode = 'file'"
            >
              选择本地文件
            </button>
            <button
              class="btn btn-sm"
              :class="{ 'btn-primary': importInputMode === 'paste' }"
              @click="importInputMode = 'paste'; importForm.storageMode = 'vault'"
            >
              粘贴私钥文本 (PEM / PPK)
            </button>
          </div>
          <div class="form-grid">
            <label>
              <span>密钥名称 *</span>
              <input v-model="importForm.name" placeholder="例如：ali-hk-key" />
            </label>
            <label>
              <span>分组</span>
              <input v-model="importForm.groupName" />
            </label>
          </div>
          <template v-if="importInputMode === 'file'">
            <label class="form-full">
              <span>私钥文件路径 *</span>
              <div class="input-group">
                <input v-model="importForm.filePath" class="mono" style="flex: 1" placeholder="C:\Users\Administrator\.ssh\id_ed25519" />
                <button class="btn" type="button" @click="pickImportFile">浏览...</button>
              </div>
            </label>
            <label class="form-full">
              <span>存储方式</span>
              <select v-model="importForm.storageMode">
                <option value="vault">托管加密导入（AES-256-GCM 存入本地库，推荐）</option>
                <option value="file">仅引用本机文件路径（不复制私钥内容）</option>
              </select>
            </label>
          </template>
          <label v-else class="form-full">
            <span>私钥内容 *（支持 OpenSSH / RSA PEM / PKCS#8 / PuTTY .ppk）</span>
            <textarea
              v-model="importForm.privateKeyPem"
              rows="7"
              class="mono"
              placeholder="-----BEGIN OPENSSH PRIVATE KEY-----"
            />
          </label>
          <div class="form-grid">
            <label>
              <span>私钥口令（未加密可留空）</span>
              <input v-model="importForm.passphrase" type="password" />
            </label>
            <label>
              <span>备注</span>
              <input v-model="importForm.remark" />
            </label>
          </div>
          <label class="chk">
            <input v-model="importForm.rememberPassphrase" type="checkbox" />
            <span>将私钥口令加密保存到 Windows 凭据管理器</span>
          </label>
          <div v-if="importError" class="err-line">{{ importError }}</div>
        </div>
        <div class="modal-foot">
          <span class="item-sub">支持 OpenSSH / RSA / ECDSA / PPK 格式</span>
          <div class="row-actions">
            <button class="btn" @click="showImportModal = false">取消</button>
            <button class="btn btn-primary" :disabled="importing" @click="submitImport">
              {{ importing ? '导入中...' : '确认导入' }}
            </button>
          </div>
        </div>
      </div>
    </div>

    <!-- ═══════════════ 弹窗：扫描 ~/.ssh ═══════════════ -->
    <div v-if="showScanModal" class="modal-mask" @click.self="showScanModal = false">
      <div class="card modal-box">
        <div class="modal-head">
          <h3>扫描本机 ~/.ssh/ 私钥</h3>
          <button class="btn btn-sm" @click="showScanModal = false">关闭</button>
        </div>
        <div class="modal-body">
          <div v-if="scanning" class="empty-cell">正在扫描本机 ~/.ssh 目录...</div>
          <div v-else-if="scanCandidates.length === 0" class="empty-cell">
            未在 ~/.ssh 目录下发现可用的私钥文件。
          </div>
          <template v-else>
            <div class="form-grid">
              <label>
                <span>导入方式</span>
                <select v-model="scanStorageMode">
                  <option value="vault">托管加密复制入库</option>
                  <option value="file">仅引用原文件路径</option>
                </select>
              </label>
              <label>
                <span>统一口令（可选，仅加密密钥需要）</span>
                <input v-model="scanPassphrase" type="password" placeholder="若选中密钥无口令可留空" />
              </label>
            </div>
            <div class="cand-list">
              <label
                v-for="c in scanCandidates"
                :key="c.filePath"
                class="cand-item"
                :class="{ 'cand-disabled': c.alreadyImported }"
              >
                <input
                  v-model="scanSelected"
                  type="checkbox"
                  :value="c.filePath"
                  :disabled="c.alreadyImported"
                />
                <div style="flex: 1">
                  <div>
                    <strong class="mono">{{ c.filename }}</strong>
                    <span v-if="c.algorithm" class="badge badge-muted mono" style="margin-left: 6px">
                      {{ algLabel(c) }}
                    </span>
                    <span v-if="c.isEncrypted" class="badge badge-warn" style="margin-left: 6px">已加密</span>
                    <span v-if="c.alreadyImported" class="badge badge-ok" style="margin-left: 6px">
                      已导入 ({{ c.existingKeyName }})
                    </span>
                  </div>
                  <div class="item-sub mono">
                    {{ c.fingerprint || c.parseError || c.filePath }}
                  </div>
                </div>
              </label>
            </div>
          </template>
          <div v-if="scanError" class="err-line">{{ scanError }}</div>
        </div>
        <div class="modal-foot">
          <span class="item-sub">已选 {{ scanSelected.length }} 项</span>
          <div class="row-actions">
            <button class="btn" @click="showScanModal = false">关闭</button>
            <button
              class="btn btn-primary"
              :disabled="scanImporting || scanSelected.length === 0"
              @click="confirmScanImport"
            >
              {{ scanImporting ? '导入中...' : '批量导入选中密钥' }}
            </button>
          </div>
        </div>
      </div>
    </div>

    <!-- ═══════════════ 弹窗：详情 / 编辑 / 改密 ═══════════════ -->
    <div v-if="showDetailModal && detailKey" class="modal-mask" @click.self="showDetailModal = false">
      <div class="card modal-box">
        <div class="modal-head">
          <h3>密钥详情与口令管理 — {{ detailKey.name }}</h3>
          <button class="btn btn-sm" @click="showDetailModal = false">关闭</button>
        </div>
        <div class="modal-body">
          <div class="meta-strip mono">
            <span>{{ algLabel(detailKey) }}</span>
            <span>·</span>
            <span>{{ detailKey.fingerprint }}</span>
            <span>·</span>
            <span>更新于 {{ formatDateTime(detailKey.updatedAt) }}</span>
          </div>
          <label class="form-full">
            <span>公钥内容</span>
            <div class="input-group">
              <textarea :value="detailKey.publicKey" readonly rows="3" class="mono" style="flex: 1" />
              <button class="btn" type="button" @click="copyText(detailKey.publicKey, '公钥')">复制</button>
            </div>
          </label>
          <div class="sub-card">
            <div class="sub-card-title">基础信息</div>
            <div class="form-grid">
              <label>
                <span>名称</span>
                <input v-model="editForm.name" />
              </label>
              <label>
                <span>分组</span>
                <input v-model="editForm.groupName" />
              </label>
            </div>
            <label v-if="detailKey.storageMode === 'file'" class="form-full">
              <span>本机私钥路径</span>
              <input v-model="editForm.filePath" class="mono" />
            </label>
            <label class="form-full">
              <span>备注</span>
              <input v-model="editForm.remark" />
            </label>
            <div class="form-grid">
              <label>
                <span>更新保存的口令（留空不修改）</span>
                <input v-model="editForm.passphrase" type="password" placeholder="输入新保存口令并校验" />
              </label>
              <div style="display: flex; align-items: end; gap: 10px; padding-bottom: 6px">
                <label class="chk">
                  <input v-model="editForm.clearSavedPassphrase" type="checkbox" />
                  <span>清除已保存口令</span>
                </label>
              </div>
            </div>
            <div style="display: flex; justify-content: flex-end">
              <button class="btn btn-sm btn-primary" :disabled="detailSaving" @click="saveKeyMeta">
                保存基础信息
              </button>
            </div>
          </div>

          <div v-if="detailKey.storageMode === 'vault'" class="sub-card">
            <div class="sub-card-title">修改私钥文件保护口令（重新加密 OpenSSH PEM）</div>
            <div class="form-grid">
              <label>
                <span>原口令（已保存或无口令可留空）</span>
                <input v-model="passChangeForm.oldPassphrase" type="password" />
              </label>
              <label>
                <span>新口令（留空表示移除保护口令）</span>
                <input v-model="passChangeForm.newPassphrase" type="password" />
              </label>
            </div>
            <div style="display: flex; justify-content: space-between; align-items: center">
              <label class="chk">
                <input v-model="passChangeForm.rememberPassphrase" type="checkbox" />
                <span>记住新口令</span>
              </label>
              <button class="btn btn-sm" :disabled="detailSaving" @click="submitChangePassphrase">
                更新私钥口令
              </button>
            </div>
          </div>

          <div v-if="detailMsg" class="test-box test-ok">{{ detailMsg }}</div>
          <div v-if="detailErr" class="err-line">{{ detailErr }}</div>
        </div>
        <div class="modal-foot">
          <button class="btn" @click="exportKeyFile(detailKey, true)">
            <Download :size="13" /> 导出私钥文件
          </button>
          <button class="btn btn-primary" @click="showDetailModal = false">完成</button>
        </div>
      </div>
    </div>

    <!-- ═══════════════ 弹窗：批量分发公钥 ═══════════════ -->
    <div v-if="showDeployModal && deployKey" class="modal-mask" @click.self="showDeployModal = false">
      <div class="card modal-box">
        <div class="modal-head">
          <h3>分发公钥到服务器 — {{ deployKey.name }}</h3>
          <button class="btn btn-sm" @click="showDeployModal = false">关闭</button>
        </div>
        <div class="modal-body">
          <div style="display: flex; justify-content: space-between; align-items: center">
            <span class="item-sub">选择目标服务器（自动按指纹去重，幂等写入 ~/.ssh/authorized_keys）：</span>
            <button class="btn btn-sm" @click="toggleAllDeployServers">
              {{ deployServerIds.length === servers.length ? '取消全选' : '全选' }}
            </button>
          </div>
          <div class="cand-list" style="max-height: 220px; overflow-y: auto">
            <label v-for="s in servers" :key="s.id" class="cand-item">
              <input v-model="deployServerIds" type="checkbox" :value="s.id" />
              <div style="flex: 1">
                <div><strong>{{ s.name }}</strong> <span class="mono item-sub">{{ s.username }}@{{ s.host }}:{{ s.port }}</span></div>
                <div class="item-sub">当前认证：{{ s.authType === 'key' ? '密钥' : '密码' }}</div>
              </div>
            </label>
          </div>
          <div class="form-grid">
            <label>
              <span>目标 Linux 用户（留空使用各服务器登录用户）</span>
              <input v-model="deployRemoteUser" class="mono" placeholder="留空自动对应服务器 username" />
            </label>
            <label>
              <span>OpenSSH 限制选项（可选）</span>
              <input v-model="deployOptions" class="mono" placeholder='例如：from="1.2.3.4"' />
            </label>
          </div>
          <label class="chk">
            <input v-model="deploySwitchAfter" type="checkbox" />
            <span>分发后先实测新密钥 SSH 握手，验证成功后再自动将该服务器切换为「密钥库认证」（防失联）</span>
          </label>
          <div v-if="deployError" class="err-line">{{ deployError }}</div>
          <div v-if="deployResults.length > 0" class="deploy-results">
            <div
              v-for="r in deployResults"
              :key="`${r.serverId}-${r.remoteUser}`"
              class="test-box"
              :class="r.ok ? 'test-ok' : 'test-fail'"
            >
              <div>
                <strong>{{ r.serverName }}</strong>
                <span class="mono item-sub"> ({{ r.remoteUser }})</span>
                <span v-if="r.switchedAuth" class="badge badge-ok" style="margin-left: 6px">已切换密钥登录</span>
                <span v-else-if="r.alreadyPresent" class="badge badge-muted" style="margin-left: 6px">已存在跳过</span>
              </div>
              <div>{{ r.message }}</div>
            </div>
          </div>
        </div>
        <div class="modal-foot">
          <span class="item-sub">已选 {{ deployServerIds.length }} 台服务器</span>
          <div class="row-actions">
            <button class="btn" @click="showDeployModal = false">关闭</button>
            <button
              class="btn btn-primary"
              :disabled="deploying || deployServerIds.length === 0"
              @click="submitDeploy"
            >
              {{ deploying ? '分发验证中...' : '开始分发' }}
            </button>
          </div>
        </div>
      </div>
    </div>

    <!-- ═══════════════ 弹窗：删除密钥确认 ═══════════════ -->
    <div v-if="deleteModal.open && deleteModal.key" class="modal-mask" @click.self="deleteModal.open = false">
      <div class="card modal-box" style="max-width: 480px">
        <div class="modal-head">
          <h3>确认删除 SSH 密钥</h3>
          <button class="btn btn-sm" @click="deleteModal.open = false">关闭</button>
        </div>
        <div class="modal-body">
          <p style="margin: 0">
            确定删除密钥 <strong>「{{ deleteModal.key.name }}」</strong> 吗？
          </p>
          <div v-if="deleteModal.key.storageMode === 'file'" class="item-sub">
            本机引用模式仅移除软件中的记录，不会删除磁盘原文件：<span class="mono">{{ deleteModal.key.filePath }}</span>
          </div>
          <div v-if="deleteModal.key.boundServerNames.length > 0" class="test-box test-fail">
            <strong>警告：以下服务器正在绑定该密钥，删除时将自动解绑（可能导致下次连接失败）：</strong>
            <div>{{ deleteModal.key.boundServerNames.join('、') }}</div>
          </div>
          <div v-if="deleteModal.error" class="err-line">{{ deleteModal.error }}</div>
        </div>
        <div class="modal-foot">
          <button class="btn" @click="deleteModal.open = false">取消</button>
          <button class="btn btn-danger" :disabled="deleteModal.busy" @click="confirmDeleteKey">
            {{ deleteModal.busy ? '删除中...' : deleteModal.key.boundServerIds.length > 0 ? '确认解绑并删除' : '确认删除' }}
          </button>
        </div>
      </div>
    </div>

    <!-- ═══════════════ 弹窗：授权远端公钥 ═══════════════ -->
    <div v-if="showAddAkModal" class="modal-mask" @click.self="showAddAkModal = false">
      <div class="card modal-box">
        <div class="modal-head">
          <h3>添加授权公钥到远端服务器</h3>
          <button class="btn btn-sm" @click="showAddAkModal = false">关闭</button>
        </div>
        <div class="modal-body">
          <div class="key-mode-switch">
            <button class="btn btn-sm" :class="{ 'btn-primary': addAkMode === 'local' }" @click="addAkMode = 'local'">
              从本地密钥库选择
            </button>
            <button class="btn btn-sm" :class="{ 'btn-primary': addAkMode === 'paste' }" @click="addAkMode = 'paste'">
              粘贴第三方公钥
            </button>
          </div>
          <label v-if="addAkMode === 'local'" class="form-full">
            <span>选择本地密钥</span>
            <select v-model="addAkLocalKeyId">
              <option v-for="k in keys" :key="k.id" :value="k.id">
                {{ k.name }} [{{ algLabel(k) }}] · {{ k.fingerprint.slice(0, 22) }}
              </option>
            </select>
          </label>
          <label v-else class="form-full">
            <span>OpenSSH 公钥（单行）</span>
            <textarea
              v-model="addAkPublicText"
              rows="4"
              class="mono"
              placeholder="ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI... user@host"
            />
          </label>
          <label class="form-full">
            <span>OpenSSH 限制选项（可选）</span>
            <input v-model="addAkOptions" class="mono" placeholder='例如：from="10.0.0.0/8",no-agent-forwarding' />
          </label>
          <div v-if="addAkError" class="err-line">{{ addAkError }}</div>
        </div>
        <div class="modal-foot">
          <span class="item-sub">自动按指纹去重并备份原 authorized_keys</span>
          <div class="row-actions">
            <button class="btn" @click="showAddAkModal = false">取消</button>
            <button class="btn btn-primary" :disabled="addAkBusy" @click="submitAddAk">
              {{ addAkBusy ? '写入中...' : '确认授权' }}
            </button>
          </div>
        </div>
      </div>
    </div>

    <!-- ═══════════════ 弹窗：撤销远端公钥 ═══════════════ -->
    <div v-if="revokeModal.open && revokeModal.item" class="modal-mask" @click.self="revokeModal.open = false">
      <div class="card modal-box" style="max-width: 500px">
        <div class="modal-head">
          <h3>确认撤销远端授权公钥</h3>
          <button class="btn btn-sm" @click="revokeModal.open = false">关闭</button>
        </div>
        <div class="modal-body">
          <p style="margin: 0">
            确定从 <code>{{ remoteData?.authKeysPath }}</code> 撤销第 <strong>#{{ revokeModal.item.lineNo }}</strong> 行公钥吗？
          </p>
          <div class="mono item-sub">
            {{ revokeModal.item.fingerprint || revokeModal.item.rawLine.slice(0, 48) }}
          </div>
          <div v-if="revokeModal.item.isCurrentServerKey" class="test-box test-fail">
            <strong>高危警告：这是当前 ServerOps 连接此服务器正在使用的密钥！</strong>
            <div>撤销后若服务器已禁用密码登录，可能导致永久失联。</div>
          </div>
          <div v-else-if="isLastValidAk" class="test-box test-fail">
            <strong>警告：这是该用户最后一把有效授权公钥！</strong>
            <div>撤销前请确认密码登录仍处于开启状态或保留有云控制台 VNC 救援入口。</div>
          </div>
          <div v-if="revokeModal.error" class="err-line">{{ revokeModal.error }}</div>
        </div>
        <div class="modal-foot">
          <button class="btn" @click="revokeModal.open = false">取消</button>
          <button class="btn btn-danger" :disabled="revokeModal.busy" @click="confirmRevoke">
            {{ revokeModal.busy ? '撤销中...' : '确认撤销' }}
          </button>
        </div>
      </div>
    </div>

    <!-- ═══════════════ 弹窗：在服务器生成密钥对 ═══════════════ -->
    <div v-if="showRemoteGenModal" class="modal-mask" @click.self="showRemoteGenModal = false">
      <div class="card modal-box" style="max-width: 560px">
        <div class="modal-head">
          <h3>在服务器 ~/.ssh/ 生成密钥对</h3>
          <button class="btn btn-sm" @click="showRemoteGenModal = false">关闭</button>
        </div>
        <div class="modal-body">
          <div class="form-grid">
            <label>
              <span>文件名（不含 .pub）*</span>
              <input v-model="remoteGenForm.filename" class="mono" placeholder="id_ed25519" />
            </label>
            <label>
              <span>算法与位数</span>
              <select v-model="remoteGenForm.algorithm">
                <option value="ed25519">Ed25519（推荐）</option>
                <option value="rsa-4096">RSA 4096</option>
                <option value="rsa-2048">RSA 2048</option>
                <option value="ecdsa-p256">ECDSA P-256</option>
                <option value="ecdsa-p384">ECDSA P-384</option>
              </select>
            </label>
          </div>
          <div class="form-grid">
            <label>
              <span>注释 (Comment)</span>
              <input v-model="remoteGenForm.comment" placeholder="例如：root@server" />
            </label>
            <label>
              <span>保护口令（可选）</span>
              <input v-model="remoteGenForm.passphrase" type="password" placeholder="留空无口令" />
            </label>
          </div>
          <div class="item-sub">
            将直接写入远端用户 <code>{{ remoteUsername || '当前登录用户' }}</code> 的 <code>~/.ssh/</code>（私钥权限 600，公钥权限 644），同名文件存在时不会覆盖。
          </div>
          <div v-if="remoteGenError" class="err-line">{{ remoteGenError }}</div>
        </div>
        <div class="modal-foot">
          <button class="btn" @click="showRemoteGenModal = false">取消</button>
          <button class="btn btn-primary" :disabled="remoteGenBusy" @click="submitRemoteGen">
            {{ remoteGenBusy ? '生成写入中...' : '确认生成' }}
          </button>
        </div>
      </div>
    </div>

    <!-- ═══════════════ 弹窗：拉取远端私钥入本地库 ═══════════════ -->
    <div v-if="showPullModal && pullTarget" class="modal-mask" @click.self="showPullModal = false">
      <div class="card modal-box" style="max-width: 540px">
        <div class="modal-head">
          <h3>拉取远端私钥到本地密钥库 — {{ pullTarget.name }}</h3>
          <button class="btn btn-sm" @click="showPullModal = false">关闭</button>
        </div>
        <div class="modal-body">
          <div class="item-sub mono">{{ pullTarget.privatePath }} {{ pullTarget.fingerprint ? `· ${pullTarget.fingerprint}` : '' }}</div>
          <div class="form-grid">
            <label>
              <span>本地密钥名称 *</span>
              <input v-model="pullForm.name" />
            </label>
            <label>
              <span>分组</span>
              <input v-model="pullForm.groupName" />
            </label>
          </div>
          <label class="form-full">
            <span>私钥口令（若远端私钥已加密请填写）</span>
            <input v-model="pullForm.passphrase" type="password" :placeholder="pullTarget.isEncrypted ? '输入私钥保护口令' : '无口令可留空'" />
          </label>
          <label class="form-full">
            <span>备注</span>
            <input v-model="pullForm.remark" placeholder="留空自动记录来源服务器" />
          </label>
          <label class="chk">
            <input v-model="pullForm.rememberPassphrase" type="checkbox" />
            <span>将私钥口令加密保存到 Windows 凭据管理器</span>
          </label>
          <div class="item-sub">私钥内容将在内存中拉取并以 AES-256-GCM 加密存入本地 SQLite，不会在磁盘留下明文文件。</div>
          <div v-if="pullError" class="err-line">{{ pullError }}</div>
        </div>
        <div class="modal-foot">
          <button class="btn" @click="showPullModal = false">取消</button>
          <button class="btn btn-primary" :disabled="pullBusy" @click="submitPull">
            {{ pullBusy ? '拉取加密中...' : '确认拉取入库' }}
          </button>
        </div>
      </div>
    </div>

    <!-- ═══════════════ 弹窗：删除远端密钥文件 ═══════════════ -->
    <div v-if="deleteRemoteModal.open && deleteRemoteModal.item" class="modal-mask" @click.self="deleteRemoteModal.open = false">
      <div class="card modal-box" style="max-width: 480px">
        <div class="modal-head">
          <h3>确认删除远端 SSH 密钥文件</h3>
          <button class="btn btn-sm" @click="deleteRemoteModal.open = false">关闭</button>
        </div>
        <div class="modal-body">
          <p style="margin: 0">
            确定删除服务器上的密钥文件 <code class="mono">{{ deleteRemoteModal.item.name }}</code> 吗？
          </p>
          <div class="item-sub mono">
            {{ deleteRemoteModal.item.hasPrivate ? deleteRemoteModal.item.privatePath : deleteRemoteModal.item.publicPath }}
          </div>
          <label v-if="deleteRemoteModal.item.hasPublic" class="chk">
            <input v-model="deleteRemoteModal.deletePublic" type="checkbox" />
            <span>同时删除对应的公钥文件 ({{ deleteRemoteModal.item.name }}.pub)</span>
          </label>
          <div class="test-box test-fail">
            <strong>提醒：</strong>若服务器上的 Git 仓库、CI/CD 或定时脚本正使用该私钥对外免密连接，删除后将导致连接失败，且操作不可撤销。
          </div>
          <div v-if="deleteRemoteModal.error" class="err-line">{{ deleteRemoteModal.error }}</div>
        </div>
        <div class="modal-foot">
          <button class="btn" @click="deleteRemoteModal.open = false">取消</button>
          <button class="btn btn-danger" :disabled="deleteRemoteModal.busy" @click="confirmDeleteRemote">
            {{ deleteRemoteModal.busy ? '删除中...' : '确认删除' }}
          </button>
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
.sshk-page {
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
.tab-bar {
  display: flex;
  gap: 6px;
  flex-wrap: wrap;
}
.kpi-grid {
  display: grid;
  grid-template-columns: repeat(4, minmax(0, 1fr));
  gap: 12px;
}
.kpi-item {
  padding: 12px 14px;
  text-align: left;
  color: inherit;
}
.kpi-clickable {
  cursor: pointer;
  transition: border-color 150ms ease, background 150ms ease;
}
.kpi-clickable:hover {
  border-color: var(--border-strong);
  background: var(--bg-elevated);
}
.primary-tabs {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 6px;
  padding: 6px;
}
.ptab-btn {
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 8px;
  padding: 9px 12px;
  border-radius: var(--radius-md);
  border: 1px solid transparent;
  background: transparent;
  color: var(--text-secondary);
  font-size: 13px;
  font-weight: 500;
  transition: background 150ms ease, color 150ms ease, border-color 150ms ease;
}
.ptab-btn:hover {
  background: var(--bg-hover);
  color: var(--text-primary);
}
.ptab-btn.active {
  background: var(--accent-soft);
  border-color: rgba(47, 129, 247, 0.45);
  color: var(--text-primary);
  font-weight: 600;
}
.ptab-badge {
  font-size: 11px;
  padding: 1px 7px;
  border-radius: 999px;
  background: rgba(139, 148, 158, 0.16);
  color: var(--text-secondary);
}
.ptab-btn.active .ptab-badge {
  background: rgba(47, 129, 247, 0.24);
  color: var(--accent);
}
.pair-badges {
  display: flex;
  flex-wrap: wrap;
  gap: 5px;
  align-items: center;
}
.kpi-label {
  font-size: 12px;
  color: var(--text-secondary);
}
.kpi-val {
  font-size: 20px;
  font-weight: 700;
  margin-top: 4px;
}
.banner {
  padding: 10px 14px;
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 10px;
}
.banner-info {
  border-color: rgba(47, 129, 247, 0.4);
  background: var(--accent-soft);
}
.banner-ok {
  border-color: rgba(63, 185, 80, 0.4);
  background: var(--ok-soft);
}
.banner-danger {
  border-color: rgba(248, 81, 73, 0.4);
  background: var(--danger-soft);
}
.sub-toolbar {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 10px;
  flex-wrap: wrap;
}
.filter-group,
.action-group {
  display: flex;
  gap: 8px;
  flex-wrap: wrap;
  align-items: center;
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
  font-weight: 600;
}
.data-table tr:last-child td {
  border-bottom: none;
}
.item-title {
  font-weight: 600;
}
.item-sub {
  font-size: 11.5px;
  color: var(--text-secondary);
}
.fp-cell {
  font-size: 11.5px;
}
.fp-btn {
  background: transparent;
  border: 1px solid transparent;
  color: var(--text-primary);
  font-family: var(--font-mono);
  font-size: 11.5px;
  padding: 2px 5px;
  border-radius: var(--radius-sm);
}
.fp-btn:hover {
  border-color: var(--border-strong);
  background: var(--bg-hover);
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
.perms-bar {
  padding: 10px 14px;
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 12px;
  flex-wrap: wrap;
}
.perms-ok {
  border-color: rgba(63, 185, 80, 0.35);
}
.perms-warn {
  border-color: rgba(210, 153, 34, 0.45);
  background: var(--warn-soft);
}
.perms-info {
  display: flex;
  align-items: center;
  gap: 9px;
}
.section-card {
  padding: 14px 16px;
  display: flex;
  flex-direction: column;
  gap: 12px;
  overflow-x: auto;
}
.section-head {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 10px;
  flex-wrap: wrap;
}
.section-head h3 {
  margin: 0;
  font-size: 14.5px;
}
.sshd-grid {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 10px;
}
.sshd-kv {
  background: var(--bg-elevated);
  border: 1px solid var(--border-subtle);
  border-radius: var(--radius-md);
  padding: 10px 12px;
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.findings-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.finding-item {
  display: flex;
  align-items: flex-start;
  gap: 9px;
  padding: 9px 12px;
  border-radius: var(--radius-md);
  border: 1px solid var(--border-subtle);
  background: var(--bg-elevated);
}
.finding-ok {
  border-color: rgba(63, 185, 80, 0.3);
}
.finding-warn {
  border-color: rgba(210, 153, 34, 0.38);
}
.finding-danger {
  border-color: rgba(248, 81, 73, 0.45);
}
.policy-actions {
  display: flex;
  gap: 8px;
  flex-wrap: wrap;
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
  max-width: 680px;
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
  gap: 10px;
}
.form-grid {
  display: grid;
  grid-template-columns: repeat(2, 1fr);
  gap: 10px;
}
.form-grid label,
.form-full {
  display: flex;
  flex-direction: column;
  gap: 5px;
  font-size: 12px;
  color: var(--text-secondary);
}
.input-group {
  display: flex;
  gap: 8px;
}
.key-mode-switch {
  display: flex;
  gap: 6px;
}
.checks-col {
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.chk {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  cursor: pointer;
  color: var(--text-primary);
  font-size: 12.5px;
}
.cand-list {
  display: flex;
  flex-direction: column;
  gap: 7px;
}
.cand-item {
  display: flex;
  align-items: flex-start;
  gap: 10px;
  padding: 8px 10px;
  border: 1px solid var(--border-subtle);
  border-radius: var(--radius-md);
  cursor: pointer;
}
.cand-disabled {
  opacity: 0.65;
  cursor: default;
}
.meta-strip {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  font-size: 11.5px;
  color: var(--text-secondary);
}
.sub-card {
  padding: 12px;
  border-radius: var(--radius-md);
  background: var(--bg-elevated);
  border: 1px solid var(--border-subtle);
  display: flex;
  flex-direction: column;
  gap: 10px;
}
.sub-card-title {
  font-size: 12.5px;
  font-weight: 600;
  color: var(--text-primary);
}
.deploy-results {
  display: flex;
  flex-direction: column;
  gap: 6px;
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
.err-line {
  color: var(--danger);
  font-size: 12.5px;
}
</style>
