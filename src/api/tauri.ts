import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { getCurrentWebview } from '@tauri-apps/api/webview'

export interface ServerConfig {
  id: number
  name: string
  groupName: string
  remark: string
  host: string
  port: number
  username: string
  authType: 'password' | 'key'
  keyPath: string
  sshKeyId?: number | null
  sshKeyName?: string
  rememberSecret: boolean
  hasSavedSecret: boolean
  connectTimeoutSec: number
  keepaliveSec: number
  pollIntervalSec: number
  maxBackoffSec: number
  autoConnect: boolean
  hostFingerprint: string
  enabled: boolean
  osInfo: string
  hasDocker: boolean
  btPanelUrl: string
  btViaSshTunnel: boolean
  btApiEnabled: boolean
  hasSavedBtKey: boolean
  giteaEnabled: boolean
  giteaUrl: string
  giteaViaSshTunnel: boolean
  giteaDeployHint: string
  hasSavedGiteaToken: boolean
  rmqEnabled: boolean
  rmqUrl: string
  rmqViaSshTunnel: boolean
  rmqUsername: string
  rmqDeployHint: string
  hasSavedRmqPassword: boolean
  createdAt: number
  updatedAt: number
}

export interface ServerInput {
  id?: number | null
  name: string
  groupName: string
  remark: string
  host: string
  port: number
  username: string
  authType: 'password' | 'key'
  keyPath: string
  sshKeyId?: number | null
  secret?: string | null
  rememberSecret: boolean
  connectTimeoutSec: number
  keepaliveSec: number
  pollIntervalSec: number
  maxBackoffSec: number
  autoConnect: boolean
  enabled: boolean
  btPanelUrl: string
  btViaSshTunnel: boolean
  btApiEnabled: boolean
  btApiKey?: string | null
  giteaEnabled: boolean
  giteaUrl: string
  giteaViaSshTunnel: boolean
  giteaDeployHint: string
  giteaToken?: string | null
  rmqEnabled: boolean
  rmqUrl: string
  rmqViaSshTunnel: boolean
  rmqUsername: string
  rmqDeployHint: string
  rmqPassword?: string | null
}

export interface SshTestResult {
  ok: boolean
  message: string
  fingerprint: string
  osInfo: string
  hasDocker: boolean
  latencyMs: number
}

export interface SshConfigCandidate {
  alias: string
  host: string
  port: number
  username: string
  keyPath: string
  authType: 'password' | 'key'
}

export interface DiskPartition {
  mount: string
  filesystem: string
  totalBytes: number
  usedBytes: number
  availBytes: number
  usedPct: number
}

export interface MetricSample {
  id: number
  serverId: number
  ts: number
  online: boolean
  cpuPct: number
  load1m: number
  load5m: number
  load15m: number
  memUsedBytes: number
  memTotalBytes: number
  memPct: number
  swapUsedBytes: number
  swapTotalBytes: number
  diskMaxPct: number
  disks: DiskPartition[]
  netRxBps: number
  netTxBps: number
  uptimeSec: number
}

export interface NodeRuntimeState {
  serverId: number
  status: 'idle' | 'connecting' | 'online' | 'retrying' | 'auth_failed' | 'fingerprint_mismatch' | 'disabled'
  lastError: string
  consecutiveFailures: number
  nextRetryAt: number | null
  latestSample: MetricSample | null
}

export interface AlertRule {
  id: number
  serverId: number | null
  name: string
  metricType: 'cpu' | 'mem' | 'disk' | 'offline'
  threshold: number
  consecutiveHits: number
  cooldownSec: number
  channelIds: number[]
  notifyRecovery: boolean
  autoHealEnabled: boolean
  autoHealCmd: string
  enabled: boolean
  createdAt: number
  updatedAt: number
}

export interface AlertRuleInput {
  id?: number | null
  serverId: number | null
  name: string
  metricType: 'cpu' | 'mem' | 'disk' | 'offline'
  threshold: number
  consecutiveHits: number
  cooldownSec: number
  channelIds: number[]
  notifyRecovery: boolean
  autoHealEnabled: boolean
  autoHealCmd: string
  enabled: boolean
}

export interface AlertChannel {
  id: number
  name: string
  channelType: 'desktop' | 'feishu' | 'wecom' | 'serverchan' | 'webhook' | 'smtp'
  config: Record<string, unknown>
  hasSecret: boolean
  enabled: boolean
  createdAt: number
  updatedAt: number
}

export interface AlertChannelInput {
  id?: number | null
  name: string
  channelType: 'desktop' | 'feishu' | 'wecom' | 'serverchan' | 'webhook' | 'smtp'
  config: Record<string, unknown>
  secret?: string | null
  enabled: boolean
}

export interface AlertEvent {
  id: number
  ruleId: number
  serverId: number
  serverName: string
  ruleName: string
  state: 'firing' | 'resolved'
  metricType: string
  metricValue: number
  threshold: number
  message: string
  notifiedStatus: string
  autoHealOutput: string
  triggeredAt: number
  resolvedAt: number | null
}

export interface SystemdService {
  unit: string
  load: string
  active: string
  sub: string
  description: string
}

export interface DockerContainer {
  id: string
  name: string
  image: string
  state: string
  status: string
  ports: string
}

export interface DockerListResult {
  dockerAvailable: boolean
  containers: DockerContainer[]
}

export interface QuickCommand {
  id: number
  name: string
  category: string
  command: string
  requireConfirm: boolean
  isBuiltin: boolean
  createdAt: number
}

export interface QuickCommandInput {
  id?: number | null
  name: string
  category: string
  command: string
  requireConfirm: boolean
}

export interface CommandExecResult {
  exitCode: number
  stdout: string
  stderr: string
  durationMs: number
}

export interface OpsAuditLog {
  id: number
  serverId: number
  serverName: string
  source: string
  command: string
  exitCode: number
  outputPreview: string
  executedAt: number
}

export type ConflictStrategy = 'skip' | 'overwrite' | 'rename'

export interface RemoteFileEntry {
  name: string
  path: string
  isDir: boolean
  isSymlink: boolean
  size: number
  permissions: string
  modeOctal: string
  uid: number | null
  gid: number | null
  mtime: number
}

export interface FileListResult {
  currentPath: string
  entries: RemoteFileEntry[]
}

export interface TransferProgress {
  taskId: string
  serverId: number
  direction: 'upload' | 'download'
  fileName: string
  remotePath: string
  localPath: string
  transferredBytes: number
  totalBytes: number
  status: 'running' | 'done' | 'skipped' | 'error'
  error: string
}

export interface BatchOpItemResult {
  source: string
  target: string
  ok: boolean
  skipped: boolean
  message: string
}

export interface BaotaFirewallRule {
  id: string
  port: string
  protocol: string
  strategy: string
  family: string
  address: string
  chain: string
  remark: string
  addtime: string
  apiFlavor: string
}

export interface PortOverviewItem {
  key: string
  portSpec: string
  protocol: string
  status: 'listening_open' | 'listening_closed' | 'listening_local' | 'open_unused'
  listeningAddresses: string[]
  processName: string
  pid: number | null
  btRuleId: string | null
  btRuleIds: string[]
  families: string[]
  btRemark: string
  btApiFlavor: string
  protected: boolean
  protectedReason: string
}

export interface PortOverviewResult {
  serverId: number
  btConfigured: boolean
  btConnected: boolean
  btError: string
  btApiFlavor: string
  sshPort: number
  btPort: number | null
  osFirewallHint: string
  items: PortOverviewItem[]
  btRules: BaotaFirewallRule[]
}

export interface BaotaTestResult {
  ok: boolean
  message: string
  apiFlavor: string
  rulesCount: number
}

export interface TermOpenResult {
  sessionId: string
  serverId: number
  serverName: string
}

export interface TermOutputEvent {
  sessionId: string
  dataB64: string
}

export interface TermClosedEvent {
  sessionId: string
  reason: string
}

export interface DockerDiskUsage {
  typeName: string
  totalCount: string
  active: string
  size: string
  reclaimable: string
}

export interface DockerOverview {
  available: boolean
  error: string
  serverVersion: string
  composeVersion: string
  containersTotal: number
  containersRunning: number
  containersPaused: number
  containersStopped: number
  images: number
  disk: DockerDiskUsage[]
}

export interface DockerContainerInfo {
  id: string
  name: string
  image: string
  command: string
  createdAt: string
  runningFor: string
  state: string
  status: string
  ports: string
  networks: string
  mounts: string
  composeProject: string
  composeService: string
  cpuPct: number | null
  memUsage: string
  memPct: number | null
  netIo: string
  blockIo: string
  pids: string
}

export interface DockerImageInfo {
  id: string
  repository: string
  tag: string
  size: string
  createdSince: string
  createdAt: string
  inUse: boolean
  dangling: boolean
}

export interface DockerComposeProject {
  name: string
  status: string
  configFiles: string[]
  workingDir: string
  running: number
  total: number
}

export interface DockerNetworkInfo {
  id: string
  name: string
  driver: string
  scope: string
  createdAt: string
  builtin: boolean
}

export interface DockerVolumeInfo {
  name: string
  driver: string
  mountpoint: string
  inUse: boolean
  anonymous: boolean
}

export type DockerContainerAction = 'start' | 'stop' | 'restart' | 'pause' | 'unpause' | 'kill'
export type DockerComposeAction = 'up' | 'down' | 'restart' | 'stop' | 'start' | 'pull' | 'ps'
export type DockerPruneKind = 'images' | 'containers' | 'networks' | 'volumes' | 'build_cache'

export type BtDbEngine = 'mysql' | 'redis' | 'pgsql' | 'mongodb' | 'sqlserver' | 'sqlite'
export type BtDbAccessMode = 'local' | 'any' | 'custom'

export interface BtDbServerLocation {
  sid: string
  name: string
  dbHost: string
  dbPort: string
  kind: 'local' | 'docker' | 'remote' | string
  containerName: string
  ps: string
}

export interface BtDatabaseItem {
  id: string
  sid: string
  name: string
  username: string
  password: string
  accept: string
  backupCount: number
  location: string
  containerName: string
  ps: string
  addtime: string
  dbType: string
}

export interface BtDatabaseListResult {
  serverId: number
  dbType: string
  btConfigured: boolean
  btConnected: boolean
  btError: string
  apiFlavor: string
  items: BtDatabaseItem[]
  locations: BtDbServerLocation[]
  dockerMysqlContainers: string[]
}

export interface BtDatabaseBackupItem {
  id: string
  name: string
  filename: string
  size: number
  sizeText: string
  addtime: string
  ps: string
}

export interface BtDatabaseTableInfo {
  tableName: string
  engine: string
  rowsCount: number
  dataSize: string
  collation: string
  comment: string
}

export interface BtDatabaseToolInfo {
  dbName: string
  dataSize: string
  tables: BtDatabaseTableInfo[]
}

export interface BtDatabaseAccessInfo {
  dbName: string
  accept: string
  mode: BtDbAccessMode | string
  customIp: string
}

export interface BtAddDatabaseInput {
  serverId: number
  name: string
  username: string
  password: string
  coding: string
  accessMode: BtDbAccessMode
  customIp: string
  sid: string
  ps: string
}

export interface GiteaIniEntry {
  section: string
  key: string
  value: string
}

export interface GiteaConfigSummary {
  rootUrl: string
  domain: string
  httpPort: string
  sshPort: string
  dbType: string
  disableRegistration: string
  lfsEnabled: string
  runUser: string
  repoRoot: string
  appDataPath: string
  extraSafeEntries: GiteaIniEntry[]
}

export interface GiteaDetectionResult {
  detected: boolean
  deployMode: 'docker' | 'systemd' | 'none' | string
  running: boolean
  statusText: string
  version: string
  containerId: string
  containerName: string
  containerImage: string
  composeProject: string
  composeWorkdir: string
  serviceUnit: string
  binaryPath: string
  runUser: string
  appIniPath: string
  hostDataDir: string
  repoDir: string
  repoDiskUsage: string
  httpPort: number
  suggestedUrl: string
  config: GiteaConfigSummary
  notes: string
}

export interface GiteaTestResult {
  ok: boolean
  message: string
  version: string
  username: string
  fullName: string
  email: string
  isAdmin: boolean
  latencyMs: number
}

export interface GiteaRepoItem {
  id: number
  owner: string
  name: string
  fullName: string
  description: string
  private: boolean
  fork: boolean
  mirror: boolean
  archived: boolean
  empty: boolean
  defaultBranch: string
  sizeKb: number
  starsCount: number
  forksCount: number
  openIssuesCount: number
  htmlUrl: string
  cloneUrl: string
  sshUrl: string
  updatedAt: string
  relation: 'owner' | 'org' | 'collaborator' | 'other' | 'public' | ''
  canAdmin: boolean
  canPush: boolean
  canPull: boolean
}

export interface GiteaCreateRepoInput {
  serverId: number
  ownerOrg: string
  name: string
  description: string
  private: boolean
  autoInit: boolean
  defaultBranch: string
  gitignores: string
  license: string
}

export interface GiteaUpdateRepoInput {
  serverId: number
  owner: string
  repo: string
  description?: string | null
  private?: boolean | null
  archived?: boolean | null
}

export interface GiteaUserItem {
  id: number
  login: string
  fullName: string
  email: string
  isAdmin: boolean
  active: boolean
  prohibitLogin: boolean
  restricted: boolean
  lastLogin: string
  created: string
  source: 'api' | 'cli' | string
}

export interface GiteaCreateUserInput {
  serverId: number
  username: string
  email: string
  password: string
  fullName: string
  isAdmin: boolean
  mustChangePassword: boolean
}

export interface GiteaUpdateUserInput {
  serverId: number
  username: string
  email?: string | null
  password?: string | null
  active?: boolean | null
  isAdmin?: boolean | null
  prohibitLogin?: boolean | null
}

export interface GiteaOrgItem {
  id: number
  username: string
  fullName: string
  description: string
  visibility: string
  website: string
}

export interface GiteaCronTask {
  name: string
  schedule: string
  next: string
  prev: string
  execTimes: number
}

export interface GiteaBackupItem {
  filename: string
  fullPath: string
  sizeBytes: number
  mtime: string
}

export interface GiteaBackupListResult {
  backupDir: string
  items: GiteaBackupItem[]
}

export interface GiteaQuickConfigInput {
  serverId: number
  giteaEnabled: boolean
  giteaUrl: string
  giteaViaSshTunnel: boolean
  giteaDeployHint: string
  giteaToken?: string | null
}

export interface GiteaHttpsStatus {
  domain: string
  port80Owner: string
  port443Owner: string
  nginxDetected: boolean
  nginxBin: string
  nginxVersion: string
  nginxVhostDir: string
  nginxConfPath: string
  nginxConfExists: boolean
  acmeInstalled: boolean
  acmeBin: string
  certExists: boolean
  certPath: string
  certIssuer: string
  certSubject: string
  certNotBefore: string
  certNotAfter: string
  daysRemaining: number | null
  giteaHttpPort: number
  giteaRootUrl: string
  giteaAppIniPath: string
  dnsResolvedIps: string
  pendingIpBackup: string
  upstreamProbe: string
}

export interface GiteaHttpsSetupInput {
  serverId: number
  domain: string
  email: string
  upstreamPort: number
  clientMaxBodyMb: number
  updateGiteaIni: boolean
  forceRenew: boolean
}

export interface GiteaHttpsSetupResult {
  ok: boolean
  error: string
  domain: string
  httpsUrl: string
  nginxConfPath: string
  certPath: string
  certNotAfter: string
  daysRemaining: number | null
  giteaIniUpdated: boolean
  giteaRestarted: boolean
  logs: string
}

export interface GiteaAccount {
  id: number
  serverId: number
  label: string
  username: string
  fullName: string
  email: string
  isAdmin: boolean
  isActive: boolean
  hasToken: boolean
  createdAt: number
  updatedAt: number
}

export interface GiteaSaveAccountInput {
  id?: number | null
  serverId: number
  label: string
  token?: string | null
  setActive: boolean
}

export interface RmqDetectionResult {
  detected: boolean
  deployMode: 'docker' | 'systemd' | 'none' | string
  running: boolean
  statusText: string
  version: string
  erlangVersion: string
  nodeName: string
  containerId: string
  containerName: string
  containerImage: string
  composeProject: string
  composeWorkdir: string
  serviceUnit: string
  hostDataDir: string
  dataDiskUsage: string
  amqpPort: number
  mgmtPort: number
  managementEnabled: boolean
  suggestedUrl: string
  suggestedUsername: string
  notes: string
}

export interface RmqTestResult {
  ok: boolean
  message: string
  version: string
  erlangVersion: string
  clusterName: string
  username: string
  tags: string[]
  latencyMs: number
}

export interface RmqNodeInfo {
  name: string
  running: boolean
  nodeType: string
  memUsed: number
  memLimit: number
  memAlarm: boolean
  diskFree: number
  diskFreeLimit: number
  diskFreeAlarm: boolean
  fdUsed: number
  fdTotal: number
  socketsUsed: number
  socketsTotal: number
  procUsed: number
  procTotal: number
  uptimeMs: number
}

export interface RmqOverviewResult {
  clusterName: string
  rabbitmqVersion: string
  erlangVersion: string
  node: string
  messagesTotal: number
  messagesReady: number
  messagesUnacknowledged: number
  publishRate: number
  deliverRate: number
  ackRate: number
  connectionsCount: number
  channelsCount: number
  queuesCount: number
  exchangesCount: number
  consumersCount: number
  nodes: RmqNodeInfo[]
}

export interface RmqQueueItem {
  name: string
  vhost: string
  queueType: string
  state: string
  durable: boolean
  autoDelete: boolean
  messages: number
  messagesReady: number
  messagesUnacknowledged: number
  consumers: number
  memory: number
  publishRate: number
  deliverRate: number
  source: 'api' | 'cli' | string
}

export interface RmqCreateQueueInput {
  serverId: number
  vhost: string
  name: string
  queueType: 'classic' | 'quorum' | 'stream'
  durable: boolean
  autoDelete: boolean
}

export interface RmqPeekMessage {
  payload: string
  payloadEncoding: string
  payloadBytes: number
  exchange: string
  routingKey: string
  redelivered: boolean
  messageCount: number
  contentType: string
  messageId: string
}

export interface RmqPublishInput {
  serverId: number
  vhost: string
  exchange: string
  routingKey: string
  payload: string
  deliveryMode: 1 | 2
}

export interface RmqExchangeItem {
  name: string
  vhost: string
  exchangeType: string
  durable: boolean
  autoDelete: boolean
  internal: boolean
  publishInRate: number
  publishOutRate: number
}

export interface RmqCreateExchangeInput {
  serverId: number
  vhost: string
  name: string
  exchangeType: 'direct' | 'topic' | 'fanout' | 'headers'
  durable: boolean
  autoDelete: boolean
  internal: boolean
}

export interface RmqBindingItem {
  source: string
  vhost: string
  destination: string
  destinationType: 'queue' | 'exchange' | string
  routingKey: string
  propertiesKey: string
}

export interface RmqCreateBindingInput {
  serverId: number
  vhost: string
  exchange: string
  destination: string
  destinationType: 'queue' | 'exchange'
  routingKey: string
}

export interface RmqConnectionItem {
  name: string
  vhost: string
  user: string
  state: string
  clientAddr: string
  clientPort: number
  channels: number
  recvOct: number
  sendOct: number
  connectedAt: number
  clientProduct: string
}

export interface RmqVhostItem {
  name: string
  description: string
  defaultQueueType: string
  tracing: boolean
  messages: number
  messagesReady: number
  messagesUnacknowledged: number
}

export interface RmqUserItem {
  name: string
  tags: string[]
  source: 'api' | 'cli' | string
}

export interface RmqUpsertUserInput {
  serverId: number
  username: string
  password: string
  tags: string[]
}

export interface RmqPermissionItem {
  user: string
  vhost: string
  configure: string
  write: string
  read: string
}

export interface RmqSetPermissionInput {
  serverId: number
  vhost: string
  username: string
  configure: string
  write: string
  read: string
}

export interface RmqBackupItem {
  filename: string
  fullPath: string
  sizeBytes: number
  mtime: string
}

export interface RmqBackupListResult {
  backupDir: string
  items: RmqBackupItem[]
}

export interface RmqQuickConfigInput {
  serverId: number
  rmqEnabled: boolean
  rmqUrl: string
  rmqViaSshTunnel: boolean
  rmqUsername: string
  rmqDeployHint: string
  rmqPassword?: string | null
}

export function isTauriEnv(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window
}

async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  if (!isTauriEnv()) {
    throw new Error('当前非 Tauri 桌面容器环境，无法调用 Rust 原生接口')
  }
  return invoke<T>(cmd, args)
}

export const api = {
  // 服务器配置
  listServers: () => call<ServerConfig[]>('list_servers'),
  saveServer: (input: ServerInput) => call<ServerConfig>('save_server', { input }),
  deleteServer: (id: number) => call<void>('delete_server', { id }),
  cloneServer: (id: number) => call<ServerConfig>('clone_server', { id }),
  resetServerFingerprint: (id: number) => call<void>('reset_server_fingerprint', { id }),
  testServerConnection: (input: ServerInput) => call<SshTestResult>('test_server_connection', { input }),
  scanLocalSshConfig: () => call<SshConfigCandidate[]>('scan_local_ssh_config'),
  importSshCandidates: (candidates: SshConfigCandidate[]) =>
    call<number>('import_ssh_candidates', { candidates }),
  exportServersJson: () => call<string>('export_servers_json'),
  importServersJson: (jsonStr: string) => call<number>('import_servers_json', { jsonStr }),

  // 监控与采集
  getRuntimeStates: () => call<NodeRuntimeState[]>('get_runtime_states'),
  getMetricHistory: (serverId: number, limit = 60) =>
    call<MetricSample[]>('get_metric_history', { serverId, limit }),
  triggerPollNow: (serverId: number) => call<NodeRuntimeState>('trigger_poll_now', { serverId }),

  // 告警规则与渠道
  listAlertChannels: () => call<AlertChannel[]>('list_alert_channels'),
  saveAlertChannel: (input: AlertChannelInput) => call<AlertChannel>('save_alert_channel', { input }),
  deleteAlertChannel: (id: number) => call<void>('delete_alert_channel', { id }),
  testAlertChannel: (id: number) => call<string>('test_alert_channel', { id }),
  listAlertRules: () => call<AlertRule[]>('list_alert_rules'),
  saveAlertRule: (input: AlertRuleInput) => call<AlertRule>('save_alert_rule', { input }),
  deleteAlertRule: (id: number) => call<void>('delete_alert_rule', { id }),
  listAlertEvents: (limit = 100) => call<AlertEvent[]>('list_alert_events', { limit }),

  // 日常运维
  listSystemdServices: (serverId: number) => call<SystemdService[]>('list_systemd_services', { serverId }),
  restartSystemdService: (serverId: number, unit: string) =>
    call<CommandExecResult>('restart_systemd_service', { serverId, unit }),
  getSystemdLogs: (serverId: number, unit: string, lines = 100) =>
    call<CommandExecResult>('get_systemd_logs', { serverId, unit, lines }),
  listDockerContainers: (serverId: number) => call<DockerListResult>('list_docker_containers', { serverId }),
  restartDockerContainer: (serverId: number, containerId: string) =>
    call<CommandExecResult>('restart_docker_container', { serverId, containerId }),
  getDockerLogs: (serverId: number, containerId: string, lines = 100) =>
    call<CommandExecResult>('get_docker_logs', { serverId, containerId, lines }),
  listQuickCommands: () => call<QuickCommand[]>('list_quick_commands'),
  saveQuickCommand: (input: QuickCommandInput) => call<QuickCommand>('save_quick_command', { input }),
  deleteQuickCommand: (id: number) => call<void>('delete_quick_command', { id }),
  executeOpsCommand: (serverId: number, command: string, source = 'manual') =>
    call<CommandExecResult>('execute_ops_command', { serverId, command, source }),
  listAuditLogs: (limit = 100) => call<OpsAuditLog[]>('list_audit_logs', { limit }),

  // 远程文件管理
  fsListDir: (serverId: number, path?: string | null) =>
    call<FileListResult>('fs_list_dir', { serverId, path: path ?? null }),
  fsCreateDir: (serverId: number, parentPath: string, name: string) =>
    call<string>('fs_create_dir', { serverId, parentPath, name }),
  fsCreateFile: (serverId: number, parentPath: string, name: string) =>
    call<string>('fs_create_file', { serverId, parentPath, name }),
  fsRename: (serverId: number, oldPath: string, newName: string) =>
    call<string>('fs_rename', { serverId, oldPath, newName }),
  fsDelete: (serverId: number, paths: string[]) =>
    call<BatchOpItemResult[]>('fs_delete', { serverId, paths }),
  fsPaste: (
    serverId: number,
    mode: 'copy' | 'cut',
    sources: string[],
    targetDir: string,
    conflictStrategy: ConflictStrategy
  ) => call<BatchOpItemResult[]>('fs_paste', { serverId, mode, sources, targetDir, conflictStrategy }),
  fsUploadFiles: (
    serverId: number,
    localPaths: string[],
    remoteDir: string,
    conflictStrategy: ConflictStrategy
  ) => call<BatchOpItemResult[]>('fs_upload_files', { serverId, localPaths, remoteDir, conflictStrategy }),
  fsDownloadFile: (serverId: number, remotePath: string, localPath: string) =>
    call<BatchOpItemResult>('fs_download_file', { serverId, remotePath, localPath }),
  fsDownloadToDir: (serverId: number, remotePaths: string[], localDir: string) =>
    call<BatchOpItemResult[]>('fs_download_to_dir', { serverId, remotePaths, localDir }),

  // 端口管理（宝塔联动）
  testBaotaConnection: (
    serverId: number,
    btPanelUrl: string,
    btViaSshTunnel: boolean,
    btApiKey?: string | null
  ) =>
    call<BaotaTestResult>('test_baota_connection', {
      serverId,
      btPanelUrl,
      btViaSshTunnel,
      btApiKey: btApiKey ?? null,
    }),
  getPortOverview: (serverId: number) => call<PortOverviewResult>('get_port_overview', { serverId }),
  btOpenPort: (serverId: number, portSpec: string, protocol: string, remark: string) =>
    call<string>('bt_open_port', { serverId, portSpec, protocol, remark }),
  btClosePort: (
    serverId: number,
    ruleId: string,
    portSpec: string,
    protocol: string,
    apiFlavor: string,
    ruleIds?: string[]
  ) => call<string>('bt_close_port', { serverId, ruleId, ruleIds: ruleIds ?? null, portSpec, protocol, apiFlavor }),

  // SSH 交互终端
  termOpen: (serverId: number, cols: number, rows: number, initialDir?: string | null) =>
    call<TermOpenResult>('term_open', { serverId, cols, rows, initialDir: initialDir ?? null }),
  termWrite: (sessionId: string, data: string) =>
    call<void>('term_write', { sessionId, data }),
  termResize: (sessionId: string, cols: number, rows: number) =>
    call<void>('term_resize', { sessionId, cols, rows }),
  termClose: (sessionId: string) =>
    call<void>('term_close', { sessionId }),

  // Docker 管理
  dockerOverview: (serverId: number) => call<DockerOverview>('docker_overview', { serverId }),
  dockerListContainers: (serverId: number, includeStats: boolean) =>
    call<DockerContainerInfo[]>('docker_list_containers', { serverId, includeStats }),
  dockerContainerAction: (serverId: number, action: DockerContainerAction, ids: string[]) =>
    call<CommandExecResult>('docker_container_action', { serverId, action, ids }),
  dockerRemoveContainer: (serverId: number, ids: string[], force: boolean, removeVolumes: boolean) =>
    call<CommandExecResult>('docker_remove_container', { serverId, ids, force, removeVolumes }),
  dockerInspect: (serverId: number, id: string) =>
    call<Record<string, unknown>>('docker_inspect', { serverId, id }),
  dockerLogs: (serverId: number, id: string, lines: number, since: string, timestamps: boolean) =>
    call<CommandExecResult>('docker_logs', { serverId, id, lines, since, timestamps }),
  dockerListImages: (serverId: number) => call<DockerImageInfo[]>('docker_list_images', { serverId }),
  dockerRemoveImage: (serverId: number, refs: string[], force: boolean) =>
    call<CommandExecResult>('docker_remove_image', { serverId, refs, force }),
  dockerPrune: (serverId: number, kind: DockerPruneKind) =>
    call<CommandExecResult>('docker_prune', { serverId, kind }),
  dockerListCompose: (serverId: number) =>
    call<DockerComposeProject[]>('docker_list_compose', { serverId }),
  dockerComposeAction: (
    serverId: number,
    project: string,
    configFiles: string[],
    workingDir: string,
    action: DockerComposeAction
  ) => call<CommandExecResult>('docker_compose_action', { serverId, project, configFiles, workingDir, action }),
  dockerComposeCommand: (project: string, configFiles: string[], workingDir: string, action: DockerComposeAction) =>
    call<string>('docker_compose_command', { project, configFiles, workingDir, action }),
  dockerListNetworks: (serverId: number) =>
    call<DockerNetworkInfo[]>('docker_list_networks', { serverId }),
  dockerRemoveNetwork: (serverId: number, names: string[]) =>
    call<CommandExecResult>('docker_remove_network', { serverId, names }),
  dockerListVolumes: (serverId: number) => call<DockerVolumeInfo[]>('docker_list_volumes', { serverId }),
  dockerRemoveVolume: (serverId: number, names: string[]) =>
    call<CommandExecResult>('docker_remove_volume', { serverId, names }),

  // 数据库管理（宝塔联动）
  btDbList: (serverId: number, dbType: BtDbEngine, search = '') =>
    call<BtDatabaseListResult>('bt_db_list', { serverId, dbType, search }),
  btDbAdd: (input: BtAddDatabaseInput) => call<string>('bt_db_add', { input }),
  btDbResetPassword: (
    serverId: number,
    id: string,
    name: string,
    newPassword: string,
    sid = '0'
  ) => call<string>('bt_db_reset_password', { serverId, id, name, newPassword, sid }),
  btDbGetAccess: (serverId: number, id: string, name: string, sid: string) =>
    call<BtDatabaseAccessInfo>('bt_db_get_access', { serverId, id, name, sid }),
  btDbSetAccess: (
    serverId: number,
    id: string,
    name: string,
    accessMode: BtDbAccessMode,
    customIp: string,
    sid: string
  ) => call<string>('bt_db_set_access', { serverId, id, name, accessMode, customIp, sid }),
  btDbSetRemark: (serverId: number, id: string, ps: string) =>
    call<string>('bt_db_set_remark', { serverId, id, ps }),
  btDbBackup: (serverId: number, id: string, name: string, sid = '0') =>
    call<string>('bt_db_backup', { serverId, id, name, sid }),
  btDbListBackups: (serverId: number, id: string) =>
    call<BtDatabaseBackupItem[]>('bt_db_list_backups', { serverId, id }),
  btDbDeleteBackup: (serverId: number, backupId: string) =>
    call<string>('bt_db_delete_backup', { serverId, backupId }),
  btDbImportSql: (
    serverId: number,
    id: string,
    name: string,
    filePath: string,
    sid = '0'
  ) => call<string>('bt_db_import_sql', { serverId, id, name, filePath, sid }),
  btDbTableInfo: (
    serverId: number,
    id: string,
    dbName: string,
    sid = '0',
    containerName = '',
    username = '',
    password = ''
  ) =>
    call<BtDatabaseToolInfo>('bt_db_table_info', {
      serverId,
      id,
      dbName,
      sid,
      containerName,
      username,
      password,
    }),
  btDbTableTool: (
    serverId: number,
    dbName: string,
    action: 'repair' | 'optimize' | 'alter_engine',
    tables: string[],
    engine = 'InnoDB',
    sid = '0'
  ) => call<string>('bt_db_table_tool', { serverId, dbName, action, tables, engine, sid }),
  btDbSync: (serverId: number, mode: 'from_server' | 'to_server', sid = '0') =>
    call<string>('bt_db_sync', { serverId, mode, sid }),
  btDbDelete: (serverId: number, targets: Array<[string, string, string]>) =>
    call<string>('bt_db_delete', { serverId, targets }),

  // Gitea 接管
  giteaSaveQuickConfig: (input: GiteaQuickConfigInput) =>
    call<ServerConfig>('gitea_save_quick_config', { input }),
  giteaDetect: (serverId: number) => call<GiteaDetectionResult>('gitea_detect', { serverId }),
  giteaTestConnection: (
    serverId: number,
    giteaUrl: string,
    viaSshTunnel: boolean,
    giteaToken?: string | null
  ) =>
    call<GiteaTestResult>('gitea_test_connection', {
      serverId,
      giteaUrl,
      viaSshTunnel,
      giteaToken: giteaToken ?? null,
    }),
  giteaCurrentUser: (serverId: number) =>
    call<GiteaUserItem>('gitea_current_user', { serverId }),
  giteaListAccounts: (serverId: number) =>
    call<GiteaAccount[]>('gitea_list_accounts', { serverId }),
  giteaSaveAccount: (input: GiteaSaveAccountInput) =>
    call<GiteaAccount>('gitea_save_account', { input }),
  giteaSwitchAccount: (serverId: number, accountId: number) =>
    call<GiteaAccount[]>('gitea_switch_account', { serverId, accountId }),
  giteaDeleteAccount: (serverId: number, accountId: number) =>
    call<GiteaAccount[]>('gitea_delete_account', { serverId, accountId }),
  giteaServiceAction: (serverId: number, action: 'start' | 'stop' | 'restart') =>
    call<CommandExecResult>('gitea_service_action', { serverId, action }),
  giteaLogs: (serverId: number, lines = 200, filter = '') =>
    call<string>('gitea_logs', { serverId, lines, filter }),
  giteaDoctor: (serverId: number) => call<CommandExecResult>('gitea_doctor', { serverId }),
  giteaListRepos: (serverId: number, query = '', limit = 100) =>
    call<GiteaRepoItem[]>('gitea_list_repos', { serverId, query, limit }),
  giteaCreateRepo: (input: GiteaCreateRepoInput) =>
    call<GiteaRepoItem>('gitea_create_repo', { input }),
  giteaUpdateRepo: (input: GiteaUpdateRepoInput) =>
    call<GiteaRepoItem>('gitea_update_repo', { input }),
  giteaSyncMirror: (serverId: number, owner: string, repo: string) =>
    call<string>('gitea_sync_mirror', { serverId, owner, repo }),
  giteaDeleteRepo: (serverId: number, owner: string, repo: string) =>
    call<string>('gitea_delete_repo', { serverId, owner, repo }),
  giteaListUsers: (serverId: number) => call<GiteaUserItem[]>('gitea_list_users', { serverId }),
  giteaCliListUsers: (serverId: number) =>
    call<GiteaUserItem[]>('gitea_cli_list_users', { serverId }),
  giteaCreateUser: (input: GiteaCreateUserInput, useCli: boolean) =>
    call<string>('gitea_create_user', { input, useCli }),
  giteaUpdateUser: (input: GiteaUpdateUserInput) =>
    call<GiteaUserItem>('gitea_update_user', { input }),
  giteaDeleteUser: (serverId: number, username: string, purge = false) =>
    call<string>('gitea_delete_user', { serverId, username, purge }),
  giteaCliChangePassword: (serverId: number, username: string, newPassword: string) =>
    call<string>('gitea_cli_change_password', { serverId, username, newPassword }),
  giteaListOrgs: (serverId: number) => call<GiteaOrgItem[]>('gitea_list_orgs', { serverId }),
  giteaCreateOrg: (
    serverId: number,
    username: string,
    fullName: string,
    description: string,
    visibility: 'public' | 'limited' | 'private'
  ) => call<GiteaOrgItem>('gitea_create_org', { serverId, username, fullName, description, visibility }),
  giteaListCron: (serverId: number) => call<GiteaCronTask[]>('gitea_list_cron', { serverId }),
  giteaRunCron: (serverId: number, taskName: string) =>
    call<string>('gitea_run_cron', { serverId, taskName }),
  giteaListBackups: (serverId: number, backupDir?: string | null) =>
    call<GiteaBackupListResult>('gitea_list_backups', { serverId, backupDir: backupDir ?? null }),
  giteaCreateBackup: (serverId: number, backupDir?: string | null) =>
    call<GiteaBackupItem>('gitea_create_backup', { serverId, backupDir: backupDir ?? null }),
  giteaDeleteBackup: (serverId: number, filename: string, backupDir?: string | null) =>
    call<string>('gitea_delete_backup', { serverId, backupDir: backupDir ?? null, filename }),
  giteaHttpsStatus: (serverId: number, domain?: string | null) =>
    call<GiteaHttpsStatus>('gitea_https_status', { serverId, domain: domain ?? null }),
  giteaSetupHttps: (input: GiteaHttpsSetupInput) =>
    call<GiteaHttpsSetupResult>('gitea_setup_https', { input }),
  giteaRenewHttps: (serverId: number, domain: string) =>
    call<GiteaHttpsSetupResult>('gitea_renew_https', { serverId, domain }),
  giteaRestoreNginxBackup: (serverId: number) =>
    call<string>('gitea_restore_nginx_backup', { serverId }),

  // RabbitMQ 接管
  rmqSaveQuickConfig: (input: RmqQuickConfigInput) =>
    call<ServerConfig>('rmq_save_quick_config', { input }),
  rmqDetect: (serverId: number) => call<RmqDetectionResult>('rmq_detect', { serverId }),
  rmqTestConnection: (
    serverId: number,
    rmqUrl: string,
    viaSshTunnel: boolean,
    username: string,
    password?: string | null
  ) =>
    call<RmqTestResult>('rmq_test_connection', {
      serverId,
      rmqUrl,
      viaSshTunnel,
      username,
      password: password ?? null,
    }),
  rmqServiceAction: (serverId: number, action: 'start' | 'stop' | 'restart') =>
    call<CommandExecResult>('rmq_service_action', { serverId, action }),
  rmqLogs: (serverId: number, lines = 200, filter = '') =>
    call<string>('rmq_logs', { serverId, lines, filter }),
  rmqEnableManagement: (serverId: number) =>
    call<string>('rmq_enable_management', { serverId }),
  rmqDiagnostics: (serverId: number) => call<CommandExecResult>('rmq_diagnostics', { serverId }),
  rmqOverview: (serverId: number) => call<RmqOverviewResult>('rmq_overview', { serverId }),
  rmqExportDefinitions: (serverId: number) => call<string>('rmq_export_definitions', { serverId }),
  rmqListQueues: (serverId: number, vhost = '') =>
    call<RmqQueueItem[]>('rmq_list_queues', { serverId, vhost }),
  rmqCliListQueues: (serverId: number, vhost = '/') =>
    call<RmqQueueItem[]>('rmq_cli_list_queues', { serverId, vhost }),
  rmqCreateQueue: (input: RmqCreateQueueInput) =>
    call<string>('rmq_create_queue', { input }),
  rmqPeekQueue: (serverId: number, vhost: string, queue: string, count = 5) =>
    call<RmqPeekMessage[]>('rmq_peek_queue', { serverId, vhost, queue, count }),
  rmqPublishMessage: (input: RmqPublishInput) =>
    call<boolean>('rmq_publish_message', { input }),
  rmqPurgeQueue: (serverId: number, vhost: string, queue: string) =>
    call<string>('rmq_purge_queue', { serverId, vhost, queue }),
  rmqDeleteQueue: (serverId: number, vhost: string, queue: string) =>
    call<string>('rmq_delete_queue', { serverId, vhost, queue }),
  rmqListExchanges: (serverId: number, vhost = '') =>
    call<RmqExchangeItem[]>('rmq_list_exchanges', { serverId, vhost }),
  rmqCreateExchange: (input: RmqCreateExchangeInput) =>
    call<string>('rmq_create_exchange', { input }),
  rmqDeleteExchange: (serverId: number, vhost: string, exchange: string) =>
    call<string>('rmq_delete_exchange', { serverId, vhost, exchange }),
  rmqListBindings: (serverId: number, vhost = '') =>
    call<RmqBindingItem[]>('rmq_list_bindings', { serverId, vhost }),
  rmqCreateBinding: (input: RmqCreateBindingInput) =>
    call<string>('rmq_create_binding', { input }),
  rmqDeleteBinding: (
    serverId: number,
    vhost: string,
    exchange: string,
    destination: string,
    destinationType: string,
    propertiesKey: string
  ) =>
    call<string>('rmq_delete_binding', {
      serverId,
      vhost,
      exchange,
      destination,
      destinationType,
      propertiesKey,
    }),
  rmqListConnections: (serverId: number) =>
    call<RmqConnectionItem[]>('rmq_list_connections', { serverId }),
  rmqCloseConnection: (serverId: number, connName: string) =>
    call<string>('rmq_close_connection', { serverId, connName }),
  rmqListVhosts: (serverId: number) => call<RmqVhostItem[]>('rmq_list_vhosts', { serverId }),
  rmqCreateVhost: (serverId: number, name: string, description: string) =>
    call<string>('rmq_create_vhost', { serverId, name, description }),
  rmqDeleteVhost: (serverId: number, name: string) =>
    call<string>('rmq_delete_vhost', { serverId, name }),
  rmqListUsers: (serverId: number) => call<RmqUserItem[]>('rmq_list_users', { serverId }),
  rmqCliListUsers: (serverId: number) => call<RmqUserItem[]>('rmq_cli_list_users', { serverId }),
  rmqUpsertUser: (input: RmqUpsertUserInput, useCli: boolean) =>
    call<string>('rmq_upsert_user', { input, useCli }),
  rmqCliChangePassword: (serverId: number, username: string, newPassword: string) =>
    call<string>('rmq_cli_change_password', { serverId, username, newPassword }),
  rmqDeleteUser: (serverId: number, username: string) =>
    call<string>('rmq_delete_user', { serverId, username }),
  rmqListPermissions: (serverId: number) =>
    call<RmqPermissionItem[]>('rmq_list_permissions', { serverId }),
  rmqSetPermission: (input: RmqSetPermissionInput) =>
    call<string>('rmq_set_permission', { input }),
  rmqListBackups: (serverId: number, backupDir?: string | null) =>
    call<RmqBackupListResult>('rmq_list_backups', { serverId, backupDir: backupDir ?? null }),
  rmqCreateBackup: (serverId: number, backupDir?: string | null) =>
    call<RmqBackupItem>('rmq_create_backup', { serverId, backupDir: backupDir ?? null }),
  rmqDeleteBackup: (serverId: number, filename: string, backupDir?: string | null) =>
    call<string>('rmq_delete_backup', { serverId, backupDir: backupDir ?? null, filename }),

  // SSH 密钥管理
  sshKeyList: () => call<SshKeyItem[]>('ssh_key_list'),
  sshKeyGenerate: (input: SshKeyGenerateInput) =>
    call<SshKeyItem>('ssh_key_generate', { input }),
  sshKeyImport: (input: SshKeyImportInput) => call<SshKeyItem>('ssh_key_import', { input }),
  sshKeyScanLocal: () => call<LocalSshKeyCandidate[]>('ssh_key_scan_local'),
  sshKeyUpdate: (input: SshKeyUpdateInput) => call<SshKeyItem>('ssh_key_update', { input }),
  sshKeyChangePassphrase: (input: SshKeyChangePassphraseInput) =>
    call<SshKeyItem>('ssh_key_change_passphrase', { input }),
  sshKeyVerifyPassphrase: (keyId: number, passphrase?: string | null) =>
    call<boolean>('ssh_key_verify_passphrase', { keyId, passphrase: passphrase ?? null }),
  sshKeyExportPrivate: (keyId: number, destPath: string, includePublicFile: boolean) =>
    call<string>('ssh_key_export_private', { keyId, destPath, includePublicFile }),
  sshKeyDelete: (keyId: number, unbindServers: boolean) =>
    call<number[]>('ssh_key_delete', { keyId, unbindServers }),
  sshKeyDeployToServers: (input: SshKeyDeployInput) =>
    call<SshKeyDeployServerResult[]>('ssh_key_deploy_to_servers', { input }),
  sshKeyListRemoteUsers: (serverId: number) =>
    call<RemoteUserInfo[]>('ssh_key_list_remote_users', { serverId }),
  sshKeyListRemoteAuthorized: (serverId: number, username = '') =>
    call<RemoteAuthorizedKeysResult>('ssh_key_list_remote_authorized', { serverId, username }),
  sshKeyAddRemoteAuthorized: (
    serverId: number,
    username: string,
    publicKey: string,
    options = ''
  ) =>
    call<[boolean, string]>('ssh_key_add_remote_authorized', {
      serverId,
      username,
      publicKey,
      options,
    }),
  sshKeyRemoveRemoteAuthorized: (
    serverId: number,
    username: string,
    lineNo: number,
    expectedFingerprint: string
  ) =>
    call<string>('ssh_key_remove_remote_authorized', {
      serverId,
      username,
      lineNo,
      expectedFingerprint,
    }),
  sshKeyFixRemotePerms: (serverId: number, username = '') =>
    call<string>('ssh_key_fix_remote_perms', { serverId, username }),
  sshKeyInspectSshd: (serverId: number) =>
    call<SshdSecurityStatus>('ssh_key_inspect_sshd', { serverId }),
  sshKeyUpdateSshdPolicy: (input: SshdPolicyUpdateInput) =>
    call<SshdPolicyUpdateResult>('ssh_key_update_sshd_policy', { input }),
  sshKeyListRemoteKeypairs: (serverId: number, username = '') =>
    call<RemoteKeyPairsResult>('ssh_key_list_remote_keypairs', { serverId, username }),
  sshKeyGenerateRemoteKeypair: (input: RemoteKeyGenerateInput) =>
    call<RemoteKeyPairItem>('ssh_key_generate_remote_keypair', { input }),
  sshKeyImportRemoteKeypair: (input: ImportRemoteKeyInput) =>
    call<SshKeyItem>('ssh_key_import_remote_keypair', { input }),
  sshKeyDeleteRemoteKeypair: (
    serverId: number,
    username: string,
    filename: string,
    deletePublic: boolean
  ) =>
    call<string>('ssh_key_delete_remote_keypair', {
      serverId,
      username,
      filename,
      deletePublic,
    }),
  sshKeyFixRemoteKeypairPerm: (serverId: number, username: string, filename: string) =>
    call<string>('ssh_key_fix_remote_keypair_perm', { serverId, username, filename }),
  sshKeyImportLegacyServerKeys: () =>
    call<ImportLegacyServerKeysResult>('ssh_key_import_legacy_server_keys'),

  // 检查更新（GitHub Releases 单源，后端会话制 apply）
  getAppVersion: () => call<string>('get_app_version'),
  checkForUpdates: () => call<UpdateCheckResult>('check_for_updates'),
  downloadUpdate: (req: DownloadUpdateRequest) =>
    call<DownloadedUpdateInfo>('download_update', { req }),
  cancelUpdateDownload: () => call<void>('cancel_update_download'),
  applyUpdateAndRestart: (sessionId: string) =>
    call<void>('apply_update_and_restart', { req: { sessionId } }),
}

export interface UpdateAssetInfo {
  name: string
  size: number
  sha256?: string | null
  downloadUrl: string
  kind: 'portable_exe' | 'installer'
}

export interface UpdateCheckResult {
  currentVersion: string
  latestVersion: string
  tagName: string
  releaseName: string
  notes: string
  publishedAt?: string | null
  htmlUrl?: string | null
  hasUpdate: boolean
  canHotSwap: boolean
  writableReason?: string | null
  preferredAsset?: UpdateAssetInfo | null
  fallbackInstaller?: UpdateAssetInfo | null
  sha256sumsUrl?: string | null
  isDevBuild: boolean
}

export interface DownloadUpdateRequest {
  targetVersion: string
  assetName: string
  assetKind: string
  downloadUrl: string
  expectedSha256?: string | null
  sha256sumsUrl: string
  expectedSize: number
}

export interface DownloadedUpdateInfo {
  sessionId: string
  targetVersion: string
  assetName: string
  assetKind: string
  sha256: string
  size: number
}

export interface UpdateProgressEvent {
  stage: 'fetching_sums' | 'downloading' | 'verifying' | 'ready'
  downloaded: number
  total: number
  percent: number
  speedBps: number
}

export async function subscribeUpdateProgress(
  onProgress: (p: UpdateProgressEvent) => void
): Promise<UnlistenFn | null> {
  if (!isTauriEnv()) return null
  return listen<UpdateProgressEvent>('update://progress', (e) => onProgress(e.payload))
}

export interface SshKeyItem {
  id: number
  name: string
  groupName: string
  remark: string
  storageMode: 'vault' | 'file'
  algorithm: string
  keyBits: number
  fingerprint: string
  publicKey: string
  comment: string
  filePath: string
  hasPassphrase: boolean
  hasSavedPassphrase: boolean
  boundServerIds: number[]
  boundServerNames: string[]
  createdAt: number
  updatedAt: number
}

export interface SshKeyGenerateInput {
  name: string
  groupName: string
  remark: string
  algorithm: 'ed25519' | 'rsa-2048' | 'rsa-4096' | 'ecdsa-p256' | 'ecdsa-p384'
  comment: string
  passphrase?: string | null
  rememberPassphrase: boolean
  saveToLocalSsh: boolean
  localFilename: string
}

export interface SshKeyImportInput {
  name: string
  groupName: string
  remark: string
  storageMode: 'vault' | 'file'
  filePath: string
  privateKeyPem: string
  passphrase?: string | null
  rememberPassphrase: boolean
}

export interface SshKeyUpdateInput {
  id: number
  name: string
  groupName: string
  remark: string
  filePath?: string | null
  passphrase?: string | null
  rememberPassphrase: boolean
  clearSavedPassphrase: boolean
}

export interface SshKeyChangePassphraseInput {
  id: number
  oldPassphrase?: string | null
  newPassphrase?: string | null
  rememberPassphrase: boolean
}

export interface LocalSshKeyCandidate {
  filename: string
  filePath: string
  pubPath: string
  algorithm: string
  keyBits: number
  fingerprint: string
  comment: string
  isEncrypted: boolean
  alreadyImported: boolean
  existingKeyName: string
  parseError: string
}

export interface SshKeyDeployInput {
  keyId: number
  serverIds: number[]
  remoteUser: string
  options: string
  switchAuthAfterVerify: boolean
}

export interface SshKeyDeployServerResult {
  serverId: number
  serverName: string
  remoteUser: string
  ok: boolean
  alreadyPresent: boolean
  switchedAuth: boolean
  verified: boolean
  message: string
}

export interface RemoteAuthorizedKeyItem {
  lineNo: number
  rawLine: string
  options: string
  algorithm: string
  keyBits: number
  fingerprint: string
  comment: string
  publicKey: string
  valid: boolean
  matchedLocalKeyId: number | null
  matchedLocalKeyName: string
  isCurrentServerKey: boolean
}

export interface RemoteAuthorizedKeysResult {
  serverId: number
  username: string
  loginUser: string
  homeDir: string
  sshDir: string
  authKeysPath: string
  sshDirMode: string
  sshDirOwner: string
  authKeysMode: string
  authKeysOwner: string
  permsOk: boolean
  permsWarning: string
  items: RemoteAuthorizedKeyItem[]
  totalLines: number
}

export interface RemoteUserInfo {
  username: string
  homeDir: string
  isLoginUser: boolean
  hasAuthorizedKeys: boolean
}

export interface SshdSecurityItem {
  level: 'ok' | 'warn' | 'danger'
  title: string
  detail: string
}

export interface SshdSecurityStatus {
  serverId: number
  source: string
  canEdit: boolean
  editBlockReason: string
  port: string
  pubkeyAuthentication: string
  passwordAuthentication: string
  permitRootLogin: string
  authorizedKeysFile: string
  maxAuthTries: string
  allowTcpForwarding: string
  x11Forwarding: string
  usesDropinDir: boolean
  authorizedKeysCount: number
  serverUsingKeyAuth: boolean
  findings: SshdSecurityItem[]
}

export interface SshdPolicyUpdateInput {
  serverId: number
  pubkeyAuthentication?: boolean | null
  passwordAuthentication?: boolean | null
  permitRootLogin?: 'yes' | 'prohibit-password' | 'no' | null
}

export interface SshdPolicyUpdateResult {
  ok: boolean
  message: string
  configPath: string
  backupPath: string
  reloaded: boolean
  sshdTestOutput: string
}

export interface RemoteKeyPairItem {
  name: string
  privatePath: string
  publicPath: string
  hasPrivate: boolean
  hasPublic: boolean
  privateMode: string
  publicMode: string
  owner: string
  algorithm: string
  keyBits: number
  fingerprint: string
  comment: string
  publicKey: string
  isEncrypted: boolean
  permsOk: boolean
  permsWarning: string
  matchedLocalKeyId: number | null
  matchedLocalKeyName: string
  parseError: string
}

export interface RemoteKeyPairsResult {
  serverId: number
  username: string
  loginUser: string
  homeDir: string
  sshDir: string
  sshDirMode: string
  sshDirOwner: string
  items: RemoteKeyPairItem[]
}

export interface RemoteKeyGenerateInput {
  serverId: number
  username: string
  filename: string
  algorithm: 'ed25519' | 'rsa-2048' | 'rsa-4096' | 'ecdsa-p256' | 'ecdsa-p384'
  comment: string
  passphrase?: string | null
}

export interface ImportRemoteKeyInput {
  serverId: number
  username: string
  filename: string
  name: string
  groupName: string
  remark: string
  passphrase?: string | null
  rememberPassphrase: boolean
}

export interface ImportLegacyServerKeysResult {
  importedCount: number
  boundCount: number
  skippedCount: number
  messages: string[]
}

export async function subscribeTransferProgress(
  onProgress: (p: TransferProgress) => void
): Promise<UnlistenFn | null> {
  if (!isTauriEnv()) return null
  return listen<TransferProgress>('file-transfer-progress', (e) => onProgress(e.payload))
}

export async function subscribeFileDrop(handlers: {
  onEnter?: (paths: string[]) => void
  onDrop: (paths: string[]) => void
  onLeave?: () => void
}): Promise<UnlistenFn | null> {
  if (!isTauriEnv()) return null
  return getCurrentWebview().onDragDropEvent((event) => {
    const payload = event.payload
    if (payload.type === 'enter') {
      handlers.onEnter?.(payload.paths)
    } else if (payload.type === 'drop') {
      handlers.onDrop(payload.paths)
    } else if (payload.type === 'leave') {
      handlers.onLeave?.()
    }
  })
}

export async function subscribeEvents(
  onMetric: (state: NodeRuntimeState) => void,
  onAlert: (ev: AlertEvent) => void
): Promise<UnlistenFn[]> {
  if (!isTauriEnv()) return []
  const u1 = await listen<NodeRuntimeState>('metric-update', (e) => onMetric(e.payload))
  const u2 = await listen<AlertEvent>('alert-event', (e) => onAlert(e.payload))
  return [u1, u2]
}

export async function subscribeTerminalEvents(
  onOutput: (ev: TermOutputEvent) => void,
  onClosed: (ev: TermClosedEvent) => void
): Promise<UnlistenFn[]> {
  if (!isTauriEnv()) return []
  const u1 = await listen<TermOutputEvent>('terminal-output', (e) => onOutput(e.payload))
  const u2 = await listen<TermClosedEvent>('terminal-closed', (e) => onClosed(e.payload))
  return [u1, u2]
}
