use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerConfig {
    pub id: i64,
    pub name: String,
    pub group_name: String,
    pub remark: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth_type: String, // "password" | "key"
    pub key_path: String,
    #[serde(default)]
    pub ssh_key_id: Option<i64>,
    #[serde(default)]
    pub ssh_key_name: String,
    pub remember_secret: bool,
    pub has_saved_secret: bool,
    pub connect_timeout_sec: u64,
    pub keepalive_sec: u64,
    pub poll_interval_sec: u64,
    pub max_backoff_sec: u64,
    pub auto_connect: bool,
    pub host_fingerprint: String,
    pub enabled: bool,
    pub os_info: String,
    pub has_docker: bool,
    pub bt_panel_url: String,
    pub bt_via_ssh_tunnel: bool,
    pub bt_api_enabled: bool,
    pub has_saved_bt_key: bool,
    pub gitea_enabled: bool,
    pub gitea_url: String,
    pub gitea_via_ssh_tunnel: bool,
    pub gitea_deploy_hint: String,
    pub has_saved_gitea_token: bool,
    pub rmq_enabled: bool,
    pub rmq_url: String,
    pub rmq_via_ssh_tunnel: bool,
    pub rmq_username: String,
    pub rmq_deploy_hint: String,
    pub has_saved_rmq_password: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerInput {
    pub id: Option<i64>,
    pub name: String,
    pub group_name: String,
    pub remark: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth_type: String,
    pub key_path: String,
    #[serde(default)]
    pub ssh_key_id: Option<i64>,
    pub secret: Option<String>, // 密码或私钥口令，None 表示修改时不改动已存凭据
    pub remember_secret: bool,
    pub connect_timeout_sec: u64,
    pub keepalive_sec: u64,
    pub poll_interval_sec: u64,
    pub max_backoff_sec: u64,
    pub auto_connect: bool,
    pub enabled: bool,
    #[serde(default)]
    pub bt_panel_url: String,
    #[serde(default = "default_true")]
    pub bt_via_ssh_tunnel: bool,
    #[serde(default)]
    pub bt_api_enabled: bool,
    #[serde(default)]
    pub bt_api_key: Option<String>,
    #[serde(default)]
    pub gitea_enabled: bool,
    #[serde(default)]
    pub gitea_url: String,
    #[serde(default = "default_true")]
    pub gitea_via_ssh_tunnel: bool,
    #[serde(default)]
    pub gitea_deploy_hint: String,
    #[serde(default)]
    pub gitea_token: Option<String>,
    #[serde(default)]
    pub rmq_enabled: bool,
    #[serde(default)]
    pub rmq_url: String,
    #[serde(default = "default_true")]
    pub rmq_via_ssh_tunnel: bool,
    #[serde(default)]
    pub rmq_username: String,
    #[serde(default)]
    pub rmq_deploy_hint: String,
    #[serde(default)]
    pub rmq_password: Option<String>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshTestResult {
    pub ok: bool,
    pub message: String,
    pub fingerprint: String,
    pub os_info: String,
    pub has_docker: bool,
    pub latency_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshConfigCandidate {
    pub alias: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub key_path: String,
    pub auth_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerExportBundle {
    pub version: u32,
    pub exported_at: i64,
    pub servers: Vec<ServerExportItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerExportItem {
    pub name: String,
    pub group_name: String,
    pub remark: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth_type: String,
    pub key_path: String,
    #[serde(default)]
    pub ssh_key_id: Option<i64>,
    pub connect_timeout_sec: u64,
    pub keepalive_sec: u64,
    pub poll_interval_sec: u64,
    pub max_backoff_sec: u64,
    pub auto_connect: bool,
    pub enabled: bool,
    #[serde(default)]
    pub bt_panel_url: String,
    #[serde(default = "default_true")]
    pub bt_via_ssh_tunnel: bool,
    #[serde(default)]
    pub bt_api_enabled: bool,
    #[serde(default)]
    pub gitea_enabled: bool,
    #[serde(default)]
    pub gitea_url: String,
    #[serde(default = "default_true")]
    pub gitea_via_ssh_tunnel: bool,
    #[serde(default)]
    pub gitea_deploy_hint: String,
    #[serde(default)]
    pub rmq_enabled: bool,
    #[serde(default)]
    pub rmq_url: String,
    #[serde(default = "default_true")]
    pub rmq_via_ssh_tunnel: bool,
    #[serde(default)]
    pub rmq_username: String,
    #[serde(default)]
    pub rmq_deploy_hint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskPartition {
    pub mount: String,
    pub filesystem: String,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub avail_bytes: u64,
    pub used_pct: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetricSample {
    pub id: i64,
    pub server_id: i64,
    pub ts: i64,
    pub online: bool,
    pub cpu_pct: f64,
    pub load_1m: f64,
    pub load_5m: f64,
    pub load_15m: f64,
    pub mem_used_bytes: u64,
    pub mem_total_bytes: u64,
    pub mem_pct: f64,
    pub swap_used_bytes: u64,
    pub swap_total_bytes: u64,
    pub disk_max_pct: f64,
    pub disks: Vec<DiskPartition>,
    pub net_rx_bps: u64,
    pub net_tx_bps: u64,
    pub uptime_sec: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeRuntimeState {
    pub server_id: i64,
    pub status: String, // "idle" | "connecting" | "online" | "retrying" | "auth_failed" | "fingerprint_mismatch" | "disabled"
    pub last_error: String,
    pub consecutive_failures: u32,
    pub next_retry_at: Option<i64>,
    pub latest_sample: Option<MetricSample>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlertRule {
    pub id: i64,
    pub server_id: Option<i64>,
    pub name: String,
    pub metric_type: String, // "cpu" | "mem" | "disk" | "offline"
    pub threshold: f64,
    pub consecutive_hits: u32,
    pub cooldown_sec: u64,
    pub channel_ids: Vec<i64>,
    pub notify_recovery: bool,
    pub auto_heal_enabled: bool,
    pub auto_heal_cmd: String,
    pub enabled: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlertRuleInput {
    pub id: Option<i64>,
    pub server_id: Option<i64>,
    pub name: String,
    pub metric_type: String,
    pub threshold: f64,
    pub consecutive_hits: u32,
    pub cooldown_sec: u64,
    pub channel_ids: Vec<i64>,
    pub notify_recovery: bool,
    pub auto_heal_enabled: bool,
    pub auto_heal_cmd: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlertChannel {
    pub id: i64,
    pub name: String,
    pub channel_type: String, // "desktop" | "feishu" | "wecom" | "serverchan" | "webhook" | "smtp"
    pub config: serde_json::Value,
    pub has_secret: bool,
    pub enabled: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlertChannelInput {
    pub id: Option<i64>,
    pub name: String,
    pub channel_type: String,
    pub config: serde_json::Value,
    pub secret: Option<String>, // webhook sign secret / SMTP password / sendkey
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlertEvent {
    pub id: i64,
    pub rule_id: i64,
    pub server_id: i64,
    pub server_name: String,
    pub rule_name: String,
    pub state: String, // "firing" | "resolved"
    pub metric_type: String,
    pub metric_value: f64,
    pub threshold: f64,
    pub message: String,
    pub notified_status: String,
    pub auto_heal_output: String,
    pub triggered_at: i64,
    pub resolved_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemdService {
    pub unit: String,
    pub load: String,
    pub active: String,
    pub sub: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DockerContainer {
    pub id: String,
    pub name: String,
    pub image: String,
    pub state: String,
    pub status: String,
    pub ports: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DockerListResult {
    pub docker_available: bool,
    pub containers: Vec<DockerContainer>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickCommand {
    pub id: i64,
    pub name: String,
    pub category: String,
    pub command: String,
    pub require_confirm: bool,
    pub is_builtin: bool,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickCommandInput {
    pub id: Option<i64>,
    pub name: String,
    pub category: String,
    pub command: String,
    pub require_confirm: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandExecResult {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpsAuditLog {
    pub id: i64,
    pub server_id: i64,
    pub server_name: String,
    pub source: String,
    pub command: String,
    pub exit_code: i32,
    pub output_preview: String,
    pub executed_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFileEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub size: u64,
    pub permissions: String,
    pub mode_octal: String,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    pub mtime: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileListResult {
    pub current_path: String,
    pub entries: Vec<RemoteFileEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferProgress {
    pub task_id: String,
    pub server_id: i64,
    pub direction: String, // "upload" | "download"
    pub file_name: String,
    pub remote_path: String,
    pub local_path: String,
    pub transferred_bytes: u64,
    pub total_bytes: u64,
    pub status: String, // "running" | "done" | "skipped" | "error"
    pub error: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchOpItemResult {
    pub source: String,
    pub target: String,
    pub ok: bool,
    pub skipped: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListeningPort {
    pub protocol: String,
    pub port: u16,
    pub address: String,
    pub process_name: String,
    pub pid: Option<u32>,
    pub is_public: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BaotaFirewallRule {
    pub id: String,
    pub port: String,
    pub protocol: String,
    pub strategy: String,
    pub family: String,
    pub address: String,
    pub chain: String,
    pub remark: String,
    pub addtime: String,
    pub api_flavor: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortOverviewItem {
    pub key: String,
    pub port_spec: String,
    pub protocol: String,
    pub status: String, // "listening_open" | "listening_closed" | "listening_local" | "open_unused"
    pub listening_addresses: Vec<String>,
    pub process_name: String,
    pub pid: Option<u32>,
    pub bt_rule_id: Option<String>,
    pub bt_rule_ids: Vec<String>,
    pub families: Vec<String>,
    pub bt_remark: String,
    pub bt_api_flavor: String,
    pub protected: bool,
    pub protected_reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortOverviewResult {
    pub server_id: i64,
    pub bt_configured: bool,
    pub bt_connected: bool,
    pub bt_error: String,
    pub bt_api_flavor: String,
    pub ssh_port: u16,
    pub bt_port: Option<u16>,
    pub os_firewall_hint: String,
    pub items: Vec<PortOverviewItem>,
    pub bt_rules: Vec<BaotaFirewallRule>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BaotaTestResult {
    pub ok: bool,
    pub message: String,
    pub api_flavor: String,
    pub rules_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TermOpenResult {
    pub session_id: String,
    pub server_id: i64,
    pub server_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TermOutputEvent {
    pub session_id: String,
    pub data_b64: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TermClosedEvent {
    pub session_id: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DockerDiskUsage {
    pub type_name: String,
    pub total_count: String,
    pub active: String,
    pub size: String,
    pub reclaimable: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DockerOverview {
    pub available: bool,
    pub error: String,
    pub server_version: String,
    pub compose_version: String,
    pub containers_total: u32,
    pub containers_running: u32,
    pub containers_paused: u32,
    pub containers_stopped: u32,
    pub images: u32,
    pub disk: Vec<DockerDiskUsage>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DockerContainerInfo {
    pub id: String,
    pub name: String,
    pub image: String,
    pub command: String,
    pub created_at: String,
    pub running_for: String,
    pub state: String,
    pub status: String,
    pub ports: String,
    pub networks: String,
    pub mounts: String,
    pub compose_project: String,
    pub compose_service: String,
    pub cpu_pct: Option<f64>,
    pub mem_usage: String,
    pub mem_pct: Option<f64>,
    pub net_io: String,
    pub block_io: String,
    pub pids: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DockerImageInfo {
    pub id: String,
    pub repository: String,
    pub tag: String,
    pub size: String,
    pub created_since: String,
    pub created_at: String,
    pub in_use: bool,
    pub dangling: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DockerComposeProject {
    pub name: String,
    pub status: String,
    pub config_files: Vec<String>,
    pub working_dir: String,
    pub running: u32,
    pub total: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DockerNetworkInfo {
    pub id: String,
    pub name: String,
    pub driver: String,
    pub scope: String,
    pub created_at: String,
    pub builtin: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DockerVolumeInfo {
    pub name: String,
    pub driver: String,
    pub mountpoint: String,
    pub in_use: bool,
    pub anonymous: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BtDbServerLocation {
    pub sid: String,
    pub name: String,
    pub db_host: String,
    pub db_port: String,
    pub kind: String, // "local" | "docker" | "remote"
    pub container_name: String,
    pub ps: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BtDatabaseItem {
    pub id: String,
    pub sid: String,
    pub name: String,
    pub username: String,
    pub password: String,
    pub accept: String,
    pub backup_count: u32,
    pub location: String,
    pub container_name: String,
    pub ps: String,
    pub addtime: String,
    pub db_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BtDatabaseListResult {
    pub server_id: i64,
    pub db_type: String,
    pub bt_configured: bool,
    pub bt_connected: bool,
    pub bt_error: String,
    pub api_flavor: String,
    pub items: Vec<BtDatabaseItem>,
    pub locations: Vec<BtDbServerLocation>,
    #[serde(default)]
    pub docker_mysql_containers: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BtDatabaseBackupItem {
    pub id: String,
    pub name: String,
    pub filename: String,
    pub size: u64,
    pub size_text: String,
    pub addtime: String,
    pub ps: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BtDatabaseTableInfo {
    pub table_name: String,
    pub engine: String,
    pub rows_count: u64,
    pub data_size: String,
    pub collation: String,
    pub comment: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BtDatabaseToolInfo {
    pub db_name: String,
    pub data_size: String,
    pub tables: Vec<BtDatabaseTableInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BtDatabaseAccessInfo {
    pub db_name: String,
    pub accept: String,
    pub mode: String, // "local" | "any" | "custom"
    pub custom_ip: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BtAddDatabaseInput {
    pub server_id: i64,
    pub name: String,
    pub username: String,
    pub password: String,
    pub coding: String,
    pub access_mode: String, // "local" | "any" | "custom"
    pub custom_ip: String,
    pub sid: String,
    pub ps: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GiteaIniEntry {
    pub section: String,
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GiteaConfigSummary {
    pub root_url: String,
    pub domain: String,
    pub http_port: String,
    pub ssh_port: String,
    pub db_type: String,
    pub disable_registration: String,
    pub lfs_enabled: String,
    pub run_user: String,
    pub repo_root: String,
    pub app_data_path: String,
    pub extra_safe_entries: Vec<GiteaIniEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GiteaDetectionResult {
    pub detected: bool,
    pub deploy_mode: String, // "docker" | "systemd" | "none"
    pub running: bool,
    pub status_text: String,
    pub version: String,
    pub container_id: String,
    pub container_name: String,
    pub container_image: String,
    pub compose_project: String,
    pub compose_workdir: String,
    pub service_unit: String,
    pub binary_path: String,
    pub run_user: String,
    pub app_ini_path: String,
    pub host_data_dir: String,
    pub repo_dir: String,
    pub repo_disk_usage: String,
    pub http_port: u16,
    pub suggested_url: String,
    pub config: GiteaConfigSummary,
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GiteaTestResult {
    pub ok: bool,
    pub message: String,
    pub version: String,
    pub username: String,
    pub full_name: String,
    pub email: String,
    pub is_admin: bool,
    pub latency_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GiteaRepoItem {
    pub id: i64,
    pub owner: String,
    pub name: String,
    pub full_name: String,
    pub description: String,
    pub private: bool,
    pub fork: bool,
    pub mirror: bool,
    pub archived: bool,
    pub empty: bool,
    pub default_branch: String,
    pub size_kb: u64,
    pub stars_count: u64,
    pub forks_count: u64,
    pub open_issues_count: u64,
    pub html_url: String,
    pub clone_url: String,
    pub ssh_url: String,
    pub updated_at: String,
    #[serde(default)]
    pub relation: String,
    #[serde(default)]
    pub can_admin: bool,
    #[serde(default)]
    pub can_push: bool,
    #[serde(default)]
    pub can_pull: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GiteaCreateRepoInput {
    pub server_id: i64,
    pub owner_org: String,
    pub name: String,
    pub description: String,
    pub private: bool,
    pub auto_init: bool,
    pub default_branch: String,
    pub gitignores: String,
    pub license: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GiteaUpdateRepoInput {
    pub server_id: i64,
    pub owner: String,
    pub repo: String,
    pub description: Option<String>,
    pub private: Option<bool>,
    pub archived: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GiteaUserItem {
    pub id: i64,
    pub login: String,
    pub full_name: String,
    pub email: String,
    pub is_admin: bool,
    pub active: bool,
    pub prohibit_login: bool,
    pub restricted: bool,
    pub last_login: String,
    pub created: String,
    pub source: String, // "api" | "cli"
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GiteaCreateUserInput {
    pub server_id: i64,
    pub username: String,
    pub email: String,
    pub password: String,
    pub full_name: String,
    pub is_admin: bool,
    pub must_change_password: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GiteaUpdateUserInput {
    pub server_id: i64,
    pub username: String,
    pub email: Option<String>,
    pub password: Option<String>,
    pub active: Option<bool>,
    pub is_admin: Option<bool>,
    pub prohibit_login: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GiteaOrgItem {
    pub id: i64,
    pub username: String,
    pub full_name: String,
    pub description: String,
    pub visibility: String,
    pub website: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GiteaCronTask {
    pub name: String,
    pub schedule: String,
    pub next: String,
    pub prev: String,
    pub exec_times: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GiteaBackupItem {
    pub filename: String,
    pub full_path: String,
    pub size_bytes: u64,
    pub mtime: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GiteaBackupListResult {
    pub backup_dir: String,
    pub items: Vec<GiteaBackupItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GiteaQuickConfigInput {
    pub server_id: i64,
    pub gitea_enabled: bool,
    pub gitea_url: String,
    pub gitea_via_ssh_tunnel: bool,
    pub gitea_deploy_hint: String,
    pub gitea_token: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GiteaAccount {
    pub id: i64,
    pub server_id: i64,
    pub label: String,
    pub username: String,
    pub full_name: String,
    pub email: String,
    pub is_admin: bool,
    pub is_active: bool,
    pub has_token: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GiteaSaveAccountInput {
    pub id: Option<i64>,
    pub server_id: i64,
    pub label: String,
    pub token: Option<String>,
    pub set_active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RmqDetectionResult {
    pub detected: bool,
    pub deploy_mode: String, // "docker" | "systemd" | "none"
    pub running: bool,
    pub status_text: String,
    pub version: String,
    pub erlang_version: String,
    pub node_name: String,
    pub container_id: String,
    pub container_name: String,
    pub container_image: String,
    pub compose_project: String,
    pub compose_workdir: String,
    pub service_unit: String,
    pub host_data_dir: String,
    pub data_disk_usage: String,
    pub amqp_port: u16,
    pub mgmt_port: u16,
    pub management_enabled: bool,
    pub suggested_url: String,
    pub suggested_username: String,
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RmqTestResult {
    pub ok: bool,
    pub message: String,
    pub version: String,
    pub erlang_version: String,
    pub cluster_name: String,
    pub username: String,
    pub tags: Vec<String>,
    pub latency_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RmqNodeInfo {
    pub name: String,
    pub running: bool,
    pub node_type: String,
    pub mem_used: u64,
    pub mem_limit: u64,
    pub mem_alarm: bool,
    pub disk_free: u64,
    pub disk_free_limit: u64,
    pub disk_free_alarm: bool,
    pub fd_used: u64,
    pub fd_total: u64,
    pub sockets_used: u64,
    pub sockets_total: u64,
    pub proc_used: u64,
    pub proc_total: u64,
    pub uptime_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RmqOverviewResult {
    pub cluster_name: String,
    pub rabbitmq_version: String,
    pub erlang_version: String,
    pub node: String,
    pub messages_total: u64,
    pub messages_ready: u64,
    pub messages_unacknowledged: u64,
    pub publish_rate: f64,
    pub deliver_rate: f64,
    pub ack_rate: f64,
    pub connections_count: u64,
    pub channels_count: u64,
    pub queues_count: u64,
    pub exchanges_count: u64,
    pub consumers_count: u64,
    pub nodes: Vec<RmqNodeInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RmqQueueItem {
    pub name: String,
    pub vhost: String,
    pub queue_type: String,
    pub state: String,
    pub durable: bool,
    pub auto_delete: bool,
    pub messages: u64,
    pub messages_ready: u64,
    pub messages_unacknowledged: u64,
    pub consumers: u64,
    pub memory: u64,
    pub publish_rate: f64,
    pub deliver_rate: f64,
    pub source: String, // "api" | "cli"
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RmqCreateQueueInput {
    pub server_id: i64,
    pub vhost: String,
    pub name: String,
    pub queue_type: String, // "classic" | "quorum" | "stream"
    pub durable: bool,
    pub auto_delete: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RmqPeekMessage {
    pub payload: String,
    pub payload_encoding: String,
    pub payload_bytes: u64,
    pub exchange: String,
    pub routing_key: String,
    pub redelivered: bool,
    pub message_count: u64,
    pub content_type: String,
    pub message_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RmqPublishInput {
    pub server_id: i64,
    pub vhost: String,
    pub exchange: String,
    pub routing_key: String,
    pub payload: String,
    pub delivery_mode: u8, // 1=non-persistent, 2=persistent
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RmqExchangeItem {
    pub name: String,
    pub vhost: String,
    pub exchange_type: String,
    pub durable: bool,
    pub auto_delete: bool,
    pub internal: bool,
    pub publish_in_rate: f64,
    pub publish_out_rate: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RmqCreateExchangeInput {
    pub server_id: i64,
    pub vhost: String,
    pub name: String,
    pub exchange_type: String, // "direct" | "topic" | "fanout" | "headers"
    pub durable: bool,
    pub auto_delete: bool,
    pub internal: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RmqBindingItem {
    pub source: String,
    pub vhost: String,
    pub destination: String,
    pub destination_type: String, // "queue" | "exchange"
    pub routing_key: String,
    pub properties_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RmqCreateBindingInput {
    pub server_id: i64,
    pub vhost: String,
    pub exchange: String,
    pub destination: String,
    pub destination_type: String, // "queue" | "exchange"
    pub routing_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RmqConnectionItem {
    pub name: String,
    pub vhost: String,
    pub user: String,
    pub state: String,
    pub client_addr: String,
    pub client_port: u16,
    pub channels: u64,
    pub recv_oct: u64,
    pub send_oct: u64,
    pub connected_at: i64,
    pub client_product: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RmqVhostItem {
    pub name: String,
    pub description: String,
    pub default_queue_type: String,
    pub tracing: bool,
    pub messages: u64,
    pub messages_ready: u64,
    pub messages_unacknowledged: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RmqUserItem {
    pub name: String,
    pub tags: Vec<String>,
    pub source: String, // "api" | "cli"
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RmqUpsertUserInput {
    pub server_id: i64,
    pub username: String,
    pub password: String,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RmqPermissionItem {
    pub user: String,
    pub vhost: String,
    pub configure: String,
    pub write: String,
    pub read: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RmqSetPermissionInput {
    pub server_id: i64,
    pub vhost: String,
    pub username: String,
    pub configure: String,
    pub write: String,
    pub read: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RmqBackupItem {
    pub filename: String,
    pub full_path: String,
    pub size_bytes: u64,
    pub mtime: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RmqBackupListResult {
    pub backup_dir: String,
    pub items: Vec<RmqBackupItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RmqQuickConfigInput {
    pub server_id: i64,
    pub rmq_enabled: bool,
    pub rmq_url: String,
    pub rmq_via_ssh_tunnel: bool,
    pub rmq_username: String,
    pub rmq_deploy_hint: String,
    pub rmq_password: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GiteaHttpsStatus {
    pub domain: String,
    pub port80_owner: String,
    pub port443_owner: String,
    pub nginx_detected: bool,
    pub nginx_bin: String,
    pub nginx_version: String,
    pub nginx_vhost_dir: String,
    pub nginx_conf_path: String,
    pub nginx_conf_exists: bool,
    pub acme_installed: bool,
    pub acme_bin: String,
    pub cert_exists: bool,
    pub cert_path: String,
    pub cert_issuer: String,
    pub cert_subject: String,
    pub cert_not_before: String,
    pub cert_not_after: String,
    pub days_remaining: Option<i64>,
    pub gitea_http_port: u16,
    pub gitea_root_url: String,
    pub gitea_app_ini_path: String,
    pub dns_resolved_ips: String,
    pub pending_ip_backup: String,
    pub upstream_probe: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GiteaHttpsSetupInput {
    pub server_id: i64,
    pub domain: String,
    pub email: String,
    pub upstream_port: u16,
    pub client_max_body_mb: u32,
    pub update_gitea_ini: bool,
    pub force_renew: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GiteaHttpsSetupResult {
    pub ok: bool,
    pub error: String,
    pub domain: String,
    pub https_url: String,
    pub nginx_conf_path: String,
    pub cert_path: String,
    pub cert_not_after: String,
    pub days_remaining: Option<i64>,
    pub gitea_ini_updated: bool,
    pub gitea_restarted: bool,
    pub logs: String,
}

// ───────────────────────── SSH 密钥管理模块模型 ─────────────────────────

/// 数据库内部记录（含加密私钥密文，禁止直接序列化返回前端）。
#[derive(Debug, Clone)]
pub struct SshKeyRecord {
    pub id: i64,
    pub name: String,
    pub group_name: String,
    pub remark: String,
    pub storage_mode: String, // "vault" | "file"
    pub algorithm: String,    // "ed25519" | "rsa" | "ecdsa-p256" | "ecdsa-p384" | ...
    pub key_bits: u32,
    pub fingerprint: String,
    pub public_key: String,
    pub comment: String,
    pub file_path: String,
    pub private_key_enc: String,
    pub has_passphrase: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

/// 返回前端的安全密钥条目（绝不包含私钥明文、密文或口令）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshKeyItem {
    pub id: i64,
    pub name: String,
    pub group_name: String,
    pub remark: String,
    pub storage_mode: String,
    pub algorithm: String,
    pub key_bits: u32,
    pub fingerprint: String,
    pub public_key: String,
    pub comment: String,
    pub file_path: String,
    pub has_passphrase: bool,
    pub has_saved_passphrase: bool,
    pub bound_server_ids: Vec<i64>,
    pub bound_server_names: Vec<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshKeyGenerateInput {
    pub name: String,
    #[serde(default)]
    pub group_name: String,
    #[serde(default)]
    pub remark: String,
    pub algorithm: String, // "ed25519" | "rsa-2048" | "rsa-4096" | "ecdsa-p256" | "ecdsa-p384"
    #[serde(default)]
    pub comment: String,
    #[serde(default)]
    pub passphrase: Option<String>,
    #[serde(default = "default_true")]
    pub remember_passphrase: bool,
    #[serde(default)]
    pub save_to_local_ssh: bool,
    #[serde(default)]
    pub local_filename: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshKeyImportInput {
    pub name: String,
    #[serde(default)]
    pub group_name: String,
    #[serde(default)]
    pub remark: String,
    pub storage_mode: String, // "vault" | "file"
    #[serde(default)]
    pub file_path: String,
    #[serde(default)]
    pub private_key_pem: String,
    #[serde(default)]
    pub passphrase: Option<String>,
    #[serde(default = "default_true")]
    pub remember_passphrase: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshKeyUpdateInput {
    pub id: i64,
    pub name: String,
    #[serde(default)]
    pub group_name: String,
    #[serde(default)]
    pub remark: String,
    #[serde(default)]
    pub file_path: Option<String>,
    #[serde(default)]
    pub passphrase: Option<String>,
    #[serde(default = "default_true")]
    pub remember_passphrase: bool,
    #[serde(default)]
    pub clear_saved_passphrase: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshKeyChangePassphraseInput {
    pub id: i64,
    #[serde(default)]
    pub old_passphrase: Option<String>,
    #[serde(default)]
    pub new_passphrase: Option<String>,
    #[serde(default = "default_true")]
    pub remember_passphrase: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalSshKeyCandidate {
    pub filename: String,
    pub file_path: String,
    pub pub_path: String,
    pub algorithm: String,
    pub key_bits: u32,
    pub fingerprint: String,
    pub comment: String,
    pub is_encrypted: bool,
    pub already_imported: bool,
    pub existing_key_name: String,
    pub parse_error: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshKeyDeployInput {
    pub key_id: i64,
    pub server_ids: Vec<i64>,
    #[serde(default)]
    pub remote_user: String,
    #[serde(default)]
    pub options: String,
    #[serde(default)]
    pub switch_auth_after_verify: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshKeyDeployServerResult {
    pub server_id: i64,
    pub server_name: String,
    pub remote_user: String,
    pub ok: bool,
    pub already_present: bool,
    pub switched_auth: bool,
    pub verified: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAuthorizedKeyItem {
    pub line_no: usize,
    pub raw_line: String,
    pub options: String,
    pub algorithm: String,
    pub key_bits: u32,
    pub fingerprint: String,
    pub comment: String,
    pub public_key: String,
    pub valid: bool,
    pub matched_local_key_id: Option<i64>,
    pub matched_local_key_name: String,
    pub is_current_server_key: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAuthorizedKeysResult {
    pub server_id: i64,
    pub username: String,
    pub login_user: String,
    pub home_dir: String,
    pub ssh_dir: String,
    pub auth_keys_path: String,
    pub ssh_dir_mode: String,
    pub ssh_dir_owner: String,
    pub auth_keys_mode: String,
    pub auth_keys_owner: String,
    pub perms_ok: bool,
    pub perms_warning: String,
    pub items: Vec<RemoteAuthorizedKeyItem>,
    pub total_lines: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteUserInfo {
    pub username: String,
    pub home_dir: String,
    pub is_login_user: bool,
    pub has_authorized_keys: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshdSecurityItem {
    pub level: String, // "ok" | "warn" | "danger"
    pub title: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshdSecurityStatus {
    pub server_id: i64,
    pub source: String,
    pub can_edit: bool,
    pub edit_block_reason: String,
    pub port: String,
    pub pubkey_authentication: String,
    pub password_authentication: String,
    pub permit_root_login: String,
    pub authorized_keys_file: String,
    pub max_auth_tries: String,
    pub allow_tcp_forwarding: String,
    pub x11_forwarding: String,
    pub uses_dropin_dir: bool,
    pub authorized_keys_count: usize,
    pub server_using_key_auth: bool,
    pub findings: Vec<SshdSecurityItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshdPolicyUpdateInput {
    pub server_id: i64,
    #[serde(default)]
    pub pubkey_authentication: Option<bool>,
    #[serde(default)]
    pub password_authentication: Option<bool>,
    #[serde(default)]
    pub permit_root_login: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshdPolicyUpdateResult {
    pub ok: bool,
    pub message: String,
    pub config_path: String,
    pub backup_path: String,
    pub reloaded: bool,
    pub sshd_test_output: String,
}

/// 远端服务器 ~/.ssh/ 目录下扫描到的密钥对条目（绝不包含私钥原文）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteKeyPairItem {
    pub name: String,
    pub private_path: String,
    pub public_path: String,
    pub has_private: bool,
    pub has_public: bool,
    pub private_mode: String,
    pub public_mode: String,
    pub owner: String,
    pub algorithm: String,
    pub key_bits: u32,
    pub fingerprint: String,
    pub comment: String,
    pub public_key: String,
    pub is_encrypted: bool,
    pub perms_ok: bool,
    pub perms_warning: String,
    pub matched_local_key_id: Option<i64>,
    pub matched_local_key_name: String,
    pub parse_error: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteKeyPairsResult {
    pub server_id: i64,
    pub username: String,
    pub login_user: String,
    pub home_dir: String,
    pub ssh_dir: String,
    pub ssh_dir_mode: String,
    pub ssh_dir_owner: String,
    pub items: Vec<RemoteKeyPairItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteKeyGenerateInput {
    pub server_id: i64,
    #[serde(default)]
    pub username: String,
    pub filename: String,
    pub algorithm: String,
    #[serde(default)]
    pub comment: String,
    #[serde(default)]
    pub passphrase: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportRemoteKeyInput {
    pub server_id: i64,
    #[serde(default)]
    pub username: String,
    pub filename: String,
    pub name: String,
    #[serde(default)]
    pub group_name: String,
    #[serde(default)]
    pub remark: String,
    #[serde(default)]
    pub passphrase: Option<String>,
    #[serde(default = "default_true")]
    pub remember_passphrase: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportLegacyServerKeysResult {
    pub imported_count: usize,
    pub bound_count: usize,
    pub skipped_count: usize,
    pub messages: Vec<String>,
}
