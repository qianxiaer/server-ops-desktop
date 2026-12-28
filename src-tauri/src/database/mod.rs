//! 宝塔联动数据库管理模块：复用已有 SSH 本地回环隧道客户端调用宝塔 v2/v1 数据库接口。

use std::collections::HashMap;

use chrono::Utc;
use serde_json::Value;

use crate::models::{
    BtAddDatabaseInput, BtDatabaseAccessInfo, BtDatabaseBackupItem, BtDatabaseItem,
    BtDatabaseListResult, BtDatabaseTableInfo, BtDatabaseToolInfo, BtDbServerLocation,
    OpsAuditLog, ServerConfig,
};
use crate::monitor::AppState;
use crate::ops::validate_identifier;
use crate::ports::{bt_post_raw_timeout, get_field_ci, value_as_string};
use crate::secret::SecretStore;
use crate::terminal::shell_quote_posix;

const TIMEOUT_FAST: u64 = 18;
const TIMEOUT_LONG: u64 = 120;

// ───────────────────────── 校验与脱敏审计 ─────────────────────────

pub fn validate_db_identifier(raw: &str, label: &str) -> Result<String, String> {
    let s = raw.trim();
    if s.is_empty() || s.len() > 64 {
        return Err(format!("{}不能为空且长度不能超过 64 个字符", label));
    }
    let ok = s
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
    if !ok {
        return Err(format!(
            "{}仅支持字母、数字、下划线(_)、中划线(-)或点(.): {}",
            label, s
        ));
    }
    Ok(s.to_string())
}

pub fn normalize_access_address(mode: &str, custom_ip: &str) -> Result<(&'static str, String), String> {
    match mode.trim() {
        "local" | "127.0.0.1" => Ok(("127.0.0.1", "127.0.0.1".to_string())),
        "any" | "%" => Ok(("%", "%".to_string())),
        "custom" | "ip" => {
            let trimmed = custom_ip.trim();
            if trimmed.is_empty() || trimmed.len() > 256 {
                return Err("请填写允许访问的指定 IP（多条用逗号分隔）".to_string());
            }
            let ok = trimmed
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | ',' | '/' | '%' | '-' | '_'));
            if !ok {
                return Err("指定 IP 包含非法字符".to_string());
            }
            Ok((trimmed_to_data_access(trimmed), trimmed.to_string()))
        }
        other => Err(format!("不支持的访问权限模式: {}", other)),
    }
}

fn trimmed_to_data_access(val: &str) -> &'static str {
    if val == "127.0.0.1" || val == "localhost" {
        "127.0.0.1"
    } else if val == "%" {
        "%"
    } else {
        "ip"
    }
}

pub fn detect_access_mode(accept: &str) -> (String, String) {
    let trimmed = accept.trim();
    if trimmed.is_empty() || trimmed == "127.0.0.1" || trimmed.eq_ignore_ascii_case("localhost") {
        ("local".to_string(), "127.0.0.1".to_string())
    } else if trimmed == "%" {
        ("any".to_string(), "%".to_string())
    } else {
        ("custom".to_string(), trimmed.to_string())
    }
}

fn validate_remote_sql_path(raw: &str) -> Result<String, String> {
    let s = raw.trim();
    if s.is_empty() || s.len() > 1024 || !s.starts_with('/') {
        return Err("SQL 文件路径必须是服务器绝对路径（以 / 开头）".to_string());
    }
    if s.chars().any(|c| c.is_control()) || s.contains("..") {
        return Err("SQL 文件路径包含非法字符".to_string());
    }
    Ok(s.to_string())
}

fn validate_bt_id(raw: &str, kind: &str) -> Result<String, String> {
    let s = raw.trim();
    if s.is_empty() || s.len() > 64 {
        return Err(format!("无效的{} ID", kind));
    }
    Ok(s.to_string())
}

fn record_db_audit(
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
        source: "database".to_string(),
        command: action.to_string(),
        exit_code: if ok { 0 } else { 1 },
        output_preview: detail.chars().take(600).collect(),
        executed_at: Utc::now().timestamp(),
    });
}

// ───────────────────────── 宝塔响应解析（v1 & v2 兼容） ─────────────────────────

pub fn extract_bt_status_and_msg(v: &Value) -> (Option<bool>, String) {
    let status = match v.get("status") {
        Some(Value::Bool(b)) => Some(*b),
        Some(Value::Number(n)) => {
            if let Some(i) = n.as_i64() {
                Some(i == 0 || i == 1 && v.get("code").is_none() && v.get("message").is_none())
            } else {
                None
            }
        }
        _ => None,
    };

    // v2 常见返回：{"status": 0, "msg": ..., "message": {"result": "..."}} 或 status: -1
    let normalized_status = match v.get("status") {
        Some(Value::Bool(b)) => Some(*b),
        Some(Value::Number(n)) => n.as_i64().map(|i| {
            if v.get("message").is_some() || v.get("timestamp").is_some() {
                i == 0
            } else {
                i > 0 || i == 0
            }
        }),
        _ => status,
    };

    let msg = v
        .get("msg")
        .and_then(|m| match m {
            Value::String(s) => Some(s.trim().to_string()),
            _ => None,
        })
        .or_else(|| {
            v.get("message").and_then(|m| match m {
                Value::String(s) => Some(s.trim().to_string()),
                Value::Object(obj) => obj
                    .get("result")
                    .or_else(|| obj.get("msg"))
                    .and_then(|r| r.as_str())
                    .map(|s| s.trim().to_string()),
                _ => None,
            })
        })
        .unwrap_or_default();

    (normalized_status, msg)
}

fn is_route_miss(code: u16, v: &Value, msg: &str) -> bool {
    if code == 404 || code == 405 {
        return true;
    }
    if let Some(raw) = v.get("_raw").and_then(|r| r.as_str()) {
        let lower = raw.to_ascii_lowercase();
        if lower.contains("404") || lower.contains("not found") || lower.contains("<html") {
            return true;
        }
    }
    let lower_msg = msg.to_ascii_lowercase();
    lower_msg.contains("404")
        || lower_msg.contains("not found")
        || lower_msg.contains("接口不存在")
        || lower_msg.contains("未知操作")
        || lower_msg.contains("method not")
}

pub fn extract_array_flexible(v: &Value) -> Option<&Vec<Value>> {
    if let Some(arr) = v.as_array() {
        return Some(arr);
    }
    let candidates = [
        v.get("data"),
        v.get("data").and_then(|d| d.get("data")),
        v.get("data").and_then(|d| d.get("list")),
        v.get("data").and_then(|d| d.get("rows")),
        v.get("list"),
        v.get("message"),
        v.get("message").and_then(|m| m.get("data")),
        v.get("message").and_then(|m| m.get("data")).and_then(|d| d.get("data")),
        v.get("message").and_then(|m| m.get("list")),
    ];
    for c in candidates.into_iter().flatten() {
        if let Some(arr) = c.as_array() {
            return Some(arr);
        }
    }
    None
}

struct BtContext {
    srv: ServerConfig,
    bt_key: String,
}

fn resolve_bt_ctx(state: &AppState, server_id: i64) -> Result<BtContext, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let bt_key = state
        .secrets
        .get_secret(&SecretStore::bt_api_key(server_id))
        .unwrap_or_default();
    if !srv.bt_api_enabled || srv.bt_panel_url.trim().is_empty() || bt_key.is_empty() {
        return Err("该节点尚未配置或开启宝塔 API 联动，请先前往「服务器配置」完善面板地址与 API 密钥".to_string());
    }
    Ok(BtContext { srv, bt_key })
}

async fn bt_call_candidates(
    state: &AppState,
    ctx: &BtContext,
    endpoints: &[(&str, &str)],
    params: &[(&str, &str)],
    timeout_sec: u64,
) -> Result<(String, Value), String> {
    let mut last_err = String::new();
    for (flavor, ep) in endpoints {
        match bt_post_raw_timeout(
            state,
            &ctx.srv,
            &ctx.srv.bt_panel_url,
            ctx.srv.bt_via_ssh_tunnel,
            &ctx.bt_key,
            ep,
            params,
            timeout_sec,
        )
        .await
        {
            Ok((code, json)) => {
                let (st, msg) = extract_bt_status_and_msg(&json);
                if is_route_miss(code, &json, &msg) {
                    last_err = format!("{} -> HTTP {}", ep, code);
                    continue;
                }
                if code >= 400 {
                    last_err = if msg.is_empty() {
                        format!("{} 返回 HTTP {}", ep, code)
                    } else {
                        msg
                    };
                    continue;
                }
                if st == Some(false) {
                    let err_m = if msg.is_empty() {
                        "宝塔接口返回失败".to_string()
                    } else {
                        msg
                    };
                    // 只有明确不是参数/业务错误且像找不到接口时才继续兜底
                    if is_route_miss(code, &json, &err_m) {
                        last_err = err_m;
                        continue;
                    }
                    return Err(err_m);
                }
                if let Some(raw) = json.get("_raw").and_then(|r| r.as_str()) {
                    let snippet: String = raw.trim().chars().take(180).collect();
                    last_err = format!("{} 返回非 JSON: {}", ep, snippet);
                    continue;
                }
                return Ok(((*flavor).to_string(), json));
            }
            Err(e) => {
                if e.starts_with("SSH_FORWARD_")
                    || e.starts_with("AUTH_FAILED:")
                    || e.starts_with("FINGERPRINT_MISMATCH:")
                {
                    return Err(e);
                }
                last_err = e;
            }
        }
    }
    Err(if last_err.is_empty() {
        "宝塔数据库接口均不可达".to_string()
    } else {
        last_err
    })
}

// ───────────────────────── 数据解析函数（可单测） ─────────────────────────

pub fn parse_locations(v: &Value) -> Vec<BtDbServerLocation> {
    let mut locs = Vec::new();
    if let Some(arr) = extract_array_flexible(v) {
        for item in arr {
            let Some(obj) = item.as_object() else { continue };
            let sid = get_field_ci(obj, &["id", "sid"])
                .map(value_as_string)
                .unwrap_or_default();
            let db_host = get_field_ci(obj, &["db_host", "host", "ip"])
                .map(value_as_string)
                .unwrap_or_default();
            let db_port = get_field_ci(obj, &["db_port", "port"])
                .map(value_as_string)
                .unwrap_or_else(|| "3306".to_string());
            let ps = get_field_ci(obj, &["ps", "name", "title", "remarks"])
                .map(value_as_string)
                .unwrap_or_default();
            let raw_type = get_field_ci(obj, &["type", "server_type", "conn_type"])
                .map(value_as_string)
                .unwrap_or_default()
                .to_ascii_lowercase();
            let container = get_field_ci(obj, &["container_name", "docker_name", "container"])
                .map(value_as_string)
                .unwrap_or_default();

            let (kind, name, resolved_container) = if !container.is_empty()
                || raw_type.contains("docker")
                || ps.to_ascii_lowercase().contains("docker")
                || (sid != "0"
                    && (db_host == "127.0.0.1"
                        || db_host == "localhost"
                        || db_host.starts_with("172.")))
            {
                let cname = if !container.is_empty() {
                    container.clone()
                } else {
                    extract_paren_name(&ps).unwrap_or_else(|| {
                        if !ps.is_empty() && !ps.contains(' ') && !ps.contains(':') {
                            ps.clone()
                        } else {
                            String::new()
                        }
                    })
                };
                let label = if cname.is_empty() {
                    "docker数据库".to_string()
                } else {
                    format!("docker数据库 ({})", cname)
                };
                ("docker".to_string(), label, cname)
            } else if sid == "0" || db_host == "127.0.0.1" || db_host == "localhost" {
                ("local".to_string(), "本地数据库".to_string(), String::new())
            } else {
                let label = if !ps.is_empty() {
                    format!("{} ({}:{})", ps, db_host, db_port)
                } else {
                    format!("{}:{}", db_host, db_port)
                };
                ("remote".to_string(), label, String::new())
            };

            if !sid.is_empty() {
                locs.push(BtDbServerLocation {
                    sid,
                    name,
                    db_host,
                    db_port,
                    kind,
                    container_name: resolved_container,
                    ps,
                });
            }
        }
    }

    if !locs.iter().any(|l| l.sid == "0") {
        locs.insert(
            0,
            BtDbServerLocation {
                sid: "0".to_string(),
                name: "本地数据库 (127.0.0.1)".to_string(),
                db_host: "127.0.0.1".to_string(),
                db_port: "3306".to_string(),
                kind: "local".to_string(),
                container_name: String::new(),
                ps: "本地数据库".to_string(),
            },
        );
    }
    locs
}

fn extract_paren_name(text: &str) -> Option<String> {
    let start = text.find('(')?;
    let end = text[start + 1..].find(')')?;
    let inner = text[start + 1..start + 1 + end].trim();
    if inner.is_empty() {
        None
    } else {
        Some(inner.to_string())
    }
}

pub fn parse_db_items(
    v: &Value,
    db_type: &str,
    locations: &[BtDbServerLocation],
) -> Vec<BtDatabaseItem> {
    let loc_map: HashMap<&str, &BtDbServerLocation> =
        locations.iter().map(|l| (l.sid.as_str(), l)).collect();

    let Some(arr) = extract_array_flexible(v) else {
        return Vec::new();
    };

    arr.iter()
        .filter_map(|item| {
            let obj = item.as_object()?;
            let name = get_field_ci(obj, &["name", "db_name", "database"])
                .map(value_as_string)
                .unwrap_or_default();
            if name.is_empty() {
                return None;
            }
            let id = get_field_ci(obj, &["id"])
                .map(value_as_string)
                .unwrap_or_else(|| name.clone());
            let sid = get_field_ci(obj, &["sid"])
                .map(value_as_string)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "0".to_string());
            let username = get_field_ci(obj, &["username", "db_user", "user"])
                .map(value_as_string)
                .unwrap_or_else(|| name.clone());
            let password = get_field_ci(obj, &["password", "pass"])
                .map(value_as_string)
                .unwrap_or_default();
            let accept = get_field_ci(obj, &["accept", "access", "address"])
                .map(value_as_string)
                .unwrap_or_else(|| "127.0.0.1".to_string());
            let backup_count = get_field_ci(obj, &["backup_count", "backups"])
                .and_then(|x| {
                    x.as_u64()
                        .or_else(|| x.as_str().and_then(|s| s.parse::<u64>().ok()))
                        .or_else(|| x.as_array().map(|a| a.len() as u64))
                })
                .unwrap_or(0) as u32;
            let ps = get_field_ci(obj, &["ps", "remark"])
                .map(value_as_string)
                .unwrap_or_default();
            let addtime = get_field_ci(obj, &["addtime", "create_time"])
                .map(value_as_string)
                .unwrap_or_default();

            // 解析位置（支持 conn_config JSON 字符串 / 对象、行内 container_name/db_pos/type、以及 sid 映射）
            let conn_cfg = get_field_ci(obj, &["conn_config", "server_info", "db_location"]);
            let parsed_cfg_holder: Option<Value> = match conn_cfg {
                Some(Value::String(s)) if s.trim().starts_with('{') => {
                    serde_json::from_str::<Value>(s.trim()).ok()
                }
                _ => None,
            };
            let effective_cfg = parsed_cfg_holder.as_ref().or(conn_cfg);

            let (mut location, mut container_name) = match effective_cfg {
                Some(Value::String(s)) if !s.trim().is_empty() => {
                    let c = extract_paren_name(s).unwrap_or_default();
                    (s.trim().to_string(), c)
                }
                Some(Value::Object(cfg)) => {
                    let cname = get_field_ci(
                        cfg,
                        &["container_name", "docker_name", "db_docker_name", "name", "ps"],
                    )
                    .map(value_as_string)
                    .unwrap_or_default();
                    let tp = get_field_ci(cfg, &["type", "kind", "db_type"])
                        .map(value_as_string)
                        .unwrap_or_default()
                        .to_ascii_lowercase();
                    let host = get_field_ci(cfg, &["db_host", "host"])
                        .map(value_as_string)
                        .unwrap_or_default();
                    if tp.contains("docker") || (!cname.is_empty() && (sid != "0" || host.is_empty())) {
                        (format!("docker数据库 ({})", cname), cname)
                    } else if host == "127.0.0.1" || host.is_empty() {
                        ("本地数据库".to_string(), String::new())
                    } else {
                        (format!("远程数据库 ({})", host), String::new())
                    }
                }
                _ => (String::new(), String::new()),
            };

            if location.is_empty() {
                let row_cname = get_field_ci(
                    obj,
                    &["container_name", "docker_name", "db_docker_name", "container"],
                )
                .map(value_as_string)
                .unwrap_or_default();
                let row_pos = get_field_ci(obj, &["db_pos", "position", "location"])
                    .map(value_as_string)
                    .unwrap_or_default();
                if !row_cname.is_empty() {
                    container_name = row_cname.clone();
                    location = format!("docker数据库 ({})", row_cname);
                } else if row_pos.to_ascii_lowercase().contains("docker") {
                    container_name = extract_paren_name(&row_pos).unwrap_or_default();
                    location = row_pos;
                } else if let Some(loc) = loc_map.get(sid.as_str()) {
                    location = loc.name.clone();
                    container_name = loc.container_name.clone();
                } else if sid == "0" {
                    location = "本地数据库".to_string();
                } else {
                    location = format!("扩展服务器 #{}", sid);
                }
            }

            Some(BtDatabaseItem {
                id,
                sid,
                name,
                username,
                password,
                accept,
                backup_count,
                location,
                container_name,
                ps,
                addtime,
                db_type: db_type.to_string(),
            })
        })
        .collect()
}

pub fn parse_backups(v: &Value) -> Vec<BtDatabaseBackupItem> {
    let Some(arr) = extract_array_flexible(v) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|item| {
            let obj = item.as_object()?;
            let id = get_field_ci(obj, &["id"])
                .map(value_as_string)
                .unwrap_or_default();
            let filename = get_field_ci(obj, &["filename", "file", "path"])
                .map(value_as_string)
                .unwrap_or_default();
            let name = get_field_ci(obj, &["name"])
                .map(value_as_string)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    filename
                        .rsplit('/')
                        .next()
                        .unwrap_or(&filename)
                        .to_string()
                });
            let size = get_field_ci(obj, &["size"])
                .and_then(|x| x.as_u64().or_else(|| x.as_str().and_then(|s| s.parse::<u64>().ok())))
                .unwrap_or(0);
            let addtime = get_field_ci(obj, &["addtime", "time"])
                .map(value_as_string)
                .unwrap_or_default();
            let ps = get_field_ci(obj, &["ps"])
                .map(value_as_string)
                .unwrap_or_default();
            if id.is_empty() && filename.is_empty() {
                return None;
            }
            Some(BtDatabaseBackupItem {
                id,
                name,
                filename,
                size,
                size_text: format_size_bytes(size),
                addtime,
                ps,
            })
        })
        .collect()
}

fn format_size_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{} B", bytes)
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else if bytes < 1024 * 1024 * 1024 {
        format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.2} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
    }
}

pub fn parse_table_info(db_name: &str, v: &Value) -> BtDatabaseToolInfo {
    let root = v
        .get("message")
        .filter(|m| m.is_object())
        .or_else(|| v.get("data").filter(|d| d.is_object()))
        .unwrap_or(v);
    let data_size = root
        .as_object()
        .and_then(|obj| get_field_ci(obj, &["data_size", "size"]))
        .map(value_as_string)
        .unwrap_or_default();

    let tables_arr = root
        .as_object()
        .and_then(|obj| get_field_ci(obj, &["tables", "data", "list"]))
        .and_then(|t| t.as_array())
        .or_else(|| extract_array_flexible(root));

    let tables = tables_arr
        .map(|arr| {
            arr.iter()
                .filter_map(|row| {
                    let obj = row.as_object()?;
                    let table_name = get_field_ci(obj, &["table_name", "name", "Name"])
                        .map(value_as_string)
                        .unwrap_or_default();
                    if table_name.is_empty() {
                        return None;
                    }
                    let engine = get_field_ci(obj, &["type", "engine", "Engine"])
                        .map(value_as_string)
                        .unwrap_or_default();
                    let rows_count = get_field_ci(obj, &["rows_count", "rows", "Rows"])
                        .and_then(|x| {
                            x.as_u64()
                                .or_else(|| x.as_str().and_then(|s| s.parse::<u64>().ok()))
                        })
                        .unwrap_or(0);
                    let tsize = get_field_ci(obj, &["data_size", "size"])
                        .map(value_as_string)
                        .unwrap_or_default();
                    let collation = get_field_ci(obj, &["collation", "Collation"])
                        .map(value_as_string)
                        .unwrap_or_default();
                    let comment = get_field_ci(obj, &["comment", "Comment", "ps"])
                        .map(value_as_string)
                        .unwrap_or_default();
                    Some(BtDatabaseTableInfo {
                        table_name,
                        engine,
                        rows_count,
                        data_size: tsize,
                        collation,
                        comment,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    BtDatabaseToolInfo {
        db_name: db_name.to_string(),
        data_size,
        tables,
    }
}

/// 解析 SSH `docker ps` 与原生 MySQL 服务探测输出，返回 `(docker_mysql_容器名列表, 原生MySQL是否运行)`。
pub fn parse_docker_mysql_probe(raw: &str) -> (Vec<String>, bool) {
    let (docker_part, local_part) = match raw.split_once("__L__") {
        Some((d, l)) => (d, l),
        None => (raw, ""),
    };
    let docker_body = docker_part.split_once("__D__").map(|(_, b)| b).unwrap_or(docker_part);

    let mut containers = Vec::new();
    for line in docker_body.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cols: Vec<&str> = trimmed.split('\t').collect();
        if cols.len() < 2 {
            continue;
        }
        let cname = cols[0].trim();
        let image = cols[1].trim().to_ascii_lowercase();
        let lower_name = cname.to_ascii_lowercase();
        if !cname.is_empty()
            && (image.contains("mysql")
                || image.contains("mariadb")
                || lower_name.starts_with("mysql"))
        {
            if !containers.iter().any(|c| c == cname) {
                containers.push(cname.to_string());
            }
        }
    }
    let native_active = local_part.lines().any(|l| l.trim() == "active");
    (containers, native_active)
}

/// 结合实机探测到的 Docker MySQL 容器校准位置列表与数据库行的显示位置/容器名。
pub fn enrich_docker_locations_and_items(
    locations: &mut [BtDbServerLocation],
    items: &mut [BtDatabaseItem],
    docker_containers: &[String],
    native_active: bool,
) {
    if docker_containers.is_empty() {
        return;
    }

    for loc in locations.iter_mut() {
        if loc.sid != "0" && loc.container_name.is_empty() {
            let matched = docker_containers
                .iter()
                .find(|c| loc.ps.contains(c.as_str()) || loc.name.contains(c.as_str()))
                .or_else(|| {
                    if docker_containers.len() == 1 && loc.kind == "docker" {
                        Some(&docker_containers[0])
                    } else {
                        None
                    }
                });
            if let Some(cname) = matched {
                loc.kind = "docker".to_string();
                loc.container_name = cname.clone();
                loc.name = format!("docker数据库 ({})", cname);
            }
        }
    }

    let primary = &docker_containers[0];
    let loc_map: HashMap<&str, (String, String)> = locations
        .iter()
        .map(|l| (l.sid.as_str(), (l.name.clone(), l.container_name.clone())))
        .collect();

    for it in items.iter_mut() {
        if it.container_name.is_empty() {
            if let Some((lname, cname)) = loc_map.get(it.sid.as_str()) {
                if !cname.is_empty() {
                    it.location = lname.clone();
                    it.container_name = cname.clone();
                    continue;
                }
            }
            if !native_active && (it.location == "本地数据库" || it.location.starts_with("本地数据库")) {
                it.container_name = primary.clone();
                it.location = format!("docker数据库 ({})", primary);
            }
        }
    }
}

pub fn parse_mysql_tables_tsv(db_name: &str, raw: &str) -> BtDatabaseToolInfo {
    let mut tables = Vec::new();
    let mut total_bytes: u64 = 0;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cols: Vec<&str> = trimmed.split('\t').collect();
        if cols.len() < 5 {
            continue;
        }
        let table_name = cols[0].trim().to_string();
        if table_name.is_empty() {
            continue;
        }
        let engine = cols[1].trim().to_string();
        let rows_count = cols[2].trim().parse::<u64>().unwrap_or(0);
        let bytes = cols[3].trim().parse::<u64>().unwrap_or(0);
        total_bytes = total_bytes.saturating_add(bytes);
        let collation = cols[4].trim().to_string();
        let comment = cols.get(5).map(|s| s.trim().to_string()).unwrap_or_default();

        tables.push(BtDatabaseTableInfo {
            table_name,
            engine,
            rows_count,
            data_size: format_size_bytes(bytes),
            collation,
            comment,
        });
    }

    BtDatabaseToolInfo {
        db_name: db_name.to_string(),
        data_size: format_size_bytes(total_bytes),
        tables,
    }
}

async fn probe_docker_mysql_env(state: &AppState, ctx: &BtContext) -> (Vec<String>, bool) {
    let Ok(auth) = state.resolve_server_auth(&ctx.srv, None) else {
        return (Vec::new(), false);
    };
    let cmd = r#"sh -c 'echo __D__; docker ps --format "{{.Names}}\t{{.Image}}\t{{.Ports}}" 2>/dev/null; echo __L__; (systemctl is-active mysqld mysql mariadb 2>/dev/null | grep -q "^active$" && echo active) || true'"#;
    match state
        .ssh_pool
        .exec_command(&ctx.srv, &auth, cmd, 8)
        .await
    {
        Ok((res, fp)) => {
            if let Some(f) = fp {
                let _ = state.db.update_server_fingerprint(ctx.srv.id, &f);
            }
            parse_docker_mysql_probe(&res.stdout)
        }
        Err(_) => (Vec::new(), false),
    }
}

async fn query_docker_mysql_tables(
    state: &AppState,
    ctx: &BtContext,
    container_name: &str,
    db_name: &str,
    username: &str,
    password: &str,
) -> Result<BtDatabaseToolInfo, String> {
    validate_identifier(container_name, "容器")?;
    let user = if username.trim().is_empty() {
        db_name.to_string()
    } else {
        validate_db_identifier(username, "用户名")?
    };
    let auth = state.resolve_server_auth(&ctx.srv, None)?;
    let sql = format!(
        "SELECT TABLE_NAME, IFNULL(ENGINE,''), IFNULL(TABLE_ROWS,0), IFNULL(DATA_LENGTH,0)+IFNULL(INDEX_LENGTH,0), IFNULL(TABLE_COLLATION,''), IFNULL(TABLE_COMMENT,'') FROM information_schema.TABLES WHERE TABLE_SCHEMA='{}' ORDER BY TABLE_NAME",
        db_name
    );
    let cmd = if password.is_empty() {
        format!(
            "docker exec {} sh -c {}",
            shell_quote_posix(container_name),
            shell_quote_posix(&format!(
                "mysql -u{} -N -B -e {}",
                shell_quote_posix(&user),
                shell_quote_posix(&sql)
            ))
        )
    } else {
        format!(
            "docker exec -e MYSQL_PWD={} {} sh -c {}",
            shell_quote_posix(password),
            shell_quote_posix(container_name),
            shell_quote_posix(&format!(
                "mysql -u{} -N -B -e {}",
                shell_quote_posix(&user),
                shell_quote_posix(&sql)
            ))
        )
    };
    let (res, _) = state
        .ssh_pool
        .exec_command(&ctx.srv, &auth, &cmd, 15)
        .await?;
    if res.exit_code != 0 {
        return Err(format!("容器查询数据表失败: {}", res.stderr.trim()));
    }
    Ok(parse_mysql_tables_tsv(db_name, &res.stdout))
}

// ───────────────────────── 业务接口实现 ─────────────────────────

pub async fn list_databases(
    state: &AppState,
    server_id: i64,
    db_type: &str,
    search: &str,
) -> Result<BtDatabaseListResult, String> {
    let db_type_norm = match db_type.trim().to_ascii_lowercase().as_str() {
        "" | "mysql" => "mysql",
        "redis" => "redis",
        "pgsql" | "postgresql" => "pgsql",
        "mongodb" => "mongodb",
        "sqlserver" => "sqlserver",
        "sqlite" => "sqlite",
        other => return Err(format!("不支持的数据库引擎类型: {}", other)),
    };

    let ctx = match resolve_bt_ctx(state, server_id) {
        Ok(c) => c,
        Err(e) => {
            return Ok(BtDatabaseListResult {
                server_id,
                db_type: db_type_norm.to_string(),
                bt_configured: false,
                bt_connected: false,
                bt_error: e,
                ..Default::default()
            });
        }
    };

    let mut locations = vec![BtDbServerLocation {
        sid: "0".to_string(),
        name: "本地数据库 (127.0.0.1)".to_string(),
        db_host: "127.0.0.1".to_string(),
        db_port: "3306".to_string(),
        kind: "local".to_string(),
        container_name: String::new(),
        ps: "本地数据库".to_string(),
    }];

    let mut docker_mysql_containers = Vec::new();
    let mut native_mysql_active = false;

    if db_type_norm == "mysql" {
        let loc_attempts: [(&[(&str, &str)], &[(&str, &str)]); 4] = [
            (
                &[("classic", "/database?action=GetCloudServer")],
                &[("type", "mysql")],
            ),
            (
                &[("classic_plain", "/database?action=GetCloudServer")],
                &[],
            ),
            (
                &[("classic_data", "/data?action=getData")],
                &[("table", "database_servers"), ("p", "1"), ("limit", "100")],
            ),
            (
                &[
                    ("v2", "/v2/database/GetCloudServer"),
                    ("v2_mysql", "/v2/database/mysql/get_cloud_server"),
                ],
                &[("type", "mysql")],
            ),
        ];

        for (eps, params) in loc_attempts {
            if let Ok((_, loc_val)) =
                bt_call_candidates(state, &ctx, eps, params, TIMEOUT_FAST).await
            {
                let parsed = parse_locations(&loc_val);
                if parsed.len() > 1 {
                    locations = parsed;
                    break;
                }
            }
        }

        let (docker_c, native_act) = probe_docker_mysql_env(state, &ctx).await;
        docker_mysql_containers = docker_c;
        native_mysql_active = native_act;
    }

    let s = search.trim();
    let res = match db_type_norm {
        "mysql" => {
            let params: Vec<(&str, &str)> = vec![
                ("table", "databases"),
                ("p", "1"),
                ("limit", "200"),
                ("search", s),
            ];
            bt_call_candidates(
                state,
                &ctx,
                &[
                    ("classic_data", "/data?action=getData"),
                    ("v2_data", "/v2/data?action=getData"),
                    ("v2_mysql", "/v2/database/mysql/get_list"),
                ],
                &params,
                TIMEOUT_FAST,
            )
            .await
        }
        "redis" => {
            bt_call_candidates(
                state,
                &ctx,
                &[
                    ("v2_redis", "/v2/database/redis/get_list"),
                    ("classic_redis", "/database/redis/get_list"),
                    ("v2_data", "/v2/data?action=getData"),
                ],
                &[("table", "databases"), ("db_type", "redis"), ("p", "1"), ("limit", "200"), ("search", s)],
                TIMEOUT_FAST,
            )
            .await
        }
        "pgsql" => {
            bt_call_candidates(
                state,
                &ctx,
                &[
                    ("v2_pgsql", "/v2/database/pgsql/get_list"),
                    ("classic_pgsql", "/database/pgsql/get_list"),
                    ("v2_pgsql_legacy", "/v2/database/pgsql/get_pgsql_list"),
                ],
                &[("p", "1"), ("limit", "200"), ("search", s)],
                TIMEOUT_FAST,
            )
            .await
        }
        "mongodb" => {
            bt_call_candidates(
                state,
                &ctx,
                &[
                    ("v2_mongo", "/v2/database/mongodb/get_list"),
                    ("classic_mongo", "/database/mongodb/get_list"),
                ],
                &[("p", "1"), ("limit", "200"), ("search", s)],
                TIMEOUT_FAST,
            )
            .await
        }
        "sqlserver" => {
            bt_call_candidates(
                state,
                &ctx,
                &[
                    ("v2_mssql", "/v2/database/sqlserver/get_list"),
                    ("classic_mssql", "/database/sqlserver/get_list"),
                ],
                &[("p", "1"), ("limit", "200"), ("search", s)],
                TIMEOUT_FAST,
            )
            .await
        }
        "sqlite" => {
            bt_call_candidates(
                state,
                &ctx,
                &[
                    ("v2_sqlite", "/v2/database/sqlite/get_list"),
                    ("classic_sqlite", "/database/sqlite/get_list"),
                ],
                &[("p", "1"), ("limit", "200"), ("search", s)],
                TIMEOUT_FAST,
            )
            .await
        }
        _ => unreachable!(),
    };

    match res {
        Ok((flavor, val)) => {
            let mut items = parse_db_items(&val, db_type_norm, &locations);
            if db_type_norm == "mysql" {
                enrich_docker_locations_and_items(
                    &mut locations,
                    &mut items,
                    &docker_mysql_containers,
                    native_mysql_active,
                );
            }
            Ok(BtDatabaseListResult {
                server_id,
                db_type: db_type_norm.to_string(),
                bt_configured: true,
                bt_connected: true,
                bt_error: String::new(),
                api_flavor: flavor,
                items,
                locations,
                docker_mysql_containers,
            })
        }
        Err(err) => Ok(BtDatabaseListResult {
            server_id,
            db_type: db_type_norm.to_string(),
            bt_configured: true,
            bt_connected: false,
            bt_error: err,
            api_flavor: String::new(),
            items: Vec::new(),
            locations,
            docker_mysql_containers,
        }),
    }
}

pub async fn add_database(state: &AppState, input: &BtAddDatabaseInput) -> Result<String, String> {
    let ctx = resolve_bt_ctx(state, input.server_id)?;
    let name = validate_db_identifier(&input.name, "数据库名")?;
    let username = if input.username.trim().is_empty() {
        name.clone()
    } else {
        validate_db_identifier(&input.username, "用户名")?
    };
    if input.password.is_empty() || input.password.len() > 128 {
        return Err("数据库密码不能为空且长度不超过 128".to_string());
    }
    let coding = match input.coding.trim() {
        "" => "utf8mb4",
        c @ ("utf8mb4" | "utf8" | "gbk" | "big5") => c,
        other => return Err(format!("不支持的编码格式: {}", other)),
    };
    let (data_access, address) = normalize_access_address(&input.access_mode, &input.custom_ip)?;
    let sid = if input.sid.trim().is_empty() { "0" } else { input.sid.trim() };
    let ps = input.ps.trim();

    let params = [
        ("name", name.as_str()),
        ("db_user", username.as_str()),
        ("password", input.password.as_str()),
        ("codeing", coding),
        ("dataAccess", data_access),
        ("address", address.as_str()),
        ("dtype", "MySQL"),
        ("sid", sid),
        ("ps", ps),
    ];

    let call = bt_call_candidates(
        state,
        &ctx,
        &[
            ("v2", "/v2/database?action=AddDatabase"),
            ("classic", "/database?action=AddDatabase"),
        ],
        &params,
        TIMEOUT_FAST,
    )
    .await;

    match call {
        Ok((_, v)) => {
            let (_, msg) = extract_bt_status_and_msg(&v);
            let summary = if msg.is_empty() {
                format!("已创建数据库 {} (用户 {}, 位置 sid={})", name, username, sid)
            } else {
                msg
            };
            record_db_audit(
                state,
                &ctx.srv,
                &format!("bt_db_add name={} user={} sid={}", name, username, sid),
                true,
                &summary,
            );
            Ok(summary)
        }
        Err(e) => {
            record_db_audit(
                state,
                &ctx.srv,
                &format!("bt_db_add name={} user={} sid={}", name, username, sid),
                false,
                &e,
            );
            Err(e)
        }
    }
}

pub async fn reset_password(
    state: &AppState,
    server_id: i64,
    id: &str,
    name: &str,
    new_password: &str,
    sid: &str,
) -> Result<String, String> {
    let ctx = resolve_bt_ctx(state, server_id)?;
    let id = validate_bt_id(id, "数据库")?;
    let name = validate_db_identifier(name, "数据库/用户名")?;
    if new_password.is_empty() || new_password.len() > 128 {
        return Err("新密码不能为空且长度不超过 128".to_string());
    }
    let sid = if sid.trim().is_empty() { "0" } else { sid.trim() };

    let params = [
        ("id", id.as_str()),
        ("name", name.as_str()),
        ("password", new_password),
        ("sid", sid),
    ];
    let call = bt_call_candidates(
        state,
        &ctx,
        &[
            ("v2", "/v2/database?action=ResDatabasePassword"),
            ("classic", "/database?action=ResDatabasePassword"),
        ],
        &params,
        TIMEOUT_FAST,
    )
    .await;

    match call {
        Ok((_, v)) => {
            let (_, msg) = extract_bt_status_and_msg(&v);
            let out = if msg.is_empty() {
                format!("数据库 {} 密码已重置", name)
            } else {
                msg
            };
            record_db_audit(state, &ctx.srv, &format!("bt_db_reset_password name={}", name), true, &out);
            Ok(out)
        }
        Err(e) => {
            record_db_audit(state, &ctx.srv, &format!("bt_db_reset_password name={}", name), false, &e);
            Err(e)
        }
    }
}

pub async fn get_access(
    state: &AppState,
    server_id: i64,
    id: &str,
    name: &str,
    sid: &str,
) -> Result<BtDatabaseAccessInfo, String> {
    let ctx = resolve_bt_ctx(state, server_id)?;
    let id = validate_bt_id(id, "数据库")?;
    let name = validate_db_identifier(name, "数据库名")?;
    let sid = if sid.trim().is_empty() { "0" } else { sid.trim() };

    let (_, val) = bt_call_candidates(
        state,
        &ctx,
        &[
            ("v2", "/v2/database?action=GetDatabaseAccess"),
            ("classic", "/database?action=GetDatabaseAccess"),
        ],
        &[("id", id.as_str()), ("name", name.as_str()), ("sid", sid)],
        TIMEOUT_FAST,
    )
    .await?;

    let accept = val
        .get("msg")
        .or_else(|| val.get("data"))
        .or_else(|| val.get("message").and_then(|m| m.get("result")))
        .or_else(|| val.get("message"))
        .map(value_as_string)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "127.0.0.1".to_string());

    let (mode, custom_ip) = detect_access_mode(&accept);
    Ok(BtDatabaseAccessInfo {
        db_name: name,
        accept,
        mode,
        custom_ip,
    })
}

pub async fn set_access(
    state: &AppState,
    server_id: i64,
    id: &str,
    name: &str,
    access_mode: &str,
    custom_ip: &str,
    sid: &str,
) -> Result<String, String> {
    let ctx = resolve_bt_ctx(state, server_id)?;
    let id = validate_bt_id(id, "数据库")?;
    let name = validate_db_identifier(name, "数据库名")?;
    let (data_access, address) = normalize_access_address(access_mode, custom_ip)?;
    let sid = if sid.trim().is_empty() { "0" } else { sid.trim() };

    let params = [
        ("id", id.as_str()),
        ("name", name.as_str()),
        ("dataAccess", data_access),
        ("access", address.as_str()),
        ("address", address.as_str()),
        ("sid", sid),
    ];
    let (_, v) = bt_call_candidates(
        state,
        &ctx,
        &[
            ("v2", "/v2/database?action=SetDatabaseAccess"),
            ("classic", "/database?action=SetDatabaseAccess"),
        ],
        &params,
        TIMEOUT_FAST,
    )
    .await?;
    let (_, msg) = extract_bt_status_and_msg(&v);
    let out = if msg.is_empty() {
        format!("已更新 {} 访问权限为 {}", name, address)
    } else {
        msg
    };
    record_db_audit(
        state,
        &ctx.srv,
        &format!("bt_db_set_access name={} access={}", name, address),
        true,
        &out,
    );
    Ok(out)
}

pub async fn set_remark(
    state: &AppState,
    server_id: i64,
    id: &str,
    ps: &str,
) -> Result<String, String> {
    let ctx = resolve_bt_ctx(state, server_id)?;
    let id = validate_bt_id(id, "数据库")?;
    let ps_trim = ps.trim();
    let (_, v) = bt_call_candidates(
        state,
        &ctx,
        &[
            ("v2", "/v2/data?action=setPs"),
            ("classic", "/data?action=setPs"),
        ],
        &[("table", "databases"), ("id", id.as_str()), ("ps", ps_trim)],
        TIMEOUT_FAST,
    )
    .await?;
    let (_, msg) = extract_bt_status_and_msg(&v);
    let out = if msg.is_empty() { "备注已保存".to_string() } else { msg };
    record_db_audit(state, &ctx.srv, &format!("bt_db_set_remark id={}", id), true, &out);
    Ok(out)
}

pub async fn backup_database(
    state: &AppState,
    server_id: i64,
    id: &str,
    name: &str,
    sid: &str,
) -> Result<String, String> {
    let ctx = resolve_bt_ctx(state, server_id)?;
    let id = validate_bt_id(id, "数据库")?;
    let name = validate_db_identifier(name, "数据库名")?;
    let sid = if sid.trim().is_empty() { "0" } else { sid.trim() };
    let (_, v) = bt_call_candidates(
        state,
        &ctx,
        &[
            ("v2", "/v2/database?action=ToBackup"),
            ("classic", "/database?action=ToBackup"),
        ],
        &[("id", id.as_str()), ("name", name.as_str()), ("sid", sid)],
        TIMEOUT_LONG,
    )
    .await?;
    let (_, msg) = extract_bt_status_and_msg(&v);
    let out = if msg.is_empty() {
        format!("数据库 {} 备份成功", name)
    } else {
        msg
    };
    record_db_audit(state, &ctx.srv, &format!("bt_db_backup name={}", name), true, &out);
    Ok(out)
}

pub async fn list_backups(
    state: &AppState,
    server_id: i64,
    id: &str,
) -> Result<Vec<BtDatabaseBackupItem>, String> {
    let ctx = resolve_bt_ctx(state, server_id)?;
    let id = validate_bt_id(id, "数据库")?;
    let (_, v) = bt_call_candidates(
        state,
        &ctx,
        &[
            ("v2", "/v2/data?action=getData"),
            ("classic", "/data?action=getData"),
        ],
        &[
            ("table", "backup"),
            ("type", "1"),
            ("search", id.as_str()),
            ("p", "1"),
            ("limit", "100"),
        ],
        TIMEOUT_FAST,
    )
    .await?;
    Ok(parse_backups(&v))
}

pub async fn delete_backup(
    state: &AppState,
    server_id: i64,
    backup_id: &str,
) -> Result<String, String> {
    let ctx = resolve_bt_ctx(state, server_id)?;
    let bid = validate_bt_id(backup_id, "备份")?;
    let (_, v) = bt_call_candidates(
        state,
        &ctx,
        &[
            ("v2", "/v2/database?action=DelBackup"),
            ("classic", "/database?action=DelBackup"),
        ],
        &[("id", bid.as_str())],
        TIMEOUT_FAST,
    )
    .await?;
    let (_, msg) = extract_bt_status_and_msg(&v);
    let out = if msg.is_empty() { "备份已删除".to_string() } else { msg };
    record_db_audit(state, &ctx.srv, &format!("bt_db_delete_backup id={}", bid), true, &out);
    Ok(out)
}

pub async fn import_sql(
    state: &AppState,
    server_id: i64,
    id: &str,
    name: &str,
    file_path: &str,
    sid: &str,
) -> Result<String, String> {
    let ctx = resolve_bt_ctx(state, server_id)?;
    let name = validate_db_identifier(name, "数据库名")?;
    let path = validate_remote_sql_path(file_path)?;
    let sid = if sid.trim().is_empty() { "0" } else { sid.trim() };
    let id_clean = id.trim();

    let call = bt_call_candidates(
        state,
        &ctx,
        &[
            ("v2", "/v2/database?action=InputSql"),
            ("classic", "/database?action=InputSql"),
        ],
        &[("id", id_clean), ("name", name.as_str()), ("file", path.as_str()), ("sid", sid)],
        TIMEOUT_LONG,
    )
    .await;

    match call {
        Ok((_, v)) => {
            let (_, msg) = extract_bt_status_and_msg(&v);
            let out = if msg.is_empty() {
                format!("已将 {} 导入数据库 {}", path, name)
            } else {
                msg
            };
            record_db_audit(
                state,
                &ctx.srv,
                &format!("bt_db_import_sql name={} file={}", name, path),
                true,
                &out,
            );
            Ok(out)
        }
        Err(e) => {
            record_db_audit(
                state,
                &ctx.srv,
                &format!("bt_db_import_sql name={} file={}", name, path),
                false,
                &e,
            );
            Err(e)
        }
    }
}

pub async fn get_table_info(
    state: &AppState,
    server_id: i64,
    id: &str,
    db_name: &str,
    sid: &str,
    container_name: &str,
    username: &str,
    password: &str,
) -> Result<BtDatabaseToolInfo, String> {
    let ctx = resolve_bt_ctx(state, server_id)?;
    let db_name = validate_db_identifier(db_name, "数据库名")?;
    let id = id.trim();
    let sid = if sid.trim().is_empty() { "0" } else { sid.trim() };
    let bt_res = bt_call_candidates(
        state,
        &ctx,
        &[
            ("v2", "/v2/database?action=GetInfo"),
            ("classic", "/database?action=GetInfo"),
        ],
        &[
            ("db_name", db_name.as_str()),
            ("name", db_name.as_str()),
            ("id", id),
            ("sid", sid),
        ],
        TIMEOUT_FAST,
    )
    .await;

    if let Ok((_, v)) = bt_res {
        let info = parse_table_info(&db_name, &v);
        if !info.tables.is_empty() || container_name.trim().is_empty() {
            return Ok(info);
        }
        if let Ok(fallback) = query_docker_mysql_tables(
            state,
            &ctx,
            container_name.trim(),
            &db_name,
            username,
            password,
        )
        .await
        {
            return Ok(fallback);
        }
        return Ok(info);
    }

    if !container_name.trim().is_empty() {
        return query_docker_mysql_tables(
            state,
            &ctx,
            container_name.trim(),
            &db_name,
            username,
            password,
        )
        .await;
    }

    Err(bt_res.unwrap_err())
}

pub async fn run_table_tool(
    state: &AppState,
    server_id: i64,
    db_name: &str,
    action: &str,
    tables: &[String],
    engine: &str,
    sid: &str,
) -> Result<String, String> {
    let ctx = resolve_bt_ctx(state, server_id)?;
    let db_name = validate_db_identifier(db_name, "数据库名")?;
    let sid = if sid.trim().is_empty() { "0" } else { sid.trim() };
    if tables.is_empty() {
        return Err("请至少选择一张数据表".to_string());
    }
    let mut clean_tables = Vec::with_capacity(tables.len());
    for t in tables {
        clean_tables.push(validate_db_identifier(t, "数据表名")?);
    }
    let tables_json = serde_json::to_string(&clean_tables).map_err(|e| e.to_string())?;

    let (v2_ep, v1_ep, extra_engine): (&str, &str, Option<&str>) = match action {
        "repair" => ("/v2/database?action=ReTable", "/database?action=ReTable", None),
        "optimize" => ("/v2/database?action=OpTable", "/database?action=OpTable", None),
        "alter_engine" => {
            let eng = match engine.trim() {
                "InnoDB" => "InnoDB",
                "MyISAM" => "MyISAM",
                other => return Err(format!("不支持的存储引擎: {}（仅支持 InnoDB / MyISAM）", other)),
            };
            ("/v2/database?action=AlTable", "/database?action=AlTable", Some(eng))
        }
        other => return Err(format!("不支持的表维护动作: {}", other)),
    };

    let mut params = vec![
        ("db_name", db_name.as_str()),
        ("tables", tables_json.as_str()),
        ("sid", sid),
    ];
    if let Some(eng) = extra_engine {
        params.push(("table_type", eng));
    }

    let (_, v) = bt_call_candidates(
        state,
        &ctx,
        &[("v2", v2_ep), ("classic", v1_ep)],
        &params,
        TIMEOUT_LONG,
    )
    .await?;
    let (_, msg) = extract_bt_status_and_msg(&v);
    let out = if msg.is_empty() {
        format!("已完成 {} 项表操作 ({})", clean_tables.len(), action)
    } else {
        msg
    };
    record_db_audit(
        state,
        &ctx.srv,
        &format!("bt_db_table_tool db={} action={} count={}", db_name, action, clean_tables.len()),
        true,
        &out,
    );
    Ok(out)
}

pub async fn sync_databases(
    state: &AppState,
    server_id: i64,
    mode: &str,
    sid: &str,
) -> Result<String, String> {
    let ctx = resolve_bt_ctx(state, server_id)?;
    let sid = if sid.trim().is_empty() { "0" } else { sid.trim() };
    let (v2_ep, v1_ep) = match mode {
        "from_server" => (
            "/v2/database?action=SyncGetDatabases",
            "/database?action=SyncGetDatabases",
        ),
        "to_server" => (
            "/v2/database?action=SyncToDatabases",
            "/database?action=SyncToDatabases",
        ),
        other => return Err(format!("不支持的同步模式: {}", other)),
    };

    let (_, v) = bt_call_candidates(
        state,
        &ctx,
        &[("v2", v2_ep), ("classic", v1_ep)],
        &[("type", "0"), ("sid", sid)],
        TIMEOUT_LONG,
    )
    .await?;
    let (_, msg) = extract_bt_status_and_msg(&v);
    let out = if msg.is_empty() { "数据库同步完成".to_string() } else { msg };
    record_db_audit(state, &ctx.srv, &format!("bt_db_sync mode={}", mode), true, &out);
    Ok(out)
}

pub async fn delete_databases(
    state: &AppState,
    server_id: i64,
    targets: Vec<(String, String, String)>,
) -> Result<String, String> {
    let ctx = resolve_bt_ctx(state, server_id)?;
    if targets.is_empty() {
        return Err("请选择要删除的数据库".to_string());
    }
    let mut ok_count = 0usize;
    let mut errs = Vec::new();
    let mut names = Vec::new();

    for (id, name, sid) in targets {
        let cid = validate_bt_id(&id, "数据库")?;
        let cname = validate_db_identifier(&name, "数据库名")?;
        let csid = if sid.trim().is_empty() { "0" } else { sid.trim() };
        match bt_call_candidates(
            state,
            &ctx,
            &[
                ("v2", "/v2/database?action=DeleteDatabase"),
                ("classic", "/database?action=DeleteDatabase"),
            ],
            &[("id", cid.as_str()), ("name", cname.as_str()), ("sid", csid)],
            TIMEOUT_FAST,
        )
        .await
        {
            Ok(_) => {
                ok_count += 1;
                names.push(cname);
            }
            Err(e) => errs.push(format!("{}: {}", cname, e)),
        }
    }

    let summary = if errs.is_empty() {
        format!("已删除 {} 个数据库", ok_count)
    } else {
        format!("成功删除 {} 个，失败 {} 个（{}）", ok_count, errs.len(), errs.join("; "))
    };
    record_db_audit(
        state,
        &ctx.srv,
        &format!("bt_db_delete [{}]", names.join(",")),
        errs.is_empty(),
        &summary,
    );
    if ok_count == 0 && !errs.is_empty() {
        return Err(summary);
    }
    Ok(summary)
}

// ───────────────────────── 单元测试 ─────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_bt_status_v1_and_v2() {
        let v1_ok = json!({ "status": true, "msg": "添加成功" });
        assert_eq!(
            extract_bt_status_and_msg(&v1_ok),
            (Some(true), "添加成功".to_string())
        );
        let v1_err = json!({ "status": false, "msg": "数据库已存在" });
        assert_eq!(
            extract_bt_status_and_msg(&v1_err),
            (Some(false), "数据库已存在".to_string())
        );

        let v2_ok = json!({ "status": 0, "timestamp": 1700000000, "message": { "result": "操作成功" } });
        assert_eq!(
            extract_bt_status_and_msg(&v2_ok),
            (Some(true), "操作成功".to_string())
        );
        let v2_err = json!({ "status": -1, "msg": "权限不足" });
        assert_eq!(
            extract_bt_status_and_msg(&v2_err),
            (Some(false), "权限不足".to_string())
        );
    }

    #[test]
    fn test_parse_db_items_and_docker_location() {
        let loc_json = json!([
            { "id": 3, "db_host": "127.0.0.1", "db_port": "3306", "type": "docker", "ps": "docker数据库 (mysql_tND4)" }
        ]);
        let locs = parse_locations(&loc_json);
        assert_eq!(locs.len(), 2);
        assert_eq!(locs[1].container_name, "mysql_tND4");

        let db_json = json!({
            "data": [
                {
                    "id": 12,
                    "sid": 3,
                    "name": "cqiang",
                    "username": "cqiang",
                    "password": "secret",
                    "accept": "127.0.0.1",
                    "backup_count": 2,
                    "ps": "cqiang"
                },
                {
                    "id": 13,
                    "sid": 0,
                    "name": "askzhao",
                    "username": "askzhao",
                    "password": "p2",
                    "conn_config": "docker数据库 (mysql_tND4)"
                }
            ]
        });
        let items = parse_db_items(&db_json, "mysql", &locs);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].location, "docker数据库 (mysql_tND4)");
        assert_eq!(items[0].container_name, "mysql_tND4");
        assert_eq!(items[0].backup_count, 2);
        assert_eq!(items[1].container_name, "mysql_tND4");
    }

    #[test]
    fn test_parse_backups_and_table_info() {
        let bk = json!({
            "data": [
                {
                    "id": 55,
                    "name": "db_cqiang_2026.sql.gz",
                    "filename": "/www/backup/database/mysql/db_cqiang_2026.sql.gz",
                    "size": 2097152,
                    "addtime": "2026-12-16 10:00:00"
                }
            ]
        });
        let list = parse_backups(&bk);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].size_text, "2.00 MB");

        let info = json!({
            "data_size": "12.4 MB",
            "tables": [
                { "table_name": "users", "type": "InnoDB", "rows_count": 100, "data_size": "64 KB", "collation": "utf8mb4_general_ci" }
            ]
        });
        let parsed = parse_table_info("cqiang", &info);
        assert_eq!(parsed.data_size, "12.4 MB");
        assert_eq!(parsed.tables.len(), 1);
        assert_eq!(parsed.tables[0].table_name, "users");
        assert_eq!(parsed.tables[0].engine, "InnoDB");
    }

    #[test]
    fn test_access_mode_and_name_validation() {
        assert_eq!(detect_access_mode("127.0.0.1"), ("local".to_string(), "127.0.0.1".to_string()));
        assert_eq!(detect_access_mode("%"), ("any".to_string(), "%".to_string()));
        assert_eq!(
            detect_access_mode("10.0.0.5"),
            ("custom".to_string(), "10.0.0.5".to_string())
        );

        assert_eq!(
            normalize_access_address("local", "").unwrap(),
            ("127.0.0.1", "127.0.0.1".to_string())
        );
        assert_eq!(
            normalize_access_address("custom", "192.168.1.10,10.0.0.2").unwrap(),
            ("ip", "192.168.1.10,10.0.0.2".to_string())
        );
        assert!(validate_db_identifier("app_prod_01", "数据库名").is_ok());
        assert!(validate_db_identifier("bad;drop", "数据库名").is_err());
        assert!(validate_remote_sql_path("/www/backup/database/a.sql.gz").is_ok());
        assert!(validate_remote_sql_path("../etc/passwd").is_err());
    }

    #[test]
    fn test_parse_db_items_conn_config_json_string() {
        let locs = parse_locations(&json!([]));
        let db_json = json!({
            "data": [
                {
                    "id": 1,
                    "sid": 0,
                    "name": "cqiang",
                    "username": "cqiang",
                    "conn_config": "{\"type\":\"docker\",\"container_name\":\"mysql_tND4\",\"db_host\":\"127.0.0.1\"}"
                },
                {
                    "id": 2,
                    "sid": 2,
                    "name": "askzhao",
                    "db_pos": "docker数据库 (mysql_tND4)"
                }
            ]
        });
        let items = parse_db_items(&db_json, "mysql", &locs);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].location, "docker数据库 (mysql_tND4)");
        assert_eq!(items[0].container_name, "mysql_tND4");
        assert_eq!(items[1].location, "docker数据库 (mysql_tND4)");
        assert_eq!(items[1].container_name, "mysql_tND4");
    }

    #[test]
    fn test_parse_locations_docker_on_loopback() {
        let loc_json = json!([
            { "id": 1, "db_host": "127.0.0.1", "db_port": "3306", "ps": "mysql_tND4" }
        ]);
        let locs = parse_locations(&loc_json);
        assert_eq!(locs.len(), 2);
        assert_eq!(locs[1].kind, "docker");
        assert_eq!(locs[1].container_name, "mysql_tND4");
        assert_eq!(locs[1].name, "docker数据库 (mysql_tND4)");
    }

    #[test]
    fn test_docker_mysql_probe_and_enrich() {
        let probe = "__D__\nmysql_tND4\tmysql:8.0\t127.0.0.1:3306->3306/tcp\nredis_1\tredis:7\t6379/tcp\n__L__\n";
        let (containers, native) = parse_docker_mysql_probe(probe);
        assert_eq!(containers, vec!["mysql_tND4".to_string()]);
        assert!(!native);

        let mut locs = parse_locations(&json!([]));
        let mut items = parse_db_items(
            &json!({ "data": [{ "id": 1, "sid": 0, "name": "cqiang" }] }),
            "mysql",
            &locs,
        );
        assert_eq!(items[0].location, "本地数据库 (127.0.0.1)");

        enrich_docker_locations_and_items(&mut locs, &mut items, &containers, native);
        assert_eq!(items[0].location, "docker数据库 (mysql_tND4)");
        assert_eq!(items[0].container_name, "mysql_tND4");
    }

    #[test]
    fn test_parse_mysql_tables_tsv() {
        let raw = "users\tInnoDB\t120\t32768\tutf8mb4_general_ci\t用户表\n";
        let info = parse_mysql_tables_tsv("cqiang", raw);
        assert_eq!(info.data_size, "32.0 KB");
        assert_eq!(info.tables.len(), 1);
        assert_eq!(info.tables[0].table_name, "users");
        assert_eq!(info.tables[0].rows_count, 120);
        assert_eq!(info.tables[0].comment, "用户表");
    }
}
