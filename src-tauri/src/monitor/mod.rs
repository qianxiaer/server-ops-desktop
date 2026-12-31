use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use chrono::Utc;
use tauri::{AppHandle, Emitter};

use crate::alert::notifier::send_notification;
use crate::alert::{AlertEvaluator, EvalOutcome};
use crate::db::Database;
use crate::models::{MetricSample, NodeRuntimeState, OpsAuditLog, ServerConfig};
use crate::ops::validate_safe_command;
use crate::secret::SecretStore;
use crate::ssh::parser::{parse_metrics_output, METRICS_COLLECT_CMD};
use crate::ssh::{SshAuthKind, SshAuthMaterial, SshPool};

pub struct AppState {
    pub db: Arc<Database>,
    pub secrets: Arc<SecretStore>,
    pub ssh_pool: Arc<SshPool>,
    pub alert_eval: Arc<AlertEvaluator>,
    pub runtimes: Arc<RwLock<HashMap<i64, NodeRuntimeState>>>,
    pub last_poll_ts: Arc<RwLock<HashMap<i64, i64>>>,
}

impl AppState {
    pub fn new(db: Database) -> Self {
        Self {
            db: Arc::new(db),
            secrets: Arc::new(SecretStore::new()),
            ssh_pool: Arc::new(SshPool::new()),
            alert_eval: Arc::new(AlertEvaluator::new()),
            runtimes: Arc::new(RwLock::new(HashMap::new())),
            last_poll_ts: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// 统一解析服务器的 SSH 认证材料（密码 / 传统私钥文件 / 托管加密密钥库 PEM / 引用密钥库文件），
    /// 并同步加载节点自定义代理密码（如有）。
    pub fn resolve_server_auth(
        &self,
        server: &ServerConfig,
        override_secret: Option<&str>,
    ) -> Result<SshAuthMaterial, String> {
        let ov = override_secret.filter(|s| !s.is_empty()).map(str::to_string);
        let kind = if server.auth_type == "key" {
            if let Some(key_id) = server.ssh_key_id {
                let rec = self
                    .db
                    .get_ssh_key(key_id)?
                    .ok_or_else(|| {
                        "AUTH_FAILED: 关联的 SSH 密钥已不存在，请在服务器配置中重新选择".to_string()
                    })?;
                let passphrase = ov
                    .or_else(|| self.secrets.get_secret(&SecretStore::ssh_key_passphrase(key_id)));
                if rec.storage_mode == "vault" {
                    let pem = crate::ssh_keys::decrypt_vault_pem(&self.secrets, &rec.private_key_enc)?;
                    SshAuthKind::KeyPem { pem, passphrase }
                } else {
                    if rec.file_path.trim().is_empty() {
                        return Err("AUTH_FAILED: 关联的本机密钥文件路径为空".to_string());
                    }
                    SshAuthKind::KeyFile {
                        path: rec.file_path,
                        passphrase,
                    }
                }
            } else {
                let passphrase = ov.or_else(|| {
                    if server.id > 0 {
                        self.secrets.get_secret(&SecretStore::server_key(server.id))
                    } else {
                        None
                    }
                });
                SshAuthKind::KeyFile {
                    path: server.key_path.clone(),
                    passphrase,
                }
            }
        } else {
            let pwd = ov
                .or_else(|| {
                    if server.id > 0 {
                        self.secrets.get_secret(&SecretStore::server_key(server.id))
                    } else {
                        None
                    }
                })
                .unwrap_or_default();
            SshAuthKind::Password(pwd)
        };

        let proxy_password = if server.proxy_mode == "custom" && server.id > 0 {
            self.secrets
                .get_secret(&SecretStore::proxy_password(server.id))
        } else {
            None
        };

        Ok(SshAuthMaterial {
            kind,
            proxy_password,
        })
    }
}

pub fn spawn_monitor_loop(app: AppHandle, state: Arc<AppState>) {
    tauri::async_runtime::spawn(async move {
        let mut last_prune = Utc::now().timestamp();
        loop {
            let now = Utc::now().timestamp();
            if now - last_prune >= 3600 {
                let _ = state.db.prune_old_samples(7);
                last_prune = now;
            }

            if let Ok(servers) = state.db.list_servers() {
                for srv in servers {
                    if !srv.enabled {
                        update_disabled_state(&state, srv.id);
                        continue;
                    }
                    if !srv.auto_connect {
                        continue;
                    }
                    let should_poll = {
                        let rt = state.runtimes.read().ok();
                        let last = state.last_poll_ts.read().ok();
                        let status = rt
                            .as_ref()
                            .and_then(|m| m.get(&srv.id))
                            .map(|s| s.status.as_str())
                            .unwrap_or("idle");
                        if status == "auth_failed" || status == "fingerprint_mismatch" {
                            false
                        } else if let Some(next_retry) = rt
                            .as_ref()
                            .and_then(|m| m.get(&srv.id))
                            .and_then(|s| s.next_retry_at)
                        {
                            now >= next_retry
                        } else {
                            let prev = last.as_ref().and_then(|m| m.get(&srv.id).copied()).unwrap_or(0);
                            now - prev >= srv.poll_interval_sec as i64
                        }
                    };

                    if should_poll {
                        if let Ok(mut lp) = state.last_poll_ts.write() {
                            lp.insert(srv.id, now);
                        }
                        let app_clone = app.clone();
                        let st_clone = state.clone();
                        tauri::async_runtime::spawn(async move {
                            let _ = poll_single_server(&app_clone, &st_clone, &srv).await;
                        });
                    }
                }
            }

            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
}

fn update_disabled_state(state: &AppState, server_id: i64) {
    if let Ok(mut map) = state.runtimes.write() {
        let entry = map.entry(server_id).or_insert_with(|| NodeRuntimeState {
            server_id,
            status: "disabled".to_string(),
            last_error: String::new(),
            consecutive_failures: 0,
            next_retry_at: None,
            latest_sample: None,
        });
        entry.status = "disabled".to_string();
        entry.next_retry_at = None;
    }
}

pub async fn poll_single_server(
    app: &AppHandle,
    state: &AppState,
    server: &ServerConfig,
) -> NodeRuntimeState {
    let now = Utc::now().timestamp();
    let auth = match state.resolve_server_auth(server, None) {
        Ok(a) => a,
        Err(err) => {
            let rt_state = record_failure(app, state, server, err, now).await;
            let _ = app.emit("metric-update", &rt_state);
            return rt_state;
        }
    };
    let exec_res = state
        .ssh_pool
        .exec_command(server, &auth, METRICS_COLLECT_CMD, 20)
        .await;

    let rt_state = match exec_res {
        Ok((cmd_res, new_fp)) => {
            if let Some(fp) = new_fp {
                let _ = state.db.update_server_fingerprint(server.id, &fp);
            }
            match parse_metrics_output(server.id, &cmd_res.stdout) {
                Ok(mut sample) => {
                    if let Ok(id) = state.db.insert_metric_sample(&sample) {
                        sample.id = id;
                    }
                    let rt = NodeRuntimeState {
                        server_id: server.id,
                        status: "online".to_string(),
                        last_error: String::new(),
                        consecutive_failures: 0,
                        next_retry_at: None,
                        latest_sample: Some(sample.clone()),
                    };
                    if let Ok(mut map) = state.runtimes.write() {
                        map.insert(server.id, rt.clone());
                    }
                    evaluate_alerts(app, state, server, Some(&sample), true, now).await;
                    rt
                }
                Err(parse_err) => {
                    record_failure(app, state, server, parse_err, now).await
                }
            }
        }
        Err(err) => record_failure(app, state, server, err, now).await,
    };

    let _ = app.emit("metric-update", &rt_state);
    rt_state
}

async fn record_failure(
    app: &AppHandle,
    state: &AppState,
    server: &ServerConfig,
    err: String,
    now: i64,
) -> NodeRuntimeState {
    let (prev_fails, prev_sample) = {
        let map = state.runtimes.read().ok();
        let prev = map.as_ref().and_then(|m| m.get(&server.id));
        (
            prev.map(|s| s.consecutive_failures).unwrap_or(0),
            prev.and_then(|s| s.latest_sample.clone()),
        )
    };
    let fails = prev_fails.saturating_add(1);

    let (status, next_retry_at) = if err.starts_with("AUTH_FAILED:") {
        ("auth_failed".to_string(), None)
    } else if err.starts_with("FINGERPRINT_MISMATCH:") {
        ("fingerprint_mismatch".to_string(), None)
    } else {
        // 指数退避：5s, 15s, 30s, max_backoff_sec
        let step = match fails {
            1 => 5,
            2 => 15,
            3 => 30,
            _ => server.max_backoff_sec.max(30),
        };
        let delay = step.min(server.max_backoff_sec.max(15)) as i64;
        ("retrying".to_string(), Some(now + delay))
    };

    let offline_sample = MetricSample {
        id: 0,
        server_id: server.id,
        ts: now,
        online: false,
        cpu_pct: 0.0,
        load_1m: 0.0,
        load_5m: 0.0,
        load_15m: 0.0,
        mem_used_bytes: 0,
        mem_total_bytes: 0,
        mem_pct: 0.0,
        swap_used_bytes: 0,
        swap_total_bytes: 0,
        disk_max_pct: 0.0,
        disks: vec![],
        net_rx_bps: 0,
        net_tx_bps: 0,
        uptime_sec: 0,
    };
    let _ = state.db.insert_metric_sample(&offline_sample);

    let rt = NodeRuntimeState {
        server_id: server.id,
        status,
        last_error: err,
        consecutive_failures: fails,
        next_retry_at,
        latest_sample: prev_sample,
    };
    if let Ok(mut map) = state.runtimes.write() {
        map.insert(server.id, rt.clone());
    }

    evaluate_alerts(app, state, server, None, false, now).await;
    rt
}

async fn evaluate_alerts(
    app: &AppHandle,
    state: &AppState,
    server: &ServerConfig,
    sample: Option<&MetricSample>,
    online: bool,
    now: i64,
) {
    let Ok(rules) = state.db.list_alert_rules() else {
        return;
    };
    let Ok(channels) = state.db.list_alert_channels() else {
        return;
    };

    for rule in rules {
        let outcome = state
            .alert_eval
            .evaluate_sample(&rule, server, sample, online, now);
        match outcome {
            EvalOutcome::Fire {
                metric_value,
                message,
            } => {
                let notify_status = dispatch_to_channels(
                    app,
                    state,
                    &rule.channel_ids,
                    &channels,
                    &format!("[告警] {}", rule.name),
                    &message,
                )
                .await;

                let mut heal_out = String::new();
                if rule.auto_heal_enabled && !rule.auto_heal_cmd.trim().is_empty() && online {
                    heal_out = execute_auto_heal(state, server, &rule.auto_heal_cmd).await;
                }

                let mut ev = AlertEvaluator::build_event(
                    &rule,
                    server,
                    "firing",
                    metric_value,
                    message,
                    notify_status,
                    heal_out,
                );
                if let Ok(id) = state.db.insert_alert_event(&ev) {
                    ev.id = id;
                }
                let _ = app.emit("alert-event", &ev);
            }
            EvalOutcome::Resolve {
                metric_value,
                message,
            } => {
                let notify_status = dispatch_to_channels(
                    app,
                    state,
                    &rule.channel_ids,
                    &channels,
                    &format!("[恢复] {}", rule.name),
                    &message,
                )
                .await;
                let mut ev = AlertEvaluator::build_event(
                    &rule,
                    server,
                    "resolved",
                    metric_value,
                    message,
                    notify_status,
                    String::new(),
                );
                if let Ok(id) = state.db.insert_alert_event(&ev) {
                    ev.id = id;
                }
                let _ = app.emit("alert-event", &ev);
            }
            EvalOutcome::None => {}
        }
    }
}

async fn dispatch_to_channels(
    app: &AppHandle,
    state: &AppState,
    channel_ids: &[i64],
    all_channels: &[crate::models::AlertChannel],
    title: &str,
    body: &str,
) -> String {
    if channel_ids.is_empty() {
        return "未配置通知渠道".to_string();
    }
    let mut statuses = Vec::new();
    for ch in all_channels {
        if !ch.enabled || !channel_ids.contains(&ch.id) {
            continue;
        }
        match send_notification(app, ch, &state.secrets, title, body).await {
            Ok(()) => statuses.push(format!("{}:成功", ch.name)),
            Err(e) => statuses.push(format!("{}:失败({})", ch.name, e)),
        }
    }
    if statuses.is_empty() {
        "关联渠道均已禁用".to_string()
    } else {
        statuses.join("; ")
    }
}

async fn execute_auto_heal(state: &AppState, server: &ServerConfig, cmd: &str) -> String {
    if let Err(reason) = validate_safe_command(cmd) {
        return format!("自愈命令被安全护栏拦截: {}", reason);
    }
    let auth = match state.resolve_server_auth(server, None) {
        Ok(a) => a,
        Err(e) => return format!("自愈认证解析失败: {}", e),
    };
    match state
        .ssh_pool
        .exec_command(server, &auth, cmd, 30)
        .await
    {
        Ok((res, _)) => {
            let combined = if res.stderr.trim().is_empty() {
                res.stdout.clone()
            } else {
                format!("{}\n[stderr] {}", res.stdout, res.stderr)
            };
            let preview: String = combined.chars().take(500).collect();
            let _ = state.db.insert_audit_log(&OpsAuditLog {
                id: 0,
                server_id: server.id,
                server_name: server.name.clone(),
                source: "auto_heal".to_string(),
                command: cmd.to_string(),
                exit_code: res.exit_code,
                output_preview: preview.clone(),
                executed_at: Utc::now().timestamp(),
            });
            format!("exit={} | {}", res.exit_code, preview)
        }
        Err(e) => format!("自愈执行失败: {}", e),
    }
}
