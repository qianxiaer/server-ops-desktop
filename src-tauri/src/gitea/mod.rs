//! Gitea 双通道接管模块：
//! 1. SSH 运维层（免 Token 即用）：自动探测 Docker / Systemd 部署、启停重启、日志查看、app.ini 脱敏读取、
//!    gitea dump 备份管理、gitea doctor 体检与 gitea admin user 应急密码/用户管理。
//! 2. Gitea REST API `/api/v1` 层（配置 Access Token 后解锁，默认走 SSH 本地回环隧道）：
//!    仓库管理、镜像同步、用户/组织管理、系统 Cron 定时任务触发。

use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use chrono::Utc;
use reqwest::Method;
use serde_json::{json, Value};

use crate::models::{
    CommandExecResult, GiteaAccount, GiteaBackupItem, GiteaBackupListResult, GiteaConfigSummary,
    GiteaCreateRepoInput, GiteaCreateUserInput, GiteaCronTask, GiteaDetectionResult,
    GiteaHttpsSetupInput, GiteaHttpsSetupResult, GiteaHttpsStatus, GiteaIniEntry, GiteaOrgItem,
    GiteaRepoItem, GiteaSaveAccountInput, GiteaTestResult, GiteaUpdateRepoInput,
    GiteaUpdateUserInput, GiteaUserItem, OpsAuditLog, ServerConfig,
};
use crate::monitor::AppState;
use crate::ops::validate_identifier;
use crate::run_ssh_ops_with_timeout;
use crate::secret::SecretStore;
use crate::terminal::shell_quote_posix;

const TIMEOUT_FAST: u64 = 25;
const TIMEOUT_ACTION: u64 = 60;
const TIMEOUT_HTTPS: u64 = 180;
const TIMEOUT_DUMP: u64 = 300;
const DEFAULT_BACKUP_DIR: &str = "/www/backup/gitea";

// ───────────────────────── 校验与脱敏工具 ─────────────────────────

pub fn parse_gitea_url(raw: &str) -> Result<(String, String, u16, String), String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err("Gitea 访问地址不能为空".to_string());
    }
    let (scheme, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        ("https".to_string(), r)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        ("http".to_string(), r)
    } else {
        return Err("Gitea 访问地址必须以 http:// 或 https:// 开头".to_string());
    };

    let (authority, base_path) = match rest.find('/') {
        Some(idx) => {
            let p = rest[idx..].trim_end_matches('/').to_string();
            (&rest[..idx], p)
        }
        None => (rest, String::new()),
    };
    if authority.is_empty() {
        return Err("Gitea 访问地址缺少主机名".to_string());
    }

    let default_port = if scheme == "https" { 443 } else { 80 };

    if let Some(bracket_end) = authority.strip_prefix('[').and_then(|s| s.find(']')) {
        let host = format!("[{}]", &authority[1..1 + bracket_end]);
        let after = &authority[2 + bracket_end..];
        let port = if let Some(p_str) = after.strip_prefix(':') {
            p_str
                .parse::<u16>()
                .map_err(|_| format!("无效端口号: {}", p_str))?
        } else {
            default_port
        };
        if port == 0 {
            return Err("端口号不能为 0".to_string());
        }
        return Ok((scheme, host, port, base_path));
    }

    if let Some((host, p_str)) = authority.rsplit_once(':') {
        if host.is_empty() {
            return Err("Gitea 访问地址缺少主机名".to_string());
        }
        let port = p_str
            .parse::<u16>()
            .map_err(|_| format!("无效端口号: {}", p_str))?;
        if port == 0 {
            return Err("端口号不能为 0".to_string());
        }
        Ok((scheme, host.to_string(), port, base_path))
    } else {
        Ok((scheme, authority.to_string(), default_port, base_path))
    }
}

pub fn validate_gitea_name(raw: &str, label: &str) -> Result<String, String> {
    let s = raw.trim();
    if s.is_empty() || s.len() > 100 {
        return Err(format!("{}不能为空且长度不能超过 100 个字符", label));
    }
    if s == "." || s == ".." || s.starts_with('-') {
        return Err(format!("{}格式非法: {}", label, s));
    }
    let ok = s
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
    if !ok {
        return Err(format!(
            "{}仅支持字母、数字、下划线(_)、中划线(-)与点(.): {}",
            label, s
        ));
    }
    Ok(s.to_string())
}

pub fn validate_remote_dir(raw: &str, label: &str) -> Result<String, String> {
    let s = raw.trim().trim_end_matches('/');
    let clean = if s.is_empty() { "" } else { s };
    if clean.is_empty() || clean.len() > 512 || !clean.starts_with('/') {
        return Err(format!("{}必须是有效的服务器绝对路径（以 / 开头）", label));
    }
    if clean == "/" || clean.contains("..") || clean.chars().any(|c| c.is_control()) {
        return Err(format!("{}包含非法路径片段: {}", label, clean));
    }
    if clean.starts_with("/www/server/panel") {
        return Err("安全护栏：禁止操作宝塔面板核心目录 /www/server/panel".to_string());
    }
    Ok(clean.to_string())
}

pub fn validate_backup_filename(raw: &str) -> Result<String, String> {
    let s = raw.trim();
    if s.is_empty() || s.len() > 180 || s.contains('/') || s.contains('\\') || s.contains("..") {
        return Err(format!("无效的备份文件名: {}", raw));
    }
    let lower = s.to_ascii_lowercase();
    if !(lower.ends_with(".zip") || lower.ends_with(".tar.gz") || lower.ends_with(".tar.xz")) {
        return Err("仅允许操作 .zip / .tar.gz / .tar.xz 格式的 Gitea 备份文件".to_string());
    }
    let ok = s
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
    if !ok {
        return Err(format!("备份文件名包含非法字符: {}", s));
    }
    Ok(s.to_string())
}

fn is_sensitive_ini_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    [
        "SECRET",
        "TOKEN",
        "PASS",
        "PWD",
        "KEY",
        "COOKIE",
        "CERT",
        "SALT",
        "AUTH",
        "PRIVATE",
    ]
    .iter()
    .any(|pat| upper.contains(pat))
}

pub fn parse_app_ini_safe(raw: &str) -> GiteaConfigSummary {
    let mut summary = GiteaConfigSummary::default();
    let mut section = String::new();
    let mut entries = Vec::new();

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(';') || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') && trimmed.len() >= 2 {
            section = trimmed[1..trimmed.len() - 1].trim().to_string();
            continue;
        }
        let Some((k_raw, v_raw)) = trimmed.split_once('=') else {
            continue;
        };
        let key = k_raw.trim().to_string();
        let val = v_raw.trim().to_string();
        if key.is_empty() {
            continue;
        }
        if is_sensitive_ini_key(&key) {
            continue;
        }

        let sec_upper = section.to_ascii_uppercase();
        let key_upper = key.to_ascii_uppercase();
        match (sec_upper.as_str(), key_upper.as_str()) {
            ("", "RUN_USER") => summary.run_user = val.clone(),
            ("SERVER", "ROOT_URL") => summary.root_url = val.clone(),
            ("SERVER", "DOMAIN") => summary.domain = val.clone(),
            ("SERVER", "HTTP_PORT") => summary.http_port = val.clone(),
            ("SERVER", "SSH_PORT") => summary.ssh_port = val.clone(),
            ("SERVER", "APP_DATA_PATH") => summary.app_data_path = val.clone(),
            ("SERVER", "LFS_START_SERVER") => summary.lfs_enabled = val.clone(),
            ("DATABASE", "DB_TYPE") => summary.db_type = val.clone(),
            ("SERVICE", "DISABLE_REGISTRATION") => summary.disable_registration = val.clone(),
            ("REPOSITORY", "ROOT") => summary.repo_root = val.clone(),
            _ => {}
        }

        if entries.len() < 40 {
            entries.push(GiteaIniEntry {
                section: if section.is_empty() {
                    "DEFAULT".to_string()
                } else {
                    section.clone()
                },
                key,
                value: val,
            });
        }
    }

    summary.extra_safe_entries = entries;
    summary
}

fn record_gitea_audit(
    state: &AppState,
    srv: &ServerConfig,
    action: &str,
    ok: bool,
    detail: &str,
) {
    let _ = state.db.insert_audit_log(&OpsAuditLog {
        id: 0,
        server_id: srv.id,
        server_name: srv.name.clone(),
        source: "gitea".to_string(),
        command: action.to_string(),
        exit_code: if ok { 0 } else { 1 },
        output_preview: detail.chars().take(600).collect(),
        executed_at: Utc::now().timestamp(),
    });
}

fn jstr(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

fn format_error_chain(err: &dyn std::error::Error) -> String {
    let mut parts = vec![err.to_string()];
    let mut cur = err.source();
    while let Some(src) = cur {
        let s = src.to_string();
        if !parts.iter().any(|p| p == &s) {
            parts.push(s);
        }
        cur = src.source();
    }
    parts.join(" -> ")
}

fn ensure_ssh_ok(res: &CommandExecResult, op: &str) -> Result<(), String> {
    if res.exit_code == 0 {
        return Ok(());
    }
    let detail = if res.stderr.trim().is_empty() {
        res.stdout.trim()
    } else {
        res.stderr.trim()
    };
    let snippet: String = detail.chars().take(500).collect();
    Err(format!("{}失败 (exit {}): {}", op, res.exit_code, snippet))
}

fn split_kv_lines(raw: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let t = line.trim();
        if let Some((k, v)) = t.split_once('=') {
            out.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    out
}

fn split_section<'a>(raw: &'a str, marker: &str) -> (&'a str, &'a str) {
    match raw.find(marker) {
        Some(idx) => (&raw[..idx], &raw[idx + marker.len()..]),
        None => (raw, ""),
    }
}

// ───────────────────────── 通道一：SSH 自动探测 ─────────────────────────

pub async fn detect(state: &AppState, server_id: i64) -> Result<GiteaDetectionResult, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let hint = srv.gitea_deploy_hint.trim();
    if !hint.is_empty() {
        validate_identifier(hint, "Gitea 部署提示")?;
    }
    let hint_q = shell_quote_posix(hint);

    let script_tpl = r#"HINT=__HINT_Q__
echo "__DOCKER__"
if command -v docker >/dev/null 2>&1; then
  CID=""
  if [ -n "$HINT" ]; then
    CID=$(docker ps -a --filter "name=^/$HINT$" --format '{{.ID}}' 2>/dev/null | head -n 1)
  fi
  if [ -z "$CID" ]; then
    CID=$(docker ps -a --format '{{.ID}}\t{{.Names}}\t{{.Image}}' 2>/dev/null | awk -F'\t' 'tolower($2) ~ /gitea/ || tolower($3) ~ /gitea/ { if (tolower($2) !~ /runner|act_runner|postgres|mysql|mariadb|redis/ && tolower($3) !~ /runner|postgres|mysql|mariadb|redis/) { print $1; exit } }')
  fi
  if [ -n "$CID" ]; then
    echo "FOUND=1"
    docker inspect -f 'ID={{.Id}}{{"\n"}}NAME={{.Name}}{{"\n"}}IMAGE={{.Config.Image}}{{"\n"}}RUNNING={{.State.Running}}{{"\n"}}STATUS={{.State.Status}}{{"\n"}}COMPOSE_PROJECT={{index .Config.Labels "com.docker.compose.project"}}{{"\n"}}COMPOSE_WORKDIR={{index .Config.Labels "com.docker.compose.project.working_dir"}}' "$CID" 2>/dev/null
    docker inspect -f '{{range .Mounts}}{{.Source}} -> {{.Destination}}{{"\n"}}{{end}}' "$CID" 2>/dev/null | awk '{print "MOUNT=" $0}'
    docker port "$CID" 3000/tcp 2>/dev/null | head -n 1 | awk '{print "PORT3000=" $0}'
    docker exec "$CID" sh -c 'gitea --version 2>/dev/null || /app/gitea/gitea --version 2>/dev/null || true' 2>/dev/null | head -n 1 | awk '{print "VERSION=" $0}'
    echo "__INI__"
    docker exec "$CID" sh -c 'cat /data/gitea/conf/app.ini 2>/dev/null || cat /etc/gitea/app.ini 2>/dev/null || true' 2>/dev/null
    echo "__DU__"
    HOST_DATA=$(docker inspect -f '{{range .Mounts}}{{if eq .Destination "/data"}}{{.Source}}{{end}}{{end}}' "$CID" 2>/dev/null | head -n 1)
    echo "HOST_DATA=$HOST_DATA"
    if [ -n "$HOST_DATA" ] && [ -d "$HOST_DATA" ]; then
      du -sh "$HOST_DATA" 2>/dev/null | awk '{print "DATA_DU=" $1}'
    fi
    exit 0
  fi
fi

echo "__SYSTEMD__"
UNIT=""
if command -v systemctl >/dev/null 2>&1; then
  if [ -n "$HINT" ]; then
    UNIT="$HINT"
    case "$UNIT" in *.service) ;; *) UNIT="$UNIT.service" ;; esac
    if ! systemctl status "$UNIT" >/dev/null 2>&1 && ! systemctl cat "$UNIT" >/dev/null 2>&1; then
      UNIT=""
    fi
  fi
  if [ -z "$UNIT" ]; then
    UNIT=$(systemctl list-units --type=service --all --no-pager --no-legend 2>/dev/null | awk '$1 ~ /gitea/ {print $1; exit}')
  fi
  if [ -z "$UNIT" ]; then
    UNIT=$(systemctl list-unit-files --type=service --no-pager --no-legend 2>/dev/null | awk '$1 ~ /gitea/ {print $1; exit}')
  fi
fi
if [ -n "$UNIT" ]; then
  echo "FOUND=1"
  echo "UNIT=$UNIT"
  systemctl show "$UNIT" -p ActiveState -p SubState -p User -p WorkingDirectory -p ExecStart --no-pager 2>/dev/null
  BIN=$(systemctl show "$UNIT" -p ExecStart --value --no-pager 2>/dev/null | sed -n 's/.*path=\([^ ;]*\).*/\1/p' | head -n 1)
  if [ -z "$BIN" ]; then
    BIN=$(command -v gitea 2>/dev/null || ls /usr/local/bin/gitea /usr/bin/gitea 2>/dev/null | head -n 1)
  fi
  echo "BIN=$BIN"
  if [ -n "$BIN" ] && [ -x "$BIN" ]; then
    "$BIN" --version 2>/dev/null | head -n 1 | awk '{print "VERSION=" $0}'
  fi
  INI=$(systemctl show "$UNIT" -p ExecStart --value --no-pager 2>/dev/null | grep -oE '(-c|--config)[= ]+[^ ;}]+' | head -n 1 | sed -E 's/^(-c|--config)[= ]+//')
  if [ -z "$INI" ]; then
    for p in /etc/gitea/app.ini /var/lib/gitea/custom/conf/app.ini /opt/gitea/custom/conf/app.ini /home/git/gitea/custom/conf/app.ini; do
      if [ -f "$p" ]; then INI="$p"; break; fi
    done
  fi
  echo "INI_PATH=$INI"
  echo "__INI__"
  if [ -n "$INI" ] && [ -f "$INI" ]; then
    cat "$INI" 2>/dev/null
  fi
  echo "__DU__"
  WD=$(systemctl show "$UNIT" -p WorkingDirectory --value --no-pager 2>/dev/null)
  if [ -n "$WD" ] && [ -d "$WD" ]; then
    du -sh "$WD" 2>/dev/null | awk '{print "DATA_DU=" $1}'
  fi
fi
"#;
    let script = script_tpl.replace("__HINT_Q__", &hint_q);

    let res = run_ssh_ops_with_timeout(state, server_id, &script, "gitea", false, TIMEOUT_FAST).await?;
    let raw = &res.stdout;

    let (_, after_docker) = split_section(raw, "__DOCKER__");
    let (docker_part, after_systemd) = split_section(after_docker, "__SYSTEMD__");

    if docker_part.contains("FOUND=1") {
        let (meta_part, rest) = split_section(docker_part, "__INI__");
        let (ini_part, du_part) = split_section(rest, "__DU__");
        let mut out = GiteaDetectionResult {
            detected: true,
            deploy_mode: "docker".to_string(),
            ..Default::default()
        };
        let mut mounts: Vec<(String, String)> = Vec::new();
        for (k, v) in split_kv_lines(meta_part) {
            match k.as_str() {
                "ID" => out.container_id = v.chars().take(12).collect(),
                "NAME" => out.container_name = v.trim_start_matches('/').to_string(),
                "IMAGE" => out.container_image = v,
                "RUNNING" => out.running = v == "true",
                "STATUS" => out.status_text = v,
                "COMPOSE_PROJECT" => out.compose_project = v,
                "COMPOSE_WORKDIR" => out.compose_workdir = v,
                "VERSION" => out.version = v,
                "PORT3000" => {
                    if let Some((_, p)) = v.rsplit_once(':') {
                        if let Ok(port_num) = p.trim().parse::<u16>() {
                            out.http_port = port_num;
                        }
                    }
                }
                "MOUNT" => {
                    if let Some((src, dst)) = v.split_once(" -> ") {
                        mounts.push((src.trim().to_string(), dst.trim().to_string()));
                    }
                }
                _ => {}
            }
        }
        for (k, v) in split_kv_lines(du_part) {
            match k.as_str() {
                "HOST_DATA" => out.host_data_dir = v,
                "DATA_DU" => out.repo_disk_usage = v,
                _ => {}
            }
        }
        out.config = parse_app_ini_safe(ini_part);
        out.run_user = if out.config.run_user.is_empty() {
            "git".to_string()
        } else {
            out.config.run_user.clone()
        };
        if out.host_data_dir.is_empty() {
            if let Some((src, _)) = mounts.iter().find(|(_, dst)| dst == "/data") {
                out.host_data_dir = src.clone();
            } else if let Some((src, _)) = mounts.first() {
                out.host_data_dir = src.clone();
            }
        }
        out.app_ini_path = if !out.host_data_dir.is_empty() {
            format!("{}/gitea/conf/app.ini", out.host_data_dir.trim_end_matches('/'))
        } else {
            "/data/gitea/conf/app.ini".to_string()
        };
        out.repo_dir = if !out.host_data_dir.is_empty() {
            format!("{}/git/repositories", out.host_data_dir.trim_end_matches('/'))
        } else {
            out.config.repo_root.clone()
        };
        if out.http_port == 0 {
            out.http_port = out.config.http_port.parse::<u16>().unwrap_or(3000);
        }
        out.suggested_url = format!("http://127.0.0.1:{}", out.http_port);
        if out.status_text.is_empty() {
            out.status_text = if out.running {
                "running".to_string()
            } else {
                "exited".to_string()
            };
        }
        return Ok(out);
    }

    if after_systemd.contains("FOUND=1") {
        let (meta_part, rest) = split_section(after_systemd, "__INI__");
        let (ini_part, du_part) = split_section(rest, "__DU__");
        let mut out = GiteaDetectionResult {
            detected: true,
            deploy_mode: "systemd".to_string(),
            ..Default::default()
        };
        let mut active_state = String::new();
        let mut sub_state = String::new();
        for (k, v) in split_kv_lines(meta_part) {
            match k.as_str() {
                "UNIT" => out.service_unit = v,
                "ActiveState" => active_state = v,
                "SubState" => sub_state = v,
                "User" => out.run_user = v,
                "WorkingDirectory" => out.host_data_dir = v,
                "BIN" => out.binary_path = v,
                "INI_PATH" => out.app_ini_path = v,
                "VERSION" => out.version = v,
                _ => {}
            }
        }
        out.running = active_state == "active";
        out.status_text = if sub_state.is_empty() {
            active_state
        } else {
            format!("{} ({})", active_state, sub_state)
        };
        out.config = parse_app_ini_safe(ini_part);
        if out.run_user.is_empty() {
            out.run_user = out.config.run_user.clone();
        }
        for (k, v) in split_kv_lines(du_part) {
            if k == "DATA_DU" {
                out.repo_disk_usage = v;
            }
        }
        out.repo_dir = out.config.repo_root.clone();
        out.http_port = out.config.http_port.parse::<u16>().unwrap_or(3000);
        out.suggested_url = format!("http://127.0.0.1:{}", out.http_port);
        return Ok(out);
    }

    Ok(GiteaDetectionResult {
        detected: false,
        deploy_mode: "none".to_string(),
        notes: "未在当前服务器自动检测到 Gitea 容器或 systemd 服务；如使用非标准名称，可在配置中填写部署提示（容器名或服务名）。".to_string(),
        ..Default::default()
    })
}

async fn require_detected(state: &AppState, server_id: i64) -> Result<GiteaDetectionResult, String> {
    let det = detect(state, server_id).await?;
    if !det.detected {
        return Err("未检测到 Gitea 实例，请先确认服务器已安装 Gitea 或在配置中填写容器名/服务名提示".to_string());
    }
    Ok(det)
}

fn build_gitea_cli_prefix(det: &GiteaDetectionResult) -> Result<String, String> {
    match det.deploy_mode.as_str() {
        "docker" => {
            validate_identifier(&det.container_name, "容器")?;
            let cname = shell_quote_posix(&det.container_name);
            let run_user = if det.run_user.trim().is_empty() {
                "git".to_string()
            } else {
                validate_identifier(det.run_user.trim(), "运行用户")?;
                det.run_user.trim().to_string()
            };
            let uq = shell_quote_posix(&run_user);
            // 容器内检测指定用户是否存在，存在则加 -u 避免污染仓属主
            Ok(format!(
                "GUSER={uq}; if docker exec {cname} id \"$GUSER\" >/dev/null 2>&1; then EXEC_U=\"-u $GUSER\"; else EXEC_U=\"\"; fi; docker exec $EXEC_U {cname} gitea"
            ))
        }
        "systemd" => {
            let bin = if det.binary_path.trim().is_empty() {
                "gitea"
            } else {
                det.binary_path.trim()
            };
            let bin_q = shell_quote_posix(bin);
            let ini_flag = if det.app_ini_path.trim().is_empty() {
                String::new()
            } else {
                format!(" --config {}", shell_quote_posix(det.app_ini_path.trim()))
            };
            let core = format!("{}{}", bin_q, ini_flag);
            let ru = det.run_user.trim();
            if !ru.is_empty() && ru != "root" {
                validate_identifier(ru, "运行用户")?;
                Ok(format!("su -s /bin/sh {} -c", shell_quote_posix(ru)))
            } else {
                Ok(core)
            }
        }
        _ => Err("不支持的 Gitea 部署类型".to_string()),
    }
}

async fn run_gitea_cli(
    state: &AppState,
    server_id: i64,
    det: &GiteaDetectionResult,
    subcommand_with_args: &str,
    timeout_sec: u64,
    audit_label: Option<&str>,
) -> Result<CommandExecResult, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let cmd = match det.deploy_mode.as_str() {
        "docker" => {
            let prefix = build_gitea_cli_prefix(det)?;
            format!("{} {}", prefix, subcommand_with_args)
        }
        "systemd" => {
            let bin = if det.binary_path.trim().is_empty() {
                "gitea"
            } else {
                det.binary_path.trim()
            };
            let bin_q = shell_quote_posix(bin);
            let ini_flag = if det.app_ini_path.trim().is_empty() {
                String::new()
            } else {
                format!(" --config {}", shell_quote_posix(det.app_ini_path.trim()))
            };
            let inner = format!("{}{} {}", bin_q, ini_flag, subcommand_with_args);
            let ru = det.run_user.trim();
            if !ru.is_empty() && ru != "root" {
                validate_identifier(ru, "运行用户")?;
                format!(
                    "su -s /bin/sh {} -c {}",
                    shell_quote_posix(ru),
                    shell_quote_posix(&inner)
                )
            } else {
                inner
            }
        }
        _ => return Err("未检测到可执行的 Gitea 部署".to_string()),
    };

    let res = run_ssh_ops_with_timeout(state, server_id, &cmd, "gitea", false, timeout_sec).await?;
    if let Some(label) = audit_label {
        let preview = if res.stderr.trim().is_empty() {
            res.stdout.trim()
        } else {
            res.stderr.trim()
        };
        record_gitea_audit(state, &srv, label, res.exit_code == 0, preview);
    }
    Ok(res)
}

// ───────────────────────── 通道一：服务启停、日志、体检、应急 CLI ─────────────────────────

pub async fn service_action(
    state: &AppState,
    server_id: i64,
    action: &str,
) -> Result<CommandExecResult, String> {
    if !matches!(action, "start" | "stop" | "restart") {
        return Err(format!("不支持的服务操作: {}", action));
    }
    let det = require_detected(state, server_id).await?;
    let cmd = match det.deploy_mode.as_str() {
        "docker" => {
            validate_identifier(&det.container_name, "容器")?;
            format!("docker {} {}", action, shell_quote_posix(&det.container_name))
        }
        "systemd" => {
            validate_identifier(&det.service_unit, "服务")?;
            format!("systemctl {} {}", action, shell_quote_posix(&det.service_unit))
        }
        _ => return Err("未知的 Gitea 部署模式".to_string()),
    };
    let res = run_ssh_ops_with_timeout(state, server_id, &cmd, "gitea", true, TIMEOUT_ACTION).await?;
    ensure_ssh_ok(&res, &format!("{} Gitea 服务", action))?;
    Ok(res)
}

pub async fn get_logs(
    state: &AppState,
    server_id: i64,
    lines: u32,
    filter: &str,
) -> Result<String, String> {
    let det = require_detected(state, server_id).await?;
    let clamped = lines.clamp(20, 2000);
    let cmd = match det.deploy_mode.as_str() {
        "docker" => {
            validate_identifier(&det.container_name, "容器")?;
            format!(
                "docker logs --tail {} --timestamps {} 2>&1",
                clamped,
                shell_quote_posix(&det.container_name)
            )
        }
        "systemd" => {
            validate_identifier(&det.service_unit, "服务")?;
            format!(
                "journalctl -u {} -n {} --no-pager 2>&1",
                shell_quote_posix(&det.service_unit),
                clamped
            )
        }
        _ => return Err("未知的 Gitea 部署模式".to_string()),
    };
    let res = run_ssh_ops_with_timeout(state, server_id, &cmd, "gitea", false, TIMEOUT_FAST).await?;
    let combined = if res.stdout.trim().is_empty() {
        res.stderr
    } else {
        res.stdout
    };
    let needle = filter.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return Ok(combined);
    }
    let filtered: Vec<&str> = combined
        .lines()
        .filter(|l| l.to_ascii_lowercase().contains(&needle))
        .collect();
    Ok(filtered.join("\n"))
}

pub async fn run_doctor(state: &AppState, server_id: i64) -> Result<CommandExecResult, String> {
    let det = require_detected(state, server_id).await?;
    run_gitea_cli(
        state,
        server_id,
        &det,
        "doctor check 2>&1",
        TIMEOUT_ACTION,
        Some("gitea doctor check"),
    )
    .await
}

pub fn parse_cli_users(raw: &str) -> Vec<GiteaUserItem> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with("ID") {
            continue;
        }
        let cols: Vec<&str> = t.split_whitespace().collect();
        if cols.len() < 4 {
            continue;
        }
        let Ok(id) = cols[0].parse::<i64>() else {
            continue;
        };
        let login = cols[1].to_string();
        let email = cols[2].to_string();
        let is_active = cols
            .iter()
            .find(|c| **c == "true" || **c == "false")
            .map(|c| *c == "true")
            .unwrap_or(true);
        let bools: Vec<bool> = cols
            .iter()
            .filter(|c| **c == "true" || **c == "false")
            .map(|c| *c == "true")
            .collect();
        let is_admin = bools.get(1).copied().unwrap_or(false);
        out.push(GiteaUserItem {
            id,
            login,
            full_name: String::new(),
            email,
            is_admin,
            active: is_active,
            prohibit_login: !is_active,
            restricted: false,
            last_login: String::new(),
            created: String::new(),
            source: "cli".to_string(),
        });
    }
    out
}

pub async fn cli_list_users(state: &AppState, server_id: i64) -> Result<Vec<GiteaUserItem>, String> {
    let det = require_detected(state, server_id).await?;
    let res = run_gitea_cli(
        state,
        server_id,
        &det,
        "admin user list 2>&1",
        TIMEOUT_FAST,
        None,
    )
    .await?;
    ensure_ssh_ok(&res, "读取 Gitea CLI 用户列表")?;
    Ok(parse_cli_users(&res.stdout))
}

pub async fn cli_change_password(
    state: &AppState,
    server_id: i64,
    username: &str,
    new_password: &str,
) -> Result<String, String> {
    let uname = validate_gitea_name(username, "用户名")?;
    if new_password.len() < 6 || new_password.len() > 128 {
        return Err("新密码长度需在 6 ~ 128 位之间".to_string());
    }
    let det = require_detected(state, server_id).await?;
    let args = format!(
        "admin user change-password --username {} --password {} 2>&1",
        shell_quote_posix(&uname),
        shell_quote_posix(new_password)
    );
    let label = format!("gitea admin user change-password --username {}", uname);
    let res = run_gitea_cli(state, server_id, &det, &args, TIMEOUT_FAST, Some(&label)).await?;
    ensure_ssh_ok(&res, "重置 Gitea 用户密码")?;
    Ok(format!("已重置用户 {} 的登录密码", uname))
}

pub async fn cli_create_user(
    state: &AppState,
    input: &GiteaCreateUserInput,
) -> Result<String, String> {
    let uname = validate_gitea_name(&input.username, "用户名")?;
    let email = input.email.trim();
    if email.is_empty() || !email.contains('@') || email.len() > 160 {
        return Err("请填写有效的邮箱地址".to_string());
    }
    if input.password.len() < 6 || input.password.len() > 128 {
        return Err("用户密码长度需在 6 ~ 128 位之间".to_string());
    }
    let det = require_detected(state, input.server_id).await?;
    let mut args = format!(
        "admin user create --username {} --email {} --password {}",
        shell_quote_posix(&uname),
        shell_quote_posix(email),
        shell_quote_posix(&input.password)
    );
    if input.is_admin {
        args.push_str(" --admin");
    }
    if !input.must_change_password {
        args.push_str(" --must-change-password=false");
    }
    args.push_str(" 2>&1");
    let label = format!("gitea admin user create --username {} (admin={})", uname, input.is_admin);
    let res = run_gitea_cli(state, input.server_id, &det, &args, TIMEOUT_FAST, Some(&label)).await?;
    ensure_ssh_ok(&res, "通过 CLI 创建 Gitea 用户")?;
    Ok(format!("已创建用户 {}", uname))
}

// ───────────────────────── 通道一：在线备份 (gitea dump) ─────────────────────────

pub async fn list_backups(
    state: &AppState,
    server_id: i64,
    backup_dir: Option<&str>,
) -> Result<GiteaBackupListResult, String> {
    let dir = validate_remote_dir(
        backup_dir
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_BACKUP_DIR),
        "备份目录",
    )?;
    let dq = shell_quote_posix(&dir);
    let cmd = format!(
        r#"DIR={dq}
if [ ! -d "$DIR" ]; then exit 0; fi
find "$DIR" -maxdepth 1 -type f \( -name '*.zip' -o -name '*.tar.gz' -o -name '*.tar.xz' \) -printf '%f\t%s\t%TY-%Tm-%Td %TH:%TM:%TS\n' 2>/dev/null | sort -r"#,
        dq = dq
    );
    let res = run_ssh_ops_with_timeout(state, server_id, &cmd, "gitea", false, TIMEOUT_FAST).await?;
    let mut items = Vec::new();
    for line in res.stdout.lines() {
        let cols: Vec<&str> = line.trim().split('\t').collect();
        if cols.len() < 3 {
            continue;
        }
        let filename = cols[0].to_string();
        let size_bytes = cols[1].parse::<u64>().unwrap_or(0);
        let mtime = cols[2].split('.').next().unwrap_or(cols[2]).to_string();
        items.push(GiteaBackupItem {
            full_path: format!("{}/{}", dir, filename),
            filename,
            size_bytes,
            mtime,
        });
    }
    Ok(GiteaBackupListResult {
        backup_dir: dir,
        items,
    })
}

pub async fn create_backup(
    state: &AppState,
    server_id: i64,
    backup_dir: Option<&str>,
) -> Result<GiteaBackupItem, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let det = require_detected(state, server_id).await?;
    let dir = validate_remote_dir(
        backup_dir
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_BACKUP_DIR),
        "备份目录",
    )?;
    let ts = Utc::now().format("%Y%m%d_%H%M%S");
    let filename = format!("gitea-dump-{}.zip", ts);
    let target_path = format!("{}/{}", dir, filename);

    let dir_q = shell_quote_posix(&dir);
    let target_q = shell_quote_posix(&target_path);

    let cmd = match det.deploy_mode.as_str() {
        "docker" => {
            validate_identifier(&det.container_name, "容器")?;
            let cname = shell_quote_posix(&det.container_name);
            let tmp_in = format!("/tmp/{}", filename);
            let tmp_q = shell_quote_posix(&tmp_in);
            let ru = if det.run_user.trim().is_empty() {
                "git".to_string()
            } else {
                validate_identifier(det.run_user.trim(), "运行用户")?;
                det.run_user.trim().to_string()
            };
            let ru_q = shell_quote_posix(&ru);
            format!(
                r#"set -e
mkdir -p {dir_q}
GUSER={ru_q}
if docker exec {cname} id "$GUSER" >/dev/null 2>&1; then EXEC_U="-u $GUSER"; else EXEC_U=""; fi
docker exec $EXEC_U {cname} gitea dump -f {tmp_q} >/dev/null
docker cp {cname}:{tmp_q} {target_q}
docker exec {cname} rm -f {tmp_q} || true
stat -c '%s\t%y' {target_q}"#,
                dir_q = dir_q,
                ru_q = ru_q,
                cname = cname,
                tmp_q = tmp_q,
                target_q = target_q
            )
        }
        "systemd" => {
            let bin = if det.binary_path.trim().is_empty() {
                "gitea"
            } else {
                det.binary_path.trim()
            };
            let bin_q = shell_quote_posix(bin);
            let ini_flag = if det.app_ini_path.trim().is_empty() {
                String::new()
            } else {
                format!(" --config {}", shell_quote_posix(det.app_ini_path.trim()))
            };
            let ru = det.run_user.trim();
            if !ru.is_empty() && ru != "root" {
                validate_identifier(ru, "运行用户")?;
                let tmp_in = format!("/tmp/{}", filename);
                let tmp_q = shell_quote_posix(&tmp_in);
                let inner = format!("{}{} dump -f {}", bin_q, ini_flag, tmp_q);
                format!(
                    r#"set -e
mkdir -p {dir_q}
su -s /bin/sh {ru_q} -c {inner_q} >/dev/null
mv {tmp_q} {target_q}
stat -c '%s\t%y' {target_q}"#,
                    dir_q = dir_q,
                    ru_q = shell_quote_posix(ru),
                    inner_q = shell_quote_posix(&inner),
                    tmp_q = tmp_q,
                    target_q = target_q
                )
            } else {
                format!(
                    r#"set -e
mkdir -p {dir_q}
{bin_q}{ini_flag} dump -f {target_q} >/dev/null
stat -c '%s\t%y' {target_q}"#,
                    dir_q = dir_q,
                    bin_q = bin_q,
                    ini_flag = ini_flag,
                    target_q = target_q
                )
            }
        }
        _ => return Err("不支持的 Gitea 部署模式".to_string()),
    };

    let res = run_ssh_ops_with_timeout(state, server_id, &cmd, "gitea", false, TIMEOUT_DUMP).await?;
    record_gitea_audit(
        state,
        &srv,
        &format!("gitea dump -> {}", target_path),
        res.exit_code == 0,
        if res.exit_code == 0 {
            &res.stdout
        } else {
            &res.stderr
        },
    );
    ensure_ssh_ok(&res, "生成 Gitea 在线备份")?;

    let line = res.stdout.lines().last().unwrap_or("");
    let cols: Vec<&str> = line.trim().split('\t').collect();
    let size_bytes = cols.first().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let mtime = cols
        .get(1)
        .map(|s| s.split('.').next().unwrap_or(s).to_string())
        .unwrap_or_else(|| Utc::now().format("%Y-%m-%d %H:%M:%S").to_string());

    Ok(GiteaBackupItem {
        filename,
        full_path: target_path,
        size_bytes,
        mtime,
    })
}

pub async fn delete_backup(
    state: &AppState,
    server_id: i64,
    backup_dir: Option<&str>,
    filename: &str,
) -> Result<String, String> {
    let dir = validate_remote_dir(
        backup_dir
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_BACKUP_DIR),
        "备份目录",
    )?;
    let fname = validate_backup_filename(filename)?;
    let full_path = format!("{}/{}", dir, fname);
    let cmd = format!("rm -f {}", shell_quote_posix(&full_path));
    let res = run_ssh_ops_with_timeout(state, server_id, &cmd, "gitea", true, TIMEOUT_FAST).await?;
    ensure_ssh_ok(&res, "删除 Gitea 备份")?;
    Ok(format!("已删除备份 {}", fname))
}

// ───────────────────────── 通道二：Gitea REST API (/api/v1) ─────────────────────────

pub fn resolve_active_gitea_token(state: &AppState, server_id: i64) -> Option<String> {
    if let Ok(Some(acc)) = state.db.get_active_gitea_account(server_id) {
        if let Some(tok) = state
            .secrets
            .get_secret(&SecretStore::gitea_account_token(server_id, acc.id))
        {
            if !tok.trim().is_empty() {
                return Some(tok);
            }
        }
    }
    state
        .secrets
        .get_secret(&SecretStore::gitea_token(server_id))
        .filter(|s| !s.trim().is_empty())
}

async fn gitea_api_request(
    state: &AppState,
    server: &ServerConfig,
    override_url: Option<&str>,
    override_tunnel: Option<bool>,
    override_token: Option<&str>,
    method: Method,
    api_path: &str,
    body: Option<Value>,
) -> Result<(u16, Value), String> {
    let raw_url = override_url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| server.gitea_url.trim());
    let (scheme, host, port, base_path) = parse_gitea_url(raw_url)?;
    let via_tunnel = override_tunnel.unwrap_or(server.gitea_via_ssh_tunnel);

    let saved_token;
    let token = match override_token.map(str::trim).filter(|s| !s.is_empty()) {
        Some(t) => t,
        None => {
            saved_token = resolve_active_gitea_token(state, server.id)
                .ok_or_else(|| "尚未配置 Gitea Access Token，请先在「账号管理」中添加".to_string())?;
            saved_token.as_str()
        }
    };

    let (base_url, forward_guard) = if via_tunnel {
        let tunnel_target = if host == "localhost" || host == "127.0.0.1" {
            "127.0.0.1"
        } else {
            host.as_str()
        };
        let auth = state.resolve_server_auth(server, None)?;
        let (local_port, join_handle, new_fp) = state
            .ssh_pool
            .start_ephemeral_forward(server, &auth, tunnel_target, port)
            .await?;
        if let Some(fp) = new_fp {
            let _ = state.db.update_server_fingerprint(server.id, &fp);
        }
        (
            format!("{}://127.0.0.1:{}{}", scheme, local_port, base_path),
            Some(join_handle),
        )
    } else {
        (
            format!("{}://{}:{}{}", scheme, host, port, base_path),
            None,
        )
    };

    let url = format!("{}/api/v1{}", base_url.trim_end_matches('/'), api_path);
    let mut builder = reqwest::Client::builder()
        .danger_accept_invalid_certs(true)
        .timeout(Duration::from_secs(TIMEOUT_FAST));
    if via_tunnel {
        builder = builder.no_proxy();
    }
    let client = builder
        .build()
        .map_err(|e| format!("构建 Gitea HTTP 客户端失败: {}", e))?;

    let mut req = client
        .request(method, &url)
        .header("Authorization", format!("token {}", token))
        .header("Accept", "application/json");
    if let Some(payload) = body {
        req = req.json(&payload);
    }

    let outcome = match req.send().await {
        Ok(resp) => {
            let status_code = resp.status().as_u16();
            match resp.text().await {
                Ok(text) => {
                    if text.trim().is_empty() {
                        Ok((status_code, Value::Null))
                    } else {
                        let json = serde_json::from_str::<Value>(&text)
                            .unwrap_or_else(|_| json!({ "_raw": text }));
                        Ok((status_code, json))
                    }
                }
                Err(e) => Err(format!("读取 Gitea API 响应失败: {}", format_error_chain(&e))),
            }
        }
        Err(e) => Err(format!("请求 Gitea API 失败 ({}): {}", url, format_error_chain(&e))),
    };

    if let Some(handle) = forward_guard {
        handle.abort();
    }
    outcome
}

fn ensure_api_ok(code: u16, json: &Value, op: &str) -> Result<(), String> {
    if (200..300).contains(&code) {
        return Ok(());
    }
    if code == 401 {
        return Err("Gitea Access Token 无效或已过期 (HTTP 401)".to_string());
    }
    if code == 403 {
        return Err(format!("{}失败：当前 Token 权限不足，需要管理员权限 (HTTP 403)", op));
    }
    let msg = json
        .get("message")
        .and_then(|v| v.as_str())
        .or_else(|| json.get("_raw").and_then(|v| v.as_str()))
        .unwrap_or("未知错误");
    let snippet: String = msg.chars().take(300).collect();
    Err(format!("{}失败 (HTTP {}): {}", op, code, snippet))
}

pub async fn test_connection(
    state: &AppState,
    server_id: i64,
    gitea_url: &str,
    via_ssh_tunnel: bool,
    gitea_token: Option<&str>,
) -> Result<GiteaTestResult, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let started = Instant::now();

    let (v_code, v_json) = gitea_api_request(
        state,
        &srv,
        Some(gitea_url),
        Some(via_ssh_tunnel),
        gitea_token,
        Method::GET,
        "/version",
        None,
    )
    .await?;
    ensure_api_ok(v_code, &v_json, "校验 Gitea 版本")?;
    let version = jstr(&v_json, "version");

    let (u_code, u_json) = gitea_api_request(
        state,
        &srv,
        Some(gitea_url),
        Some(via_ssh_tunnel),
        gitea_token,
        Method::GET,
        "/user",
        None,
    )
    .await?;
    ensure_api_ok(u_code, &u_json, "获取当前 Gitea 用户")?;

    let username = jstr(&u_json, "login");
    let full_name = jstr(&u_json, "full_name");
    let email = jstr(&u_json, "email");
    let is_admin = u_json
        .get("is_admin")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let email_part = if email.is_empty() {
        String::new()
    } else {
        format!(" <{}>", email)
    };

    Ok(GiteaTestResult {
        ok: true,
        message: format!(
            "连接成功：Gitea v{} · 登录账号 {}{}{}",
            version,
            username,
            email_part,
            if is_admin { " (管理员)" } else { " (普通用户)" }
        ),
        version,
        username,
        full_name,
        email,
        is_admin,
        latency_ms: started.elapsed().as_millis() as u64,
    })
}

pub async fn get_current_user(state: &AppState, server_id: i64) -> Result<GiteaUserItem, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let (code, json) =
        gitea_api_request(state, &srv, None, None, None, Method::GET, "/user", None).await?;
    ensure_api_ok(code, &json, "获取当前 Token 归属账号")?;
    Ok(parse_user_item(&json))
}

fn hydrate_accounts(state: &AppState, server_id: i64, mut list: Vec<GiteaAccount>) -> Vec<GiteaAccount> {
    for a in &mut list {
        a.has_token = state
            .secrets
            .has_secret(&SecretStore::gitea_account_token(server_id, a.id));
    }
    list
}

pub async fn list_accounts(state: &AppState, server_id: i64) -> Result<Vec<GiteaAccount>, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let existing = state.db.list_gitea_accounts(server_id)?;
    if existing.is_empty() {
        // 无感迁移旧的单 Token 配置到多账号表
        if let Some(legacy_tok) = state
            .secrets
            .get_secret(&SecretStore::gitea_token(server_id))
            .filter(|s| !s.trim().is_empty())
        {
            let (mut uname, mut fname, mut email, mut is_admin) =
                ("已保存账号".to_string(), String::new(), String::new(), false);
            if !srv.gitea_url.trim().is_empty() {
                if let Ok((code, u_json)) = gitea_api_request(
                    state,
                    &srv,
                    None,
                    None,
                    Some(&legacy_tok),
                    Method::GET,
                    "/user",
                    None,
                )
                .await
                {
                    if (200..300).contains(&code) {
                        let u = parse_user_item(&u_json);
                        if !u.login.is_empty() {
                            uname = u.login;
                            fname = u.full_name;
                            email = u.email;
                            is_admin = u.is_admin;
                        }
                    }
                }
            }
            let label = if is_admin { "管理员" } else { "默认账号" };
            let new_id = state.db.upsert_gitea_account(
                None, server_id, label, &uname, &fname, &email, is_admin, true,
            )?;
            let _ = state.secrets.save_secret(
                &SecretStore::gitea_account_token(server_id, new_id),
                legacy_tok.trim(),
                true,
            );
            let list = state.db.list_gitea_accounts(server_id)?;
            return Ok(hydrate_accounts(state, server_id, list));
        }
    }
    Ok(hydrate_accounts(state, server_id, existing))
}

pub async fn save_account(
    state: &AppState,
    input: &GiteaSaveAccountInput,
) -> Result<GiteaAccount, String> {
    let srv = state
        .db
        .get_server(input.server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    if srv.gitea_url.trim().is_empty() {
        return Err("请先在「API 配置」中填写 Gitea 访问地址（如 http://127.0.0.1:3000）".to_string());
    }

    let provided = input.token.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let token_val = match provided {
        Some(t) => t.to_string(),
        None => {
            if let Some(id) = input.id {
                state
                    .secrets
                    .get_secret(&SecretStore::gitea_account_token(input.server_id, id))
                    .ok_or_else(|| "请填写 Gitea Access Token".to_string())?
            } else {
                return Err("请填写 Gitea Access Token".to_string());
            }
        }
    };

    let (code, u_json) = gitea_api_request(
        state,
        &srv,
        None,
        None,
        Some(&token_val),
        Method::GET,
        "/user",
        None,
    )
    .await?;
    ensure_api_ok(code, &u_json, "校验 Gitea 账号 Token")?;
    let u = parse_user_item(&u_json);
    if u.login.trim().is_empty() {
        return Err("未能从 Token 获取到有效用户名".to_string());
    }

    let target_id = if input.id.is_some() {
        input.id
    } else {
        state
            .db
            .find_gitea_account_by_username(input.server_id, &u.login)?
            .map(|a| a.id)
    };

    let label = if input.label.trim().is_empty() {
        if u.is_admin {
            "管理员".to_string()
        } else {
            "普通成员".to_string()
        }
    } else {
        input.label.trim().to_string()
    };

    let acc_id = state.db.upsert_gitea_account(
        target_id,
        input.server_id,
        &label,
        &u.login,
        &u.full_name,
        &u.email,
        u.is_admin,
        input.set_active,
    )?;
    state.secrets.save_secret(
        &SecretStore::gitea_account_token(input.server_id, acc_id),
        &token_val,
        true,
    )?;
    record_gitea_audit(
        state,
        &srv,
        &format!(
            "保存 Gitea 账号 @{} ({})",
            u.login,
            if u.is_admin { "管理员" } else { "普通成员" }
        ),
        true,
        &label,
    );

    let list = hydrate_accounts(state, input.server_id, state.db.list_gitea_accounts(input.server_id)?);
    list.into_iter()
        .find(|a| a.id == acc_id)
        .ok_or_else(|| "读取保存后的账号失败".to_string())
}

pub fn switch_account(
    state: &AppState,
    server_id: i64,
    account_id: i64,
) -> Result<Vec<GiteaAccount>, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    state.db.set_active_gitea_account(server_id, account_id)?;
    let list = hydrate_accounts(state, server_id, state.db.list_gitea_accounts(server_id)?);
    if let Some(active) = list.iter().find(|a| a.id == account_id) {
        record_gitea_audit(
            state,
            &srv,
            &format!("切换 Gitea 账号 -> @{}", active.username),
            true,
            if active.is_admin { "管理员" } else { "普通成员" },
        );
    }
    Ok(list)
}

pub fn delete_account(
    state: &AppState,
    server_id: i64,
    account_id: i64,
) -> Result<Vec<GiteaAccount>, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let prev = state.db.list_gitea_accounts(server_id)?;
    let removed_name = prev
        .iter()
        .find(|a| a.id == account_id)
        .map(|a| a.username.clone())
        .unwrap_or_default();

    state.db.delete_gitea_account(server_id, account_id)?;
    state
        .secrets
        .delete_secret(&SecretStore::gitea_account_token(server_id, account_id));

    let remaining = state.db.list_gitea_accounts(server_id)?;
    if remaining.is_empty() {
        state.secrets.delete_secret(&SecretStore::gitea_token(server_id));
    }
    record_gitea_audit(
        state,
        &srv,
        &format!("删除 Gitea 账号 @{}", removed_name),
        true,
        "deleted",
    );
    Ok(hydrate_accounts(state, server_id, remaining))
}

fn parse_repo_item(v: &Value) -> GiteaRepoItem {
    let owner = v
        .get("owner")
        .and_then(|o| o.get("login").or_else(|| o.get("username")))
        .and_then(|s| s.as_str())
        .unwrap_or("")
        .to_string();
    let perms = v.get("permissions");
    let can_admin = perms
        .and_then(|p| p.get("admin"))
        .and_then(|x| x.as_bool())
        .unwrap_or(false);
    let can_push = perms
        .and_then(|p| p.get("push"))
        .and_then(|x| x.as_bool())
        .unwrap_or(false);
    let can_pull = perms
        .and_then(|p| p.get("pull"))
        .and_then(|x| x.as_bool())
        .unwrap_or(false);
    GiteaRepoItem {
        id: v.get("id").and_then(|x| x.as_i64()).unwrap_or(0),
        owner,
        name: jstr(v, "name"),
        full_name: jstr(v, "full_name"),
        description: jstr(v, "description"),
        private: v.get("private").and_then(|x| x.as_bool()).unwrap_or(false),
        fork: v.get("fork").and_then(|x| x.as_bool()).unwrap_or(false),
        mirror: v.get("mirror").and_then(|x| x.as_bool()).unwrap_or(false),
        archived: v.get("archived").and_then(|x| x.as_bool()).unwrap_or(false),
        empty: v.get("empty").and_then(|x| x.as_bool()).unwrap_or(false),
        default_branch: jstr(v, "default_branch"),
        size_kb: v.get("size").and_then(|x| x.as_u64()).unwrap_or(0),
        stars_count: v.get("stars_count").and_then(|x| x.as_u64()).unwrap_or(0),
        forks_count: v.get("forks_count").and_then(|x| x.as_u64()).unwrap_or(0),
        open_issues_count: v
            .get("open_issues_count")
            .and_then(|x| x.as_u64())
            .unwrap_or(0),
        html_url: jstr(v, "html_url"),
        clone_url: jstr(v, "clone_url"),
        ssh_url: jstr(v, "ssh_url"),
        updated_at: jstr(v, "updated_at"),
        relation: String::new(),
        can_admin,
        can_push,
        can_pull,
    }
}

fn classify_repo_relation(
    repo: &GiteaRepoItem,
    my_login_lower: &str,
    my_is_admin: bool,
    my_orgs: &std::collections::HashSet<String>,
    all_orgs: &std::collections::HashSet<String>,
    affiliated_ids: &std::collections::HashSet<i64>,
) -> &'static str {
    let owner_lower = repo.owner.trim().to_lowercase();
    if !my_login_lower.is_empty() && owner_lower == my_login_lower {
        "owner"
    } else if my_orgs.contains(&owner_lower) {
        "org"
    } else if affiliated_ids.contains(&repo.id)
        || (!my_is_admin
            && !my_login_lower.is_empty()
            && (repo.private || repo.can_push || repo.can_admin))
    {
        "collaborator"
    } else if all_orgs.contains(&owner_lower) {
        "org"
    } else if my_is_admin {
        "other"
    } else if !my_login_lower.is_empty() {
        "public"
    } else {
        ""
    }
}

pub async fn list_repos(
    state: &AppState,
    server_id: i64,
    query: &str,
    limit: usize,
) -> Result<Vec<GiteaRepoItem>, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let q_encoded: String = query
        .trim()
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.') {
                (b as char).to_string()
            } else {
                format!("%{:02X}", b)
            }
        })
        .collect();
    let lim = limit.clamp(1, 200);
    let path = format!("/repos/search?q={}&limit={}&sort=updated&order=desc", q_encoded, lim);
    let (search_res, user_res, orgs_res, user_repos_res) = tokio::join!(
        gitea_api_request(state, &srv, None, None, None, Method::GET, &path, None),
        gitea_api_request(state, &srv, None, None, None, Method::GET, "/user", None),
        gitea_api_request(state, &srv, None, None, None, Method::GET, "/user/orgs?limit=100", None),
        gitea_api_request(state, &srv, None, None, None, Method::GET, "/user/repos?limit=200", None),
    );
    let (code, json) = search_res?;
    ensure_api_ok(code, &json, "查询仓库列表")?;
    let arr = json
        .get("data")
        .and_then(|d| d.as_array())
        .or_else(|| json.as_array())
        .ok_or_else(|| "Gitea 仓库响应格式异常".to_string())?;

    let (my_login_lower, my_is_admin) = match user_res {
        Ok((200..=299, u)) => (
            u.get("login")
                .or_else(|| u.get("username"))
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .trim()
                .to_lowercase(),
            u.get("is_admin").and_then(|x| x.as_bool()).unwrap_or(false),
        ),
        _ => (String::new(), false),
    };

    let mut my_orgs = std::collections::HashSet::new();
    if let Ok((200..=299, org_json)) = orgs_res {
        if let Some(org_arr) = org_json.as_array() {
            for item in org_arr {
                let uname = item
                    .get("username")
                    .or_else(|| item.get("name"))
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_lowercase();
                if !uname.is_empty() {
                    my_orgs.insert(uname);
                }
            }
        }
    }

    let mut affiliated_ids = std::collections::HashSet::new();
    if let Ok((200..=299, repo_json)) = user_repos_res {
        if let Some(repo_arr) = repo_json.as_array() {
            for item in repo_arr {
                if let Some(id) = item.get("id").and_then(|x| x.as_i64()) {
                    affiliated_ids.insert(id);
                }
            }
        }
    }

    let mut all_orgs = std::collections::HashSet::new();
    if my_is_admin {
        if let Ok((200..=299, admin_org_json)) = gitea_api_request(
            state,
            &srv,
            None,
            None,
            None,
            Method::GET,
            "/admin/orgs?limit=100",
            None,
        )
        .await
        {
            if let Some(org_arr) = admin_org_json.as_array() {
                for item in org_arr {
                    let uname = item
                        .get("username")
                        .or_else(|| item.get("name"))
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_lowercase();
                    if !uname.is_empty() {
                        all_orgs.insert(uname);
                    }
                }
            }
        }
    }

    let mut items: Vec<GiteaRepoItem> = arr.iter().map(parse_repo_item).collect();
    for r in &mut items {
        r.relation = classify_repo_relation(
            r,
            &my_login_lower,
            my_is_admin,
            &my_orgs,
            &all_orgs,
            &affiliated_ids,
        )
        .to_string();
    }
    Ok(items)
}

pub async fn create_repo(state: &AppState, input: &GiteaCreateRepoInput) -> Result<GiteaRepoItem, String> {
    let srv = state
        .db
        .get_server(input.server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let name = validate_gitea_name(&input.name, "仓库名称")?;
    let owner_org = input.owner_org.trim();
    let path = if owner_org.is_empty() {
        "/user/repos".to_string()
    } else {
        let org = validate_gitea_name(owner_org, "组织名称")?;
        format!("/orgs/{}/repos", org)
    };
    let mut payload = json!({
        "name": name,
        "description": input.description.trim(),
        "private": input.private,
        "auto_init": input.auto_init,
    });
    if !input.default_branch.trim().is_empty() {
        payload["default_branch"] = json!(input.default_branch.trim());
    }
    if !input.gitignores.trim().is_empty() {
        payload["gitignores"] = json!(input.gitignores.trim());
    }
    if !input.license.trim().is_empty() {
        payload["license"] = json!(input.license.trim());
    }

    let (code, json) =
        gitea_api_request(state, &srv, None, None, None, Method::POST, &path, Some(payload)).await?;
    record_gitea_audit(
        state,
        &srv,
        &format!("API 创建仓库 {}/{}", if owner_org.is_empty() { "self" } else { owner_org }, name),
        (200..300).contains(&code),
        &format!("HTTP {}", code),
    );
    ensure_api_ok(code, &json, "创建仓库")?;
    Ok(parse_repo_item(&json))
}

pub async fn update_repo(state: &AppState, input: &GiteaUpdateRepoInput) -> Result<GiteaRepoItem, String> {
    let srv = state
        .db
        .get_server(input.server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let owner = validate_gitea_name(&input.owner, "仓库所有者")?;
    let repo = validate_gitea_name(&input.repo, "仓库名称")?;
    let mut payload = serde_json::Map::new();
    if let Some(ref d) = input.description {
        payload.insert("description".to_string(), json!(d.trim()));
    }
    if let Some(p) = input.private {
        payload.insert("private".to_string(), json!(p));
    }
    if let Some(a) = input.archived {
        payload.insert("archived".to_string(), json!(a));
    }
    let path = format!("/repos/{}/{}", owner, repo);
    let (code, json) = gitea_api_request(
        state,
        &srv,
        None,
        None,
        None,
        Method::PATCH,
        &path,
        Some(Value::Object(payload)),
    )
    .await?;
    record_gitea_audit(
        state,
        &srv,
        &format!("API 更新仓库 {}/{}", owner, repo),
        (200..300).contains(&code),
        &format!("HTTP {}", code),
    );
    ensure_api_ok(code, &json, "更新仓库设置")?;
    Ok(parse_repo_item(&json))
}

pub async fn sync_mirror(
    state: &AppState,
    server_id: i64,
    owner: &str,
    repo: &str,
) -> Result<String, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let o = validate_gitea_name(owner, "仓库所有者")?;
    let r = validate_gitea_name(repo, "仓库名称")?;
    let path = format!("/repos/{}/{}/mirror-sync", o, r);
    let (code, json) =
        gitea_api_request(state, &srv, None, None, None, Method::POST, &path, None).await?;
    record_gitea_audit(
        state,
        &srv,
        &format!("API 触发镜像同步 {}/{}", o, r),
        (200..300).contains(&code),
        &format!("HTTP {}", code),
    );
    ensure_api_ok(code, &json, "触发镜像同步")?;
    Ok(format!("已触发 {}/{} 镜像同步", o, r))
}

pub async fn delete_repo(
    state: &AppState,
    server_id: i64,
    owner: &str,
    repo: &str,
) -> Result<String, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let o = validate_gitea_name(owner, "仓库所有者")?;
    let r = validate_gitea_name(repo, "仓库名称")?;
    let path = format!("/repos/{}/{}", o, r);
    let (code, json) =
        gitea_api_request(state, &srv, None, None, None, Method::DELETE, &path, None).await?;
    record_gitea_audit(
        state,
        &srv,
        &format!("API 删除仓库 {}/{}", o, r),
        (200..300).contains(&code),
        &format!("HTTP {}", code),
    );
    ensure_api_ok(code, &json, "删除仓库")?;
    Ok(format!("已删除仓库 {}/{}", o, r))
}

fn parse_user_item(v: &Value) -> GiteaUserItem {
    GiteaUserItem {
        id: v.get("id").and_then(|x| x.as_i64()).unwrap_or(0),
        login: jstr(v, "login"),
        full_name: jstr(v, "full_name"),
        email: jstr(v, "email"),
        is_admin: v.get("is_admin").and_then(|x| x.as_bool()).unwrap_or(false),
        active: v.get("active").and_then(|x| x.as_bool()).unwrap_or(true),
        prohibit_login: v
            .get("prohibit_login")
            .and_then(|x| x.as_bool())
            .unwrap_or(false),
        restricted: v
            .get("restricted")
            .and_then(|x| x.as_bool())
            .unwrap_or(false),
        last_login: jstr(v, "last_login"),
        created: jstr(v, "created"),
        source: "api".to_string(),
    }
}

pub async fn list_users(state: &AppState, server_id: i64) -> Result<Vec<GiteaUserItem>, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let (code, json) = gitea_api_request(
        state,
        &srv,
        None,
        None,
        None,
        Method::GET,
        "/admin/users?limit=100",
        None,
    )
    .await?;
    ensure_api_ok(code, &json, "读取全站用户列表")?;
    let arr = json
        .as_array()
        .ok_or_else(|| "Gitea 用户列表响应格式异常".to_string())?;
    Ok(arr.iter().map(parse_user_item).collect())
}

pub async fn create_user(state: &AppState, input: &GiteaCreateUserInput) -> Result<GiteaUserItem, String> {
    let srv = state
        .db
        .get_server(input.server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let uname = validate_gitea_name(&input.username, "用户名")?;
    let email = input.email.trim();
    if email.is_empty() || !email.contains('@') {
        return Err("请填写有效的邮箱地址".to_string());
    }
    if input.password.len() < 6 {
        return Err("用户密码长度不能少于 6 位".to_string());
    }
    let payload = json!({
        "username": uname,
        "email": email,
        "password": input.password,
        "full_name": input.full_name.trim(),
        "must_change_password": input.must_change_password,
        "send_notify": false,
    });
    let (code, json) = gitea_api_request(
        state,
        &srv,
        None,
        None,
        None,
        Method::POST,
        "/admin/users",
        Some(payload),
    )
    .await?;
    record_gitea_audit(
        state,
        &srv,
        &format!("API 创建用户 {}", uname),
        (200..300).contains(&code),
        &format!("HTTP {}", code),
    );
    ensure_api_ok(code, &json, "创建用户")?;

    let mut user = parse_user_item(&json);
    if input.is_admin && !user.is_admin {
        let _ = update_user(
            state,
            &GiteaUpdateUserInput {
                server_id: input.server_id,
                username: uname.clone(),
                email: None,
                password: None,
                active: None,
                is_admin: Some(true),
                prohibit_login: None,
            },
        )
        .await;
        user.is_admin = true;
    }
    Ok(user)
}

pub async fn update_user(state: &AppState, input: &GiteaUpdateUserInput) -> Result<GiteaUserItem, String> {
    let srv = state
        .db
        .get_server(input.server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let uname = validate_gitea_name(&input.username, "用户名")?;
    let mut payload = serde_json::Map::new();
    payload.insert("login_name".to_string(), json!(uname));
    if let Some(ref email) = input.email {
        if !email.trim().is_empty() {
            payload.insert("email".to_string(), json!(email.trim()));
        }
    }
    if let Some(ref pwd) = input.password {
        if !pwd.is_empty() {
            if pwd.len() < 6 {
                return Err("密码长度不能少于 6 位".to_string());
            }
            payload.insert("password".to_string(), json!(pwd));
        }
    }
    if let Some(active) = input.active {
        payload.insert("active".to_string(), json!(active));
    }
    if let Some(admin) = input.is_admin {
        payload.insert("admin".to_string(), json!(admin));
    }
    if let Some(prohibit) = input.prohibit_login {
        payload.insert("prohibit_login".to_string(), json!(prohibit));
    }

    let path = format!("/admin/users/{}", uname);
    let (code, json) = gitea_api_request(
        state,
        &srv,
        None,
        None,
        None,
        Method::PATCH,
        &path,
        Some(Value::Object(payload)),
    )
    .await?;
    record_gitea_audit(
        state,
        &srv,
        &format!("API 更新用户 {}", uname),
        (200..300).contains(&code),
        &format!("HTTP {}", code),
    );
    ensure_api_ok(code, &json, "更新用户")?;
    Ok(parse_user_item(&json))
}

pub async fn delete_user(
    state: &AppState,
    server_id: i64,
    username: &str,
    purge: bool,
) -> Result<String, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let uname = validate_gitea_name(username, "用户名")?;
    let path = format!("/admin/users/{}?purge={}", uname, purge);
    let (code, json) =
        gitea_api_request(state, &srv, None, None, None, Method::DELETE, &path, None).await?;
    record_gitea_audit(
        state,
        &srv,
        &format!("API 删除用户 {} (purge={})", uname, purge),
        (200..300).contains(&code),
        &format!("HTTP {}", code),
    );
    ensure_api_ok(code, &json, "删除用户")?;
    Ok(format!("已删除用户 {}", uname))
}

pub async fn list_orgs(state: &AppState, server_id: i64) -> Result<Vec<GiteaOrgItem>, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let (code, json) = gitea_api_request(
        state,
        &srv,
        None,
        None,
        None,
        Method::GET,
        "/admin/orgs?limit=100",
        None,
    )
    .await?;
    let (final_code, final_json) = if code == 403 || code == 404 {
        gitea_api_request(
            state,
            &srv,
            None,
            None,
            None,
            Method::GET,
            "/user/orgs?limit=100",
            None,
        )
        .await?
    } else {
        (code, json)
    };
    ensure_api_ok(final_code, &final_json, "读取组织列表")?;
    let arr = final_json
        .as_array()
        .ok_or_else(|| "Gitea 组织响应格式异常".to_string())?;
    Ok(arr
        .iter()
        .map(|v| GiteaOrgItem {
            id: v.get("id").and_then(|x| x.as_i64()).unwrap_or(0),
            username: jstr(v, "username"),
            full_name: jstr(v, "full_name"),
            description: jstr(v, "description"),
            visibility: jstr(v, "visibility"),
            website: jstr(v, "website"),
        })
        .collect())
}

pub async fn create_org(
    state: &AppState,
    server_id: i64,
    username: &str,
    full_name: &str,
    description: &str,
    visibility: &str,
) -> Result<GiteaOrgItem, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let uname = validate_gitea_name(username, "组织标识")?;
    let vis = match visibility.trim() {
        "private" | "limited" | "public" => visibility.trim(),
        _ => "public",
    };
    let payload = json!({
        "username": uname,
        "full_name": full_name.trim(),
        "description": description.trim(),
        "visibility": vis,
    });
    let (code, json) =
        gitea_api_request(state, &srv, None, None, None, Method::POST, "/orgs", Some(payload)).await?;
    record_gitea_audit(
        state,
        &srv,
        &format!("API 创建组织 {}", uname),
        (200..300).contains(&code),
        &format!("HTTP {}", code),
    );
    ensure_api_ok(code, &json, "创建组织")?;
    Ok(GiteaOrgItem {
        id: json.get("id").and_then(|x| x.as_i64()).unwrap_or(0),
        username: jstr(&json, "username"),
        full_name: jstr(&json, "full_name"),
        description: jstr(&json, "description"),
        visibility: jstr(&json, "visibility"),
        website: jstr(&json, "website"),
    })
}

pub async fn list_cron(state: &AppState, server_id: i64) -> Result<Vec<GiteaCronTask>, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let (code, json) = gitea_api_request(
        state,
        &srv,
        None,
        None,
        None,
        Method::GET,
        "/admin/cron?limit=100",
        None,
    )
    .await?;
    ensure_api_ok(code, &json, "读取 Cron 维护任务")?;
    let arr = json
        .as_array()
        .ok_or_else(|| "Cron 任务响应格式异常".to_string())?;
    Ok(arr
        .iter()
        .map(|v| GiteaCronTask {
            name: jstr(v, "name"),
            schedule: jstr(v, "schedule"),
            next: jstr(v, "next"),
            prev: jstr(v, "prev"),
            exec_times: v.get("exec_times").and_then(|x| x.as_u64()).unwrap_or(0),
        })
        .collect())
}

pub async fn run_cron(state: &AppState, server_id: i64, task_name: &str) -> Result<String, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let name = validate_gitea_name(task_name, "Cron 任务名")?;
    let path = format!("/admin/cron/{}", name);
    let (code, json) =
        gitea_api_request(state, &srv, None, None, None, Method::POST, &path, None).await?;
    record_gitea_audit(
        state,
        &srv,
        &format!("API 触发 Cron {}", name),
        (200..300).contains(&code),
        &format!("HTTP {}", code),
    );
    ensure_api_ok(code, &json, "触发 Cron 任务")?;
    Ok(format!("已触发定时任务 {}", name))
}

// ───────────────────────── 域名反代 (Nginx) & HTTPS 证书 (acme.sh) ─────────────────────────

pub fn validate_domain(raw: &str) -> Result<String, String> {
    let mut s = raw.trim().to_ascii_lowercase();
    if let Some(rest) = s.strip_prefix("https://") {
        s = rest.to_string();
    } else if let Some(rest) = s.strip_prefix("http://") {
        s = rest.to_string();
    }
    if let Some((host_only, _)) = s.split_once('/') {
        s = host_only.to_string();
    }
    let s = s.trim_end_matches('.').trim().to_string();
    if s.parse::<std::net::IpAddr>().is_ok() {
        return Err("不能填写 IP 地址，请输入真实域名（例如 git.askzhao.site）".to_string());
    }
    if s.len() < 3 || s.len() > 253 || !s.contains('.') {
        return Err(format!("请输入有效的二级/一级域名（如 git.askzhao.site）: {}", raw));
    }
    let labels: Vec<&str> = s.split('.').collect();
    if let Some(tld) = labels.last() {
        if tld.chars().all(|c| c.is_ascii_digit()) {
            return Err("域名顶级后缀不能为纯数字，请输入真实域名（如 git.askzhao.site）".to_string());
        }
    }
    for label in labels {
        if label.is_empty() || label.len() > 63 || label.starts_with('-') || label.ends_with('-') {
            return Err(format!("域名格式不合法: {}", s));
        }
        if !label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Err(format!("域名包含非法字符: {}", s));
        }
    }
    Ok(s)
}

pub fn validate_optional_email(raw: &str, domain: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(format!("admin@{}", domain));
    }
    if trimmed.len() > 160 || !trimmed.contains('@') {
        return Err("证书通知邮箱格式不正确".to_string());
    }
    let ok = trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '@' | '.' | '_' | '-' | '+'));
    if !ok {
        return Err("邮箱包含非法字符".to_string());
    }
    Ok(trimmed.to_string())
}

pub fn render_nginx_http_bootstrap(domain: &str, upstream_port: u16) -> String {
    format!(
        r#"# Managed by ServerOps (Gitea HTTPS bootstrap)
server {{
    listen 80;
    server_name {domain};

    location ^~ /.well-known/acme-challenge/ {{
        root /var/www/acme-challenge;
        default_type "text/plain";
        allow all;
    }}

    location / {{
        proxy_pass http://127.0.0.1:{port};
        proxy_http_version 1.1;
        proxy_set_header Host $host;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection "upgrade";
    }}
}}
"#,
        domain = domain,
        port = upstream_port
    )
}

pub fn render_nginx_https_conf(
    domain: &str,
    upstream_port: u16,
    cert_dir: &str,
    max_body_mb: u32,
) -> String {
    format!(
        r#"# Managed by ServerOps (Gitea HTTPS Reverse Proxy)
server {{
    listen 80;
    server_name {domain};

    location ^~ /.well-known/acme-challenge/ {{
        root /var/www/acme-challenge;
        default_type "text/plain";
        allow all;
    }}

    location / {{
        return 301 https://$host$request_uri;
    }}
}}

server {{
    listen 443 ssl http2;
    server_name {domain};

    ssl_certificate {cert_dir}/fullchain.pem;
    ssl_certificate_key {cert_dir}/privkey.pem;
    ssl_protocols TLSv1.2 TLSv1.3;
    ssl_prefer_server_ciphers on;
    ssl_session_cache shared:SSL:10m;
    ssl_session_timeout 10m;

    client_max_body_size {max_body}m;

    location / {{
        proxy_pass http://127.0.0.1:{port};
        proxy_http_version 1.1;
        proxy_set_header Host $host;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection "upgrade";
        proxy_read_timeout 300s;
        proxy_send_timeout 300s;
    }}
}}
"#,
        domain = domain,
        cert_dir = cert_dir,
        max_body = max_body_mb.clamp(10, 4096),
        port = upstream_port
    )
}

fn extract_domain_from_url(raw: &str) -> String {
    let t = raw.trim();
    if t.is_empty() {
        return String::new();
    }
    if let Ok((_, host, _, _)) = parse_gitea_url(t) {
        if host != "localhost" && host.parse::<std::net::IpAddr>().is_err() && host.contains('.') {
            return validate_domain(&host).unwrap_or_default();
        }
    }
    String::new()
}

pub async fn https_status(
    state: &AppState,
    server_id: i64,
    domain_hint: Option<&str>,
) -> Result<GiteaHttpsStatus, String> {
    let det = detect(state, server_id).await.unwrap_or_default();
    let domain = match domain_hint.map(str::trim).filter(|s| !s.is_empty()) {
        Some(d) => validate_domain(d)?,
        None => {
            let from_cfg = det.config.domain.trim();
            if !from_cfg.is_empty()
                && from_cfg != "localhost"
                && from_cfg.parse::<std::net::IpAddr>().is_err()
            {
                validate_domain(from_cfg).unwrap_or_default()
            } else {
                extract_domain_from_url(&det.config.root_url)
            }
        }
    };

    let upstream_port = if det.http_port > 0 { det.http_port } else { 3000 };
    let domain_q = shell_quote_posix(&domain);
    let tpl = r#"DOM=__DOMAIN_Q__
UP_PORT=__UP_PORT__
echo "P80=$(ss -tulnpH 'sport = :80' 2>/dev/null | head -n 1)"
echo "P443=$(ss -tulnpH 'sport = :443' 2>/dev/null | head -n 1)"
NGX_BIN=""
for p in /www/server/nginx/sbin/nginx "$(command -v nginx 2>/dev/null)"; do
  if [ -n "$p" ] && [ -x "$p" ]; then NGX_BIN="$p"; break; fi
done
echo "NGX_BIN=$NGX_BIN"
if [ -n "$NGX_BIN" ]; then
  echo "NGX_VER=$($NGX_BIN -v 2>&1 | head -n 1)"
fi
VHOST_DIR=""
for d in /www/server/panel/vhost/nginx /etc/nginx/conf.d /etc/nginx/sites-enabled; do
  if [ -d "$d" ]; then VHOST_DIR="$d"; break; fi
done
echo "VHOST_DIR=$VHOST_DIR"
ACME_BIN=""
for a in /root/.acme.sh/acme.sh "$(command -v acme.sh 2>/dev/null)"; do
  if [ -n "$a" ] && [ -x "$a" ]; then ACME_BIN="$a"; break; fi
done
echo "ACME_BIN=$ACME_BIN"
IP_BAK=$(ls -t /tmp/serverops-nginx-bak-[0-9]*.*.[0-9]*.conf 2>/dev/null | head -n 1 || true)
echo "IP_BAK=$IP_BAK"
PROBE=$(curl -sS --max-time 3 "http://127.0.0.1:$UP_PORT/api/v1/version" 2>/dev/null | tr '\n' ' ' | head -c 160 || true)
echo "UP_PROBE=$PROBE"
if [ -n "$DOM" ]; then
  if [ -n "$VHOST_DIR" ] && [ -f "$VHOST_DIR/$DOM.conf" ]; then
    echo "VHOST_CONF=$VHOST_DIR/$DOM.conf"
    echo "VHOST_EXISTS=1"
  elif [ -n "$VHOST_DIR" ]; then
    echo "VHOST_CONF=$VHOST_DIR/$DOM.conf"
    echo "VHOST_EXISTS=0"
  fi
  echo "DNS_IPS=$(getent ahosts "$DOM" 2>/dev/null | awk '{print $1}' | sort -u | tr '\n' ',' | sed 's/,$//')"
  CERT_P=""
  for c in "/etc/ssl/serverops-gitea/$DOM/fullchain.pem" "/www/server/panel/vhost/cert/$DOM/fullchain.pem" "/etc/letsencrypt/live/$DOM/fullchain.pem"; do
    if [ -f "$c" ]; then CERT_P="$c"; break; fi
  done
  echo "CERT_PATH=$CERT_P"
  if [ -n "$CERT_P" ] && command -v openssl >/dev/null 2>&1; then
    echo "CERT_EXISTS=1"
    echo "CERT_ISSUER=$(openssl x509 -in "$CERT_P" -noout -issuer 2>/dev/null | sed 's/^issuer=//')"
    echo "CERT_SUBJECT=$(openssl x509 -in "$CERT_P" -noout -subject 2>/dev/null | sed 's/^subject=//')"
    NB=$(openssl x509 -in "$CERT_P" -noout -startdate 2>/dev/null | sed 's/^notBefore=//')
    NA=$(openssl x509 -in "$CERT_P" -noout -enddate 2>/dev/null | sed 's/^notAfter=//')
    echo "CERT_NB=$NB"
    echo "CERT_NA=$NA"
    if [ -n "$NA" ]; then
      EXP_TS=$(date -d "$NA" +%s 2>/dev/null || true)
      echo "CERT_EXP_TS=$EXP_TS"
    fi
  fi
fi
"#;
    let script = tpl
        .replace("__DOMAIN_Q__", &domain_q)
        .replace("__UP_PORT__", &upstream_port.to_string());
    let res = run_ssh_ops_with_timeout(state, server_id, &script, "gitea", false, TIMEOUT_FAST).await?;

    let mut st = GiteaHttpsStatus {
        domain,
        gitea_http_port: upstream_port,
        gitea_root_url: det.config.root_url.clone(),
        gitea_app_ini_path: det.app_ini_path.clone(),
        ..Default::default()
    };
    let mut exp_ts: Option<i64> = None;

    for (k, v) in split_kv_lines(&res.stdout) {
        match k.as_str() {
            "P80" => st.port80_owner = v,
            "P443" => st.port443_owner = v,
            "NGX_BIN" => {
                st.nginx_detected = !v.is_empty();
                st.nginx_bin = v;
            }
            "NGX_VER" => st.nginx_version = v,
            "VHOST_DIR" => st.nginx_vhost_dir = v,
            "VHOST_CONF" => st.nginx_conf_path = v,
            "VHOST_EXISTS" => st.nginx_conf_exists = v == "1",
            "ACME_BIN" => {
                st.acme_installed = !v.is_empty();
                st.acme_bin = v;
            }
            "IP_BAK" => st.pending_ip_backup = v,
            "UP_PROBE" => st.upstream_probe = v,
            "DNS_IPS" => st.dns_resolved_ips = v,
            "CERT_PATH" => st.cert_path = v,
            "CERT_EXISTS" => st.cert_exists = v == "1",
            "CERT_ISSUER" => st.cert_issuer = v,
            "CERT_SUBJECT" => st.cert_subject = v,
            "CERT_NB" => st.cert_not_before = v,
            "CERT_NA" => st.cert_not_after = v,
            "CERT_EXP_TS" => {
                if let Ok(ts) = v.parse::<i64>() {
                    exp_ts = Some(ts);
                }
            }
            _ => {}
        }
    }

    if let Some(ts) = exp_ts {
        let now = Utc::now().timestamp();
        st.days_remaining = Some((ts - now) / 86400);
    }

    Ok(st)
}

async fn update_gitea_ini_domain(
    state: &AppState,
    server_id: i64,
    det: &GiteaDetectionResult,
    domain: &str,
) -> Result<bool, String> {
    let root_url = format!("https://{}/", domain);
    let dom_q = shell_quote_posix(domain);
    let url_q = shell_quote_posix(&root_url);

    // 通过 python3 / awk 仅修改 [server] 节的 DOMAIN 与 ROOT_URL，保留其余节及密钥原样
    let py_snippet = r#"
import sys, re
path, dom, url = sys.argv[1], sys.argv[2], sys.argv[3]
with open(path, 'r', encoding='utf-8') as f:
    lines = f.readlines()
out, in_srv, saw_srv, set_d, set_u = [], False, False, False, False
for line in lines:
    s = line.strip()
    if s.startswith('[') and s.endswith(']'):
        if in_srv:
            if not set_d: out.append(f'DOMAIN = {dom}\n'); set_d = True
            if not set_u: out.append(f'ROOT_URL = {url}\n'); set_u = True
        in_srv = (s.lower() == '[server]')
        if in_srv: saw_srv = True
        out.append(line)
        continue
    if in_srv:
        if re.match(r'^DOMAIN\s*=', s, re.I):
            out.append(f'DOMAIN = {dom}\n'); set_d = True; continue
        if re.match(r'^ROOT_URL\s*=', s, re.I):
            out.append(f'ROOT_URL = {url}\n'); set_u = True; continue
    out.append(line)
if in_srv:
    if not set_d: out.append(f'DOMAIN = {dom}\n')
    if not set_u: out.append(f'ROOT_URL = {url}\n')
elif not saw_srv:
    out.extend(['\n[server]\n', f'DOMAIN = {dom}\n', f'ROOT_URL = {url}\n'])
with open(path, 'w', encoding='utf-8') as f:
    f.writelines(out)
"#;
    let py_b64 = B64.encode(py_snippet.as_bytes());

    let cmd = match det.deploy_mode.as_str() {
        "docker" => {
            validate_identifier(&det.container_name, "容器")?;
            let cname = shell_quote_posix(&det.container_name);
            let host_ini = if !det.app_ini_path.is_empty() && det.app_ini_path != "/data/gitea/conf/app.ini" {
                det.app_ini_path.clone()
            } else {
                String::new()
            };
            if !host_ini.is_empty() {
                let ini_q = shell_quote_posix(&host_ini);
                let tpl = r#"set -e
INI=__INI_Q__
if [ ! -f "$INI" ]; then echo "INI_NOT_FOUND"; exit 1; fi
cp -a "$INI" "$INI.bak.$(date +%Y%m%d_%H%M%S)"
echo '__PY_B64__' | base64 -d > /tmp/serverops_ini_patch.py
if command -v python3 >/dev/null 2>&1; then
  python3 /tmp/serverops_ini_patch.py "$INI" __DOM_Q__ __URL_Q__
else
  awk -v dom=__DOM_Q__ -v url=__URL_Q__ '
    BEGIN { in_s=0; sd=0; su=0 }
    /^\[.*\]/ {
      if (in_s) { if (!sd) print "DOMAIN = " dom; if (!su) print "ROOT_URL = " url; sd=1; su=1 }
      in_s = (tolower($0) ~ /^\[server\]/); print; next
    }
    in_s && /^[[:space:]]*DOMAIN[[:space:]]*=/ { print "DOMAIN = " dom; sd=1; next }
    in_s && /^[[:space:]]*ROOT_URL[[:space:]]*=/ { print "ROOT_URL = " url; su=1; next }
    { print }
    END { if (in_s) { if (!sd) print "DOMAIN = " dom; if (!su) print "ROOT_URL = " url } }
  ' "$INI" > "$INI.tmp" && mv "$INI.tmp" "$INI"
fi
rm -f /tmp/serverops_ini_patch.py
echo "INI_UPDATED=1"
"#;
                tpl.replace("__INI_Q__", &ini_q)
                    .replace("__PY_B64__", &py_b64)
                    .replace("__DOM_Q__", &dom_q)
                    .replace("__URL_Q__", &url_q)
            } else {
                let tpl = r#"set -e
CNAME=__CNAME__
docker cp "$CNAME:/data/gitea/conf/app.ini" /tmp/serverops_gitea_app.ini
cp -a /tmp/serverops_gitea_app.ini /tmp/serverops_gitea_app.ini.bak
echo '__PY_B64__' | base64 -d > /tmp/serverops_ini_patch.py
python3 /tmp/serverops_ini_patch.py /tmp/serverops_gitea_app.ini __DOM_Q__ __URL_Q__
docker cp /tmp/serverops_gitea_app.ini "$CNAME:/data/gitea/conf/app.ini"
rm -f /tmp/serverops_gitea_app.ini /tmp/serverops_ini_patch.py
echo "INI_UPDATED=1"
"#;
                tpl.replace("__CNAME__", &cname)
                    .replace("__PY_B64__", &py_b64)
                    .replace("__DOM_Q__", &dom_q)
                    .replace("__URL_Q__", &url_q)
            }
        }
        "systemd" => {
            if det.app_ini_path.trim().is_empty() {
                return Ok(false);
            }
            let ini_q = shell_quote_posix(det.app_ini_path.trim());
            let tpl = r#"set -e
INI=__INI_Q__
if [ ! -f "$INI" ]; then echo "INI_NOT_FOUND"; exit 1; fi
cp -a "$INI" "$INI.bak.$(date +%Y%m%d_%H%M%S)"
echo '__PY_B64__' | base64 -d > /tmp/serverops_ini_patch.py
if command -v python3 >/dev/null 2>&1; then
  python3 /tmp/serverops_ini_patch.py "$INI" __DOM_Q__ __URL_Q__
else
  awk -v dom=__DOM_Q__ -v url=__URL_Q__ '
    BEGIN { in_s=0; sd=0; su=0 }
    /^\[.*\]/ {
      if (in_s) { if (!sd) print "DOMAIN = " dom; if (!su) print "ROOT_URL = " url; sd=1; su=1 }
      in_s = (tolower($0) ~ /^\[server\]/); print; next
    }
    in_s && /^[[:space:]]*DOMAIN[[:space:]]*=/ { print "DOMAIN = " dom; sd=1; next }
    in_s && /^[[:space:]]*ROOT_URL[[:space:]]*=/ { print "ROOT_URL = " url; su=1; next }
    { print }
    END { if (in_s) { if (!sd) print "DOMAIN = " dom; if (!su) print "ROOT_URL = " url } }
  ' "$INI" > "$INI.tmp" && mv "$INI.tmp" "$INI"
fi
rm -f /tmp/serverops_ini_patch.py
echo "INI_UPDATED=1"
"#;
            tpl.replace("__INI_Q__", &ini_q)
                .replace("__PY_B64__", &py_b64)
                .replace("__DOM_Q__", &dom_q)
                .replace("__URL_Q__", &url_q)
        }
        _ => return Ok(false),
    };

    let res = run_ssh_ops_with_timeout(state, server_id, &cmd, "gitea", true, TIMEOUT_FAST).await?;
    ensure_ssh_ok(&res, "更新 Gitea app.ini 域名与 ROOT_URL")?;
    Ok(res.stdout.contains("INI_UPDATED=1"))
}

pub async fn setup_https(
    state: &AppState,
    input: &GiteaHttpsSetupInput,
) -> Result<GiteaHttpsSetupResult, String> {
    let srv = state
        .db
        .get_server(input.server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let domain = validate_domain(&input.domain)?;
    let email = validate_optional_email(&input.email, &domain)?;
    let det = detect(state, input.server_id).await.unwrap_or_default();
    let upstream_port = if input.upstream_port > 0 {
        input.upstream_port
    } else if det.http_port > 0 {
        det.http_port
    } else {
        3000
    };

    let cert_dir = format!("/etc/ssl/serverops-gitea/{}", domain);
    let http_conf = render_nginx_http_bootstrap(&domain, upstream_port);
    let https_conf = render_nginx_https_conf(&domain, upstream_port, &cert_dir, input.client_max_body_mb);

    let http_b64 = B64.encode(http_conf.as_bytes());
    let https_b64 = B64.encode(https_conf.as_bytes());
    let dom_q = shell_quote_posix(&domain);
    let email_q = shell_quote_posix(&email);
    let cert_dir_q = shell_quote_posix(&cert_dir);
    let force_flag = if input.force_renew { "--force" } else { "" };

    let tpl = r#"set -e
DOM=__DOM_Q__
EMAIL=__EMAIL_Q__
CERT_DIR=__CERT_DIR_Q__
FORCE_FLAG=__FORCE_FLAG__

NGX_BIN=""
for p in /www/server/nginx/sbin/nginx "$(command -v nginx 2>/dev/null)"; do
  if [ -n "$p" ] && [ -x "$p" ]; then NGX_BIN="$p"; break; fi
done
if [ -z "$NGX_BIN" ]; then
  echo "ERR: 未找到 Nginx 可执行文件，无法按 Nginx 反代方案配置" >&2
  exit 1
fi

VHOST_DIR=""
for d in /www/server/panel/vhost/nginx /etc/nginx/conf.d /etc/nginx/sites-enabled; do
  if [ -d "$d" ]; then VHOST_DIR="$d"; break; fi
done
if [ -z "$VHOST_DIR" ]; then
  echo "ERR: 未找到 Nginx 虚拟主机目录" >&2
  exit 1
fi

CONF_PATH="$VHOST_DIR/$DOM.conf"
BAK_PATH="/tmp/serverops-nginx-bak-$DOM-$(date +%s).conf"
if [ -f "$CONF_PATH" ]; then
  cp -a "$CONF_PATH" "$BAK_PATH"
  echo "[1/5] 已备份原 Nginx 配置至 $BAK_PATH"
fi

reload_nginx() {
  if [ -x /etc/init.d/nginx ]; then
    /etc/init.d/nginx reload >/dev/null 2>&1 || "$NGX_BIN" -s reload
  elif command -v systemctl >/dev/null 2>&1 && systemctl is-active nginx >/dev/null 2>&1; then
    systemctl reload nginx
  else
    "$NGX_BIN" -s reload
  fi
}

restore_backup() {
  if [ -f "$BAK_PATH" ]; then
    cp -a "$BAK_PATH" "$CONF_PATH"
  else
    rm -f "$CONF_PATH"
  fi
  "$NGX_BIN" -t >/dev/null 2>&1 && reload_nginx || true
}

mkdir -p /var/www/acme-challenge "$CERT_DIR"
chmod 755 /var/www/acme-challenge

echo "[2/5] 写入阶段一 HTTP 反代与 ACME 验证配置: $CONF_PATH"
echo '__HTTP_B64__' | base64 -d > "$CONF_PATH"
if ! "$NGX_BIN" -t; then
  echo "ERR: 阶段一 Nginx 配置校验失败，已自动回滚" >&2
  restore_backup
  exit 1
fi
reload_nginx

ACME_BIN=""
for a in /root/.acme.sh/acme.sh "$(command -v acme.sh 2>/dev/null)"; do
  if [ -n "$a" ] && [ -x "$a" ]; then ACME_BIN="$a"; break; fi
done
if [ -z "$ACME_BIN" ]; then
  echo "[3/5] 未检测到 acme.sh，优先尝试 Gitee 官方镜像安装..."
  if command -v git >/dev/null 2>&1; then
    rm -rf /tmp/serverops-acme-src
    if git clone --depth=1 https://gitee.com/neilpang/acme.sh.git /tmp/serverops-acme-src; then
      (cd /tmp/serverops-acme-src && ./acme.sh --install -m "$EMAIL") || true
      rm -rf /tmp/serverops-acme-src
    fi
  fi
  if [ ! -x /root/.acme.sh/acme.sh ]; then
    echo "[3/5] 尝试镜像脚本源安装 acme.sh..."
    (curl -fsSL --connect-timeout 10 https://gitee.com/neilpang/acme.sh/raw/master/acme.sh | sh -s -- --install-online -m "$EMAIL") || true
  fi
  if [ ! -x /root/.acme.sh/acme.sh ]; then
    (curl -fsSL --connect-timeout 10 https://get.acme.sh | sh -s email="$EMAIL") || true
  fi
  ACME_BIN="/root/.acme.sh/acme.sh"
else
  echo "[3/5] 检测到已安装 acme.sh: $ACME_BIN"
fi

if [ ! -x "$ACME_BIN" ]; then
  echo "ERR: acme.sh 安装失败（GitHub/Gitee 下载均未成功），已自动还原 Nginx 原配置" >&2
  restore_backup
  exit 1
fi

echo "[4/5] 通过 Let's Encrypt HTTP-01 签发证书 ($DOM)..."
set +e
"$ACME_BIN" --issue --server letsencrypt -d "$DOM" -w /var/www/acme-challenge $FORCE_FLAG
ACME_RC=$?
set -e
if [ "$ACME_RC" -ne 0 ] && [ "$ACME_RC" -ne 2 ]; then
  echo "ERR: acme.sh 签发失败 (exit $ACME_RC)，请检查 $DOM 公网 80 端口与 DNS 解析；已还原 Nginx 原配置" >&2
  restore_backup
  exit "$ACME_RC"
fi

RELOAD_CMD="$NGX_BIN -s reload"
if [ -x /etc/init.d/nginx ]; then
  RELOAD_CMD="/etc/init.d/nginx reload"
elif command -v systemctl >/dev/null 2>&1 && systemctl is-active nginx >/dev/null 2>&1; then
  RELOAD_CMD="systemctl reload nginx"
fi

if ! "$ACME_BIN" --install-cert -d "$DOM" \
  --key-file "$CERT_DIR/privkey.pem" \
  --fullchain-file "$CERT_DIR/fullchain.pem" \
  --reloadcmd "$RELOAD_CMD"; then
  echo "ERR: 证书安装失败，已自动还原 Nginx 原配置" >&2
  restore_backup
  exit 1
fi

echo "[5/5] 写入阶段二完整 HTTPS + WebSocket + 大文件配置并重载 Nginx..."
echo '__HTTPS_B64__' | base64 -d > "$CONF_PATH"
if ! "$NGX_BIN" -t; then
  echo "ERR: 阶段二 HTTPS Nginx 配置校验失败，已自动回滚" >&2
  restore_backup
  exit 1
fi
reload_nginx
echo "SETUP_DONE=1"
echo "CONF_PATH=$CONF_PATH"
echo "CERT_FILE=$CERT_DIR/fullchain.pem"
"#;

    let script = tpl
        .replace("__DOM_Q__", &dom_q)
        .replace("__EMAIL_Q__", &email_q)
        .replace("__CERT_DIR_Q__", &cert_dir_q)
        .replace("__FORCE_FLAG__", force_flag)
        .replace("__HTTP_B64__", &http_b64)
        .replace("__HTTPS_B64__", &https_b64);

    let res = run_ssh_ops_with_timeout(state, input.server_id, &script, "gitea", false, TIMEOUT_HTTPS).await?;
    let mut log_buf = format!("{}\n{}", res.stdout.trim(), res.stderr.trim()).trim().to_string();
    let script_ok = res.exit_code == 0 && res.stdout.contains("SETUP_DONE=1");
    record_gitea_audit(
        state,
        &srv,
        &format!("Gitea HTTPS 反代与证书签发 {}", domain),
        script_ok,
        &log_buf,
    );
    if !script_ok {
        let err_msg = format!(
            "配置 Nginx 反代与签发 HTTPS 证书失败 (exit {}): 请查看下方执行日志（Nginx 原配置已保护性回滚）",
            res.exit_code
        );
        return Ok(GiteaHttpsSetupResult {
            ok: false,
            error: err_msg,
            domain,
            logs: log_buf,
            ..Default::default()
        });
    }

    let mut conf_path = String::new();
    let mut cert_path = format!("{}/fullchain.pem", cert_dir);
    for (k, v) in split_kv_lines(&res.stdout) {
        if k == "CONF_PATH" {
            conf_path = v;
        } else if k == "CERT_FILE" {
            cert_path = v;
        }
    }

    let mut ini_updated = false;
    let mut gitea_restarted = false;
    if input.update_gitea_ini && det.detected {
        ini_updated = update_gitea_ini_domain(state, input.server_id, &det, &domain).await?;
        if ini_updated {
            log_buf.push_str(&format!(
                "\n[6/6] 已更新 Gitea app.ini: DOMAIN={}, ROOT_URL=https://{}/",
                domain, domain
            ));
            service_action(state, input.server_id, "restart").await?;
            gitea_restarted = true;
            log_buf.push_str("\n[6/6] 已重启 Gitea 使新 ROOT_URL 生效");
        }
    }

    let status_after = https_status(state, input.server_id, Some(&domain))
        .await
        .unwrap_or_default();

    Ok(GiteaHttpsSetupResult {
        ok: true,
        error: String::new(),
        domain: domain.clone(),
        https_url: format!("https://{}/", domain),
        nginx_conf_path: if conf_path.is_empty() {
            status_after.nginx_conf_path
        } else {
            conf_path
        },
        cert_path: if status_after.cert_path.is_empty() {
            cert_path
        } else {
            status_after.cert_path
        },
        cert_not_after: status_after.cert_not_after,
        days_remaining: status_after.days_remaining,
        gitea_ini_updated: ini_updated,
        gitea_restarted,
        logs: log_buf,
    })
}

pub async fn restore_nginx_backup(state: &AppState, server_id: i64) -> Result<String, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let script = r#"set -e
BAK=$(ls -t /tmp/serverops-nginx-bak-[0-9]*.*.[0-9]*.conf 2>/dev/null | head -n 1 || true)
if [ -z "$BAK" ] || [ ! -f "$BAK" ]; then
  echo "未找到可恢复的 IP Nginx 备份文件" >&2
  exit 1
fi
BASE=$(basename "$BAK")
TARGET=$(echo "$BASE" | sed -E 's/^serverops-nginx-bak-(.+)-[0-9]+\.conf$/\1/')
VHOST_DIR=""
for d in /www/server/panel/vhost/nginx /etc/nginx/conf.d /etc/nginx/sites-enabled; do
  if [ -d "$d" ]; then VHOST_DIR="$d"; break; fi
done
if [ -z "$VHOST_DIR" ]; then
  echo "未找到 Nginx vhost 目录" >&2
  exit 1
fi
NGX_BIN=""
for p in /www/server/nginx/sbin/nginx "$(command -v nginx 2>/dev/null)"; do
  if [ -n "$p" ] && [ -x "$p" ]; then NGX_BIN="$p"; break; fi
done
cp -a "$BAK" "$VHOST_DIR/$TARGET.conf"
if [ -n "$NGX_BIN" ]; then
  "$NGX_BIN" -t
fi
if [ -x /etc/init.d/nginx ]; then
  /etc/init.d/nginx reload >/dev/null 2>&1 || "$NGX_BIN" -s reload
elif command -v systemctl >/dev/null 2>&1 && systemctl is-active nginx >/dev/null 2>&1; then
  systemctl reload nginx
elif [ -n "$NGX_BIN" ]; then
  "$NGX_BIN" -s reload
fi
rm -f "$BAK"
echo "RESTORED=$VHOST_DIR/$TARGET.conf"
"#;
    let res = run_ssh_ops_with_timeout(state, server_id, script, "gitea", false, TIMEOUT_FAST).await?;
    let msg = res.stdout.trim().to_string();
    record_gitea_audit(
        state,
        &srv,
        "恢复误覆盖的 Nginx IP 配置备份",
        res.exit_code == 0,
        if res.exit_code == 0 { &msg } else { &res.stderr },
    );
    ensure_ssh_ok(&res, "恢复 Nginx 配置备份")?;
    Ok(format!("已恢复原 Nginx 配置并重载生效 ({})", msg))
}

pub async fn renew_https(
    state: &AppState,
    server_id: i64,
    domain: &str,
) -> Result<GiteaHttpsSetupResult, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let dom = validate_domain(domain)?;
    let cert_dir = format!("/etc/ssl/serverops-gitea/{}", dom);
    let tpl = r#"set -e
DOM=__DOM_Q__
CERT_DIR=__CERT_DIR_Q__
ACME_BIN=""
for a in /root/.acme.sh/acme.sh "$(command -v acme.sh 2>/dev/null)"; do
  if [ -n "$a" ] && [ -x "$a" ]; then ACME_BIN="$a"; break; fi
done
if [ -z "$ACME_BIN" ]; then
  echo "ERR: 未找到 acme.sh，请先执行一次「一键配置并签发」" >&2
  exit 1
fi
NGX_BIN=""
for p in /www/server/nginx/sbin/nginx "$(command -v nginx 2>/dev/null)"; do
  if [ -n "$p" ] && [ -x "$p" ]; then NGX_BIN="$p"; break; fi
done
RELOAD_CMD="true"
if [ -x /etc/init.d/nginx ]; then
  RELOAD_CMD="/etc/init.d/nginx reload"
elif [ -n "$NGX_BIN" ]; then
  RELOAD_CMD="$NGX_BIN -s reload"
fi
set +e
"$ACME_BIN" --renew --server letsencrypt -d "$DOM" --force
RC=$?
set -e
if [ "$RC" -ne 0 ] && [ "$RC" -ne 2 ]; then
  exit "$RC"
fi
mkdir -p "$CERT_DIR"
"$ACME_BIN" --install-cert -d "$DOM" \
  --key-file "$CERT_DIR/privkey.pem" \
  --fullchain-file "$CERT_DIR/fullchain.pem" \
  --reloadcmd "$RELOAD_CMD"
"#;
    let cmd = tpl
        .replace("__DOM_Q__", &shell_quote_posix(&dom))
        .replace("__CERT_DIR_Q__", &shell_quote_posix(&cert_dir));
    let res = run_ssh_ops_with_timeout(state, server_id, &cmd, "gitea", false, TIMEOUT_HTTPS).await?;
    let log_buf = format!("{}\n{}", res.stdout.trim(), res.stderr.trim()).trim().to_string();
    record_gitea_audit(
        state,
        &srv,
        &format!("Gitea HTTPS 证书续期 {}", dom),
        res.exit_code == 0,
        &log_buf,
    );
    ensure_ssh_ok(&res, "续期 Gitea HTTPS 证书")?;
    let st = https_status(state, server_id, Some(&dom))
        .await
        .unwrap_or_default();

    Ok(GiteaHttpsSetupResult {
        ok: true,
        error: String::new(),
        domain: dom.clone(),
        https_url: format!("https://{}/", dom),
        nginx_conf_path: st.nginx_conf_path,
        cert_path: st.cert_path,
        cert_not_after: st.cert_not_after,
        days_remaining: st.days_remaining,
        gitea_ini_updated: false,
        gitea_restarted: false,
        logs: log_buf,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_gitea_url() {
        assert_eq!(
            parse_gitea_url("http://127.0.0.1:3000/").unwrap(),
            ("http".to_string(), "127.0.0.1".to_string(), 3000, "".to_string())
        );
        assert_eq!(
            parse_gitea_url("https://git.example.com/gitea").unwrap(),
            ("https".to_string(), "git.example.com".to_string(), 443, "/gitea".to_string())
        );
        assert!(parse_gitea_url("ftp://127.0.0.1:3000").is_err());
        assert!(parse_gitea_url("http://127.0.0.1:0").is_err());
    }

    #[test]
    fn test_parse_app_ini_redacts_secrets() {
        let ini = r#"
APP_NAME = My Gitea
RUN_USER = git

[server]
DOMAIN = git.example.com
HTTP_PORT = 3000
ROOT_URL = https://git.example.com/
SSH_PORT = 2222
LFS_START_SERVER = true

[database]
DB_TYPE = postgres
PASSWD = super-secret-db-password

[security]
SECRET_KEY = very-secret-key
INTERNAL_TOKEN = jwt-internal-token

[oauth2]
JWT_SECRET = oauth-secret

[repository]
ROOT = /data/git/repositories
"#;
        let parsed = parse_app_ini_safe(ini);
        assert_eq!(parsed.run_user, "git");
        assert_eq!(parsed.http_port, "3000");
        assert_eq!(parsed.db_type, "postgres");
        assert_eq!(parsed.repo_root, "/data/git/repositories");
        for entry in &parsed.extra_safe_entries {
            assert!(!entry.value.contains("secret"));
            assert!(!entry.value.contains("token"));
            assert_ne!(entry.key, "PASSWD");
            assert_ne!(entry.key, "SECRET_KEY");
            assert_ne!(entry.key, "INTERNAL_TOKEN");
            assert_ne!(entry.key, "JWT_SECRET");
        }
    }

    #[test]
    fn test_parse_cli_users() {
        let raw = r#"ID   Username   Email             IsActive IsAdmin
1    root       root@example.com  true     true
2    dev        dev@example.com   false    false
"#;
        let users = parse_cli_users(raw);
        assert_eq!(users.len(), 2);
        assert_eq!(users[0].login, "root");
        assert!(users[0].is_admin);
        assert!(users[0].active);
        assert_eq!(users[1].login, "dev");
        assert!(!users[1].is_admin);
        assert!(!users[1].active);
    }

    #[test]
    fn test_validators() {
        assert!(validate_gitea_name("my-repo_1.0", "仓库名").is_ok());
        assert!(validate_gitea_name("../evil", "仓库名").is_err());
        assert!(validate_gitea_name("repo;rm", "仓库名").is_err());
        assert!(validate_remote_dir("/www/backup/gitea", "备份目录").is_ok());
        assert!(validate_remote_dir("/", "备份目录").is_err());
        assert!(validate_remote_dir("/www/server/panel/data", "备份目录").is_err());
        assert!(validate_backup_filename("gitea-dump-20261219_120000.zip").is_ok());
        assert!(validate_backup_filename("../evil.zip").is_err());
        assert!(validate_backup_filename("evil.sh").is_err());
    }

    #[test]
    fn test_validate_domain_and_email() {
        assert_eq!(
            validate_domain("https://GIT.AskZhao.site/").unwrap(),
            "git.askzhao.site"
        );
        assert!(validate_domain("43.180.203.248").is_err());
        assert!(validate_domain("http://43.180.203.248/").is_err());
        assert!(validate_domain("localhost").is_err());
        assert!(validate_domain("git.askzhao.site;rm -rf /").is_err());
        assert_eq!(
            validate_optional_email("", "git.askzhao.site").unwrap(),
            "admin@git.askzhao.site"
        );
        assert!(validate_optional_email("bad email", "git.askzhao.site").is_err());
    }

    #[test]
    fn test_render_nginx_https_conf() {
        let conf = render_nginx_https_conf(
            "git.askzhao.site",
            3000,
            "/etc/ssl/serverops-gitea/git.askzhao.site",
            512,
        );
        assert!(conf.contains("server_name git.askzhao.site;"));
        assert!(conf.contains("listen 443 ssl http2;"));
        assert!(conf.contains("proxy_pass http://127.0.0.1:3000;"));
        assert!(conf.contains("client_max_body_size 512m;"));
        assert!(conf.contains("/.well-known/acme-challenge/"));
    }

    #[test]
    fn test_parse_repo_item_permissions() {
        let with_perms = json!({
            "id": 12,
            "owner": { "login": "kele-bot" },
            "name": "repo-template",
            "full_name": "kele-bot/repo-template",
            "private": true,
            "permissions": {
                "admin": false,
                "push": true,
                "pull": true
            }
        });
        let item = parse_repo_item(&with_perms);
        assert_eq!(item.owner, "kele-bot");
        assert!(!item.can_admin);
        assert!(item.can_push);
        assert!(item.can_pull);
        assert_eq!(item.relation, "");

        let without_perms = json!({
            "id": 13,
            "owner": { "username": "work" },
            "name": "docs",
            "full_name": "work/docs"
        });
        let item2 = parse_repo_item(&without_perms);
        assert_eq!(item2.owner, "work");
        assert!(!item2.can_admin);
        assert!(!item2.can_push);
        assert!(!item2.can_pull);
    }

    #[test]
    fn test_classify_repo_relation() {
        let mut my_orgs = std::collections::HashSet::new();
        my_orgs.insert("work".to_string());
        let mut all_orgs = std::collections::HashSet::new();
        all_orgs.insert("work".to_string());
        all_orgs.insert("archive".to_string());
        let mut affiliated_ids = std::collections::HashSet::new();
        affiliated_ids.insert(102);
        affiliated_ids.insert(103);

        let own_repo = GiteaRepoItem {
            id: 100,
            owner: "QianXiao".to_string(),
            ..Default::default()
        };
        assert_eq!(
            classify_repo_relation(&own_repo, "qianxiao", false, &my_orgs, &all_orgs, &affiliated_ids),
            "owner"
        );

        let org_repo = GiteaRepoItem {
            id: 101,
            owner: "work".to_string(),
            ..Default::default()
        };
        assert_eq!(
            classify_repo_relation(&org_repo, "qianxiao", false, &my_orgs, &all_orgs, &affiliated_ids),
            "org"
        );

        // 私有协作者仓库（如 kele-bot/repo-template）
        let collab_private = GiteaRepoItem {
            id: 102,
            owner: "kele-bot".to_string(),
            private: true,
            can_push: true,
            can_pull: true,
            ..Default::default()
        };
        assert_eq!(
            classify_repo_relation(&collab_private, "qianxiao", false, &my_orgs, &all_orgs, &affiliated_ids),
            "collaborator"
        );

        // 公开但被加为协作者的仓库
        let collab_public = GiteaRepoItem {
            id: 103,
            owner: "alice".to_string(),
            private: false,
            can_push: true,
            can_pull: true,
            ..Default::default()
        };
        assert_eq!(
            classify_repo_relation(&collab_public, "qianxiao", false, &my_orgs, &all_orgs, &affiliated_ids),
            "collaborator"
        );

        // admin 视角下未加入但存在的所有组织仓库
        let admin_unjoined_org = GiteaRepoItem {
            id: 104,
            owner: "archive".to_string(),
            ..Default::default()
        };
        assert_eq!(
            classify_repo_relation(&admin_unjoined_org, "admin", true, &my_orgs, &all_orgs, &affiliated_ids),
            "org"
        );

        // admin 视角下其他用户的仓库
        let admin_other_user = GiteaRepoItem {
            id: 105,
            owner: "bob".to_string(),
            private: true,
            ..Default::default()
        };
        assert_eq!(
            classify_repo_relation(&admin_other_user, "admin", true, &my_orgs, &all_orgs, &affiliated_ids),
            "other"
        );

        // 普通成员视角下他人公开可见但非协作的仓库
        let unrelated_public = GiteaRepoItem {
            id: 106,
            owner: "bob".to_string(),
            private: false,
            can_pull: true,
            ..Default::default()
        };
        assert_eq!(
            classify_repo_relation(&unrelated_public, "qianxiao", false, &my_orgs, &all_orgs, &affiliated_ids),
            "public"
        );
    }
}
