//! RabbitMQ 双通道零侵入接管模块：
//! 1. SSH 运维层（免 Management 密码即用，兼容宝塔 Docker 如 rabbitmq_7hCD 及 Systemd 原生部署）：
//!    自动探测容器/服务、动态识别宿主机映射端口（如 15670 -> 15672 与 5672）、启停重启、日志、
//!    启用 Management 插件、节点健康体检、export_definitions 远端备份与 rabbitmqctl 应急管理。
//! 2. Management HTTP API `/api` 层（配置账号密码后解锁，默认走 SSH 本地回环隧道）：
//!    集群概览与节点水位、队列创建/只读 Peek/发布测试消息/Purge/删除、交换机与绑定、连接强断、VHost 与用户权限。

use std::time::{Duration, Instant};

use chrono::Utc;
use reqwest::Method;
use serde_json::{json, Value};

use crate::models::{
    CommandExecResult, OpsAuditLog, RmqBackupItem, RmqBackupListResult, RmqBindingItem,
    RmqConnectionItem, RmqCreateBindingInput, RmqCreateExchangeInput, RmqCreateQueueInput,
    RmqDetectionResult, RmqExchangeItem, RmqNodeInfo, RmqOverviewResult, RmqPeekMessage,
    RmqPermissionItem, RmqPublishInput, RmqQueueItem, RmqSetPermissionInput, RmqTestResult,
    RmqUpsertUserInput, RmqUserItem, RmqVhostItem, ServerConfig,
};
use crate::monitor::AppState;
use crate::ops::validate_identifier;
use crate::run_ssh_ops_with_timeout;
use crate::secret::SecretStore;
use crate::terminal::shell_quote_posix;

const TIMEOUT_FAST: u64 = 25;
const TIMEOUT_ACTION: u64 = 60;
const SAFE_PATH_PREFIX: &str = "export PATH=\"$PATH:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin:/opt/rabbitmq/sbin:/opt/bitnami/rabbitmq/sbin\"; ";
const DEFAULT_BACKUP_DIR: &str = "/www/backup/rabbitmq";

// ───────────────────────── 校验与编码工具 ─────────────────────────

pub fn parse_rmq_url(raw: &str) -> Result<(String, String, u16, String), String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err("RabbitMQ Management 地址不能为空".to_string());
    }
    let (scheme, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        ("https".to_string(), r)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        ("http".to_string(), r)
    } else {
        return Err("RabbitMQ Management 地址必须以 http:// 或 https:// 开头".to_string());
    };

    let (authority, base_path) = match rest.find('/') {
        Some(idx) => {
            let p = rest[idx..].trim_end_matches('/').to_string();
            (&rest[..idx], p)
        }
        None => (rest, String::new()),
    };
    if authority.is_empty() {
        return Err("RabbitMQ 地址缺少主机名".to_string());
    }

    let default_port = if scheme == "https" { 443 } else { 15672 };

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
            return Err("RabbitMQ 地址缺少主机名".to_string());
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

/// 严格 RFC 3986 路径段百分号编码（确保 vhost `/` -> `%2F`，连接名空格与 `->` 完整编码）。
pub fn encode_path_segment(raw: &str) -> String {
    raw.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
                (b as char).to_string()
            } else {
                format!("%{:02X}", b)
            }
        })
        .collect()
}

pub fn validate_rmq_name(raw: &str, label: &str) -> Result<String, String> {
    let s = raw.trim();
    if s.is_empty() || s.len() > 255 {
        return Err(format!("{}不能为空且长度不能超过 255 个字符", label));
    }
    if s.chars().any(|c| c.is_control()) {
        return Err(format!("{}包含非法控制字符", label));
    }
    Ok(s.to_string())
}

pub fn validate_cli_identifier(raw: &str, label: &str) -> Result<String, String> {
    let s = raw.trim();
    if s.is_empty() || s.len() > 128 || s.starts_with('-') {
        return Err(format!("无效的{}", label));
    }
    let ok = s
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/'));
    if !ok {
        return Err(format!(
            "{}仅支持字母、数字、下划线、中划线、点或斜杠: {}",
            label, s
        ));
    }
    Ok(s.to_string())
}

pub fn validate_remote_dir(raw: &str, label: &str) -> Result<String, String> {
    let clean = raw.trim().trim_end_matches('/');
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
    if !(lower.ends_with(".json") || lower.ends_with(".tar.gz") || lower.ends_with(".zip")) {
        return Err("仅允许操作 .json / .tar.gz / .zip 格式的 RabbitMQ 备份文件".to_string());
    }
    let ok = s
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
    if !ok {
        return Err(format!("备份文件名包含非法字符: {}", s));
    }
    Ok(s.to_string())
}

pub fn is_protected_exchange(name: &str) -> bool {
    let trimmed = name.trim();
    trimmed.is_empty() || trimmed.eq_ignore_ascii_case("amq.default") || trimmed.starts_with("amq.")
}

fn record_rmq_audit(state: &AppState, srv: &ServerConfig, action: &str, ok: bool, detail: &str) {
    let _ = state.db.insert_audit_log(&OpsAuditLog {
        id: 0,
        server_id: srv.id,
        server_name: srv.name.clone(),
        source: "rabbitmq".to_string(),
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

fn ju64(v: &Value, key: &str) -> u64 {
    v.get(key).and_then(|x| x.as_u64()).unwrap_or(0)
}

fn jf64(v: &Value, key: &str) -> f64 {
    v.get(key).and_then(|x| x.as_f64()).unwrap_or(0.0)
}

fn jbool(v: &Value, key: &str) -> bool {
    v.get(key).and_then(|x| x.as_bool()).unwrap_or(false)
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

fn split_section<'a>(raw: &'a str, marker: &str) -> (&'a str, &'a str) {
    match raw.find(marker) {
        Some(idx) => (&raw[..idx], &raw[idx + marker.len()..]),
        None => (raw, ""),
    }
}

fn split_kv_lines(raw: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in raw.lines() {
        if let Some((k, v)) = line.trim().split_once('=') {
            out.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    out
}

fn parse_mapped_port(raw: &str) -> u16 {
    // 形式如 "0.0.0.0:15670" 或 "[::]:15670"
    raw.rsplit_once(':')
        .and_then(|(_, p)| p.trim().parse::<u16>().ok())
        .unwrap_or(0)
}

pub fn parse_listener_ports(raw: &str) -> (u16, u16) {
    // 解析 `rabbitmq-diagnostics -q listeners` 输出中的 amqp 与 http/management 端口
    let mut amqp = 0u16;
    let mut mgmt = 0u16;
    for line in raw.lines() {
        let lower = line.to_ascii_lowercase();
        let port = lower
            .split("port:")
            .nth(1)
            .and_then(|rest| rest.trim().split([',', ' ', '\t']).next())
            .and_then(|n| n.trim().parse::<u16>().ok())
            .unwrap_or(0);
        if port == 0 {
            continue;
        }
        if lower.contains("http") || lower.contains("management") {
            if mgmt == 0 {
                mgmt = port;
            }
        } else if lower.contains("amqp") && amqp == 0 {
            amqp = port;
        }
    }
    (amqp, mgmt)
}

// ───────────────────────── 通道一：SSH 自动探测 ─────────────────────────

pub async fn detect(state: &AppState, server_id: i64) -> Result<RmqDetectionResult, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let hint = srv.rmq_deploy_hint.trim();
    if !hint.is_empty() {
        validate_identifier(hint, "RabbitMQ 部署提示")?;
    }
    let hint_q = shell_quote_posix(hint);

    let script_tpl = r#"__PATH_PREFIX__
HINT=__HINT_Q__
echo "__DOCKER__"
if command -v docker >/dev/null 2>&1; then
  CID=""
  if [ -n "$HINT" ]; then
    CID=$(docker ps --filter "name=^/${HINT}$" --format '{{.ID}}' 2>/dev/null | head -n 1)
    if [ -z "$CID" ]; then
      CID=$(docker ps --format '{{.ID}}\t{{.Names}}' 2>/dev/null | awk -F'\t' -v h="$HINT" 'tolower($2) == tolower(h) { print $1; exit }')
    fi
    if [ -z "$CID" ]; then
      CID=$(docker ps --format '{{.ID}}\t{{.Names}}' 2>/dev/null | awk -F'\t' -v h="$HINT" 'index(tolower($2), tolower(h)) > 0 { print $1; exit }')
    fi
    if [ -z "$CID" ]; then
      CID=$(docker ps -a --filter "name=^/${HINT}$" --format '{{.ID}}' 2>/dev/null | head -n 1)
    fi
    if [ -z "$CID" ]; then
      CID=$(docker ps -a --format '{{.ID}}\t{{.Names}}' 2>/dev/null | awk -F'\t' -v h="$HINT" 'tolower($2) == tolower(h) { print $1; exit }')
    fi
    if [ -z "$CID" ]; then
      CID=$(docker ps -a --format '{{.ID}}\t{{.Names}}' 2>/dev/null | awk -F'\t' -v h="$HINT" 'index(tolower($2), tolower(h)) > 0 { print $1; exit }')
    fi
  fi
  if [ -z "$CID" ]; then
    CID=$(docker ps --format '{{.ID}}\t{{.Names}}\t{{.Image}}' 2>/dev/null | awk -F'\t' 'tolower($2) ~ /rabbitmq/ || tolower($3) ~ /rabbitmq/ { if (tolower($2) !~ /exporter|prometheus/ && tolower($3) !~ /exporter|prometheus/) { print $1; exit } }')
  fi
  if [ -z "$CID" ]; then
    CID=$(docker ps -a --format '{{.ID}}\t{{.Names}}\t{{.Image}}' 2>/dev/null | awk -F'\t' 'tolower($2) ~ /rabbitmq/ || tolower($3) ~ /rabbitmq/ { if (tolower($2) !~ /exporter|prometheus/ && tolower($3) !~ /exporter|prometheus/) { print $1; exit } }')
  fi
  if [ -n "$CID" ]; then
    echo "FOUND=1"
    docker inspect -f 'ID={{.Id}}{{"\n"}}NAME={{.Name}}{{"\n"}}IMAGE={{.Config.Image}}{{"\n"}}RUNNING={{.State.Running}}{{"\n"}}STATUS={{.State.Status}}{{"\n"}}NET_MODE={{.HostConfig.NetworkMode}}{{"\n"}}COMPOSE_PROJECT={{index .Config.Labels "com.docker.compose.project"}}{{"\n"}}COMPOSE_WORKDIR={{index .Config.Labels "com.docker.compose.project.working_dir"}}' "$CID" 2>/dev/null
    docker inspect -f '{{range .Config.Env}}{{println .}}{{end}}' "$CID" 2>/dev/null | awk -F'=' '$1=="RABBITMQ_DEFAULT_USER" { print "DEF_USER=" $2 } $1=="RABBITMQ_MANAGEMENT_PORT" { print "ENV_MGMT_PORT=" $2 } $1=="RABBITMQ_NODE_PORT" { print "ENV_AMQP_PORT=" $2 }'
    docker inspect -f '{{range .Mounts}}{{.Source}} -> {{.Destination}}{{"\n"}}{{end}}' "$CID" 2>/dev/null | awk '{print "MOUNT=" $0}'
    docker port "$CID" 15672/tcp 2>/dev/null | head -n 1 | awk '{print "PORT_MGMT=" $0}'
    docker port "$CID" 5672/tcp 2>/dev/null | head -n 1 | awk '{print "PORT_AMQP=" $0}'
    docker port "$CID" 2>/dev/null | awk '{print "PORT_MAP=" $0}'
    HOST_DATA=$(docker inspect -f '{{range .Mounts}}{{if eq .Destination "/var/lib/rabbitmq"}}{{.Source}}{{end}}{{end}}' "$CID" 2>/dev/null | head -n 1)
    echo "HOST_DATA=$HOST_DATA"
    if [ -n "$HOST_DATA" ] && [ -d "$HOST_DATA" ]; then
      du -sh "$HOST_DATA" 2>/dev/null | awk '{print "DATA_DU=" $1}'
    fi
    if [ "$(docker inspect -f '{{.State.Running}}' "$CID" 2>/dev/null)" = "true" ]; then
      VER=$(docker exec "$CID" sh -c 'PATH="$PATH:/opt/rabbitmq/sbin:/opt/bitnami/rabbitmq/sbin" rabbitmqctl version 2>/dev/null | tail -n 1')
      echo "VERSION=$VER"
      PLUG=$(docker exec "$CID" sh -c 'PATH="$PATH:/opt/rabbitmq/sbin:/opt/bitnami/rabbitmq/sbin" rabbitmq-plugins list -e -m 2>/dev/null | grep -x rabbitmq_management || true')
      if [ -n "$PLUG" ]; then echo "MGMT_ENABLED=1"; else echo "MGMT_ENABLED=0"; fi
      NODE=$(docker exec "$CID" sh -c 'PATH="$PATH:/opt/rabbitmq/sbin:/opt/bitnami/rabbitmq/sbin" rabbitmqctl eval "node()." 2>/dev/null | tail -n 1 | tr -d "'\''"')
      echo "NODE_NAME=$NODE"
      docker exec "$CID" sh -c 'PATH="$PATH:/opt/rabbitmq/sbin:/opt/bitnami/rabbitmq/sbin" rabbitmq-diagnostics -q listeners 2>/dev/null' | awk '{print "LISTENER=" $0}'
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
    UNIT=$(systemctl list-units --type=service --all --no-pager --no-legend 2>/dev/null | awk '$1 ~ /rabbitmq/ {print $1; exit}')
  fi
  if [ -z "$UNIT" ]; then
    UNIT=$(systemctl list-unit-files --type=service --no-pager --no-legend 2>/dev/null | awk '$1 ~ /rabbitmq/ {print $1; exit}')
  fi
fi
if [ -n "$UNIT" ]; then
  echo "FOUND=1"
  echo "UNIT=$UNIT"
  systemctl show "$UNIT" -p ActiveState -p SubState --no-pager 2>/dev/null
  if [ -d /var/lib/rabbitmq ]; then
    echo "HOST_DATA=/var/lib/rabbitmq"
    du -sh /var/lib/rabbitmq 2>/dev/null | awk '{print "DATA_DU=" $1}'
  fi
  if command -v rabbitmqctl >/dev/null 2>&1; then
    VER=$(rabbitmqctl version 2>/dev/null | tail -n 1)
    echo "VERSION=$VER"
    PLUG=$(rabbitmq-plugins list -e -m 2>/dev/null | grep -x 'rabbitmq_management' || true)
    if [ -n "$PLUG" ]; then echo "MGMT_ENABLED=1"; else echo "MGMT_ENABLED=0"; fi
    NODE=$(rabbitmqctl eval 'node().' 2>/dev/null | tail -n 1 | tr -d "'")
    echo "NODE_NAME=$NODE"
  fi
  if command -v rabbitmq-diagnostics >/dev/null 2>&1; then
    rabbitmq-diagnostics -q listeners 2>/dev/null | awk '{print "LISTENER=" $0}'
  fi
  exit 0
fi

echo "__PROCESS__"
HAS_PROC=0
PROC_PID=""
if command -v pgrep >/dev/null 2>&1; then
  PROC_PID=$(pgrep -f 'beam\.smp' 2>/dev/null | while read -r p; do tr '\0' ' ' < "/proc/$p/cmdline" 2>/dev/null | grep -iq 'rabbit' && echo "$p" && break; done)
fi
if [ -n "$PROC_PID" ] || command -v rabbitmqctl >/dev/null 2>&1 || [ -x /etc/init.d/rabbitmq-server ]; then
  HAS_PROC=1
fi
if [ "$HAS_PROC" = "1" ]; then
  echo "FOUND=1"
  if [ -n "$PROC_PID" ]; then
    echo "RUNNING=1"
  elif command -v service >/dev/null 2>&1 && service rabbitmq-server status >/dev/null 2>&1; then
    echo "RUNNING=1"
  else
    echo "RUNNING=0"
  fi
  if [ -d /var/lib/rabbitmq ]; then
    echo "HOST_DATA=/var/lib/rabbitmq"
    du -sh /var/lib/rabbitmq 2>/dev/null | awk '{print "DATA_DU=" $1}'
  fi
  if command -v rabbitmqctl >/dev/null 2>&1; then
    VER=$(rabbitmqctl version 2>/dev/null | tail -n 1)
    echo "VERSION=$VER"
    PLUG=$(rabbitmq-plugins list -e -m 2>/dev/null | grep -x 'rabbitmq_management' || true)
    if [ -n "$PLUG" ]; then echo "MGMT_ENABLED=1"; else echo "MGMT_ENABLED=0"; fi
    NODE=$(rabbitmqctl eval 'node().' 2>/dev/null | tail -n 1 | tr -d "'")
    echo "NODE_NAME=$NODE"
  fi
  if command -v rabbitmq-diagnostics >/dev/null 2>&1; then
    rabbitmq-diagnostics -q listeners 2>/dev/null | awk '{print "LISTENER=" $0}'
  fi
fi
"#;
    let script = script_tpl
        .replace("__PATH_PREFIX__", SAFE_PATH_PREFIX)
        .replace("__HINT_Q__", &hint_q);

    let res = run_ssh_ops_with_timeout(state, server_id, &script, "rabbitmq", false, TIMEOUT_FAST).await?;
    let (_, after_docker) = split_section(&res.stdout, "__DOCKER__");
    let (docker_part, after_systemd) = split_section(after_docker, "__SYSTEMD__");
    let (systemd_part, process_part) = split_section(after_systemd, "__PROCESS__");

    if docker_part.contains("FOUND=1") {
        let mut out = RmqDetectionResult {
            detected: true,
            deploy_mode: "docker".to_string(),
            amqp_port: 5672,
            mgmt_port: 15672,
            ..Default::default()
        };
        let mut mounts: Vec<(String, String)> = Vec::new();
        let mut port_maps: Vec<String> = Vec::new();
        let mut listeners_raw = String::new();
        let mut env_mgmt_port: u16 = 0;
        let mut env_amqp_port: u16 = 0;
        let mut explicit_mgmt_port: u16 = 0;
        let mut explicit_amqp_port: u16 = 0;
        for (k, v) in split_kv_lines(docker_part) {
            match k.as_str() {
                "ID" => out.container_id = v.chars().take(12).collect(),
                "NAME" => out.container_name = v.trim_start_matches('/').to_string(),
                "IMAGE" => out.container_image = v,
                "RUNNING" => out.running = v == "true",
                "STATUS" => out.status_text = v,
                "COMPOSE_PROJECT" => out.compose_project = v,
                "COMPOSE_WORKDIR" => out.compose_workdir = v,
                "DEF_USER" => out.suggested_username = v,
                "ENV_MGMT_PORT" => env_mgmt_port = v.parse::<u16>().unwrap_or(0),
                "ENV_AMQP_PORT" => env_amqp_port = v.parse::<u16>().unwrap_or(0),
                "HOST_DATA" => out.host_data_dir = v,
                "DATA_DU" => out.data_disk_usage = v,
                "VERSION" => out.version = v,
                "NODE_NAME" => out.node_name = v,
                "MGMT_ENABLED" => out.management_enabled = v == "1",
                "PORT_MGMT" => {
                    let p = parse_mapped_port(&v);
                    if p > 0 {
                        explicit_mgmt_port = p;
                    }
                }
                "PORT_AMQP" => {
                    let p = parse_mapped_port(&v);
                    if p > 0 {
                        explicit_amqp_port = p;
                    }
                }
                "PORT_MAP" => port_maps.push(v),
                "LISTENER" => {
                    listeners_raw.push_str(&v);
                    listeners_raw.push('\n');
                }
                "MOUNT" => {
                    if let Some((src, dst)) = v.split_once(" -> ") {
                        mounts.push((src.trim().to_string(), dst.trim().to_string()));
                    }
                }
                _ => {}
            }
        }
        let (l_amqp, l_mgmt) = parse_listener_ports(&listeners_raw);
        if explicit_mgmt_port > 0 {
            out.mgmt_port = explicit_mgmt_port;
        } else {
            let from_map = port_maps.iter().find_map(|line| {
                let (container_side, host_side) = line.split_once("->")?;
                let cport = container_side
                    .split('/')
                    .next()
                    .and_then(|s| s.trim().parse::<u16>().ok())
                    .unwrap_or(0);
                if (l_mgmt > 0 && cport == l_mgmt)
                    || (env_mgmt_port > 0 && cport == env_mgmt_port)
                    || cport == 15672
                {
                    let hp = parse_mapped_port(host_side);
                    if hp > 0 {
                        return Some(hp);
                    }
                }
                None
            });
            if let Some(p) = from_map {
                out.mgmt_port = p;
            } else if l_mgmt > 0 {
                out.mgmt_port = l_mgmt;
            } else if env_mgmt_port > 0 {
                out.mgmt_port = env_mgmt_port;
            }
        }
        if explicit_amqp_port > 0 {
            out.amqp_port = explicit_amqp_port;
        } else if l_amqp > 0 {
            out.amqp_port = l_amqp;
        } else if env_amqp_port > 0 {
            out.amqp_port = env_amqp_port;
        }
        if out.host_data_dir.is_empty() {
            if !out.compose_workdir.is_empty() {
                out.host_data_dir = out.compose_workdir.clone();
            } else if let Some((src, _)) = mounts.first() {
                out.host_data_dir = src.clone();
            }
        }
        out.suggested_url = format!("http://127.0.0.1:{}", out.mgmt_port);
        if out.suggested_username.is_empty() {
            out.suggested_username = "guest".to_string();
        }
        if out.status_text.is_empty() {
            out.status_text = if out.running {
                "running".to_string()
            } else {
                "exited".to_string()
            };
        }
        return Ok(out);
    }

    if systemd_part.contains("FOUND=1") {
        let mut out = RmqDetectionResult {
            detected: true,
            deploy_mode: "systemd".to_string(),
            amqp_port: 5672,
            mgmt_port: 15672,
            suggested_username: "guest".to_string(),
            ..Default::default()
        };
        let mut active = String::new();
        let mut sub = String::new();
        let mut listeners_raw = String::new();
        for (k, v) in split_kv_lines(systemd_part) {
            match k.as_str() {
                "UNIT" => out.service_unit = v,
                "ActiveState" => active = v,
                "SubState" => sub = v,
                "HOST_DATA" => out.host_data_dir = v,
                "DATA_DU" => out.data_disk_usage = v,
                "VERSION" => out.version = v,
                "NODE_NAME" => out.node_name = v,
                "MGMT_ENABLED" => out.management_enabled = v == "1",
                "LISTENER" => {
                    listeners_raw.push_str(&v);
                    listeners_raw.push('\n');
                }
                _ => {}
            }
        }
        let (l_amqp, l_mgmt) = parse_listener_ports(&listeners_raw);
        if l_amqp > 0 {
            out.amqp_port = l_amqp;
        }
        if l_mgmt > 0 {
            out.mgmt_port = l_mgmt;
        }
        out.running = active == "active";
        out.status_text = if sub.is_empty() {
            active
        } else {
            format!("{} ({})", active, sub)
        };
        out.suggested_url = format!("http://127.0.0.1:{}", out.mgmt_port);
        return Ok(out);
    }

    if process_part.contains("FOUND=1") {
        let mut out = RmqDetectionResult {
            detected: true,
            deploy_mode: "process".to_string(),
            amqp_port: 5672,
            mgmt_port: 15672,
            suggested_username: "guest".to_string(),
            service_unit: "rabbitmq-server".to_string(),
            ..Default::default()
        };
        let mut listeners_raw = String::new();
        for (k, v) in split_kv_lines(process_part) {
            match k.as_str() {
                "RUNNING" => out.running = v == "1",
                "HOST_DATA" => out.host_data_dir = v,
                "DATA_DU" => out.data_disk_usage = v,
                "VERSION" => out.version = v,
                "NODE_NAME" => out.node_name = v,
                "MGMT_ENABLED" => out.management_enabled = v == "1",
                "LISTENER" => {
                    listeners_raw.push_str(&v);
                    listeners_raw.push('\n');
                }
                _ => {}
            }
        }
        let (l_amqp, l_mgmt) = parse_listener_ports(&listeners_raw);
        if l_amqp > 0 {
            out.amqp_port = l_amqp;
        }
        if l_mgmt > 0 {
            out.mgmt_port = l_mgmt;
        }
        out.status_text = if out.running {
            "active (process)".to_string()
        } else {
            "stopped (process)".to_string()
        };
        out.suggested_url = format!("http://127.0.0.1:{}", out.mgmt_port);
        return Ok(out);
    }

    Ok(RmqDetectionResult {
        detected: false,
        deploy_mode: "none".to_string(),
        notes: "未在当前服务器检测到 RabbitMQ 容器、Systemd 服务或本机进程；如容器名特殊，可在配置中填写部署提示。".to_string(),
        ..Default::default()
    })
}

async fn require_detected(state: &AppState, server_id: i64) -> Result<RmqDetectionResult, String> {
    let det = detect(state, server_id).await?;
    if !det.detected {
        return Err("未检测到 RabbitMQ 实例，请确认服务器已部署或填写容器名/服务名提示".to_string());
    }
    Ok(det)
}

async fn run_rmq_cli(
    state: &AppState,
    server_id: i64,
    det: &RmqDetectionResult,
    tool: &str,
    args: &str,
    timeout_sec: u64,
    audit_label: Option<&str>,
) -> Result<CommandExecResult, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let cmd = match det.deploy_mode.as_str() {
        "docker" => {
            validate_identifier(&det.container_name, "容器")?;
            let inner = format!(
                "PATH=\"$PATH:/opt/rabbitmq/sbin:/opt/bitnami/rabbitmq/sbin\" {} {}",
                tool, args
            );
            format!(
                "{}docker exec {} sh -c {}",
                SAFE_PATH_PREFIX,
                shell_quote_posix(&det.container_name),
                shell_quote_posix(&inner)
            )
        }
        "systemd" | "process" => format!("{}{} {}", SAFE_PATH_PREFIX, tool, args),
        _ => return Err("不支持的 RabbitMQ 部署模式".to_string()),
    };
    let res = run_ssh_ops_with_timeout(state, server_id, &cmd, "rabbitmq", false, timeout_sec).await?;
    if let Some(label) = audit_label {
        let preview = if res.stderr.trim().is_empty() {
            res.stdout.trim()
        } else {
            res.stderr.trim()
        };
        record_rmq_audit(state, &srv, label, res.exit_code == 0, preview);
    }
    Ok(res)
}

// ───────────────────────── 通道一：服务控制、日志、插件、体检、CLI 应急 ─────────────────────────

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
            format!("{}docker {} {}", SAFE_PATH_PREFIX, action, shell_quote_posix(&det.container_name))
        }
        "systemd" => {
            validate_identifier(&det.service_unit, "服务")?;
            format!("{}systemctl {} {}", SAFE_PATH_PREFIX, action, shell_quote_posix(&det.service_unit))
        }
        "process" => format!(
            "{}(command -v service >/dev/null 2>&1 && service rabbitmq-server {} || /etc/init.d/rabbitmq-server {})",
            SAFE_PATH_PREFIX, action, action
        ),
        _ => return Err("不支持的部署模式".to_string()),
    };
    let res = run_ssh_ops_with_timeout(state, server_id, &cmd, "rabbitmq", true, TIMEOUT_ACTION).await?;
    ensure_ssh_ok(&res, &format!("{} RabbitMQ 服务", action))?;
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
                "{}docker logs --tail {} --timestamps {} 2>&1",
                SAFE_PATH_PREFIX,
                clamped,
                shell_quote_posix(&det.container_name)
            )
        }
        "systemd" => {
            validate_identifier(&det.service_unit, "服务")?;
            format!(
                "{}journalctl -u {} -n {} --no-pager 2>&1",
                SAFE_PATH_PREFIX,
                shell_quote_posix(&det.service_unit),
                clamped
            )
        }
        "process" => format!(
            "{}tail -n {} /var/log/rabbitmq/*.log 2>&1",
            SAFE_PATH_PREFIX, clamped
        ),
        _ => return Err("不支持的部署模式".to_string()),
    };
    let res = run_ssh_ops_with_timeout(state, server_id, &cmd, "rabbitmq", false, TIMEOUT_FAST).await?;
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

pub async fn enable_management_plugin(state: &AppState, server_id: i64) -> Result<String, String> {
    let det = require_detected(state, server_id).await?;
    let res = run_rmq_cli(
        state,
        server_id,
        &det,
        "rabbitmq-plugins",
        "enable rabbitmq_management 2>&1",
        TIMEOUT_ACTION,
        Some("rabbitmq-plugins enable rabbitmq_management"),
    )
    .await?;
    ensure_ssh_ok(&res, "启用 rabbitmq_management 插件")?;
    Ok("已启用 rabbitmq_management 管理插件".to_string())
}

pub async fn run_diagnostics(state: &AppState, server_id: i64) -> Result<CommandExecResult, String> {
    let det = require_detected(state, server_id).await?;
    let r1 = run_rmq_cli(
        state,
        server_id,
        &det,
        "rabbitmq-diagnostics",
        "check_running 2>&1",
        TIMEOUT_FAST,
        Some("rabbitmq-diagnostics check_running"),
    )
    .await?;
    let r2 = run_rmq_cli(
        state,
        server_id,
        &det,
        "rabbitmqctl",
        "cluster_status 2>&1",
        TIMEOUT_FAST,
        None,
    )
    .await?;
    Ok(CommandExecResult {
        exit_code: if r1.exit_code == 0 { r2.exit_code } else { r1.exit_code },
        stdout: format!(
            "=== rabbitmq-diagnostics check_running ===\n{}\n\n=== rabbitmqctl cluster_status ===\n{}",
            r1.stdout.trim(),
            r2.stdout.trim()
        ),
        stderr: format!("{}\n{}", r1.stderr, r2.stderr).trim().to_string(),
        duration_ms: r1.duration_ms + r2.duration_ms,
    })
}

pub fn parse_cli_users(raw: &str) -> Vec<RmqUserItem> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let t = line.trim();
        if t.is_empty()
            || t.starts_with("Listing users")
            || t.starts_with("user\t")
            || t == "...done."
        {
            continue;
        }
        let parts: Vec<&str> = t.split('\t').collect();
        let (name, tags_raw) = if parts.len() >= 2 {
            (parts[0].trim(), parts[1].trim())
        } else {
            let ws: Vec<&str> = t.split_whitespace().collect();
            if ws.is_empty() {
                continue;
            }
            (ws[0], ws.get(1).copied().unwrap_or(""))
        };
        if name.is_empty() {
            continue;
        }
        let cleaned = tags_raw.trim_start_matches('[').trim_end_matches(']');
        let tags: Vec<String> = cleaned
            .split([',', ' '])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .collect();
        out.push(RmqUserItem {
            name: name.to_string(),
            tags,
            source: "cli".to_string(),
        });
    }
    out
}

pub async fn cli_list_users(state: &AppState, server_id: i64) -> Result<Vec<RmqUserItem>, String> {
    let det = require_detected(state, server_id).await?;
    let mut res = run_rmq_cli(
        state,
        server_id,
        &det,
        "rabbitmqctl",
        "list_users --formatter=tsv 2>&1",
        TIMEOUT_FAST,
        None,
    )
    .await?;
    if res.exit_code != 0 {
        res = run_rmq_cli(
            state,
            server_id,
            &det,
            "rabbitmqctl",
            "list_users -q 2>&1",
            TIMEOUT_FAST,
            None,
        )
        .await?;
    }
    if res.exit_code != 0 {
        res = run_rmq_cli(
            state,
            server_id,
            &det,
            "rabbitmqctl",
            "list_users 2>&1",
            TIMEOUT_FAST,
            None,
        )
        .await?;
    }
    ensure_ssh_ok(&res, "读取 RabbitMQ CLI 用户列表")?;
    Ok(parse_cli_users(&res.stdout))
}

pub fn parse_cli_queues(raw: &str) -> Vec<RmqQueueItem> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let t = line.trim();
        if t.is_empty()
            || t.starts_with("Timeout:")
            || t.starts_with("Listing queues")
            || t.starts_with("name\t")
            || t == "...done."
        {
            continue;
        }
        let cols: Vec<&str> = t.split('\t').collect();
        if cols.len() < 2 {
            continue;
        }
        let name = cols[0].trim();
        if name.is_empty() {
            continue;
        }
        let messages = cols[1].trim().parse::<u64>().unwrap_or(0);
        let (ready, unacked, consumers, state) = if cols.len() >= 6 {
            (
                cols[2].trim().parse::<u64>().unwrap_or(messages),
                cols[3].trim().parse::<u64>().unwrap_or(0),
                cols[4].trim().parse::<u64>().unwrap_or(0),
                cols[5].trim().to_string(),
            )
        } else if cols.len() == 3 {
            (
                messages,
                0,
                cols[2].trim().parse::<u64>().unwrap_or(0),
                "running".to_string(),
            )
        } else {
            (
                cols.get(2).and_then(|s| s.trim().parse::<u64>().ok()).unwrap_or(messages),
                cols.get(3).and_then(|s| s.trim().parse::<u64>().ok()).unwrap_or(0),
                cols.get(4).and_then(|s| s.trim().parse::<u64>().ok()).unwrap_or(0),
                cols.get(5).map(|s| s.trim().to_string()).unwrap_or_else(|| "running".to_string()),
            )
        };
        out.push(RmqQueueItem {
            name: name.to_string(),
            vhost: "/".to_string(),
            queue_type: "classic".to_string(),
            state,
            durable: true,
            auto_delete: false,
            messages,
            messages_ready: ready,
            messages_unacknowledged: unacked,
            consumers,
            memory: 0,
            publish_rate: 0.0,
            deliver_rate: 0.0,
            source: "cli".to_string(),
        });
    }
    out
}

pub async fn cli_list_queues(
    state: &AppState,
    server_id: i64,
    vhost: &str,
) -> Result<Vec<RmqQueueItem>, String> {
    let det = require_detected(state, server_id).await?;
    let vh = if vhost.trim().is_empty() { "/" } else { vhost.trim() };
    validate_cli_identifier(vh, "VHost")?;
    let vh_q = shell_quote_posix(vh);
    let mut res = run_rmq_cli(
        state,
        server_id,
        &det,
        "rabbitmqctl",
        &format!(
            "list_queues --formatter=tsv -p {} name messages messages_ready messages_unacknowledged consumers state 2>&1",
            vh_q
        ),
        TIMEOUT_FAST,
        None,
    )
    .await?;
    if res.exit_code != 0 {
        res = run_rmq_cli(
            state,
            server_id,
            &det,
            "rabbitmqctl",
            &format!(
                "list_queues -q -p {} name messages messages_ready messages_unacknowledged consumers state 2>&1",
                vh_q
            ),
            TIMEOUT_FAST,
            None,
        )
        .await?;
    }
    if res.exit_code != 0 {
        res = run_rmq_cli(
            state,
            server_id,
            &det,
            "rabbitmqctl",
            &format!("list_queues -q -p {} name messages consumers 2>&1", vh_q),
            TIMEOUT_FAST,
            None,
        )
        .await?;
    }
    ensure_ssh_ok(&res, "读取 RabbitMQ CLI 队列列表")?;
    let mut items = parse_cli_queues(&res.stdout);
    for q in &mut items {
        q.vhost = vh.to_string();
    }
    Ok(items)
}

pub async fn cli_create_user(state: &AppState, input: &RmqUpsertUserInput) -> Result<String, String> {
    let uname = validate_cli_identifier(&input.username, "用户名")?;
    if input.password.len() < 4 || input.password.len() > 128 {
        return Err("密码长度需在 4 ~ 128 位之间".to_string());
    }
    let det = require_detected(state, input.server_id).await?;
    let tags: Vec<String> = input
        .tags
        .iter()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .collect();
    for t in &tags {
        validate_cli_identifier(t, "用户标签")?;
    }
    let add_args = format!(
        "add_user {} {} 2>&1",
        shell_quote_posix(&uname),
        shell_quote_posix(&input.password)
    );
    let res = run_rmq_cli(
        state,
        input.server_id,
        &det,
        "rabbitmqctl",
        &add_args,
        TIMEOUT_FAST,
        Some(&format!("rabbitmqctl add_user {}", uname)),
    )
    .await?;
    ensure_ssh_ok(&res, "创建 RabbitMQ 用户")?;

    if !tags.is_empty() {
        let tag_args = tags
            .iter()
            .map(|t| shell_quote_posix(t))
            .collect::<Vec<_>>()
            .join(" ");
        let cmd_tags = format!("set_user_tags {} {} 2>&1", shell_quote_posix(&uname), tag_args);
        let r_tag = run_rmq_cli(state, input.server_id, &det, "rabbitmqctl", &cmd_tags, TIMEOUT_FAST, None).await?;
        ensure_ssh_ok(&r_tag, "设置用户角色标签")?;
    }
    let perm_args = format!(
        "set_permissions -p / {} '.*' '.*' '.*' 2>&1",
        shell_quote_posix(&uname)
    );
    let _ = run_rmq_cli(state, input.server_id, &det, "rabbitmqctl", &perm_args, TIMEOUT_FAST, None).await;
    Ok(format!("已创建用户 {} 并授予默认 / 读写权限", uname))
}

pub async fn cli_change_password(
    state: &AppState,
    server_id: i64,
    username: &str,
    new_password: &str,
) -> Result<String, String> {
    let uname = validate_cli_identifier(username, "用户名")?;
    if new_password.len() < 4 || new_password.len() > 128 {
        return Err("新密码长度需在 4 ~ 128 位之间".to_string());
    }
    let det = require_detected(state, server_id).await?;
    let args = format!(
        "change_password {} {} 2>&1",
        shell_quote_posix(&uname),
        shell_quote_posix(new_password)
    );
    let res = run_rmq_cli(
        state,
        server_id,
        &det,
        "rabbitmqctl",
        &args,
        TIMEOUT_FAST,
        Some(&format!("rabbitmqctl change_password {}", uname)),
    )
    .await?;
    ensure_ssh_ok(&res, "重置 RabbitMQ 密码")?;
    Ok(format!("已重置用户 {} 的密码", uname))
}

// ───────────────────────── 通道一：远端元数据备份 ─────────────────────────

pub async fn list_backups(
    state: &AppState,
    server_id: i64,
    backup_dir: Option<&str>,
) -> Result<RmqBackupListResult, String> {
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
find "$DIR" -maxdepth 1 -type f \( -name '*.json' -o -name '*.tar.gz' -o -name '*.zip' \) -printf '%f\t%s\t%TY-%Tm-%Td %TH:%TM:%TS\n' 2>/dev/null | sort -r"#,
        dq = dq
    );
    let res = run_ssh_ops_with_timeout(state, server_id, &cmd, "rabbitmq", false, TIMEOUT_FAST).await?;
    let mut items = Vec::new();
    for line in res.stdout.lines() {
        let cols: Vec<&str> = line.trim().split('\t').collect();
        if cols.len() < 3 {
            continue;
        }
        let filename = cols[0].to_string();
        items.push(RmqBackupItem {
            full_path: format!("{}/{}", dir, filename),
            filename,
            size_bytes: cols[1].parse::<u64>().unwrap_or(0),
            mtime: cols[2].split('.').next().unwrap_or(cols[2]).to_string(),
        });
    }
    Ok(RmqBackupListResult {
        backup_dir: dir,
        items,
    })
}

pub async fn create_backup(
    state: &AppState,
    server_id: i64,
    backup_dir: Option<&str>,
) -> Result<RmqBackupItem, String> {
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
    let filename = format!("rabbitmq-definitions-{}.json", ts);
    let target_path = format!("{}/{}", dir, filename);

    let dir_q = shell_quote_posix(&dir);
    let target_q = shell_quote_posix(&target_path);

    let cmd = match det.deploy_mode.as_str() {
        "docker" => {
            validate_identifier(&det.container_name, "容器")?;
            let cname = shell_quote_posix(&det.container_name);
            format!(
                r#"{prefix}set -e
mkdir -p {dir_q}
docker exec {cname} sh -c 'PATH="$PATH:/opt/rabbitmq/sbin:/opt/bitnami/rabbitmq/sbin" rabbitmqctl export_definitions -' > {target_q}
stat -c '%s\t%y' {target_q}"#,
                prefix = SAFE_PATH_PREFIX,
                dir_q = dir_q,
                cname = cname,
                target_q = target_q
            )
        }
        "systemd" | "process" => format!(
            r#"{prefix}set -e
mkdir -p {dir_q}
rabbitmqctl export_definitions - > {target_q}
stat -c '%s\t%y' {target_q}"#,
            prefix = SAFE_PATH_PREFIX,
            dir_q = dir_q,
            target_q = target_q
        ),
        _ => return Err("不支持的 RabbitMQ 部署模式".to_string()),
    };

    let res = run_ssh_ops_with_timeout(state, server_id, &cmd, "rabbitmq", false, TIMEOUT_ACTION).await?;
    record_rmq_audit(
        state,
        &srv,
        &format!("rabbitmqctl export_definitions -> {}", target_path),
        res.exit_code == 0,
        if res.exit_code == 0 {
            &res.stdout
        } else {
            &res.stderr
        },
    );
    ensure_ssh_ok(&res, "生成 RabbitMQ 元数据备份")?;

    let line = res.stdout.lines().last().unwrap_or("");
    let cols: Vec<&str> = line.trim().split('\t').collect();
    Ok(RmqBackupItem {
        filename,
        full_path: target_path,
        size_bytes: cols.first().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0),
        mtime: cols
            .get(1)
            .map(|s| s.split('.').next().unwrap_or(s).to_string())
            .unwrap_or_else(|| Utc::now().format("%Y-%m-%d %H:%M:%S").to_string()),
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
    let res = run_ssh_ops_with_timeout(state, server_id, &cmd, "rabbitmq", true, TIMEOUT_FAST).await?;
    ensure_ssh_ok(&res, "删除 RabbitMQ 备份")?;
    Ok(format!("已删除备份 {}", fname))
}

// ───────────────────────── 通道二：Management HTTP API ─────────────────────────

async fn rmq_api_request(
    state: &AppState,
    server: &ServerConfig,
    override_url: Option<&str>,
    override_tunnel: Option<bool>,
    override_user: Option<&str>,
    override_pass: Option<&str>,
    method: Method,
    api_path: &str,
    body: Option<Value>,
) -> Result<(u16, Value, String), String> {
    let raw_url = override_url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| server.rmq_url.trim());
    let (scheme, host, port, base_path) = parse_rmq_url(raw_url)?;
    let via_tunnel = override_tunnel.unwrap_or(server.rmq_via_ssh_tunnel);

    let username = override_user
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| server.rmq_username.trim());
    if username.is_empty() {
        return Err("尚未填写 RabbitMQ Management 用户名".to_string());
    }

    let saved_pass;
    let password = match override_pass.filter(|s| !s.is_empty()) {
        Some(p) => p,
        None => {
            saved_pass = state
                .secrets
                .get_secret(&SecretStore::rmq_password(server.id))
                .ok_or_else(|| "尚未配置 RabbitMQ Management 密码，请先在「API 配置」中填写".to_string())?;
            saved_pass.as_str()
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

    let url = format!("{}/api{}", base_url.trim_end_matches('/'), api_path);
    let mut builder = reqwest::Client::builder()
        .danger_accept_invalid_certs(true)
        .timeout(Duration::from_secs(TIMEOUT_FAST));
    if via_tunnel {
        builder = builder.no_proxy();
    }
    let client = builder
        .build()
        .map_err(|e| format!("构建 RabbitMQ HTTP 客户端失败: {}", e))?;

    let mut req = client
        .request(method, &url)
        .basic_auth(username, Some(password))
        .header("Accept", "application/json");
    if let Some(payload) = body {
        req = req.json(&payload);
    }

    let outcome = match req.send().await {
        Ok(resp) => {
            let status_code = resp.status().as_u16();
            match resp.text().await {
                Ok(text) => {
                    let json = if text.trim().is_empty() {
                        Value::Null
                    } else {
                        serde_json::from_str::<Value>(&text)
                            .unwrap_or_else(|_| json!({ "_raw": text }))
                    };
                    Ok((status_code, json, text))
                }
                Err(e) => Err(format!("读取 RabbitMQ API 响应失败: {}", format_error_chain(&e))),
            }
        }
        Err(e) => Err(format!(
            "请求 RabbitMQ Management API 失败 ({}): {}",
            url,
            format_error_chain(&e)
        )),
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
        return Err("RabbitMQ Management 账号或密码错误 (HTTP 401)".to_string());
    }
    if code == 403 {
        return Err(format!("{}失败：当前账号权限不足 (HTTP 403)", op));
    }
    let msg = json
        .get("reason")
        .and_then(|v| v.as_str())
        .or_else(|| json.get("error").and_then(|v| v.as_str()))
        .or_else(|| json.get("_raw").and_then(|v| v.as_str()))
        .unwrap_or("未知错误");
    let snippet: String = msg.chars().take(300).collect();
    Err(format!("{}失败 (HTTP {}): {}", op, code, snippet))
}

fn parse_tags_field(v: &Value) -> Vec<String> {
    if let Some(arr) = v.as_array() {
        return arr
            .iter()
            .filter_map(|x| x.as_str().map(|s| s.to_string()))
            .collect();
    }
    if let Some(s) = v.as_str() {
        return s
            .split(',')
            .map(str::trim)
            .filter(|x| !x.is_empty())
            .map(|x| x.to_string())
            .collect();
    }
    Vec::new()
}

pub async fn test_connection(
    state: &AppState,
    server_id: i64,
    rmq_url: &str,
    via_ssh_tunnel: bool,
    username: &str,
    password: Option<&str>,
) -> Result<RmqTestResult, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let started = Instant::now();

    let (w_code, w_json, _) = rmq_api_request(
        state,
        &srv,
        Some(rmq_url),
        Some(via_ssh_tunnel),
        Some(username),
        password,
        Method::GET,
        "/whoami",
        None,
    )
    .await?;
    ensure_api_ok(w_code, &w_json, "校验 RabbitMQ 身份")?;

    let (o_code, o_json, _) = rmq_api_request(
        state,
        &srv,
        Some(rmq_url),
        Some(via_ssh_tunnel),
        Some(username),
        password,
        Method::GET,
        "/overview",
        None,
    )
    .await?;
    ensure_api_ok(o_code, &o_json, "读取 RabbitMQ 概览")?;

    let uname = jstr(&w_json, "name");
    let tags = w_json.get("tags").map(parse_tags_field).unwrap_or_default();
    let version = jstr(&o_json, "rabbitmq_version");
    let erlang_version = jstr(&o_json, "erlang_version");
    let cluster_name = jstr(&o_json, "cluster_name");

    Ok(RmqTestResult {
        ok: true,
        message: format!(
            "连接成功：RabbitMQ v{} · 登录账号 {} [{}]",
            version,
            uname,
            if tags.is_empty() {
                "normal".to_string()
            } else {
                tags.join(", ")
            }
        ),
        version,
        erlang_version,
        cluster_name,
        username: uname,
        tags,
        latency_ms: started.elapsed().as_millis() as u64,
    })
}

pub async fn get_overview(state: &AppState, server_id: i64) -> Result<RmqOverviewResult, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let (o_code, o_json, _) =
        rmq_api_request(state, &srv, None, None, None, None, Method::GET, "/overview", None)
            .await?;
    ensure_api_ok(o_code, &o_json, "读取集群概览")?;

    let (n_code, n_json, _) =
        rmq_api_request(state, &srv, None, None, None, None, Method::GET, "/nodes", None).await?;
    let nodes = if (200..300).contains(&n_code) {
        n_json
            .as_array()
            .map(|arr| {
                arr.iter()
                    .map(|n| RmqNodeInfo {
                        name: jstr(n, "name"),
                        running: jbool(n, "running"),
                        node_type: jstr(n, "type"),
                        mem_used: ju64(n, "mem_used"),
                        mem_limit: ju64(n, "mem_limit"),
                        mem_alarm: jbool(n, "mem_alarm"),
                        disk_free: ju64(n, "disk_free"),
                        disk_free_limit: ju64(n, "disk_free_limit"),
                        disk_free_alarm: jbool(n, "disk_free_alarm"),
                        fd_used: ju64(n, "fd_used"),
                        fd_total: ju64(n, "fd_total"),
                        sockets_used: ju64(n, "sockets_used"),
                        sockets_total: ju64(n, "sockets_total"),
                        proc_used: ju64(n, "proc_used"),
                        proc_total: ju64(n, "proc_total"),
                        uptime_ms: ju64(n, "uptime"),
                    })
                    .collect()
            })
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let q_tot = o_json.get("queue_totals").unwrap_or(&Value::Null);
    let msg_stats = o_json.get("message_stats").unwrap_or(&Value::Null);
    let obj_tot = o_json.get("object_totals").unwrap_or(&Value::Null);

    Ok(RmqOverviewResult {
        cluster_name: jstr(&o_json, "cluster_name"),
        rabbitmq_version: jstr(&o_json, "rabbitmq_version"),
        erlang_version: jstr(&o_json, "erlang_version"),
        node: jstr(&o_json, "node"),
        messages_total: ju64(q_tot, "messages"),
        messages_ready: ju64(q_tot, "messages_ready"),
        messages_unacknowledged: ju64(q_tot, "messages_unacknowledged"),
        publish_rate: msg_stats
            .get("publish_details")
            .map(|d| jf64(d, "rate"))
            .unwrap_or(0.0),
        deliver_rate: msg_stats
            .get("deliver_get_details")
            .map(|d| jf64(d, "rate"))
            .unwrap_or(0.0),
        ack_rate: msg_stats
            .get("ack_details")
            .map(|d| jf64(d, "rate"))
            .unwrap_or(0.0),
        connections_count: ju64(obj_tot, "connections"),
        channels_count: ju64(obj_tot, "channels"),
        queues_count: ju64(obj_tot, "queues"),
        exchanges_count: ju64(obj_tot, "exchanges"),
        consumers_count: ju64(obj_tot, "consumers"),
        nodes,
    })
}

pub async fn export_definitions_json(state: &AppState, server_id: i64) -> Result<String, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let (code, json, raw) =
        rmq_api_request(state, &srv, None, None, None, None, Method::GET, "/definitions", None)
            .await?;
    ensure_api_ok(code, &json, "导出 Definitions")?;
    if json != Value::Null {
        serde_json::to_string_pretty(&json).map_err(|e| e.to_string())
    } else {
        Ok(raw)
    }
}

pub async fn list_queues(
    state: &AppState,
    server_id: i64,
    vhost: &str,
) -> Result<Vec<RmqQueueItem>, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let path = if vhost.trim().is_empty() {
        "/queues".to_string()
    } else {
        format!("/queues/{}", encode_path_segment(vhost.trim()))
    };
    let (code, json, _) =
        rmq_api_request(state, &srv, None, None, None, None, Method::GET, &path, None).await?;
    ensure_api_ok(code, &json, "读取队列列表")?;
    let arr = json
        .as_array()
        .ok_or_else(|| "RabbitMQ 队列响应格式异常".to_string())?;
    Ok(arr
        .iter()
        .map(|q| {
            let ms = q.get("message_stats").unwrap_or(&Value::Null);
            let qtype = jstr(q, "type");
            RmqQueueItem {
                name: jstr(q, "name"),
                vhost: jstr(q, "vhost"),
                queue_type: if qtype.is_empty() {
                    "classic".to_string()
                } else {
                    qtype
                },
                state: jstr(q, "state"),
                durable: jbool(q, "durable"),
                auto_delete: jbool(q, "auto_delete"),
                messages: ju64(q, "messages"),
                messages_ready: ju64(q, "messages_ready"),
                messages_unacknowledged: ju64(q, "messages_unacknowledged"),
                consumers: ju64(q, "consumers"),
                memory: ju64(q, "memory"),
                publish_rate: ms
                    .get("publish_details")
                    .map(|d| jf64(d, "rate"))
                    .unwrap_or(0.0),
                deliver_rate: ms
                    .get("deliver_get_details")
                    .map(|d| jf64(d, "rate"))
                    .unwrap_or(0.0),
                source: "api".to_string(),
            }
        })
        .collect())
}

pub async fn create_queue(state: &AppState, input: &RmqCreateQueueInput) -> Result<String, String> {
    let srv = state
        .db
        .get_server(input.server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let vh = if input.vhost.trim().is_empty() {
        "/"
    } else {
        input.vhost.trim()
    };
    let qname = validate_rmq_name(&input.name, "队列名称")?;
    let qtype = match input.queue_type.trim() {
        "quorum" => "quorum",
        "stream" => "stream",
        _ => "classic",
    };
    let mut args = serde_json::Map::new();
    if qtype != "classic" {
        args.insert("x-queue-type".to_string(), json!(qtype));
    }
    let payload = json!({
        "durable": if qtype == "classic" { input.durable } else { true },
        "auto_delete": if qtype == "classic" { input.auto_delete } else { false },
        "arguments": Value::Object(args),
    });
    let path = format!(
        "/queues/{}/{}",
        encode_path_segment(vh),
        encode_path_segment(&qname)
    );
    let (code, json, _) =
        rmq_api_request(state, &srv, None, None, None, None, Method::PUT, &path, Some(payload))
            .await?;
    record_rmq_audit(
        state,
        &srv,
        &format!("API 创建队列 [{}] {}", vh, qname),
        (200..300).contains(&code),
        &format!("HTTP {}", code),
    );
    ensure_api_ok(code, &json, "创建队列")?;
    Ok(format!("已创建队列 {}", qname))
}

pub async fn peek_queue(
    state: &AppState,
    server_id: i64,
    vhost: &str,
    queue: &str,
    count: u32,
) -> Result<Vec<RmqPeekMessage>, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let vh = if vhost.trim().is_empty() { "/" } else { vhost.trim() };
    let qname = validate_rmq_name(queue, "队列名称")?;
    let path = format!(
        "/queues/{}/{}/get",
        encode_path_segment(vh),
        encode_path_segment(&qname)
    );
    let payload = json!({
        "count": count.clamp(1, 20),
        "ackmode": "ack_requeue_true",
        "encoding": "auto",
        "truncate": 50000
    });
    let (code, json, _) = rmq_api_request(
        state,
        &srv,
        None,
        None,
        None,
        None,
        Method::POST,
        &path,
        Some(payload),
    )
    .await?;
    ensure_api_ok(code, &json, "只读预览队列消息")?;
    let arr = json
        .as_array()
        .ok_or_else(|| "RabbitMQ 消息预览响应格式异常".to_string())?;
    Ok(arr
        .iter()
        .map(|m| {
            let props = m.get("properties").unwrap_or(&Value::Null);
            RmqPeekMessage {
                payload: jstr(m, "payload"),
                payload_encoding: jstr(m, "payload_encoding"),
                payload_bytes: ju64(m, "payload_bytes"),
                exchange: jstr(m, "exchange"),
                routing_key: jstr(m, "routing_key"),
                redelivered: jbool(m, "redelivered"),
                message_count: ju64(m, "message_count"),
                content_type: jstr(props, "content_type"),
                message_id: jstr(props, "message_id"),
            }
        })
        .collect())
}

pub async fn publish_message(state: &AppState, input: &RmqPublishInput) -> Result<bool, String> {
    let srv = state
        .db
        .get_server(input.server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let vh = if input.vhost.trim().is_empty() {
        "/"
    } else {
        input.vhost.trim()
    };
    let ex = if input.exchange.trim().is_empty() {
        "amq.default"
    } else {
        input.exchange.trim()
    };
    let path = format!(
        "/exchanges/{}/{}/publish",
        encode_path_segment(vh),
        encode_path_segment(ex)
    );
    let payload = json!({
        "properties": {
            "delivery_mode": if input.delivery_mode == 2 { 2 } else { 1 }
        },
        "routing_key": input.routing_key,
        "payload": input.payload,
        "payload_encoding": "string"
    });
    let (code, json, _) = rmq_api_request(
        state,
        &srv,
        None,
        None,
        None,
        None,
        Method::POST,
        &path,
        Some(payload),
    )
    .await?;
    record_rmq_audit(
        state,
        &srv,
        &format!("API 发布消息 [{}] {} -> {}", vh, ex, input.routing_key),
        (200..300).contains(&code),
        &format!("HTTP {}", code),
    );
    ensure_api_ok(code, &json, "发布测试消息")?;
    Ok(jbool(&json, "routed"))
}

pub async fn purge_queue(
    state: &AppState,
    server_id: i64,
    vhost: &str,
    queue: &str,
) -> Result<String, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let vh = if vhost.trim().is_empty() { "/" } else { vhost.trim() };
    let qname = validate_rmq_name(queue, "队列名称")?;
    let path = format!(
        "/queues/{}/{}/contents",
        encode_path_segment(vh),
        encode_path_segment(&qname)
    );
    let (code, json, _) =
        rmq_api_request(state, &srv, None, None, None, None, Method::DELETE, &path, None).await?;
    record_rmq_audit(
        state,
        &srv,
        &format!("API 清空队列 [{}] {}", vh, qname),
        (200..300).contains(&code),
        &format!("HTTP {}", code),
    );
    ensure_api_ok(code, &json, "清空队列")?;
    Ok(format!("已清空队列 {}", qname))
}

pub async fn delete_queue(
    state: &AppState,
    server_id: i64,
    vhost: &str,
    queue: &str,
) -> Result<String, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let vh = if vhost.trim().is_empty() { "/" } else { vhost.trim() };
    let qname = validate_rmq_name(queue, "队列名称")?;
    let path = format!(
        "/queues/{}/{}",
        encode_path_segment(vh),
        encode_path_segment(&qname)
    );
    let (code, json, _) =
        rmq_api_request(state, &srv, None, None, None, None, Method::DELETE, &path, None).await?;
    record_rmq_audit(
        state,
        &srv,
        &format!("API 删除队列 [{}] {}", vh, qname),
        (200..300).contains(&code),
        &format!("HTTP {}", code),
    );
    ensure_api_ok(code, &json, "删除队列")?;
    Ok(format!("已删除队列 {}", qname))
}

pub async fn list_exchanges(
    state: &AppState,
    server_id: i64,
    vhost: &str,
) -> Result<Vec<RmqExchangeItem>, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let path = if vhost.trim().is_empty() {
        "/exchanges".to_string()
    } else {
        format!("/exchanges/{}", encode_path_segment(vhost.trim()))
    };
    let (code, json, _) =
        rmq_api_request(state, &srv, None, None, None, None, Method::GET, &path, None).await?;
    ensure_api_ok(code, &json, "读取交换机列表")?;
    let arr = json
        .as_array()
        .ok_or_else(|| "RabbitMQ 交换机响应格式异常".to_string())?;
    Ok(arr
        .iter()
        .map(|e| {
            let ms = e.get("message_stats").unwrap_or(&Value::Null);
            RmqExchangeItem {
                name: jstr(e, "name"),
                vhost: jstr(e, "vhost"),
                exchange_type: jstr(e, "type"),
                durable: jbool(e, "durable"),
                auto_delete: jbool(e, "auto_delete"),
                internal: jbool(e, "internal"),
                publish_in_rate: ms
                    .get("publish_in_details")
                    .map(|d| jf64(d, "rate"))
                    .unwrap_or(0.0),
                publish_out_rate: ms
                    .get("publish_out_details")
                    .map(|d| jf64(d, "rate"))
                    .unwrap_or(0.0),
            }
        })
        .collect())
}

pub async fn create_exchange(
    state: &AppState,
    input: &RmqCreateExchangeInput,
) -> Result<String, String> {
    let srv = state
        .db
        .get_server(input.server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let vh = if input.vhost.trim().is_empty() {
        "/"
    } else {
        input.vhost.trim()
    };
    let ename = validate_rmq_name(&input.name, "交换机名称")?;
    let etype = match input.exchange_type.trim() {
        "topic" | "fanout" | "headers" | "direct" => input.exchange_type.trim(),
        _ => "direct",
    };
    let path = format!(
        "/exchanges/{}/{}",
        encode_path_segment(vh),
        encode_path_segment(&ename)
    );
    let payload = json!({
        "type": etype,
        "durable": input.durable,
        "auto_delete": input.auto_delete,
        "internal": input.internal,
        "arguments": {}
    });
    let (code, json, _) =
        rmq_api_request(state, &srv, None, None, None, None, Method::PUT, &path, Some(payload))
            .await?;
    record_rmq_audit(
        state,
        &srv,
        &format!("API 创建交换机 [{}] {} ({})", vh, ename, etype),
        (200..300).contains(&code),
        &format!("HTTP {}", code),
    );
    ensure_api_ok(code, &json, "创建交换机")?;
    Ok(format!("已创建交换机 {}", ename))
}

pub async fn delete_exchange(
    state: &AppState,
    server_id: i64,
    vhost: &str,
    exchange: &str,
) -> Result<String, String> {
    if is_protected_exchange(exchange) {
        return Err("安全护栏：禁止删除 RabbitMQ 内置默认交换机 (amq.*)".to_string());
    }
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let vh = if vhost.trim().is_empty() { "/" } else { vhost.trim() };
    let ename = validate_rmq_name(exchange, "交换机名称")?;
    let path = format!(
        "/exchanges/{}/{}",
        encode_path_segment(vh),
        encode_path_segment(&ename)
    );
    let (code, json, _) =
        rmq_api_request(state, &srv, None, None, None, None, Method::DELETE, &path, None).await?;
    record_rmq_audit(
        state,
        &srv,
        &format!("API 删除交换机 [{}] {}", vh, ename),
        (200..300).contains(&code),
        &format!("HTTP {}", code),
    );
    ensure_api_ok(code, &json, "删除交换机")?;
    Ok(format!("已删除交换机 {}", ename))
}

pub async fn list_bindings(
    state: &AppState,
    server_id: i64,
    vhost: &str,
) -> Result<Vec<RmqBindingItem>, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let path = if vhost.trim().is_empty() {
        "/bindings".to_string()
    } else {
        format!("/bindings/{}", encode_path_segment(vhost.trim()))
    };
    let (code, json, _) =
        rmq_api_request(state, &srv, None, None, None, None, Method::GET, &path, None).await?;
    ensure_api_ok(code, &json, "读取绑定关系")?;
    let arr = json
        .as_array()
        .ok_or_else(|| "RabbitMQ 绑定响应格式异常".to_string())?;
    Ok(arr
        .iter()
        .map(|b| RmqBindingItem {
            source: jstr(b, "source"),
            vhost: jstr(b, "vhost"),
            destination: jstr(b, "destination"),
            destination_type: jstr(b, "destination_type"),
            routing_key: jstr(b, "routing_key"),
            properties_key: jstr(b, "properties_key"),
        })
        .collect())
}

pub async fn create_binding(state: &AppState, input: &RmqCreateBindingInput) -> Result<String, String> {
    let srv = state
        .db
        .get_server(input.server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let vh = if input.vhost.trim().is_empty() {
        "/"
    } else {
        input.vhost.trim()
    };
    let ex = validate_rmq_name(&input.exchange, "源交换机")?;
    let dst = validate_rmq_name(&input.destination, "目标名称")?;
    let kind_seg = if input.destination_type == "exchange" {
        "e"
    } else {
        "q"
    };
    let path = format!(
        "/bindings/{}/e/{}/{}/{}",
        encode_path_segment(vh),
        encode_path_segment(&ex),
        kind_seg,
        encode_path_segment(&dst)
    );
    let payload = json!({
        "routing_key": input.routing_key,
        "arguments": {}
    });
    let (code, json, _) = rmq_api_request(
        state,
        &srv,
        None,
        None,
        None,
        None,
        Method::POST,
        &path,
        Some(payload),
    )
    .await?;
    record_rmq_audit(
        state,
        &srv,
        &format!("API 创建绑定 [{}] {} -> {} ({})", vh, ex, dst, input.routing_key),
        (200..300).contains(&code),
        &format!("HTTP {}", code),
    );
    ensure_api_ok(code, &json, "创建绑定关系")?;
    Ok("已创建绑定关系".to_string())
}

pub async fn delete_binding(
    state: &AppState,
    server_id: i64,
    vhost: &str,
    exchange: &str,
    destination: &str,
    destination_type: &str,
    properties_key: &str,
) -> Result<String, String> {
    if exchange.trim().is_empty() {
        return Err("默认交换机的系统隐式绑定不允许解绑".to_string());
    }
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let vh = if vhost.trim().is_empty() { "/" } else { vhost.trim() };
    let kind_seg = if destination_type == "exchange" { "e" } else { "q" };
    let path = format!(
        "/bindings/{}/e/{}/{}/{}/{}",
        encode_path_segment(vh),
        encode_path_segment(exchange.trim()),
        kind_seg,
        encode_path_segment(destination.trim()),
        encode_path_segment(properties_key)
    );
    let (code, json, _) =
        rmq_api_request(state, &srv, None, None, None, None, Method::DELETE, &path, None).await?;
    record_rmq_audit(
        state,
        &srv,
        &format!("API 解除绑定 [{}] {} -> {}", vh, exchange, destination),
        (200..300).contains(&code),
        &format!("HTTP {}", code),
    );
    ensure_api_ok(code, &json, "解除绑定关系")?;
    Ok("已解除绑定关系".to_string())
}

pub async fn list_connections(
    state: &AppState,
    server_id: i64,
) -> Result<Vec<RmqConnectionItem>, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let (code, json, _) =
        rmq_api_request(state, &srv, None, None, None, None, Method::GET, "/connections", None)
            .await?;
    ensure_api_ok(code, &json, "读取连接列表")?;
    let arr = json
        .as_array()
        .ok_or_else(|| "RabbitMQ 连接列表响应格式异常".to_string())?;
    Ok(arr
        .iter()
        .map(|c| {
            let props = c.get("client_properties").unwrap_or(&Value::Null);
            RmqConnectionItem {
                name: jstr(c, "name"),
                vhost: jstr(c, "vhost"),
                user: jstr(c, "user"),
                state: jstr(c, "state"),
                client_addr: jstr(c, "peer_host"),
                client_port: ju64(c, "peer_port") as u16,
                channels: ju64(c, "channels"),
                recv_oct: ju64(c, "recv_oct"),
                send_oct: ju64(c, "send_oct"),
                connected_at: c.get("connected_at").and_then(|x| x.as_i64()).unwrap_or(0),
                client_product: jstr(props, "product"),
            }
        })
        .collect())
}

pub async fn close_connection(
    state: &AppState,
    server_id: i64,
    conn_name: &str,
) -> Result<String, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let cname = validate_rmq_name(conn_name, "连接名称")?;
    let path = format!("/connections/{}", encode_path_segment(&cname));
    let (code, json, _) =
        rmq_api_request(state, &srv, None, None, None, None, Method::DELETE, &path, None).await?;
    record_rmq_audit(
        state,
        &srv,
        &format!("API 强制断开连接 {}", cname),
        (200..300).contains(&code),
        &format!("HTTP {}", code),
    );
    ensure_api_ok(code, &json, "断开连接")?;
    Ok(format!("已断开连接 {}", cname))
}

pub async fn list_vhosts(state: &AppState, server_id: i64) -> Result<Vec<RmqVhostItem>, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let (code, json, _) =
        rmq_api_request(state, &srv, None, None, None, None, Method::GET, "/vhosts", None).await?;
    ensure_api_ok(code, &json, "读取 VHost 列表")?;
    let arr = json
        .as_array()
        .ok_or_else(|| "RabbitMQ VHost 响应格式异常".to_string())?;
    Ok(arr
        .iter()
        .map(|v| RmqVhostItem {
            name: jstr(v, "name"),
            description: jstr(v, "description"),
            default_queue_type: jstr(v, "default_queue_type"),
            tracing: jbool(v, "tracing"),
            messages: ju64(v, "messages"),
            messages_ready: ju64(v, "messages_ready"),
            messages_unacknowledged: ju64(v, "messages_unacknowledged"),
        })
        .collect())
}

pub async fn create_vhost(
    state: &AppState,
    server_id: i64,
    name: &str,
    description: &str,
) -> Result<String, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let vname = validate_rmq_name(name, "VHost 名称")?;
    let path = format!("/vhosts/{}", encode_path_segment(&vname));
    let payload = json!({
        "description": description.trim(),
    });
    let (code, json, _) =
        rmq_api_request(state, &srv, None, None, None, None, Method::PUT, &path, Some(payload))
            .await?;
    record_rmq_audit(
        state,
        &srv,
        &format!("API 创建 VHost {}", vname),
        (200..300).contains(&code),
        &format!("HTTP {}", code),
    );
    ensure_api_ok(code, &json, "创建 VHost")?;
    Ok(format!("已创建 VHost {}", vname))
}

pub async fn delete_vhost(state: &AppState, server_id: i64, name: &str) -> Result<String, String> {
    if name.trim() == "/" {
        return Err("安全护栏：禁止删除默认 VHost (/)".to_string());
    }
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let vname = validate_rmq_name(name, "VHost 名称")?;
    let path = format!("/vhosts/{}", encode_path_segment(&vname));
    let (code, json, _) =
        rmq_api_request(state, &srv, None, None, None, None, Method::DELETE, &path, None).await?;
    record_rmq_audit(
        state,
        &srv,
        &format!("API 删除 VHost {}", vname),
        (200..300).contains(&code),
        &format!("HTTP {}", code),
    );
    ensure_api_ok(code, &json, "删除 VHost")?;
    Ok(format!("已删除 VHost {}", vname))
}

pub async fn list_users(state: &AppState, server_id: i64) -> Result<Vec<RmqUserItem>, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let (code, json, _) =
        rmq_api_request(state, &srv, None, None, None, None, Method::GET, "/users", None).await?;
    ensure_api_ok(code, &json, "读取用户列表")?;
    let arr = json
        .as_array()
        .ok_or_else(|| "RabbitMQ 用户列表响应格式异常".to_string())?;
    Ok(arr
        .iter()
        .map(|u| RmqUserItem {
            name: jstr(u, "name"),
            tags: u.get("tags").map(parse_tags_field).unwrap_or_default(),
            source: "api".to_string(),
        })
        .collect())
}

pub async fn upsert_user(state: &AppState, input: &RmqUpsertUserInput) -> Result<String, String> {
    let srv = state
        .db
        .get_server(input.server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let uname = validate_rmq_name(&input.username, "用户名")?;
    if input.password.trim().is_empty() {
        return Err("用户密码不能为空".to_string());
    }
    let tags_str = input
        .tags
        .iter()
        .map(|t| t.trim())
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join(",");
    let path = format!("/users/{}", encode_path_segment(&uname));
    let payload = json!({
        "password": input.password,
        "tags": tags_str,
    });
    let (code, json, _) =
        rmq_api_request(state, &srv, None, None, None, None, Method::PUT, &path, Some(payload))
            .await?;
    record_rmq_audit(
        state,
        &srv,
        &format!("API 保存用户 {} (tags={})", uname, tags_str),
        (200..300).contains(&code),
        &format!("HTTP {}", code),
    );
    ensure_api_ok(code, &json, "保存用户")?;
    Ok(format!("已保存用户 {}", uname))
}

pub async fn delete_user(
    state: &AppState,
    server_id: i64,
    username: &str,
) -> Result<String, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let uname = validate_rmq_name(username, "用户名")?;
    let path = format!("/users/{}", encode_path_segment(&uname));
    let (code, json, _) =
        rmq_api_request(state, &srv, None, None, None, None, Method::DELETE, &path, None).await?;
    record_rmq_audit(
        state,
        &srv,
        &format!("API 删除用户 {}", uname),
        (200..300).contains(&code),
        &format!("HTTP {}", code),
    );
    ensure_api_ok(code, &json, "删除用户")?;
    Ok(format!("已删除用户 {}", uname))
}

pub async fn list_permissions(
    state: &AppState,
    server_id: i64,
) -> Result<Vec<RmqPermissionItem>, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let (code, json, _) =
        rmq_api_request(state, &srv, None, None, None, None, Method::GET, "/permissions", None)
            .await?;
    ensure_api_ok(code, &json, "读取权限列表")?;
    let arr = json
        .as_array()
        .ok_or_else(|| "RabbitMQ 权限响应格式异常".to_string())?;
    Ok(arr
        .iter()
        .map(|p| RmqPermissionItem {
            user: jstr(p, "user"),
            vhost: jstr(p, "vhost"),
            configure: jstr(p, "configure"),
            write: jstr(p, "write"),
            read: jstr(p, "read"),
        })
        .collect())
}

pub async fn set_permission(
    state: &AppState,
    input: &RmqSetPermissionInput,
) -> Result<String, String> {
    let srv = state
        .db
        .get_server(input.server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let vh = if input.vhost.trim().is_empty() {
        "/"
    } else {
        input.vhost.trim()
    };
    let uname = validate_rmq_name(&input.username, "用户名")?;
    let path = format!(
        "/permissions/{}/{}",
        encode_path_segment(vh),
        encode_path_segment(&uname)
    );
    let payload = json!({
        "configure": if input.configure.trim().is_empty() { ".*" } else { input.configure.trim() },
        "write": if input.write.trim().is_empty() { ".*" } else { input.write.trim() },
        "read": if input.read.trim().is_empty() { ".*" } else { input.read.trim() },
    });
    let (code, json, _) =
        rmq_api_request(state, &srv, None, None, None, None, Method::PUT, &path, Some(payload))
            .await?;
    record_rmq_audit(
        state,
        &srv,
        &format!("API 配置权限 [{}] {}", vh, uname),
        (200..300).contains(&code),
        &format!("HTTP {}", code),
    );
    ensure_api_ok(code, &json, "设置用户权限")?;
    Ok(format!("已配置 {} 在 {} 的访问权限", uname, vh))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_rmq_url() {
        assert_eq!(
            parse_rmq_url("http://127.0.0.1:15670/").unwrap(),
            ("http".to_string(), "127.0.0.1".to_string(), 15670, "".to_string())
        );
        assert_eq!(
            parse_rmq_url("https://mq.example.com/rmq").unwrap(),
            ("https".to_string(), "mq.example.com".to_string(), 443, "/rmq".to_string())
        );
        assert!(parse_rmq_url("amqp://127.0.0.1:5672").is_err());
        assert!(parse_rmq_url("http://127.0.0.1:0").is_err());
    }

    #[test]
    fn test_encode_path_segment() {
        assert_eq!(encode_path_segment("/"), "%2F");
        assert_eq!(encode_path_segment("app/prod"), "app%2Fprod");
        assert_eq!(
            encode_path_segment("172.18.0.1:51234 -> 172.18.0.5:5672"),
            "172.18.0.1%3A51234%20-%3E%20172.18.0.5%3A5672"
        );
    }

    #[test]
    fn test_parse_cli_users_and_queues() {
        let raw_users = "Listing users ...\nuser\ttags\nadmin\t[administrator]\ndev\t[monitoring, policymaker]\n";
        let users = parse_cli_users(raw_users);
        assert_eq!(users.len(), 2);
        assert_eq!(users[0].name, "admin");
        assert_eq!(users[0].tags, vec!["administrator"]);
        assert_eq!(users[1].tags, vec!["monitoring", "policymaker"]);

        let raw_queues = "Timeout: 60.0 seconds ...\nListing queues for vhost / ...\nname\tmessages\tmessages_ready\tmessages_unacknowledged\tconsumers\tstate\norders.created\t12\t10\t2\t3\trunning\n...done.\n";
        let queues = parse_cli_queues(raw_queues);
        assert_eq!(queues.len(), 1);
        assert_eq!(queues[0].name, "orders.created");
        assert_eq!(queues[0].messages, 12);
        assert_eq!(queues[0].messages_ready, 10);
        assert_eq!(queues[0].messages_unacknowledged, 2);
        assert_eq!(queues[0].consumers, 3);

        // 兼容老版本 3 列回退格式 (name, messages, consumers)
        let raw_legacy_3col = "Listing queues for vhost / ...\nlegacy.q\t7\t2\n...done.\n";
        let q3 = parse_cli_queues(raw_legacy_3col);
        assert_eq!(q3.len(), 1);
        assert_eq!(q3[0].name, "legacy.q");
        assert_eq!(q3[0].messages, 7);
        assert_eq!(q3[0].messages_ready, 7);
        assert_eq!(q3[0].messages_unacknowledged, 0);
        assert_eq!(q3[0].consumers, 2);
    }

    #[test]
    fn test_parse_listener_ports() {
        let raw = "Interface: [::], port: 5672, protocol: amqp, purpose: AMQP 0-9-1 and AMQP 1.0\nInterface: [::], port: 15670, protocol: http, purpose: HTTP API\n";
        assert_eq!(parse_listener_ports(raw), (5672, 15670));
    }

    #[test]
    fn test_protection_and_validators() {
        assert!(is_protected_exchange(""));
        assert!(is_protected_exchange("amq.direct"));
        assert!(is_protected_exchange("amq.default"));
        assert!(!is_protected_exchange("orders.events"));
        assert!(validate_backup_filename("rabbitmq-definitions-20261219_200000.json").is_ok());
        assert!(validate_backup_filename("../evil.json").is_err());
        assert!(validate_remote_dir("/www/server/panel", "备份目录").is_err());
    }
}
