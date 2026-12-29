mod alert;
mod database;
mod db;
mod docker;
mod files;
mod gitea;
mod models;
mod monitor;
mod ops;
mod ports;
mod rabbitmq;
mod secret;
mod ssh;
mod ssh_keys;
mod terminal;
mod updater;
mod window_state;

use std::sync::Arc;

use chrono::Utc;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Manager, State, WindowEvent};

use crate::alert::notifier::send_notification;
use crate::db::Database;
use crate::models::{
    AlertChannel, AlertChannelInput, AlertEvent, AlertRule, AlertRuleInput, BaotaTestResult,
    BatchOpItemResult, BtAddDatabaseInput, BtDatabaseAccessInfo, BtDatabaseBackupItem,
    BtDatabaseListResult, BtDatabaseToolInfo, CommandExecResult, DockerComposeProject,
    DockerContainerInfo, DockerImageInfo, DockerListResult, DockerNetworkInfo, DockerOverview,
    DockerVolumeInfo, FileListResult, GiteaAccount, GiteaBackupItem, GiteaBackupListResult,
    GiteaCreateRepoInput, GiteaCreateUserInput, GiteaCronTask, GiteaDetectionResult,
    GiteaHttpsSetupInput, GiteaHttpsSetupResult, GiteaHttpsStatus, GiteaOrgItem,
    GiteaQuickConfigInput, GiteaRepoItem, GiteaSaveAccountInput, GiteaTestResult,
    GiteaUpdateRepoInput, GiteaUpdateUserInput, GiteaUserItem, MetricSample, NodeRuntimeState,
    OpsAuditLog,
    PortOverviewResult, QuickCommand, QuickCommandInput, RmqBackupItem, RmqBackupListResult,
    RmqBindingItem, RmqConnectionItem, RmqCreateBindingInput, RmqCreateExchangeInput,
    RmqCreateQueueInput, RmqDetectionResult, RmqExchangeItem, RmqOverviewResult, RmqPeekMessage,
    RmqPermissionItem, RmqPublishInput, RmqQueueItem, RmqQuickConfigInput, RmqSetPermissionInput,
    RmqTestResult, RmqUpsertUserInput, RmqUserItem, RmqVhostItem, ServerConfig,
    ServerExportBundle, ServerExportItem, ServerInput, SshConfigCandidate,
    ImportLegacyServerKeysResult, ImportRemoteKeyInput, LocalSshKeyCandidate,
    RemoteAuthorizedKeysResult, RemoteKeyGenerateInput, RemoteKeyPairItem,
    RemoteKeyPairsResult, RemoteUserInfo,
    SshKeyChangePassphraseInput, SshKeyDeployInput, SshKeyDeployServerResult,
    SshKeyGenerateInput, SshKeyImportInput, SshKeyItem, SshKeyUpdateInput,
    SshdPolicyUpdateInput, SshdPolicyUpdateResult, SshdSecurityStatus,
    SshTestResult, SystemdService, TermOpenResult,
};
use crate::monitor::{poll_single_server, spawn_monitor_loop, AppState};
use crate::ops::{parse_docker_ps, parse_systemd_list, validate_identifier, validate_safe_command};
use crate::secret::SecretStore;
use crate::ssh::config_import::load_local_ssh_config;
use crate::ssh::SshPool;
use crate::terminal::TerminalManager;
use crate::window_state::WindowStateManager;

fn hydrate_server(state: &AppState, mut srv: ServerConfig) -> ServerConfig {
    srv.has_saved_secret = state.secrets.has_secret(&SecretStore::server_key(srv.id));
    srv.has_saved_bt_key = state.secrets.has_secret(&SecretStore::bt_api_key(srv.id));
    srv.has_saved_gitea_token = gitea::resolve_active_gitea_token(state, srv.id).is_some();
    srv.has_saved_rmq_password = state.secrets.has_secret(&SecretStore::rmq_password(srv.id));
    srv.ssh_key_name = srv
        .ssh_key_id
        .and_then(|kid| state.db.get_ssh_key(kid).ok().flatten())
        .map(|k| k.name)
        .unwrap_or_default();
    srv
}

#[tauri::command]
fn list_servers(state: State<'_, Arc<AppState>>) -> Result<Vec<ServerConfig>, String> {
    let list = state.db.list_servers()?;
    Ok(list
        .into_iter()
        .map(|s| hydrate_server(state.inner(), s))
        .collect())
}

#[tauri::command]
async fn save_server(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    input: ServerInput,
) -> Result<ServerConfig, String> {
    if input.name.trim().is_empty() || input.host.trim().is_empty() {
        return Err("节点名称与主机地址不能为空".to_string());
    }
    let id = state.db.upsert_server(&input)?;

    if let Some(ref secret_val) = input.secret {
        if !secret_val.is_empty() {
            state
                .secrets
                .save_secret(&SecretStore::server_key(id), secret_val, input.remember_secret)?;
        } else if !input.remember_secret {
            state.secrets.delete_secret(&SecretStore::server_key(id));
        }
    } else if !input.remember_secret {
        // 未提供新密码且取消记住密码，清理持久化的 keyring
        if let Some(existing) = state.secrets.get_secret(&SecretStore::server_key(id)) {
            state
                .secrets
                .save_secret(&SecretStore::server_key(id), &existing, false)?;
        }
    }

    if let Some(ref bt_key) = input.bt_api_key {
        if !bt_key.trim().is_empty() {
            state
                .secrets
                .save_secret(&SecretStore::bt_api_key(id), bt_key.trim(), true)?;
        }
    }

    if let Some(ref gt_tok) = input.gitea_token {
        if !gt_tok.trim().is_empty() {
            state
                .secrets
                .save_secret(&SecretStore::gitea_token(id), gt_tok.trim(), true)?;
        }
    }

    if let Some(ref rmq_pwd) = input.rmq_password {
        if !rmq_pwd.is_empty() {
            state
                .secrets
                .save_secret(&SecretStore::rmq_password(id), rmq_pwd, true)?;
        }
    }

    // 使旧 SSH 连接失效以便按新配置生效
    state.ssh_pool.invalidate(id).await;
    if let Ok(mut rt) = state.runtimes.write() {
        rt.remove(&id);
    }
    if let Ok(mut lp) = state.last_poll_ts.write() {
        lp.remove(&id);
    }

    let srv = state
        .db
        .get_server(id)?
        .ok_or_else(|| "保存后读取节点失败".to_string())?;
    let hydrated = hydrate_server(state.inner(), srv.clone());

    if srv.enabled && srv.auto_connect {
        let app_c = app.clone();
        let st_c = state.inner().clone();
        tauri::async_runtime::spawn(async move {
            let _ = poll_single_server(&app_c, &st_c, &srv).await;
        });
    }

    Ok(hydrated)
}

#[tauri::command]
async fn delete_server(state: State<'_, Arc<AppState>>, id: i64) -> Result<(), String> {
    state.ssh_pool.invalidate(id).await;
    if let Ok(accs) = state.db.list_gitea_accounts(id) {
        for acc in accs {
            state
                .secrets
                .delete_secret(&SecretStore::gitea_account_token(id, acc.id));
        }
    }
    state.secrets.delete_secret(&SecretStore::server_key(id));
    state.secrets.delete_secret(&SecretStore::bt_api_key(id));
    state.secrets.delete_secret(&SecretStore::gitea_token(id));
    state.secrets.delete_secret(&SecretStore::rmq_password(id));
    state.db.delete_server(id)?;
    if let Ok(mut rt) = state.runtimes.write() {
        rt.remove(&id);
    }
    Ok(())
}

#[tauri::command]
fn clone_server(state: State<'_, Arc<AppState>>, id: i64) -> Result<ServerConfig, String> {
    let orig = state
        .db
        .get_server(id)?
        .ok_or_else(|| "源节点不存在".to_string())?;
    let new_id = state.db.upsert_server(&ServerInput {
        id: None,
        name: format!("{} (副本)", orig.name),
        group_name: orig.group_name,
        remark: orig.remark,
        host: orig.host,
        port: orig.port,
        username: orig.username,
        auth_type: orig.auth_type,
        key_path: orig.key_path,
        ssh_key_id: orig.ssh_key_id,
        secret: None,
        remember_secret: orig.remember_secret,
        connect_timeout_sec: orig.connect_timeout_sec,
        keepalive_sec: orig.keepalive_sec,
        poll_interval_sec: orig.poll_interval_sec,
        max_backoff_sec: orig.max_backoff_sec,
        auto_connect: false,
        enabled: true,
        bt_panel_url: orig.bt_panel_url,
        bt_via_ssh_tunnel: orig.bt_via_ssh_tunnel,
        bt_api_enabled: orig.bt_api_enabled,
        bt_api_key: None,
        gitea_enabled: orig.gitea_enabled,
        gitea_url: orig.gitea_url,
        gitea_via_ssh_tunnel: orig.gitea_via_ssh_tunnel,
        gitea_deploy_hint: orig.gitea_deploy_hint,
        gitea_token: None,
        rmq_enabled: orig.rmq_enabled,
        rmq_url: orig.rmq_url,
        rmq_via_ssh_tunnel: orig.rmq_via_ssh_tunnel,
        rmq_username: orig.rmq_username,
        rmq_deploy_hint: orig.rmq_deploy_hint,
        rmq_password: None,
    })?;
    if let Some(sec) = state.secrets.get_secret(&SecretStore::server_key(id)) {
        let _ = state
            .secrets
            .save_secret(&SecretStore::server_key(new_id), &sec, orig.remember_secret);
    }
    if let Some(bt_k) = state.secrets.get_secret(&SecretStore::bt_api_key(id)) {
        let _ = state
            .secrets
            .save_secret(&SecretStore::bt_api_key(new_id), &bt_k, true);
    }
    if let Some(gt_t) = state.secrets.get_secret(&SecretStore::gitea_token(id)) {
        let _ = state
            .secrets
            .save_secret(&SecretStore::gitea_token(new_id), &gt_t, true);
    }
    if let Some(rmq_p) = state.secrets.get_secret(&SecretStore::rmq_password(id)) {
        let _ = state
            .secrets
            .save_secret(&SecretStore::rmq_password(new_id), &rmq_p, true);
    }
    let srv = state
        .db
        .get_server(new_id)?
        .ok_or_else(|| "克隆节点失败".to_string())?;
    Ok(hydrate_server(state.inner(), srv))
}

#[tauri::command]
async fn reset_server_fingerprint(state: State<'_, Arc<AppState>>, id: i64) -> Result<(), String> {
    state.db.update_server_fingerprint(id, "")?;
    state.ssh_pool.invalidate(id).await;
    if let Ok(mut rt) = state.runtimes.write() {
        rt.remove(&id);
    }
    Ok(())
}

#[tauri::command]
async fn test_server_connection(
    state: State<'_, Arc<AppState>>,
    input: ServerInput,
) -> Result<SshTestResult, String> {
    if input.host.trim().is_empty() {
        return Err("主机地址不能为空".to_string());
    }
    let mut existing_fp = String::new();
    let secret_override = input.secret.clone().filter(|s| !s.is_empty());
    if let Some(id) = input.id {
        if let Some(srv) = state.db.get_server(id)? {
            existing_fp = srv.host_fingerprint;
        }
    }

    let tmp_cfg = ServerConfig {
        id: input.id.unwrap_or(0),
        name: input.name,
        group_name: input.group_name,
        remark: input.remark,
        host: input.host.trim().to_string(),
        port: if input.port == 0 { 22 } else { input.port },
        username: input.username.trim().to_string(),
        auth_type: input.auth_type,
        key_path: input.key_path.trim().to_string(),
        ssh_key_id: input.ssh_key_id,
        ssh_key_name: String::new(),
        remember_secret: input.remember_secret,
        has_saved_secret: false,
        connect_timeout_sec: input.connect_timeout_sec.max(3),
        keepalive_sec: input.keepalive_sec.max(10),
        poll_interval_sec: input.poll_interval_sec.max(3),
        max_backoff_sec: input.max_backoff_sec.max(15),
        auto_connect: input.auto_connect,
        host_fingerprint: existing_fp,
        enabled: input.enabled,
        os_info: String::new(),
        has_docker: false,
        bt_panel_url: input.bt_panel_url,
        bt_via_ssh_tunnel: input.bt_via_ssh_tunnel,
        bt_api_enabled: input.bt_api_enabled,
        has_saved_bt_key: false,
        gitea_enabled: input.gitea_enabled,
        gitea_url: input.gitea_url,
        gitea_via_ssh_tunnel: input.gitea_via_ssh_tunnel,
        gitea_deploy_hint: input.gitea_deploy_hint,
        has_saved_gitea_token: false,
        rmq_enabled: input.rmq_enabled,
        rmq_url: input.rmq_url,
        rmq_via_ssh_tunnel: input.rmq_via_ssh_tunnel,
        rmq_username: input.rmq_username,
        rmq_deploy_hint: input.rmq_deploy_hint,
        has_saved_rmq_password: false,
        created_at: 0,
        updated_at: 0,
    };

    let auth = match state.resolve_server_auth(&tmp_cfg, secret_override.as_deref()) {
        Ok(a) => a,
        Err(e) => {
            return Ok(SshTestResult {
                ok: false,
                message: e,
                fingerprint: String::new(),
                os_info: String::new(),
                has_docker: false,
                latency_ms: 0,
            });
        }
    };
    let res = SshPool::test_connection(&tmp_cfg, &auth).await;
    if res.ok {
        if let Some(id) = input.id {
            if !res.os_info.is_empty() {
                let _ = state.db.update_server_env(id, &res.os_info, res.has_docker);
            }
            if tmp_cfg.host_fingerprint.is_empty() && !res.fingerprint.is_empty() {
                let _ = state.db.update_server_fingerprint(id, &res.fingerprint);
            }
        }
    }
    Ok(res)
}

#[tauri::command]
fn scan_local_ssh_config() -> Result<Vec<SshConfigCandidate>, String> {
    load_local_ssh_config()
}

#[tauri::command]
fn import_ssh_candidates(
    state: State<'_, Arc<AppState>>,
    candidates: Vec<SshConfigCandidate>,
) -> Result<usize, String> {
    let mut imported = 0usize;
    for c in candidates {
        state.db.upsert_server(&ServerInput {
            id: None,
            name: c.alias,
            group_name: "SSH导入".to_string(),
            remark: "从 ~/.ssh/config 导入".to_string(),
            host: c.host,
            port: c.port,
            username: c.username,
            auth_type: c.auth_type,
            key_path: c.key_path,
            ssh_key_id: None,
            secret: None,
            remember_secret: true,
            connect_timeout_sec: 10,
            keepalive_sec: 30,
            poll_interval_sec: 10,
            max_backoff_sec: 60,
            auto_connect: true,
            enabled: true,
            bt_panel_url: String::new(),
            bt_via_ssh_tunnel: true,
            bt_api_enabled: false,
            bt_api_key: None,
            gitea_enabled: false,
            gitea_url: String::new(),
            gitea_via_ssh_tunnel: true,
            gitea_deploy_hint: String::new(),
            gitea_token: None,
            rmq_enabled: false,
            rmq_url: String::new(),
            rmq_via_ssh_tunnel: true,
            rmq_username: String::new(),
            rmq_deploy_hint: String::new(),
            rmq_password: None,
        })?;
        imported += 1;
    }
    Ok(imported)
}

#[tauri::command]
fn export_servers_json(state: State<'_, Arc<AppState>>) -> Result<String, String> {
    let list = state.db.list_servers()?;
    let bundle = ServerExportBundle {
        version: 1,
        exported_at: Utc::now().timestamp(),
        servers: list
            .into_iter()
            .map(|s| ServerExportItem {
                name: s.name,
                group_name: s.group_name,
                remark: s.remark,
                host: s.host,
                port: s.port,
                username: s.username,
                auth_type: s.auth_type,
                key_path: s.key_path,
                ssh_key_id: s.ssh_key_id,
                connect_timeout_sec: s.connect_timeout_sec,
                keepalive_sec: s.keepalive_sec,
                poll_interval_sec: s.poll_interval_sec,
                max_backoff_sec: s.max_backoff_sec,
                auto_connect: s.auto_connect,
                enabled: s.enabled,
                bt_panel_url: s.bt_panel_url,
                bt_via_ssh_tunnel: s.bt_via_ssh_tunnel,
                bt_api_enabled: s.bt_api_enabled,
                gitea_enabled: s.gitea_enabled,
                gitea_url: s.gitea_url,
                gitea_via_ssh_tunnel: s.gitea_via_ssh_tunnel,
                gitea_deploy_hint: s.gitea_deploy_hint,
                rmq_enabled: s.rmq_enabled,
                rmq_url: s.rmq_url,
                rmq_via_ssh_tunnel: s.rmq_via_ssh_tunnel,
                rmq_username: s.rmq_username,
                rmq_deploy_hint: s.rmq_deploy_hint,
            })
            .collect(),
    };
    serde_json::to_string_pretty(&bundle).map_err(|e| e.to_string())
}

#[tauri::command]
fn import_servers_json(state: State<'_, Arc<AppState>>, json_str: String) -> Result<usize, String> {
    let bundle: ServerExportBundle =
        serde_json::from_str(&json_str).map_err(|e| format!("JSON 格式解析失败: {}", e))?;
    let mut count = 0usize;
    for s in bundle.servers {
        state.db.upsert_server(&ServerInput {
            id: None,
            name: s.name,
            group_name: s.group_name,
            remark: s.remark,
            host: s.host,
            port: s.port,
            username: s.username,
            auth_type: s.auth_type,
            key_path: s.key_path,
            ssh_key_id: s.ssh_key_id,
            secret: None,
            remember_secret: true,
            connect_timeout_sec: s.connect_timeout_sec,
            keepalive_sec: s.keepalive_sec,
            poll_interval_sec: s.poll_interval_sec,
            max_backoff_sec: s.max_backoff_sec,
            auto_connect: s.auto_connect,
            enabled: s.enabled,
            bt_panel_url: s.bt_panel_url,
            bt_via_ssh_tunnel: s.bt_via_ssh_tunnel,
            bt_api_enabled: s.bt_api_enabled,
            bt_api_key: None,
            gitea_enabled: s.gitea_enabled,
            gitea_url: s.gitea_url,
            gitea_via_ssh_tunnel: s.gitea_via_ssh_tunnel,
            gitea_deploy_hint: s.gitea_deploy_hint,
            gitea_token: None,
            rmq_enabled: s.rmq_enabled,
            rmq_url: s.rmq_url,
            rmq_via_ssh_tunnel: s.rmq_via_ssh_tunnel,
            rmq_username: s.rmq_username,
            rmq_deploy_hint: s.rmq_deploy_hint,
            rmq_password: None,
        })?;
        count += 1;
    }
    Ok(count)
}

#[tauri::command]
fn get_runtime_states(state: State<'_, Arc<AppState>>) -> Result<Vec<NodeRuntimeState>, String> {
    let servers = state.db.list_servers()?;
    let rt_map = state.runtimes.read().map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for srv in servers {
        if let Some(existing) = rt_map.get(&srv.id) {
            out.push(existing.clone());
        } else {
            let latest = state
                .db
                .list_metric_history(srv.id, 1)
                .ok()
                .and_then(|v| v.into_iter().last());
            out.push(NodeRuntimeState {
                server_id: srv.id,
                status: if srv.enabled {
                    "idle".to_string()
                } else {
                    "disabled".to_string()
                },
                last_error: String::new(),
                consecutive_failures: 0,
                next_retry_at: None,
                latest_sample: latest,
            });
        }
    }
    Ok(out)
}

#[tauri::command]
fn get_metric_history(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    limit: usize,
) -> Result<Vec<MetricSample>, String> {
    state.db.list_metric_history(server_id, limit.min(500))
}

#[tauri::command]
async fn trigger_poll_now(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    server_id: i64,
) -> Result<NodeRuntimeState, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    // 允许手动重连突破 auth_failed 暂停状态
    state.ssh_pool.invalidate(server_id).await;
    Ok(poll_single_server(&app, state.inner(), &srv).await)
}

#[tauri::command]
fn list_alert_channels(state: State<'_, Arc<AppState>>) -> Result<Vec<AlertChannel>, String> {
    let list = state.db.list_alert_channels()?;
    Ok(list
        .into_iter()
        .map(|mut c| {
            c.has_secret = state.secrets.has_secret(&SecretStore::channel_key(c.id));
            c
        })
        .collect())
}

#[tauri::command]
fn save_alert_channel(
    state: State<'_, Arc<AppState>>,
    input: AlertChannelInput,
) -> Result<AlertChannel, String> {
    if input.name.trim().is_empty() {
        return Err("渠道名称不能为空".to_string());
    }
    let id = state.db.upsert_alert_channel(&input)?;
    if let Some(ref sec) = input.secret {
        if !sec.is_empty() {
            state
                .secrets
                .save_secret(&SecretStore::channel_key(id), sec, true)?;
        }
    }
    let list = state.db.list_alert_channels()?;
    list.into_iter()
        .find(|c| c.id == id)
        .map(|mut c| {
            c.has_secret = state.secrets.has_secret(&SecretStore::channel_key(c.id));
            c
        })
        .ok_or_else(|| "保存渠道失败".to_string())
}

#[tauri::command]
fn delete_alert_channel(state: State<'_, Arc<AppState>>, id: i64) -> Result<(), String> {
    state.secrets.delete_secret(&SecretStore::channel_key(id));
    state.db.delete_alert_channel(id)
}

#[tauri::command]
async fn test_alert_channel(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    id: i64,
) -> Result<String, String> {
    let channels = state.db.list_alert_channels()?;
    let ch = channels
        .into_iter()
        .find(|c| c.id == id)
        .ok_or_else(|| "告警渠道不存在".to_string())?;
    send_notification(
        &app,
        &ch,
        &state.secrets,
        "ServerOps 测试通知",
        "这是一条来自 ServerOps 桌面端监控工具的渠道连通性测试消息。",
    )
    .await?;
    Ok("测试消息发送成功".to_string())
}

#[tauri::command]
fn list_alert_rules(state: State<'_, Arc<AppState>>) -> Result<Vec<AlertRule>, String> {
    state.db.list_alert_rules()
}

#[tauri::command]
fn save_alert_rule(
    state: State<'_, Arc<AppState>>,
    input: AlertRuleInput,
) -> Result<AlertRule, String> {
    if input.name.trim().is_empty() {
        return Err("规则名称不能为空".to_string());
    }
    if input.auto_heal_enabled && !input.auto_heal_cmd.trim().is_empty() {
        validate_safe_command(&input.auto_heal_cmd)?;
    }
    let id = state.db.upsert_alert_rule(&input)?;
    state
        .db
        .list_alert_rules()?
        .into_iter()
        .find(|r| r.id == id)
        .ok_or_else(|| "保存规则失败".to_string())
}

#[tauri::command]
fn delete_alert_rule(state: State<'_, Arc<AppState>>, id: i64) -> Result<(), String> {
    state.db.delete_alert_rule(id)
}

#[tauri::command]
fn list_alert_events(
    state: State<'_, Arc<AppState>>,
    limit: usize,
) -> Result<Vec<AlertEvent>, String> {
    state.db.list_alert_events(limit.min(500))
}

async fn run_ssh_ops(
    state: &AppState,
    server_id: i64,
    command: &str,
    source: &str,
    write_audit: bool,
) -> Result<CommandExecResult, String> {
    run_ssh_ops_with_timeout(state, server_id, command, source, write_audit, 30).await
}

/// 可自定义超时的 SSH 运维执行（可选写入审计日志）。
pub(crate) async fn run_ssh_ops_with_timeout(
    state: &AppState,
    server_id: i64,
    command: &str,
    source: &str,
    write_audit: bool,
    timeout_sec: u64,
) -> Result<CommandExecResult, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let auth = state.resolve_server_auth(&srv, None)?;
    let (res, fp) = state
        .ssh_pool
        .exec_command(&srv, &auth, command, timeout_sec)
        .await?;
    if let Some(f) = fp {
        let _ = state.db.update_server_fingerprint(server_id, &f);
    }
    if write_audit {
        let preview: String = if res.stderr.trim().is_empty() {
            res.stdout.chars().take(600).collect()
        } else {
            format!("{}\n[stderr] {}", res.stdout, res.stderr)
                .chars()
                .take(600)
                .collect()
        };
        let _ = state.db.insert_audit_log(&OpsAuditLog {
            id: 0,
            server_id,
            server_name: srv.name,
            source: source.to_string(),
            command: command.to_string(),
            exit_code: res.exit_code,
            output_preview: preview,
            executed_at: Utc::now().timestamp(),
        });
    }
    Ok(res)
}

#[tauri::command]
async fn list_systemd_services(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
) -> Result<Vec<SystemdService>, String> {
    let cmd = "systemctl list-units --type=service --all --no-pager --no-legend 2>/dev/null | head -n 120";
    let res = run_ssh_ops(state.inner(), server_id, cmd, "service", false).await?;
    Ok(parse_systemd_list(&res.stdout))
}

#[tauri::command]
async fn restart_systemd_service(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    unit: String,
) -> Result<CommandExecResult, String> {
    validate_identifier(&unit, "服务")?;
    let cmd = format!("systemctl restart {}", unit);
    run_ssh_ops(state.inner(), server_id, &cmd, "service", true).await
}

#[tauri::command]
async fn get_systemd_logs(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    unit: String,
    lines: u32,
) -> Result<CommandExecResult, String> {
    validate_identifier(&unit, "服务")?;
    let n = lines.clamp(10, 500);
    let cmd = format!("journalctl -u {} -n {} --no-pager 2>&1", unit, n);
    run_ssh_ops(state.inner(), server_id, &cmd, "service", false).await
}

#[tauri::command]
async fn list_docker_containers(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
) -> Result<DockerListResult, String> {
    let cmd = r#"sh -c 'if command -v docker >/dev/null 2>&1; then echo "__DOCKER_OK__"; docker ps -a --format "{{.ID}}\t{{.Names}}\t{{.Image}}\t{{.State}}\t{{.Status}}\t{{.Ports}}" 2>&1; else echo "__NO_DOCKER__"; fi'"#;
    let res = run_ssh_ops(state.inner(), server_id, cmd, "docker", false).await?;
    if !res.stdout.contains("__DOCKER_OK__") {
        return Ok(DockerListResult {
            docker_available: false,
            containers: vec![],
        });
    }
    let body = res
        .stdout
        .split_once("__DOCKER_OK__")
        .map(|(_, r)| r)
        .unwrap_or("");
    Ok(DockerListResult {
        docker_available: true,
        containers: parse_docker_ps(body),
    })
}

#[tauri::command]
async fn restart_docker_container(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    container_id: String,
) -> Result<CommandExecResult, String> {
    validate_identifier(&container_id, "容器")?;
    let cmd = format!("docker restart {}", container_id);
    run_ssh_ops(state.inner(), server_id, &cmd, "docker", true).await
}

#[tauri::command]
async fn get_docker_logs(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    container_id: String,
    lines: u32,
) -> Result<CommandExecResult, String> {
    validate_identifier(&container_id, "容器")?;
    let n = lines.clamp(10, 500);
    let cmd = format!("docker logs --tail {} {} 2>&1", n, container_id);
    run_ssh_ops(state.inner(), server_id, &cmd, "docker", false).await
}

#[tauri::command]
fn list_quick_commands(state: State<'_, Arc<AppState>>) -> Result<Vec<QuickCommand>, String> {
    state.db.list_quick_commands()
}

#[tauri::command]
fn save_quick_command(
    state: State<'_, Arc<AppState>>,
    input: QuickCommandInput,
) -> Result<QuickCommand, String> {
    if input.name.trim().is_empty() {
        return Err("命令名称不能为空".to_string());
    }
    validate_safe_command(&input.command)?;
    let id = state.db.upsert_quick_command(&input)?;
    state
        .db
        .list_quick_commands()?
        .into_iter()
        .find(|c| c.id == id)
        .ok_or_else(|| "保存快捷命令失败".to_string())
}

#[tauri::command]
fn delete_quick_command(state: State<'_, Arc<AppState>>, id: i64) -> Result<(), String> {
    state.db.delete_quick_command(id)
}

#[tauri::command]
async fn execute_ops_command(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    command: String,
    source: String,
) -> Result<CommandExecResult, String> {
    validate_safe_command(&command)?;
    run_ssh_ops(state.inner(), server_id, &command, &source, true).await
}

#[tauri::command]
fn list_audit_logs(
    state: State<'_, Arc<AppState>>,
    limit: usize,
) -> Result<Vec<OpsAuditLog>, String> {
    state.db.list_audit_logs(limit.min(300))
}

#[tauri::command]
async fn fs_list_dir(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    path: Option<String>,
) -> Result<FileListResult, String> {
    files::list_dir(state.inner(), server_id, path).await
}

#[tauri::command]
async fn fs_create_dir(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    parent_path: String,
    name: String,
) -> Result<String, String> {
    files::create_dir(state.inner(), server_id, &parent_path, &name).await
}

#[tauri::command]
async fn fs_create_file(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    parent_path: String,
    name: String,
) -> Result<String, String> {
    files::create_file(state.inner(), server_id, &parent_path, &name).await
}

#[tauri::command]
async fn fs_rename(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    old_path: String,
    new_name: String,
) -> Result<String, String> {
    files::rename_entry(state.inner(), server_id, &old_path, &new_name).await
}

#[tauri::command]
async fn fs_delete(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    paths: Vec<String>,
) -> Result<Vec<BatchOpItemResult>, String> {
    files::delete_entries(state.inner(), server_id, paths).await
}

#[tauri::command]
async fn fs_paste(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    mode: String,
    sources: Vec<String>,
    target_dir: String,
    conflict_strategy: String,
) -> Result<Vec<BatchOpItemResult>, String> {
    files::paste_entries(
        state.inner(),
        server_id,
        &mode,
        sources,
        &target_dir,
        &conflict_strategy,
    )
    .await
}

#[tauri::command]
async fn fs_upload_files(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    local_paths: Vec<String>,
    remote_dir: String,
    conflict_strategy: String,
) -> Result<Vec<BatchOpItemResult>, String> {
    files::upload_files(
        &app,
        state.inner(),
        server_id,
        local_paths,
        &remote_dir,
        &conflict_strategy,
    )
    .await
}

#[tauri::command]
async fn fs_download_file(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    remote_path: String,
    local_path: String,
) -> Result<BatchOpItemResult, String> {
    files::download_file(&app, state.inner(), server_id, &remote_path, &local_path).await
}

#[tauri::command]
async fn fs_download_to_dir(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    remote_paths: Vec<String>,
    local_dir: String,
) -> Result<Vec<BatchOpItemResult>, String> {
    files::download_to_dir(&app, state.inner(), server_id, remote_paths, &local_dir).await
}

#[tauri::command]
async fn test_baota_connection(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    bt_panel_url: String,
    bt_via_ssh_tunnel: bool,
    bt_api_key: Option<String>,
) -> Result<BaotaTestResult, String> {
    ports::test_baota_connection(
        state.inner(),
        server_id,
        &bt_panel_url,
        bt_via_ssh_tunnel,
        bt_api_key,
    )
    .await
}

#[tauri::command]
async fn get_port_overview(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
) -> Result<PortOverviewResult, String> {
    ports::get_port_overview(state.inner(), server_id).await
}

#[tauri::command]
async fn bt_open_port(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    port_spec: String,
    protocol: String,
    remark: String,
) -> Result<String, String> {
    ports::open_bt_port(state.inner(), server_id, &port_spec, &protocol, &remark).await
}

#[tauri::command]
async fn bt_close_port(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    rule_id: String,
    rule_ids: Option<Vec<String>>,
    port_spec: String,
    protocol: String,
    api_flavor: String,
) -> Result<String, String> {
    ports::close_bt_port(
        state.inner(),
        server_id,
        &rule_id,
        rule_ids,
        &port_spec,
        &protocol,
        &api_flavor,
    )
    .await
}

#[tauri::command]
async fn docker_overview(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
) -> Result<DockerOverview, String> {
    docker::overview(state.inner(), server_id).await
}

#[tauri::command]
async fn docker_list_containers(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    include_stats: bool,
) -> Result<Vec<DockerContainerInfo>, String> {
    docker::list_containers(state.inner(), server_id, include_stats).await
}

#[tauri::command]
async fn docker_container_action(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    action: String,
    ids: Vec<String>,
) -> Result<CommandExecResult, String> {
    docker::container_action(state.inner(), server_id, &action, &ids).await
}

#[tauri::command]
async fn docker_remove_container(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    ids: Vec<String>,
    force: bool,
    remove_volumes: bool,
) -> Result<CommandExecResult, String> {
    docker::remove_containers(state.inner(), server_id, &ids, force, remove_volumes).await
}

#[tauri::command]
async fn docker_inspect(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    id: String,
) -> Result<serde_json::Value, String> {
    docker::inspect(state.inner(), server_id, &id).await
}

#[tauri::command]
async fn docker_logs(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    id: String,
    lines: u32,
    since: String,
    timestamps: bool,
) -> Result<CommandExecResult, String> {
    docker::logs(state.inner(), server_id, &id, lines, &since, timestamps).await
}

#[tauri::command]
async fn docker_list_images(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
) -> Result<Vec<DockerImageInfo>, String> {
    docker::list_images(state.inner(), server_id).await
}

#[tauri::command]
async fn docker_remove_image(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    refs: Vec<String>,
    force: bool,
) -> Result<CommandExecResult, String> {
    docker::remove_images(state.inner(), server_id, &refs, force).await
}

#[tauri::command]
async fn docker_prune(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    kind: String,
) -> Result<CommandExecResult, String> {
    docker::prune(state.inner(), server_id, &kind).await
}

#[tauri::command]
async fn docker_list_compose(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
) -> Result<Vec<DockerComposeProject>, String> {
    docker::list_compose(state.inner(), server_id).await
}

#[tauri::command]
async fn docker_compose_action(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    project: String,
    config_files: Vec<String>,
    working_dir: String,
    action: String,
) -> Result<CommandExecResult, String> {
    docker::compose_action(state.inner(), server_id, &project, &config_files, &working_dir, &action)
        .await
}

#[tauri::command]
fn docker_compose_command(
    project: String,
    config_files: Vec<String>,
    working_dir: String,
    action: String,
) -> Result<String, String> {
    docker::build_compose_command(&project, &config_files, &working_dir, &action)
}

#[tauri::command]
async fn docker_list_networks(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
) -> Result<Vec<DockerNetworkInfo>, String> {
    docker::list_networks(state.inner(), server_id).await
}

#[tauri::command]
async fn docker_remove_network(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    names: Vec<String>,
) -> Result<CommandExecResult, String> {
    docker::remove_networks(state.inner(), server_id, &names).await
}

#[tauri::command]
async fn docker_list_volumes(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
) -> Result<Vec<DockerVolumeInfo>, String> {
    docker::list_volumes(state.inner(), server_id).await
}

#[tauri::command]
async fn docker_remove_volume(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    names: Vec<String>,
) -> Result<CommandExecResult, String> {
    docker::remove_volumes(state.inner(), server_id, &names).await
}

#[tauri::command]
async fn bt_db_list(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    db_type: String,
    search: String,
) -> Result<BtDatabaseListResult, String> {
    database::list_databases(state.inner(), server_id, &db_type, &search).await
}

#[tauri::command]
async fn bt_db_add(
    state: State<'_, Arc<AppState>>,
    input: BtAddDatabaseInput,
) -> Result<String, String> {
    database::add_database(state.inner(), &input).await
}

#[tauri::command]
async fn bt_db_reset_password(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    id: String,
    name: String,
    new_password: String,
    sid: Option<String>,
) -> Result<String, String> {
    database::reset_password(
        state.inner(),
        server_id,
        &id,
        &name,
        &new_password,
        sid.as_deref().unwrap_or("0"),
    )
    .await
}

#[tauri::command]
async fn bt_db_get_access(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    id: String,
    name: String,
    sid: String,
) -> Result<BtDatabaseAccessInfo, String> {
    database::get_access(state.inner(), server_id, &id, &name, &sid).await
}

#[tauri::command]
async fn bt_db_set_access(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    id: String,
    name: String,
    access_mode: String,
    custom_ip: String,
    sid: String,
) -> Result<String, String> {
    database::set_access(state.inner(), server_id, &id, &name, &access_mode, &custom_ip, &sid).await
}

#[tauri::command]
async fn bt_db_set_remark(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    id: String,
    ps: String,
) -> Result<String, String> {
    database::set_remark(state.inner(), server_id, &id, &ps).await
}

#[tauri::command]
async fn bt_db_backup(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    id: String,
    name: String,
    sid: Option<String>,
) -> Result<String, String> {
    database::backup_database(
        state.inner(),
        server_id,
        &id,
        &name,
        sid.as_deref().unwrap_or("0"),
    )
    .await
}

#[tauri::command]
async fn bt_db_list_backups(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    id: String,
) -> Result<Vec<BtDatabaseBackupItem>, String> {
    database::list_backups(state.inner(), server_id, &id).await
}

#[tauri::command]
async fn bt_db_delete_backup(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    backup_id: String,
) -> Result<String, String> {
    database::delete_backup(state.inner(), server_id, &backup_id).await
}

#[tauri::command]
async fn bt_db_import_sql(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    id: Option<String>,
    name: String,
    file_path: String,
    sid: Option<String>,
) -> Result<String, String> {
    database::import_sql(
        state.inner(),
        server_id,
        id.as_deref().unwrap_or(""),
        &name,
        &file_path,
        sid.as_deref().unwrap_or("0"),
    )
    .await
}

#[tauri::command]
async fn bt_db_table_info(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    id: String,
    db_name: String,
    sid: Option<String>,
    container_name: Option<String>,
    username: Option<String>,
    password: Option<String>,
) -> Result<BtDatabaseToolInfo, String> {
    database::get_table_info(
        state.inner(),
        server_id,
        &id,
        &db_name,
        sid.as_deref().unwrap_or("0"),
        container_name.as_deref().unwrap_or(""),
        username.as_deref().unwrap_or(""),
        password.as_deref().unwrap_or(""),
    )
    .await
}

#[tauri::command]
async fn bt_db_table_tool(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    db_name: String,
    action: String,
    tables: Vec<String>,
    engine: String,
    sid: Option<String>,
) -> Result<String, String> {
    database::run_table_tool(
        state.inner(),
        server_id,
        &db_name,
        &action,
        &tables,
        &engine,
        sid.as_deref().unwrap_or("0"),
    )
    .await
}

#[tauri::command]
async fn bt_db_sync(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    mode: String,
    sid: String,
) -> Result<String, String> {
    database::sync_databases(state.inner(), server_id, &mode, &sid).await
}

#[tauri::command]
async fn bt_db_delete(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    targets: Vec<(String, String, String)>,
) -> Result<String, String> {
    database::delete_databases(state.inner(), server_id, targets).await
}

#[tauri::command]
fn gitea_save_quick_config(
    state: State<'_, Arc<AppState>>,
    input: GiteaQuickConfigInput,
) -> Result<ServerConfig, String> {
    let url = input.gitea_url.trim();
    if input.gitea_enabled && !url.is_empty() {
        gitea::parse_gitea_url(url)?;
    }
    state.db.update_server_gitea_config(
        input.server_id,
        input.gitea_enabled,
        url,
        input.gitea_via_ssh_tunnel,
        &input.gitea_deploy_hint,
    )?;
    if let Some(ref tok) = input.gitea_token {
        let trimmed = tok.trim();
        if !trimmed.is_empty() {
            state.secrets.save_secret(
                &SecretStore::gitea_token(input.server_id),
                trimmed,
                true,
            )?;
            if let Ok(Some(active_acc)) = state.db.get_active_gitea_account(input.server_id) {
                let _ = state.secrets.save_secret(
                    &SecretStore::gitea_account_token(input.server_id, active_acc.id),
                    trimmed,
                    true,
                );
            }
        }
    }
    let srv = state
        .db
        .get_server(input.server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    Ok(hydrate_server(state.inner(), srv))
}

#[tauri::command]
async fn gitea_detect(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
) -> Result<GiteaDetectionResult, String> {
    gitea::detect(state.inner(), server_id).await
}

#[tauri::command]
async fn gitea_test_connection(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    gitea_url: String,
    via_ssh_tunnel: bool,
    gitea_token: Option<String>,
) -> Result<GiteaTestResult, String> {
    gitea::test_connection(
        state.inner(),
        server_id,
        &gitea_url,
        via_ssh_tunnel,
        gitea_token.as_deref(),
    )
    .await
}

#[tauri::command]
async fn gitea_current_user(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
) -> Result<GiteaUserItem, String> {
    gitea::get_current_user(state.inner(), server_id).await
}

#[tauri::command]
async fn gitea_list_accounts(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
) -> Result<Vec<GiteaAccount>, String> {
    gitea::list_accounts(state.inner(), server_id).await
}

#[tauri::command]
async fn gitea_save_account(
    state: State<'_, Arc<AppState>>,
    input: GiteaSaveAccountInput,
) -> Result<GiteaAccount, String> {
    gitea::save_account(state.inner(), &input).await
}

#[tauri::command]
fn gitea_switch_account(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    account_id: i64,
) -> Result<Vec<GiteaAccount>, String> {
    gitea::switch_account(state.inner(), server_id, account_id)
}

#[tauri::command]
fn gitea_delete_account(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    account_id: i64,
) -> Result<Vec<GiteaAccount>, String> {
    gitea::delete_account(state.inner(), server_id, account_id)
}

#[tauri::command]
async fn gitea_service_action(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    action: String,
) -> Result<CommandExecResult, String> {
    gitea::service_action(state.inner(), server_id, &action).await
}

#[tauri::command]
async fn gitea_logs(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    lines: u32,
    filter: String,
) -> Result<String, String> {
    gitea::get_logs(state.inner(), server_id, lines, &filter).await
}

#[tauri::command]
async fn gitea_doctor(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
) -> Result<CommandExecResult, String> {
    gitea::run_doctor(state.inner(), server_id).await
}

#[tauri::command]
async fn gitea_list_repos(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    query: String,
    limit: usize,
) -> Result<Vec<GiteaRepoItem>, String> {
    gitea::list_repos(state.inner(), server_id, &query, limit).await
}

#[tauri::command]
async fn gitea_create_repo(
    state: State<'_, Arc<AppState>>,
    input: GiteaCreateRepoInput,
) -> Result<GiteaRepoItem, String> {
    gitea::create_repo(state.inner(), &input).await
}

#[tauri::command]
async fn gitea_update_repo(
    state: State<'_, Arc<AppState>>,
    input: GiteaUpdateRepoInput,
) -> Result<GiteaRepoItem, String> {
    gitea::update_repo(state.inner(), &input).await
}

#[tauri::command]
async fn gitea_sync_mirror(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    owner: String,
    repo: String,
) -> Result<String, String> {
    gitea::sync_mirror(state.inner(), server_id, &owner, &repo).await
}

#[tauri::command]
async fn gitea_delete_repo(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    owner: String,
    repo: String,
) -> Result<String, String> {
    gitea::delete_repo(state.inner(), server_id, &owner, &repo).await
}

#[tauri::command]
async fn gitea_list_users(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
) -> Result<Vec<GiteaUserItem>, String> {
    gitea::list_users(state.inner(), server_id).await
}

#[tauri::command]
async fn gitea_cli_list_users(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
) -> Result<Vec<GiteaUserItem>, String> {
    gitea::cli_list_users(state.inner(), server_id).await
}

#[tauri::command]
async fn gitea_create_user(
    state: State<'_, Arc<AppState>>,
    input: GiteaCreateUserInput,
    use_cli: bool,
) -> Result<String, String> {
    if use_cli {
        gitea::cli_create_user(state.inner(), &input).await
    } else {
        let u = gitea::create_user(state.inner(), &input).await?;
        Ok(format!("已创建用户 {}", u.login))
    }
}

#[tauri::command]
async fn gitea_update_user(
    state: State<'_, Arc<AppState>>,
    input: GiteaUpdateUserInput,
) -> Result<GiteaUserItem, String> {
    gitea::update_user(state.inner(), &input).await
}

#[tauri::command]
async fn gitea_delete_user(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    username: String,
    purge: bool,
) -> Result<String, String> {
    gitea::delete_user(state.inner(), server_id, &username, purge).await
}

#[tauri::command]
async fn gitea_cli_change_password(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    username: String,
    new_password: String,
) -> Result<String, String> {
    gitea::cli_change_password(state.inner(), server_id, &username, &new_password).await
}

#[tauri::command]
async fn gitea_list_orgs(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
) -> Result<Vec<GiteaOrgItem>, String> {
    gitea::list_orgs(state.inner(), server_id).await
}

#[tauri::command]
async fn gitea_create_org(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    username: String,
    full_name: String,
    description: String,
    visibility: String,
) -> Result<GiteaOrgItem, String> {
    gitea::create_org(
        state.inner(),
        server_id,
        &username,
        &full_name,
        &description,
        &visibility,
    )
    .await
}

#[tauri::command]
async fn gitea_list_cron(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
) -> Result<Vec<GiteaCronTask>, String> {
    gitea::list_cron(state.inner(), server_id).await
}

#[tauri::command]
async fn gitea_run_cron(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    task_name: String,
) -> Result<String, String> {
    gitea::run_cron(state.inner(), server_id, &task_name).await
}

#[tauri::command]
async fn gitea_list_backups(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    backup_dir: Option<String>,
) -> Result<GiteaBackupListResult, String> {
    gitea::list_backups(state.inner(), server_id, backup_dir.as_deref()).await
}

#[tauri::command]
async fn gitea_create_backup(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    backup_dir: Option<String>,
) -> Result<GiteaBackupItem, String> {
    gitea::create_backup(state.inner(), server_id, backup_dir.as_deref()).await
}

#[tauri::command]
async fn gitea_delete_backup(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    backup_dir: Option<String>,
    filename: String,
) -> Result<String, String> {
    gitea::delete_backup(state.inner(), server_id, backup_dir.as_deref(), &filename).await
}

#[tauri::command]
async fn gitea_https_status(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    domain: Option<String>,
) -> Result<GiteaHttpsStatus, String> {
    gitea::https_status(state.inner(), server_id, domain.as_deref()).await
}

#[tauri::command]
async fn gitea_setup_https(
    state: State<'_, Arc<AppState>>,
    input: GiteaHttpsSetupInput,
) -> Result<GiteaHttpsSetupResult, String> {
    gitea::setup_https(state.inner(), &input).await
}

#[tauri::command]
async fn gitea_renew_https(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    domain: String,
) -> Result<GiteaHttpsSetupResult, String> {
    gitea::renew_https(state.inner(), server_id, &domain).await
}

#[tauri::command]
async fn gitea_restore_nginx_backup(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
) -> Result<String, String> {
    gitea::restore_nginx_backup(state.inner(), server_id).await
}

#[tauri::command]
fn rmq_save_quick_config(
    state: State<'_, Arc<AppState>>,
    input: RmqQuickConfigInput,
) -> Result<ServerConfig, String> {
    let url = input.rmq_url.trim();
    if input.rmq_enabled && !url.is_empty() {
        rabbitmq::parse_rmq_url(url)?;
    }
    state.db.update_server_rmq_config(
        input.server_id,
        input.rmq_enabled,
        url,
        input.rmq_via_ssh_tunnel,
        &input.rmq_username,
        &input.rmq_deploy_hint,
    )?;
    if let Some(ref pwd) = input.rmq_password {
        if !pwd.is_empty() {
            state.secrets.save_secret(
                &SecretStore::rmq_password(input.server_id),
                pwd,
                true,
            )?;
        }
    }
    let srv = state
        .db
        .get_server(input.server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    Ok(hydrate_server(state.inner(), srv))
}

#[tauri::command]
async fn rmq_detect(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
) -> Result<RmqDetectionResult, String> {
    rabbitmq::detect(state.inner(), server_id).await
}

#[tauri::command]
async fn rmq_test_connection(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    rmq_url: String,
    via_ssh_tunnel: bool,
    username: String,
    password: Option<String>,
) -> Result<RmqTestResult, String> {
    rabbitmq::test_connection(
        state.inner(),
        server_id,
        &rmq_url,
        via_ssh_tunnel,
        &username,
        password.as_deref(),
    )
    .await
}

#[tauri::command]
async fn rmq_service_action(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    action: String,
) -> Result<CommandExecResult, String> {
    rabbitmq::service_action(state.inner(), server_id, &action).await
}

#[tauri::command]
async fn rmq_logs(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    lines: u32,
    filter: String,
) -> Result<String, String> {
    rabbitmq::get_logs(state.inner(), server_id, lines, &filter).await
}

#[tauri::command]
async fn rmq_enable_management(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
) -> Result<String, String> {
    rabbitmq::enable_management_plugin(state.inner(), server_id).await
}

#[tauri::command]
async fn rmq_diagnostics(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
) -> Result<CommandExecResult, String> {
    rabbitmq::run_diagnostics(state.inner(), server_id).await
}

#[tauri::command]
async fn rmq_overview(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
) -> Result<RmqOverviewResult, String> {
    rabbitmq::get_overview(state.inner(), server_id).await
}

#[tauri::command]
async fn rmq_export_definitions(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
) -> Result<String, String> {
    rabbitmq::export_definitions_json(state.inner(), server_id).await
}

#[tauri::command]
async fn rmq_list_queues(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    vhost: String,
) -> Result<Vec<RmqQueueItem>, String> {
    rabbitmq::list_queues(state.inner(), server_id, &vhost).await
}

#[tauri::command]
async fn rmq_cli_list_queues(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    vhost: String,
) -> Result<Vec<RmqQueueItem>, String> {
    rabbitmq::cli_list_queues(state.inner(), server_id, &vhost).await
}

#[tauri::command]
async fn rmq_create_queue(
    state: State<'_, Arc<AppState>>,
    input: RmqCreateQueueInput,
) -> Result<String, String> {
    rabbitmq::create_queue(state.inner(), &input).await
}

#[tauri::command]
async fn rmq_peek_queue(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    vhost: String,
    queue: String,
    count: u32,
) -> Result<Vec<RmqPeekMessage>, String> {
    rabbitmq::peek_queue(state.inner(), server_id, &vhost, &queue, count).await
}

#[tauri::command]
async fn rmq_publish_message(
    state: State<'_, Arc<AppState>>,
    input: RmqPublishInput,
) -> Result<bool, String> {
    rabbitmq::publish_message(state.inner(), &input).await
}

#[tauri::command]
async fn rmq_purge_queue(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    vhost: String,
    queue: String,
) -> Result<String, String> {
    rabbitmq::purge_queue(state.inner(), server_id, &vhost, &queue).await
}

#[tauri::command]
async fn rmq_delete_queue(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    vhost: String,
    queue: String,
) -> Result<String, String> {
    rabbitmq::delete_queue(state.inner(), server_id, &vhost, &queue).await
}

#[tauri::command]
async fn rmq_list_exchanges(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    vhost: String,
) -> Result<Vec<RmqExchangeItem>, String> {
    rabbitmq::list_exchanges(state.inner(), server_id, &vhost).await
}

#[tauri::command]
async fn rmq_create_exchange(
    state: State<'_, Arc<AppState>>,
    input: RmqCreateExchangeInput,
) -> Result<String, String> {
    rabbitmq::create_exchange(state.inner(), &input).await
}

#[tauri::command]
async fn rmq_delete_exchange(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    vhost: String,
    exchange: String,
) -> Result<String, String> {
    rabbitmq::delete_exchange(state.inner(), server_id, &vhost, &exchange).await
}

#[tauri::command]
async fn rmq_list_bindings(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    vhost: String,
) -> Result<Vec<RmqBindingItem>, String> {
    rabbitmq::list_bindings(state.inner(), server_id, &vhost).await
}

#[tauri::command]
async fn rmq_create_binding(
    state: State<'_, Arc<AppState>>,
    input: RmqCreateBindingInput,
) -> Result<String, String> {
    rabbitmq::create_binding(state.inner(), &input).await
}

#[tauri::command]
async fn rmq_delete_binding(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    vhost: String,
    exchange: String,
    destination: String,
    destination_type: String,
    properties_key: String,
) -> Result<String, String> {
    rabbitmq::delete_binding(
        state.inner(),
        server_id,
        &vhost,
        &exchange,
        &destination,
        &destination_type,
        &properties_key,
    )
    .await
}

#[tauri::command]
async fn rmq_list_connections(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
) -> Result<Vec<RmqConnectionItem>, String> {
    rabbitmq::list_connections(state.inner(), server_id).await
}

#[tauri::command]
async fn rmq_close_connection(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    conn_name: String,
) -> Result<String, String> {
    rabbitmq::close_connection(state.inner(), server_id, &conn_name).await
}

#[tauri::command]
async fn rmq_list_vhosts(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
) -> Result<Vec<RmqVhostItem>, String> {
    rabbitmq::list_vhosts(state.inner(), server_id).await
}

#[tauri::command]
async fn rmq_create_vhost(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    name: String,
    description: String,
) -> Result<String, String> {
    rabbitmq::create_vhost(state.inner(), server_id, &name, &description).await
}

#[tauri::command]
async fn rmq_delete_vhost(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    name: String,
) -> Result<String, String> {
    rabbitmq::delete_vhost(state.inner(), server_id, &name).await
}

#[tauri::command]
async fn rmq_list_users(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
) -> Result<Vec<RmqUserItem>, String> {
    rabbitmq::list_users(state.inner(), server_id).await
}

#[tauri::command]
async fn rmq_cli_list_users(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
) -> Result<Vec<RmqUserItem>, String> {
    rabbitmq::cli_list_users(state.inner(), server_id).await
}

#[tauri::command]
async fn rmq_upsert_user(
    state: State<'_, Arc<AppState>>,
    input: RmqUpsertUserInput,
    use_cli: bool,
) -> Result<String, String> {
    if use_cli {
        rabbitmq::cli_create_user(state.inner(), &input).await
    } else {
        rabbitmq::upsert_user(state.inner(), &input).await
    }
}

#[tauri::command]
async fn rmq_cli_change_password(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    username: String,
    new_password: String,
) -> Result<String, String> {
    rabbitmq::cli_change_password(state.inner(), server_id, &username, &new_password).await
}

#[tauri::command]
async fn rmq_delete_user(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    username: String,
) -> Result<String, String> {
    rabbitmq::delete_user(state.inner(), server_id, &username).await
}

#[tauri::command]
async fn rmq_list_permissions(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
) -> Result<Vec<RmqPermissionItem>, String> {
    rabbitmq::list_permissions(state.inner(), server_id).await
}

#[tauri::command]
async fn rmq_set_permission(
    state: State<'_, Arc<AppState>>,
    input: RmqSetPermissionInput,
) -> Result<String, String> {
    rabbitmq::set_permission(state.inner(), &input).await
}

#[tauri::command]
async fn rmq_list_backups(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    backup_dir: Option<String>,
) -> Result<RmqBackupListResult, String> {
    rabbitmq::list_backups(state.inner(), server_id, backup_dir.as_deref()).await
}

#[tauri::command]
async fn rmq_create_backup(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    backup_dir: Option<String>,
) -> Result<RmqBackupItem, String> {
    rabbitmq::create_backup(state.inner(), server_id, backup_dir.as_deref()).await
}

#[tauri::command]
async fn rmq_delete_backup(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    backup_dir: Option<String>,
    filename: String,
) -> Result<String, String> {
    rabbitmq::delete_backup(state.inner(), server_id, backup_dir.as_deref(), &filename).await
}

#[tauri::command]
async fn term_open(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    term_mgr: State<'_, Arc<TerminalManager>>,
    server_id: i64,
    cols: u32,
    rows: u32,
    initial_dir: Option<String>,
) -> Result<TermOpenResult, String> {
    term_mgr
        .open_session(&app, state.inner(), server_id, cols, rows, initial_dir)
        .await
}

#[tauri::command]
async fn term_write(
    term_mgr: State<'_, Arc<TerminalManager>>,
    session_id: String,
    data: String,
) -> Result<(), String> {
    term_mgr.write_input(&session_id, &data).await
}

#[tauri::command]
async fn term_resize(
    term_mgr: State<'_, Arc<TerminalManager>>,
    session_id: String,
    cols: u32,
    rows: u32,
) -> Result<(), String> {
    term_mgr.resize(&session_id, cols, rows).await
}

#[tauri::command]
async fn term_close(
    term_mgr: State<'_, Arc<TerminalManager>>,
    session_id: String,
) -> Result<(), String> {
    term_mgr.close_session(&session_id).await
}

// ───────────────────────── SSH 密钥管理命令 ─────────────────────────

#[tauri::command]
fn ssh_key_list(state: State<'_, Arc<AppState>>) -> Result<Vec<SshKeyItem>, String> {
    ssh_keys::list_keys(state.inner())
}

#[tauri::command]
async fn ssh_key_generate(
    state: State<'_, Arc<AppState>>,
    input: SshKeyGenerateInput,
) -> Result<SshKeyItem, String> {
    ssh_keys::generate_key(state.inner(), input).await
}

#[tauri::command]
fn ssh_key_import(
    state: State<'_, Arc<AppState>>,
    input: SshKeyImportInput,
) -> Result<SshKeyItem, String> {
    ssh_keys::import_key(state.inner(), input)
}

#[tauri::command]
fn ssh_key_scan_local(
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<LocalSshKeyCandidate>, String> {
    ssh_keys::scan_local_ssh_dir(&state.db)
}

#[tauri::command]
async fn ssh_key_update(
    state: State<'_, Arc<AppState>>,
    input: SshKeyUpdateInput,
) -> Result<SshKeyItem, String> {
    ssh_keys::update_key(state.inner(), input).await
}

#[tauri::command]
async fn ssh_key_change_passphrase(
    state: State<'_, Arc<AppState>>,
    input: SshKeyChangePassphraseInput,
) -> Result<SshKeyItem, String> {
    ssh_keys::change_vault_passphrase(state.inner(), input).await
}

#[tauri::command]
fn ssh_key_verify_passphrase(
    state: State<'_, Arc<AppState>>,
    key_id: i64,
    passphrase: Option<String>,
) -> Result<bool, String> {
    ssh_keys::verify_key_passphrase(state.inner(), key_id, passphrase.as_deref())
}

#[tauri::command]
fn ssh_key_export_private(
    state: State<'_, Arc<AppState>>,
    key_id: i64,
    dest_path: String,
    include_public_file: bool,
) -> Result<String, String> {
    ssh_keys::export_private_key_to_path(state.inner(), key_id, &dest_path, include_public_file)
}

#[tauri::command]
async fn ssh_key_delete(
    state: State<'_, Arc<AppState>>,
    key_id: i64,
    unbind_servers: bool,
) -> Result<Vec<i64>, String> {
    ssh_keys::delete_key(state.inner(), key_id, unbind_servers).await
}

#[tauri::command]
async fn ssh_key_deploy_to_servers(
    state: State<'_, Arc<AppState>>,
    input: SshKeyDeployInput,
) -> Result<Vec<SshKeyDeployServerResult>, String> {
    ssh_keys::deploy_key_to_servers(state.inner(), input).await
}

#[tauri::command]
async fn ssh_key_list_remote_users(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
) -> Result<Vec<RemoteUserInfo>, String> {
    ssh_keys::list_remote_users(state.inner(), server_id).await
}

#[tauri::command]
async fn ssh_key_list_remote_authorized(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    username: String,
) -> Result<RemoteAuthorizedKeysResult, String> {
    ssh_keys::list_remote_authorized_keys(state.inner(), server_id, &username).await
}

#[tauri::command]
async fn ssh_key_add_remote_authorized(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    username: String,
    public_key: String,
    options: String,
) -> Result<(bool, String), String> {
    ssh_keys::add_remote_authorized_key(state.inner(), server_id, &username, &public_key, &options)
        .await
}

#[tauri::command]
async fn ssh_key_remove_remote_authorized(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    username: String,
    line_no: usize,
    expected_fingerprint: String,
) -> Result<String, String> {
    ssh_keys::remove_remote_authorized_key(
        state.inner(),
        server_id,
        &username,
        line_no,
        &expected_fingerprint,
    )
    .await
}

#[tauri::command]
async fn ssh_key_fix_remote_perms(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    username: String,
) -> Result<String, String> {
    ssh_keys::fix_remote_ssh_perms(state.inner(), server_id, &username).await
}

#[tauri::command]
async fn ssh_key_inspect_sshd(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
) -> Result<SshdSecurityStatus, String> {
    ssh_keys::inspect_sshd(state.inner(), server_id).await
}

#[tauri::command]
async fn ssh_key_update_sshd_policy(
    state: State<'_, Arc<AppState>>,
    input: SshdPolicyUpdateInput,
) -> Result<SshdPolicyUpdateResult, String> {
    ssh_keys::update_sshd_policy(state.inner(), input).await
}

#[tauri::command]
async fn ssh_key_list_remote_keypairs(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    username: String,
) -> Result<RemoteKeyPairsResult, String> {
    ssh_keys::list_remote_keypairs(state.inner(), server_id, &username).await
}

#[tauri::command]
async fn ssh_key_generate_remote_keypair(
    state: State<'_, Arc<AppState>>,
    input: RemoteKeyGenerateInput,
) -> Result<RemoteKeyPairItem, String> {
    ssh_keys::generate_remote_keypair(state.inner(), input).await
}

#[tauri::command]
async fn ssh_key_import_remote_keypair(
    state: State<'_, Arc<AppState>>,
    input: ImportRemoteKeyInput,
) -> Result<SshKeyItem, String> {
    ssh_keys::import_remote_keypair_to_vault(state.inner(), input).await
}

#[tauri::command]
async fn ssh_key_delete_remote_keypair(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    username: String,
    filename: String,
    delete_public: bool,
) -> Result<String, String> {
    ssh_keys::delete_remote_keypair(state.inner(), server_id, &username, &filename, delete_public)
        .await
}

#[tauri::command]
async fn ssh_key_fix_remote_keypair_perm(
    state: State<'_, Arc<AppState>>,
    server_id: i64,
    username: String,
    filename: String,
) -> Result<String, String> {
    ssh_keys::fix_remote_keypair_perm(state.inner(), server_id, &username, &filename).await
}

#[tauri::command]
async fn ssh_key_import_legacy_server_keys(
    state: State<'_, Arc<AppState>>,
) -> Result<ImportLegacyServerKeysResult, String> {
    ssh_keys::import_legacy_server_keys(state.inner()).await
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let wait_pid = updater::parse_wait_pid_from_args();
    // 热更新重启时须先同步等旧进程退出，再打开 SQLite 与初始化 single-instance，
    // 避免新进程在旧进程释放单实例锁前被误判为重复启动而退出（普通冷启动零阻塞）
    updater::wait_for_old_instance_if_needed(wait_pid);
    updater::spawn_post_update_cleanup(wait_pid.is_some());
    let db = Database::open_default().expect("初始化本地 SQLite 数据库失败");
    let app_state = Arc::new(AppState::new(db));
    let term_manager = Arc::new(TerminalManager::new());
    let term_manager_quit = term_manager.clone();
    let win_state = Arc::new(WindowStateManager::open_default());
    let win_state_setup = win_state.clone();
    let win_state_event = win_state.clone();
    let win_state_quit = win_state.clone();

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.unminimize();
                let _ = win.show();
                let _ = win.set_focus();
            }
        }))
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .manage(app_state.clone())
        .manage(term_manager.clone())
        .manage(updater::UpdaterState::default())
        .setup(move |app| {
            if let Some(win) = app.get_webview_window("main") {
                win_state_setup.apply_to_window(&win);
            }

            // 系统托盘
            let show_item = MenuItem::with_id(app, "show", "打开 ServerOps 主界面", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "退出监控程序", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show_item, &quit_item])?;

            let mut tray_builder = TrayIconBuilder::new()
                .menu(&menu)
                .tooltip("ServerOps — 服务器后台监控中")
                .on_menu_event(move |app, event| match event.id.as_ref() {
                    "show" => {
                        if let Some(win) = app.get_webview_window("main") {
                            let _ = win.unminimize();
                            let _ = win.show();
                            let _ = win.set_focus();
                        }
                    }
                    "quit" => {
                        if let Some(win) = app.get_webview_window("main") {
                            win_state_quit.record_from_webview(&win);
                        }
                        tauri::async_runtime::block_on(term_manager_quit.close_all());
                        app.exit(0);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        let app = tray.app_handle();
                        if let Some(win) = app.get_webview_window("main") {
                            let _ = win.unminimize();
                            let _ = win.show();
                            let _ = win.set_focus();
                        }
                    }
                });

            if let Some(icon) = app.default_window_icon().cloned() {
                tray_builder = tray_builder.icon(icon);
            }
            tray_builder.build(app)?;

            // 启动后台轮询监控协程
            spawn_monitor_loop(app.handle().clone(), app_state.clone());
            Ok(())
        })
        .on_window_event(move |window, event| match event {
            WindowEvent::Resized(_) | WindowEvent::Moved(_) => {
                win_state_event.record_from_window(window);
            }
            WindowEvent::CloseRequested { api, .. } => {
                win_state_event.record_from_window(window);
                let _ = window.hide();
                api.prevent_close();
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            list_servers,
            save_server,
            delete_server,
            clone_server,
            reset_server_fingerprint,
            test_server_connection,
            scan_local_ssh_config,
            import_ssh_candidates,
            export_servers_json,
            import_servers_json,
            get_runtime_states,
            get_metric_history,
            trigger_poll_now,
            list_alert_channels,
            save_alert_channel,
            delete_alert_channel,
            test_alert_channel,
            list_alert_rules,
            save_alert_rule,
            delete_alert_rule,
            list_alert_events,
            list_systemd_services,
            restart_systemd_service,
            get_systemd_logs,
            list_docker_containers,
            restart_docker_container,
            get_docker_logs,
            list_quick_commands,
            save_quick_command,
            delete_quick_command,
            execute_ops_command,
            list_audit_logs,
            fs_list_dir,
            fs_create_dir,
            fs_create_file,
            fs_rename,
            fs_delete,
            fs_paste,
            fs_upload_files,
            fs_download_file,
            fs_download_to_dir,
            test_baota_connection,
            get_port_overview,
            bt_open_port,
            bt_close_port,
            term_open,
            term_write,
            term_resize,
            term_close,
            docker_overview,
            docker_list_containers,
            docker_container_action,
            docker_remove_container,
            docker_inspect,
            docker_logs,
            docker_list_images,
            docker_remove_image,
            docker_prune,
            docker_list_compose,
            docker_compose_action,
            docker_compose_command,
            docker_list_networks,
            docker_remove_network,
            docker_list_volumes,
            docker_remove_volume,
            bt_db_list,
            bt_db_add,
            bt_db_reset_password,
            bt_db_get_access,
            bt_db_set_access,
            bt_db_set_remark,
            bt_db_backup,
            bt_db_list_backups,
            bt_db_delete_backup,
            bt_db_import_sql,
            bt_db_table_info,
            bt_db_table_tool,
            bt_db_sync,
            bt_db_delete,
            gitea_save_quick_config,
            gitea_detect,
            gitea_test_connection,
            gitea_current_user,
            gitea_list_accounts,
            gitea_save_account,
            gitea_switch_account,
            gitea_delete_account,
            gitea_service_action,
            gitea_logs,
            gitea_doctor,
            gitea_list_repos,
            gitea_create_repo,
            gitea_update_repo,
            gitea_sync_mirror,
            gitea_delete_repo,
            gitea_list_users,
            gitea_cli_list_users,
            gitea_create_user,
            gitea_update_user,
            gitea_delete_user,
            gitea_cli_change_password,
            gitea_list_orgs,
            gitea_create_org,
            gitea_list_cron,
            gitea_run_cron,
            gitea_list_backups,
            gitea_create_backup,
            gitea_delete_backup,
            gitea_https_status,
            gitea_setup_https,
            gitea_renew_https,
            gitea_restore_nginx_backup,
            rmq_save_quick_config,
            rmq_detect,
            rmq_test_connection,
            rmq_service_action,
            rmq_logs,
            rmq_enable_management,
            rmq_diagnostics,
            rmq_overview,
            rmq_export_definitions,
            rmq_list_queues,
            rmq_cli_list_queues,
            rmq_create_queue,
            rmq_peek_queue,
            rmq_publish_message,
            rmq_purge_queue,
            rmq_delete_queue,
            rmq_list_exchanges,
            rmq_create_exchange,
            rmq_delete_exchange,
            rmq_list_bindings,
            rmq_create_binding,
            rmq_delete_binding,
            rmq_list_connections,
            rmq_close_connection,
            rmq_list_vhosts,
            rmq_create_vhost,
            rmq_delete_vhost,
            rmq_list_users,
            rmq_cli_list_users,
            rmq_upsert_user,
            rmq_cli_change_password,
            rmq_delete_user,
            rmq_list_permissions,
            rmq_set_permission,
            rmq_list_backups,
            rmq_create_backup,
            rmq_delete_backup,
            ssh_key_list,
            ssh_key_generate,
            ssh_key_import,
            ssh_key_scan_local,
            ssh_key_update,
            ssh_key_change_passphrase,
            ssh_key_verify_passphrase,
            ssh_key_export_private,
            ssh_key_delete,
            ssh_key_deploy_to_servers,
            ssh_key_list_remote_users,
            ssh_key_list_remote_authorized,
            ssh_key_add_remote_authorized,
            ssh_key_remove_remote_authorized,
            ssh_key_fix_remote_perms,
            ssh_key_inspect_sshd,
            ssh_key_update_sshd_policy,
            ssh_key_list_remote_keypairs,
            ssh_key_generate_remote_keypair,
            ssh_key_import_remote_keypair,
            ssh_key_delete_remote_keypair,
            ssh_key_fix_remote_keypair_perm,
            ssh_key_import_legacy_server_keys,
            updater::get_app_version,
            updater::check_for_updates,
            updater::download_update,
            updater::cancel_update_download,
            updater::apply_update_and_restart,
        ])
        .run(tauri::generate_context!())
        .expect("启动 ServerOps 桌面应用失败");
}
