use std::collections::BTreeMap;
use std::time::Duration;

use chrono::Utc;
use serde_json::Value;

use crate::models::{
    BaotaFirewallRule, BaotaTestResult, ListeningPort, OpsAuditLog, PortOverviewItem,
    PortOverviewResult, ServerConfig,
};
use crate::monitor::AppState;
use crate::secret::SecretStore;

pub fn compute_bt_token(api_key: &str, timestamp: i64) -> String {
    let key_hash = format!("{:x}", md5::compute(api_key.trim().as_bytes()));
    let combined = format!("{}{}", timestamp, key_hash);
    format!("{:x}", md5::compute(combined.as_bytes()))
}

/// 解析宝塔面板地址，返回 (scheme, host, port)。
pub fn parse_panel_url(raw: &str) -> Result<(String, String, u16), String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err("宝塔面板地址不能为空".to_string());
    }
    let (scheme, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        ("https".to_string(), r)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        ("http".to_string(), r)
    } else {
        return Err("宝塔面板地址必须以 http:// 或 https:// 开头".to_string());
    };

    let authority = rest.split('/').next().unwrap_or("");
    if authority.is_empty() {
        return Err("宝塔面板地址缺少主机名".to_string());
    }

    if let Some(bracket_end) = authority.strip_prefix('[').and_then(|s| s.find(']')) {
        let host = format!("[{}]", &authority[1..1 + bracket_end]);
        let after = &authority[2 + bracket_end..];
        let port = if let Some(p_str) = after.strip_prefix(':') {
            p_str
                .parse::<u16>()
                .map_err(|_| format!("无效端口号: {}", p_str))?
        } else {
            8888
        };
        return Ok((scheme, host, port));
    }

    if let Some((host, p_str)) = authority.rsplit_once(':') {
        let port = p_str
            .parse::<u16>()
            .map_err(|_| format!("无效端口号: {}", p_str))?;
        Ok((scheme, host.to_string(), port))
    } else {
        Ok((scheme, authority.to_string(), 8888))
    }
}

pub fn validate_port_spec(spec: &str) -> Result<String, String> {
    let clean = spec.trim();
    if clean.is_empty() {
        return Err("端口不能为空".to_string());
    }
    if let Some((a, b)) = clean.split_once('-') {
        let start = a
            .trim()
            .parse::<u16>()
            .map_err(|_| format!("无效起始端口: {}", clean))?;
        let end = b
            .trim()
            .parse::<u16>()
            .map_err(|_| format!("无效结束端口: {}", clean))?;
        if start == 0 || end == 0 || start >= end {
            return Err("端口范围需满足 1 <= 起始端口 < 结束端口 <= 65535".to_string());
        }
        Ok(format!("{}-{}", start, end))
    } else {
        let p = clean
            .parse::<u16>()
            .map_err(|_| format!("无效端口号: {}", clean))?;
        if p == 0 {
            return Err("端口号必须在 1..=65535 之间".to_string());
        }
        Ok(p.to_string())
    }
}

pub fn port_spec_covers(spec: &str, target: u16) -> bool {
    // 兼容 "8899 (ipv6)" / "80,443" / "8000-8010"
    let base = spec
        .split('(')
        .next()
        .unwrap_or(spec)
        .trim();
    for part in base.split(',') {
        let clean = part.trim();
        if let Some((a, b)) = clean.split_once('-') {
            if let (Ok(s), Ok(e)) = (a.trim().parse::<u16>(), b.trim().parse::<u16>()) {
                if target >= s && target <= e {
                    return true;
                }
            }
        } else if let Ok(p) = clean.parse::<u16>() {
            if p == target {
                return true;
            }
        }
    }
    false
}

pub fn check_protected_port(spec: &str, ssh_port: u16, bt_port: Option<u16>) -> Option<String> {
    if port_spec_covers(spec, ssh_port) {
        return Some(format!(
            "防锁死护栏：{} 包含当前 SSH 端口 {}，禁止关闭",
            spec, ssh_port
        ));
    }
    if let Some(bp) = bt_port {
        if port_spec_covers(spec, bp) {
            return Some(format!(
                "防锁死护栏：{} 包含宝塔面板端口 {}，禁止关闭",
                spec, bp
            ));
        }
    }
    None
}

fn split_addr_port(addr_port: &str) -> Option<(String, u16)> {
    let trimmed = addr_port.trim();
    // 形如 0.0.0.0:80, *:22, [::]:443, 127.0.0.1%lo:53
    let (host_part, port_str) = trimmed.rsplit_once(':')?;
    let port = port_str.parse::<u16>().ok()?;
    let host = host_part
        .trim_start_matches('[')
        .trim_end_matches(']')
        .split('%')
        .next()
        .unwrap_or(host_part)
        .to_string();
    Some((host, port))
}

fn extract_process_info(raw: &str) -> (String, Option<u32>) {
    // users:(("nginx",pid=1234,fd=6),("nginx",pid=1235,fd=6))
    let name = if let Some(first_q) = raw.find("((\"") {
        let rest = &raw[first_q + 3..];
        rest.split('"').next().unwrap_or("").to_string()
    } else {
        String::new()
    };
    let pid = if let Some(pid_pos) = raw.find("pid=") {
        let rest = &raw[pid_pos + 4..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        digits.parse::<u32>().ok()
    } else {
        None
    };
    (name, pid)
}

/// 解析 `ss -tulnpH` 或 `ss -tulnp` 的输出为监听端口清单。
pub fn parse_ss_listening_ports(raw: &str) -> Vec<ListeningPort> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("Netid") || trimmed.starts_with("State") {
            continue;
        }
        let cols: Vec<&str> = trimmed.split_whitespace().collect();
        if cols.len() < 5 {
            continue;
        }
        let netid = cols[0].to_ascii_lowercase();
        let protocol = if netid.starts_with("tcp") {
            "tcp".to_string()
        } else if netid.starts_with("udp") {
            "udp".to_string()
        } else {
            continue;
        };
        let state = cols[1].to_ascii_uppercase();
        if protocol == "tcp" && state != "LISTEN" {
            continue;
        }

        let Some((address, port)) = split_addr_port(cols[4]) else {
            continue;
        };
        let rest_joined = if cols.len() > 6 {
            cols[6..].join(" ")
        } else {
            String::new()
        };
        let (process_name, pid) = extract_process_info(&rest_joined);
        // 整个 127.0.0.0/8 (含 systemd-resolve 127.0.0.53/54) 与 ::1 均为本地回环
        let is_public =
            !address.starts_with("127.") && address != "::1" && address != "localhost";

        let dedup_key = format!("{}:{}:{}", protocol, port, address);
        if seen.insert(dedup_key) {
            out.push(ListeningPort {
                protocol,
                port,
                address,
                process_name,
                pid,
                is_public,
            });
        }
    }
    out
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

fn should_retry_opposite_scheme(scheme: &str, status_code: u16, json: &Value) -> bool {
    if scheme == "http" && status_code == 400 {
        let raw = json
            .get("_raw")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if raw.contains("https") || raw.contains("ssl") {
            return true;
        }
    }
    false
}

async fn bt_post_once(
    state: &AppState,
    server: &ServerConfig,
    scheme: &str,
    host: &str,
    bt_port: u16,
    via_ssh_tunnel: bool,
    bt_key: &str,
    endpoint: &str,
    extra_params: &[(&str, &str)],
    timeout_sec: u64,
) -> Result<(u16, Value), String> {
    let ts = Utc::now().timestamp();
    let token = compute_bt_token(bt_key, ts);
    let ts_str = ts.to_string();

    let mut form: Vec<(&str, &str)> = Vec::with_capacity(2 + extra_params.len());
    form.push(("request_time", &ts_str));
    form.push(("request_token", &token));
    form.extend_from_slice(extra_params);

    let (base_url, forward_guard) = if via_ssh_tunnel {
        let auth = state.resolve_server_auth(server, None)?;
        let (local_port, join_handle, new_fp) = state
            .ssh_pool
            .start_ephemeral_forward(server, &auth, "127.0.0.1", bt_port)
            .await?;
        if let Some(fp) = new_fp {
            let _ = state.db.update_server_fingerprint(server.id, &fp);
        }
        (
            format!("{}://127.0.0.1:{}", scheme, local_port),
            Some(join_handle),
        )
    } else {
        (format!("{}://{}:{}", scheme, host, bt_port), None)
    };

    let url = format!("{}{}", base_url, endpoint);
    let mut builder = reqwest::Client::builder()
        .danger_accept_invalid_certs(true)
        .timeout(Duration::from_secs(timeout_sec.max(5)));
    if via_ssh_tunnel {
        // 避免 Windows 系统代理劫持 127.0.0.1 本地转发端口
        builder = builder.no_proxy();
    }
    let client = builder
        .build()
        .map_err(|e| format!("构建 HTTP 客户端失败: {}", e))?;

    let send_res = client.post(&url).form(&form).send().await;
    let outcome = match send_res {
        Ok(resp) => {
            let status_code = resp.status().as_u16();
            match resp.text().await {
                Ok(text) => {
                    let json = serde_json::from_str::<Value>(&text)
                        .unwrap_or_else(|_| serde_json::json!({ "_raw": text }));
                    Ok((status_code, json))
                }
                Err(e) => Err(format!("读取宝塔响应失败: {}", format_error_chain(&e))),
            }
        }
        Err(e) => Err(format!("请求宝塔面板失败 ({}): {}", url, format_error_chain(&e))),
    };

    if let Some(handle) = forward_guard {
        handle.abort();
    }
    outcome
}

async fn bt_post_raw(
    state: &AppState,
    server: &ServerConfig,
    bt_panel_url: &str,
    via_ssh_tunnel: bool,
    bt_key: &str,
    endpoint: &str,
    extra_params: &[(&str, &str)],
) -> Result<(u16, Value), String> {
    bt_post_raw_timeout(
        state,
        server,
        bt_panel_url,
        via_ssh_tunnel,
        bt_key,
        endpoint,
        extra_params,
        12,
    )
    .await
}

pub(crate) async fn bt_post_raw_timeout(
    state: &AppState,
    server: &ServerConfig,
    bt_panel_url: &str,
    via_ssh_tunnel: bool,
    bt_key: &str,
    endpoint: &str,
    extra_params: &[(&str, &str)],
    timeout_sec: u64,
) -> Result<(u16, Value), String> {
    let (scheme, host, bt_port) = parse_panel_url(bt_panel_url)?;
    let alt_scheme = if scheme == "http" { "https" } else { "http" };

    match bt_post_once(
        state,
        server,
        &scheme,
        &host,
        bt_port,
        via_ssh_tunnel,
        bt_key,
        endpoint,
        extra_params,
        timeout_sec,
    )
    .await
    {
        Ok((code, json)) if should_retry_opposite_scheme(&scheme, code, &json) => {
            bt_post_once(
                state,
                server,
                alt_scheme,
                &host,
                bt_port,
                via_ssh_tunnel,
                bt_key,
                endpoint,
                extra_params,
                timeout_sec,
            )
            .await
        }
        Ok(res) => Ok(res),
        Err(first_err) => {
            // 若是 SSH 隧道本身被拒绝或禁止，直接返回明确错误，无需重试另一协议
            if first_err.starts_with("SSH_FORWARD_")
                || first_err.starts_with("AUTH_FAILED:")
                || first_err.starts_with("FINGERPRINT_MISMATCH:")
            {
                return Err(first_err);
            }
            // 自动兼容宝塔面板 SSL (HTTP <-> HTTPS)
            match bt_post_once(
                state,
                server,
                alt_scheme,
                &host,
                bt_port,
                via_ssh_tunnel,
                bt_key,
                endpoint,
                extra_params,
                timeout_sec,
            )
            .await
            {
                Ok(res) => Ok(res),
                Err(second_err) => Err(format!(
                    "{}；尝试切换 {} 重试仍失败：{}",
                    first_err, alt_scheme, second_err
                )),
            }
        }
    }
}

pub(crate) fn is_v2_firewall_flavor(flavor: &str) -> bool {
    matches!(flavor, "v2_api" | "v2_safe" | "v2_table")
}

pub(crate) fn normalize_bt_rule_address(addr: &str) -> &str {
    let trimmed = addr.trim();
    if trimmed.is_empty() || trimmed == "所有IP" || trimmed.eq_ignore_ascii_case("all") {
        ""
    } else {
        trimmed
    }
}

pub(crate) fn build_bt_safe_list_data_json(page: usize) -> String {
    serde_json::json!({
        "p": page,
        "limit": 200,
        "query": ""
    })
    .to_string()
}

pub(crate) fn build_bt_safe_create_data_json(proto: &str, clean_port: &str, remark: &str) -> String {
    let mut brief: String = remark.trim().chars().take(64).collect();
    loop {
        let s = serde_json::json!({
            "protocol": proto,
            "ports": clean_port,
            "choose": "all",
            "types": "accept",
            "brief": brief,
            "address": "",
            "domain": ""
        })
        .to_string();
        if s.len() <= 240 || brief.is_empty() {
            return s;
        }
        brief.pop();
    }
}

pub(crate) fn build_bt_safe_remove_data_json(
    rule_id: &str,
    address: &str,
    protocol: &str,
    clean_port: &str,
    strategy: &str,
) -> String {
    let trimmed_id = rule_id.trim();
    let id_val = if let Ok(n) = trimmed_id.parse::<i64>() {
        Value::from(n)
    } else {
        Value::from(trimmed_id)
    };
    serde_json::json!({
        "id": id_val,
        "address": address,
        "protocol": protocol,
        "ports": clean_port,
        "types": strategy
    })
    .to_string()
}

fn extract_bt_msg_text(v: &Value) -> String {
    v.get("msg")
        .and_then(|m| m.as_str())
        .or_else(|| {
            v.get("message").and_then(|m| match m {
                Value::String(s) => Some(s.as_str()),
                Value::Object(obj) => obj
                    .get("result")
                    .or_else(|| obj.get("msg"))
                    .and_then(|r| r.as_str()),
                _ => None,
            })
        })
        .unwrap_or("")
        .trim()
        .to_string()
}

fn check_bt_error_msg(v: &Value) -> Option<String> {
    if let Some(raw) = v.get("_raw").and_then(|r| r.as_str()) {
        let snippet: String = raw.trim().chars().take(180).collect();
        return Some(if snippet.is_empty() {
            "宝塔返回空非 JSON 响应".to_string()
        } else {
            format!("宝塔返回非 JSON 响应: {}", snippet)
        });
    }
    if let Some(st) = v.get("status") {
        if st.as_bool() == Some(false) {
            let msg = extract_bt_msg_text(v);
            return Some(if msg.is_empty() {
                "宝塔 API 返回失败".to_string()
            } else {
                msg
            });
        }
        if let Some(code_num) = st.as_i64() {
            let is_v2_envelope = v.get("message").is_some() || v.get("timestamp").is_some();
            if code_num < 0 || (is_v2_envelope && code_num != 0) {
                let msg = extract_bt_msg_text(v);
                return Some(if msg.is_empty() {
                    format!("宝塔 API 返回错误码 {}", code_num)
                } else {
                    msg
                });
            }
        }
    }
    None
}

pub(crate) fn get_field_ci<'a>(
    obj: &'a serde_json::Map<String, Value>,
    keys: &[&str],
) -> Option<&'a Value> {
    for want in keys {
        if let Some(v) = obj.get(*want) {
            return Some(v);
        }
        for (k, v) in obj {
            if k.eq_ignore_ascii_case(want) {
                return Some(v);
            }
        }
    }
    None
}

pub(crate) fn value_as_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}

fn find_rules_array(v: &Value) -> Option<&Vec<Value>> {
    if let Some(arr) = v.as_array() {
        return Some(arr);
    }
    let candidates = [
        v.get("data"),
        v.get("data").and_then(|d| d.get("data")),
        v.get("data").and_then(|d| d.get("list")),
        v.get("message").and_then(|m| m.get("data")),
        v.get("message").and_then(|m| m.get("data")).and_then(|d| d.get("data")),
        v.get("message").and_then(|m| m.get("list")),
        v.get("list"),
    ];
    for c in candidates.into_iter().flatten() {
        if let Some(arr) = c.as_array() {
            return Some(arr);
        }
    }
    None
}

fn parse_bt_rules_flexible(v: &Value, flavor: &str) -> Option<Vec<BaotaFirewallRule>> {
    let arr = find_rules_array(v)?;
    let mut out = Vec::new();
    for item in arr {
        let Some(obj) = item.as_object() else { continue };
        let ports_raw = get_field_ci(obj, &["ports", "port", "dport"])
            .map(value_as_string)
            .unwrap_or_default();
        if ports_raw.is_empty() {
            continue;
        }
        let clean_port = ports_raw
            .split('(')
            .next()
            .unwrap_or(&ports_raw)
            .trim()
            .to_string();

        let id = get_field_ci(obj, &["id", "rule_id"])
            .map(value_as_string)
            .unwrap_or_default();
        let protocol = get_field_ci(obj, &["protocol", "proto"])
            .map(value_as_string)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "tcp".to_string())
            .to_ascii_lowercase();

        let raw_strategy = get_field_ci(obj, &["strategy", "types", "action", "type"])
            .map(value_as_string)
            .unwrap_or_else(|| "accept".to_string())
            .to_ascii_lowercase();
        let strategy = if matches!(
            raw_strategy.as_str(),
            "drop" | "deny" | "reject" | "0" | "block" | "屏蔽"
        ) {
            "drop".to_string()
        } else {
            "accept".to_string()
        };

        let mut family = get_field_ci(obj, &["family", "ip_type"])
            .map(value_as_string)
            .unwrap_or_default()
            .to_ascii_lowercase();
        if family.is_empty() {
            let lower_ports = ports_raw.to_ascii_lowercase();
            if lower_ports.contains("ipv6") || lower_ports.contains("v6") {
                family = "ipv6".to_string();
            } else {
                family = "ipv4".to_string();
            }
        } else if family == "inet" {
            family = "ipv4".to_string();
        } else if family == "inet6" {
            family = "ipv6".to_string();
        }

        let address = get_field_ci(obj, &["address", "source", "per", "ip"])
            .map(value_as_string)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "所有IP".to_string());

        let chain = get_field_ci(obj, &["chain", "direction"])
            .map(value_as_string)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "INPUT".to_string());

        let remark = get_field_ci(obj, &["brief", "ps", "note", "notes", "remark"])
            .map(value_as_string)
            .unwrap_or_default();
        let addtime = get_field_ci(obj, &["addtime", "create_time", "time"])
            .map(value_as_string)
            .unwrap_or_default();

        out.push(BaotaFirewallRule {
            id,
            port: clean_port,
            protocol,
            strategy,
            family,
            address,
            chain,
            remark,
            addtime,
            api_flavor: flavor.to_string(),
        });
    }
    Some(out)
}

fn is_bt_auth_error(msg: &str) -> bool {
    msg.contains("密钥")
        || msg.contains("白名单")
        || msg.contains("IP")
        || msg.contains("未开启")
        || msg.contains("校验")
        || msg.contains("非法")
}

async fn fetch_bt_firewall_rules(
    state: &AppState,
    server: &ServerConfig,
    bt_panel_url: &str,
    via_ssh_tunnel: bool,
    bt_key: &str,
) -> Result<(String, Vec<BaotaFirewallRule>), String> {
    let endpoints = [
        ("v2_api", "/v2/safe/firewall/get_rules_list"),
        ("v2_safe", "/safe/firewall/get_rules_list"),
        ("v2_table", "/data?action=getData&table=firewall_new"),
        ("v1_classic", "/data?action=getData&table=firewall"),
    ];

    let mut diag_notes: Vec<String> = Vec::new();

    for (flavor, endpoint) in endpoints {
        let mut all_rules: Vec<BaotaFirewallRule> = Vec::new();
        let mut seen_keys = std::collections::HashSet::new();
        let mut endpoint_valid = false;

        for page in 1..=10 {
            let page_str = page.to_string();
            let list_data_json = build_bt_safe_list_data_json(page);
            let params: Vec<(&str, &str)> = match flavor {
                "v2_safe" => vec![("data", list_data_json.as_str())],
                "v2_api" => vec![
                    ("data", list_data_json.as_str()),
                    ("p", &page_str),
                    ("limit", "200"),
                    ("row", "200"),
                    ("query", ""),
                ],
                _ => vec![("p", &page_str), ("limit", "200"), ("row", "200")],
            };

            let (code, val) = bt_post_raw(
                state,
                server,
                bt_panel_url,
                via_ssh_tunnel,
                bt_key,
                endpoint,
                &params,
            )
            .await?;

            if code != 200 {
                if page == 1 {
                    diag_notes.push(format!("{}=HTTP {}", flavor, code));
                }
                break;
            }
            if let Some(err_msg) = check_bt_error_msg(&val) {
                if is_bt_auth_error(&err_msg) {
                    return Err(err_msg);
                }
                if page == 1 {
                    diag_notes.push(format!("{}=err({})", flavor, err_msg));
                }
                break;
            }

            if let Some(page_rules) = parse_bt_rules_flexible(&val, flavor) {
                endpoint_valid = true;
                let count = page_rules.len();
                if page == 1 && count == 0 {
                    let preview: String = val.to_string().chars().take(160).collect();
                    diag_notes.push(format!("{}=0条({})", flavor, preview));
                    break;
                }
                let mut newly_added = 0usize;
                for r in page_rules {
                    let dedup = format!("{}:{}:{}:{}", r.id, r.port, r.protocol, r.family);
                    if seen_keys.insert(dedup) {
                        all_rules.push(r);
                        newly_added += 1;
                    }
                }
                // 如果本页不足典型分页大小(如 15)或本页没有新数据，说明已经拉全
                if count < 15 || newly_added == 0 {
                    break;
                }
            } else {
                if page == 1 {
                    let preview: String = val.to_string().chars().take(160).collect();
                    diag_notes.push(format!("{}=未识别({})", flavor, preview));
                }
                break;
            }
        }

        if endpoint_valid && !all_rules.is_empty() {
            return Ok((flavor.to_string(), all_rules));
        }
    }

    if diag_notes.is_empty() {
        Ok(("v2_safe".to_string(), vec![]))
    } else {
        Err(format!(
            "已连通宝塔面板，但未能读取到端口规则（调试摘要：{}）",
            diag_notes.join(" | ")
        ))
    }
}

fn rule_matches_listening(rule: &BaotaFirewallRule, lp: &ListeningPort) -> bool {
    if rule.strategy == "drop" {
        return false;
    }
    let proto_match = rule.protocol == "tcp/udp"
        || rule.protocol == "all"
        || rule.protocol.eq_ignore_ascii_case(&lp.protocol);
    proto_match && port_spec_covers(&rule.port, lp.port)
}

fn rule_dedup_key(rule: &BaotaFirewallRule) -> String {
    if !rule.id.is_empty() {
        format!("{}:{}:{}", rule.id, rule.port, rule.family)
    } else {
        format!("{}:{}:{}", rule.port, rule.protocol, rule.family)
    }
}

fn merge_protocols(protos: impl IntoIterator<Item = String>) -> String {
    let mut has_tcp = false;
    let mut has_udp = false;
    let mut other = String::new();
    for p in protos {
        let lower = p.trim().to_ascii_lowercase();
        if lower == "tcp/udp" || lower == "all" {
            has_tcp = true;
            has_udp = true;
        } else if lower == "tcp" {
            has_tcp = true;
        } else if lower == "udp" {
            has_udp = true;
        } else if !lower.is_empty() {
            other = lower;
        }
    }
    match (has_tcp, has_udp) {
        (true, true) => "tcp/udp".to_string(),
        (true, false) => "tcp".to_string(),
        (false, true) => "udp".to_string(),
        (false, false) => {
            if other.is_empty() {
                "tcp".to_string()
            } else {
                other
            }
        }
    }
}

fn port_sort_key(spec: &str) -> (u16, u8) {
    let base = spec.split('(').next().unwrap_or(spec).trim();
    if let Some((a, _)) = base.split_once('-') {
        (a.trim().parse::<u16>().unwrap_or(u16::MAX), 1)
    } else {
        (base.parse::<u16>().unwrap_or(u16::MAX), 0)
    }
}

/// 合并 SSH 监听端口与宝塔放行规则，按同一端口聚合去重（消除 TCP/UDP 与 IPv4/IPv6 重复行）。
pub fn merge_ports_and_rules(
    listening: Vec<ListeningPort>,
    bt_rules: &[BaotaFirewallRule],
    bt_connected: bool,
    ssh_port: u16,
    bt_port: Option<u16>,
) -> Vec<PortOverviewItem> {
    let mut grouped: BTreeMap<u16, Vec<ListeningPort>> = BTreeMap::new();
    for item in listening {
        grouped.entry(item.port).or_default().push(item);
    }

    let mut matched_rule_keys = std::collections::HashSet::new();
    let mut items = Vec::new();

    for (port, group) in grouped {
        let port_str = port.to_string();
        let proto = merge_protocols(group.iter().map(|g| g.protocol.clone()));
        let has_public = group.iter().any(|g| g.is_public);

        let mut addrs: Vec<String> = Vec::new();
        for g in &group {
            if !addrs.contains(&g.address) {
                addrs.push(g.address.clone());
            }
        }
        let proc_name = group
            .iter()
            .find(|g| !g.process_name.is_empty())
            .map(|g| g.process_name.clone())
            .unwrap_or_default();
        let pid = group.iter().find_map(|g| g.pid);

        // 收集所有匹配的宝塔规则（含 IPv4 + IPv6、TCP + UDP）
        let matched_rules: Vec<&BaotaFirewallRule> = bt_rules
            .iter()
            .filter(|r| group.iter().any(|lp| rule_matches_listening(r, lp)))
            .collect();

        let (status, bt_rule_id, bt_rule_ids, families, bt_remark, bt_api_flavor) =
            if !matched_rules.is_empty() {
                let mut rule_ids = Vec::new();
                let mut fams = Vec::new();
                let mut remarks = Vec::new();
                for r in &matched_rules {
                    matched_rule_keys.insert(rule_dedup_key(r));
                    if !r.id.is_empty() && !rule_ids.contains(&r.id) {
                        rule_ids.push(r.id.clone());
                    }
                    if !r.family.is_empty() && !fams.contains(&r.family) {
                        fams.push(r.family.clone());
                    }
                    let rem = r.remark.trim().to_string();
                    if !rem.is_empty() && !remarks.contains(&rem) {
                        remarks.push(rem);
                    }
                }
                let first = matched_rules[0];
                (
                    "listening_open".to_string(),
                    Some(first.id.clone()),
                    rule_ids,
                    fams,
                    remarks.join(" / "),
                    first.api_flavor.clone(),
                )
            } else if !has_public {
                (
                    "listening_local".to_string(),
                    None,
                    vec![],
                    vec![],
                    String::new(),
                    String::new(),
                )
            } else if bt_connected {
                (
                    "listening_closed".to_string(),
                    None,
                    vec![],
                    vec![],
                    String::new(),
                    String::new(),
                )
            } else {
                (
                    "listening_local".to_string(),
                    None,
                    vec![],
                    vec![],
                    String::new(),
                    String::new(),
                )
            };

        let prot_reason = check_protected_port(&port_str, ssh_port, bt_port);
        items.push(PortOverviewItem {
            key: format!("L:{}", port),
            port_spec: port_str,
            protocol: proto,
            status,
            listening_addresses: addrs,
            process_name: proc_name,
            pid,
            bt_rule_id,
            bt_rule_ids,
            families,
            bt_remark,
            bt_api_flavor,
            protected: prot_reason.is_some(),
            protected_reason: prot_reason.unwrap_or_default(),
        });
    }

    // 补充宝塔已放行但当前无进程监听的端口，同样按同一端口聚合去重（如 IPv4 + IPv6 合并成 1 条）
    let mut unused_groups: BTreeMap<String, Vec<&BaotaFirewallRule>> = BTreeMap::new();
    for rule in bt_rules {
        if rule.strategy == "drop" {
            continue;
        }
        let r_key = rule_dedup_key(rule);
        if matched_rule_keys.contains(&r_key) {
            continue;
        }
        unused_groups.entry(rule.port.clone()).or_default().push(rule);
    }

    for (port_spec, group) in unused_groups {
        let proto = merge_protocols(group.iter().map(|r| r.protocol.clone()));
        let mut rule_ids = Vec::new();
        let mut fams = Vec::new();
        let mut remarks = Vec::new();
        for r in &group {
            if !r.id.is_empty() && !rule_ids.contains(&r.id) {
                rule_ids.push(r.id.clone());
            }
            if !r.family.is_empty() && !fams.contains(&r.family) {
                fams.push(r.family.clone());
            }
            let rem = r.remark.trim().to_string();
            if !rem.is_empty() && !remarks.contains(&rem) {
                remarks.push(rem);
            }
        }
        let first = group[0];
        let prot_reason = check_protected_port(&port_spec, ssh_port, bt_port);
        items.push(PortOverviewItem {
            key: format!("B:{}", port_spec),
            port_spec,
            protocol: proto,
            status: "open_unused".to_string(),
            listening_addresses: vec![],
            process_name: String::new(),
            pid: None,
            bt_rule_id: Some(first.id.clone()),
            bt_rule_ids: rule_ids,
            families: fams,
            bt_remark: remarks.join(" / "),
            bt_api_flavor: first.api_flavor.clone(),
            protected: prot_reason.is_some(),
            protected_reason: prot_reason.unwrap_or_default(),
        });
    }

    items.sort_by(|a, b| port_sort_key(&a.port_spec).cmp(&port_sort_key(&b.port_spec)));
    items
}

pub async fn test_baota_connection(
    state: &AppState,
    server_id: i64,
    bt_panel_url: &str,
    bt_via_ssh_tunnel: bool,
    bt_api_key_input: Option<String>,
) -> Result<BaotaTestResult, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let key = bt_api_key_input
        .filter(|k| !k.trim().is_empty())
        .or_else(|| state.secrets.get_secret(&SecretStore::bt_api_key(server_id)))
        .ok_or_else(|| "请填写宝塔 API 密钥".to_string())?;

    match fetch_bt_firewall_rules(state, &srv, bt_panel_url, bt_via_ssh_tunnel, &key).await {
        Ok((flavor, rules)) => Ok(BaotaTestResult {
            ok: true,
            message: format!("宝塔 API 联动成功（当前已读取 {} 条防火墙规则）", rules.len()),
            api_flavor: flavor,
            rules_count: rules.len(),
        }),
        Err(err) => Ok(BaotaTestResult {
            ok: false,
            message: err,
            api_flavor: String::new(),
            rules_count: 0,
        }),
    }
}

pub async fn get_port_overview(
    state: &AppState,
    server_id: i64,
) -> Result<PortOverviewResult, String> {
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let auth = state.resolve_server_auth(&srv, None)?;

    let probe_cmd = r#"sh -c 'echo "__SS__"; ss -tulnpH 2>/dev/null || ss -tulnp 2>/dev/null; echo "__FW__"; (ufw status 2>/dev/null | head -n 1) || (firewall-cmd --state 2>/dev/null) || echo "unknown"'"#;
    let (exec_res, new_fp) = state
        .ssh_pool
        .exec_command(&srv, &auth, probe_cmd, 20)
        .await?;
    if let Some(fp) = new_fp {
        let _ = state.db.update_server_fingerprint(server_id, &fp);
    }

    let ss_block = exec_res
        .stdout
        .split_once("__SS__")
        .map(|(_, r)| r)
        .unwrap_or("")
        .split_once("__FW__")
        .map(|(l, _)| l)
        .unwrap_or("");
    let fw_hint = exec_res
        .stdout
        .split_once("__FW__")
        .map(|(_, r)| r.trim().lines().next().unwrap_or("unknown").to_string())
        .unwrap_or_else(|| "unknown".to_string());

    let listening = parse_ss_listening_ports(ss_block);
    let bt_port = if !srv.bt_panel_url.trim().is_empty() {
        parse_panel_url(&srv.bt_panel_url).ok().map(|(_, _, p)| p)
    } else {
        None
    };

    let bt_key = state.secrets.get_secret(&SecretStore::bt_api_key(server_id));
    let bt_configured = srv.bt_api_enabled
        && !srv.bt_panel_url.trim().is_empty()
        && bt_key.as_ref().map(|k| !k.is_empty()).unwrap_or(false);

    let (bt_connected, bt_error, bt_api_flavor, bt_rules) = if bt_configured {
        match fetch_bt_firewall_rules(
            state,
            &srv,
            &srv.bt_panel_url,
            srv.bt_via_ssh_tunnel,
            bt_key.as_deref().unwrap_or(""),
        )
        .await
        {
            Ok((flavor, rules)) => (true, String::new(), flavor, rules),
            Err(err) => (false, err, String::new(), vec![]),
        }
    } else {
        (false, String::new(), String::new(), vec![])
    };

    let items = merge_ports_and_rules(listening, &bt_rules, bt_connected, srv.port, bt_port);

    Ok(PortOverviewResult {
        server_id,
        bt_configured,
        bt_connected,
        bt_error,
        bt_api_flavor,
        ssh_port: srv.port,
        bt_port,
        os_firewall_hint: fw_hint,
        items,
        bt_rules,
    })
}

pub async fn open_bt_port(
    state: &AppState,
    server_id: i64,
    port_spec: &str,
    protocol: &str,
    remark: &str,
) -> Result<String, String> {
    let clean_port = validate_port_spec(port_spec)?;
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    if !srv.bt_api_enabled || srv.bt_panel_url.trim().is_empty() {
        return Err("该节点尚未启用宝塔端口联动配置".to_string());
    }
    let bt_key = state
        .secrets
        .get_secret(&SecretStore::bt_api_key(server_id))
        .ok_or_else(|| "未保存宝塔 API 密钥，请在服务器配置中补充".to_string())?;

    let proto = match protocol.trim().to_ascii_lowercase().as_str() {
        "udp" => "udp",
        "tcp/udp" | "all" => "tcp/udp",
        _ => "tcp",
    };

    let (flavor, _) = fetch_bt_firewall_rules(
        state,
        &srv,
        &srv.bt_panel_url,
        srv.bt_via_ssh_tunnel,
        &bt_key,
    )
    .await?;

    let (ok, msg) = if is_v2_firewall_flavor(&flavor) {
        let create_data_json = build_bt_safe_create_data_json(proto, &clean_port, remark);
        let safe_params = [("data", create_data_json.as_str())];
        let flat_params = [
            ("protocol", proto),
            ("ports", clean_port.as_str()),
            ("port", clean_port.as_str()),
            ("choose", "all"),
            ("types", "accept"),
            ("strategy", "accept"),
            ("chain", "INPUT"),
            ("brief", remark.trim()),
            ("source", ""),
            ("address", ""),
            ("domain", ""),
        ];
        let mut v2_both_params = Vec::with_capacity(1 + flat_params.len());
        v2_both_params.push(("data", create_data_json.as_str()));
        v2_both_params.extend_from_slice(&flat_params);

        let candidates: [(&str, &[(&str, &str)]); 2] = if flavor == "v2_api" {
            [
                ("/v2/safe/firewall/create_rules", &v2_both_params),
                ("/safe/firewall/create_rules", &safe_params),
            ]
        } else {
            [
                ("/safe/firewall/create_rules", &safe_params),
                ("/v2/safe/firewall/create_rules", &v2_both_params),
            ]
        };

        let mut notes: Vec<String> = Vec::new();
        let mut succeeded = false;
        for (ep, params) in candidates {
            let (code, val) = bt_post_raw(
                state,
                &srv,
                &srv.bt_panel_url,
                srv.bt_via_ssh_tunnel,
                &bt_key,
                ep,
                params,
            )
            .await?;
            if code == 200 && check_bt_error_msg(&val).is_none() {
                succeeded = true;
                break;
            }
            let reason =
                check_bt_error_msg(&val).unwrap_or_else(|| format!("HTTP {}", code));
            notes.push(format!("{}={}", ep, reason));
        }

        if succeeded {
            (true, format!("已在宝塔放行 {}/{}", clean_port, proto))
        } else {
            (false, format!("放行端口 {} 失败：{}", clean_port, notes.join(" | ")))
        }
    } else {
        let (code, val) = bt_post_raw(
            state,
            &srv,
            &srv.bt_panel_url,
            srv.bt_via_ssh_tunnel,
            &bt_key,
            "/firewall?action=AddAcceptPort",
            &[("port", &clean_port), ("ps", remark.trim()), ("type", "port")],
        )
        .await?;
        if code == 200 && check_bt_error_msg(&val).is_none() {
            (true, format!("已在宝塔放行端口 {}", clean_port))
        } else {
            (
                false,
                check_bt_error_msg(&val).unwrap_or_else(|| format!("宝塔返回 HTTP {}", code)),
            )
        }
    };

    let _ = state.db.insert_audit_log(&OpsAuditLog {
        id: 0,
        server_id: srv.id,
        server_name: srv.name,
        source: "ports".to_string(),
        command: format!("baota open {}/{} ({})", clean_port, proto, remark.trim()),
        exit_code: if ok { 0 } else { 1 },
        output_preview: msg.clone(),
        executed_at: Utc::now().timestamp(),
    });

    if ok {
        Ok(msg)
    } else {
        Err(msg)
    }
}

async fn is_rule_still_present(
    state: &AppState,
    srv: &ServerConfig,
    bt_key: &str,
    rule_id: &str,
    clean_port: &str,
    protocol: &str,
) -> Option<bool> {
    let (_, rules) = fetch_bt_firewall_rules(
        state,
        srv,
        &srv.bt_panel_url,
        srv.bt_via_ssh_tunnel,
        bt_key,
    )
    .await
    .ok()?;
    if !rule_id.is_empty() {
        Some(rules.iter().any(|r| r.id == rule_id))
    } else {
        Some(
            rules
                .iter()
                .any(|r| r.port == clean_port && r.protocol.eq_ignore_ascii_case(protocol)),
        )
    }
}

async fn remove_single_bt_rule(
    state: &AppState,
    srv: &ServerConfig,
    bt_key: &str,
    rule_id: &str,
    clean_port: &str,
    protocol: &str,
    api_flavor: &str,
    matched: Option<&BaotaFirewallRule>,
) -> (bool, String) {
    let eff_strategy = matched
        .map(|r| r.strategy.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("accept");
    let eff_chain = matched
        .map(|r| r.chain.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("INPUT");
    let eff_address = matched
        .map(|r| normalize_bt_rule_address(&r.address))
        .unwrap_or("");
    let eff_family = matched
        .map(|r| r.family.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("ipv4");

    let remove_data_json =
        build_bt_safe_remove_data_json(rule_id, eff_address, protocol, clean_port, eff_strategy);
    let safe_params = [("data", remove_data_json.as_str())];
    let v2_flat_params = [
        ("id", rule_id),
        ("protocol", protocol),
        ("ports", clean_port),
        ("port", clean_port),
        ("types", eff_strategy),
        ("strategy", eff_strategy),
        ("address", eff_address),
        ("chain", eff_chain),
        ("domain", ""),
        ("family", eff_family),
    ];
    let mut v2_both_params = Vec::with_capacity(1 + v2_flat_params.len());
    v2_both_params.push(("data", remove_data_json.as_str()));
    v2_both_params.extend_from_slice(&v2_flat_params);
    let classic_params = [("id", rule_id), ("port", clean_port)];

    #[derive(Copy, Clone)]
    enum BtRemoveMode {
        SafeJson,
        V2Both,
        Classic,
    }

    let attempts: Vec<(&str, BtRemoveMode)> = if is_v2_firewall_flavor(api_flavor) {
        if api_flavor == "v2_api" {
            vec![
                ("/v2/safe/firewall/remove_rules", BtRemoveMode::V2Both),
                ("/safe/firewall/remove_rules", BtRemoveMode::SafeJson),
                ("/firewall?action=DelAcceptPort", BtRemoveMode::Classic),
            ]
        } else {
            vec![
                ("/safe/firewall/remove_rules", BtRemoveMode::SafeJson),
                ("/v2/safe/firewall/remove_rules", BtRemoveMode::V2Both),
                ("/firewall?action=DelAcceptPort", BtRemoveMode::Classic),
            ]
        }
    } else {
        vec![
            ("/firewall?action=DelAcceptPort", BtRemoveMode::Classic),
            ("/safe/firewall/remove_rules", BtRemoveMode::SafeJson),
        ]
    };

    let mut notes = Vec::new();
    for (ep, mode) in attempts {
        let params: &[(&str, &str)] = match mode {
            BtRemoveMode::SafeJson => &safe_params,
            BtRemoveMode::V2Both => &v2_both_params,
            BtRemoveMode::Classic => &classic_params,
        };
        match bt_post_raw(
            state,
            srv,
            &srv.bt_panel_url,
            srv.bt_via_ssh_tunnel,
            bt_key,
            ep,
            params,
        )
        .await
        {
            Ok((code, val)) => {
                if code != 200 {
                    notes.push(format!("{}=HTTP {}", ep, code));
                    continue;
                }
                if let Some(err) = check_bt_error_msg(&val) {
                    notes.push(format!("{}={}", ep, err));
                    continue;
                }
                // 关键复核：确认宝塔规则列表中确实已删除该规则，避免接口假成功
                match is_rule_still_present(state, srv, bt_key, rule_id, clean_port, protocol).await
                {
                    Some(false) => {
                        return (true, format!("已在宝塔关闭放行 {}/{}", clean_port, protocol));
                    }
                    Some(true) => {
                        let resp_preview: String = val.to_string().chars().take(120).collect();
                        notes.push(format!("{} 返回 {} 但规则仍在列表中", ep, resp_preview));
                    }
                    None => {
                        return (true, format!("已在宝塔关闭放行 {}/{}", clean_port, protocol));
                    }
                }
            }
            Err(e) => {
                notes.push(format!("{}={}", ep, e));
            }
        }
    }

    (
        false,
        if notes.is_empty() {
            format!("未能关闭宝塔端口 {}", clean_port)
        } else {
            format!("关闭端口 {} 未生效：{}", clean_port, notes.join(" | "))
        },
    )
}

pub async fn close_bt_port(
    state: &AppState,
    server_id: i64,
    rule_id: &str,
    rule_ids: Option<Vec<String>>,
    port_spec: &str,
    protocol: &str,
    api_flavor: &str,
) -> Result<String, String> {
    let clean_port = validate_port_spec(port_spec)?;
    let srv = state
        .db
        .get_server(server_id)?
        .ok_or_else(|| "服务器节点不存在".to_string())?;
    let bt_port = parse_panel_url(&srv.bt_panel_url).ok().map(|(_, _, p)| p);
    if let Some(reason) = check_protected_port(&clean_port, srv.port, bt_port) {
        return Err(reason);
    }
    if !srv.bt_api_enabled || srv.bt_panel_url.trim().is_empty() {
        return Err("该节点尚未启用宝塔端口联动配置".to_string());
    }
    let bt_key = state
        .secrets
        .get_secret(&SecretStore::bt_api_key(server_id))
        .ok_or_else(|| "未保存宝塔 API 密钥".to_string())?;

    let mut target_ids: Vec<String> = rule_ids
        .unwrap_or_default()
        .into_iter()
        .filter(|s| !s.trim().is_empty())
        .collect();
    if target_ids.is_empty() && !rule_id.trim().is_empty() {
        target_ids.push(rule_id.trim().to_string());
    }
    if target_ids.is_empty() {
        target_ids.push(String::new());
    }

    // 拉取当前规则列表，用于匹配每条 rule_id 对应的原始 protocol，避免合并后的 tcp/udp 影响单条删除
    let current_rules = fetch_bt_firewall_rules(
        state,
        &srv,
        &srv.bt_panel_url,
        srv.bt_via_ssh_tunnel,
        &bt_key,
    )
    .await
    .map(|(_, r)| r)
    .unwrap_or_default();

    let mut ok_count = 0usize;
    let mut last_err = String::new();
    for tid in &target_ids {
        let matched = current_rules.iter().find(|r| !tid.is_empty() && &r.id == tid);
        let eff_proto = matched.map(|r| r.protocol.as_str()).unwrap_or(protocol);
        let eff_flavor = matched.map(|r| r.api_flavor.as_str()).unwrap_or(api_flavor);
        let (item_ok, item_msg) = remove_single_bt_rule(
            state,
            &srv,
            &bt_key,
            tid,
            &clean_port,
            eff_proto,
            eff_flavor,
            matched,
        )
        .await;
        if item_ok {
            ok_count += 1;
        } else {
            last_err = item_msg;
        }
    }

    let ok = ok_count > 0 && last_err.is_empty();
    let msg = if ok {
        format!("已在宝塔关闭端口 {} 的 {} 条放行规则", clean_port, ok_count)
    } else if ok_count > 0 {
        format!(
            "端口 {} 已关闭 {} 条规则，部分失败：{}",
            clean_port, ok_count, last_err
        )
    } else {
        last_err
    };

    let _ = state.db.insert_audit_log(&OpsAuditLog {
        id: 0,
        server_id: srv.id,
        server_name: srv.name,
        source: "ports".to_string(),
        command: format!("baota close {}/{} (ids={})", clean_port, protocol, target_ids.join(",")),
        exit_code: if ok { 0 } else { 1 },
        output_preview: msg.clone(),
        executed_at: Utc::now().timestamp(),
    });

    if ok {
        Ok(msg)
    } else {
        Err(msg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_bt_token_and_url_parse() {
        let tok = compute_bt_token("secret123", 1700000000);
        assert_eq!(tok.len(), 32);
        assert!(tok.chars().all(|c| c.is_ascii_hexdigit()));

        assert_eq!(
            parse_panel_url("https://127.0.0.1:8888/login").unwrap(),
            ("https".to_string(), "127.0.0.1".to_string(), 8888)
        );
        assert_eq!(
            parse_panel_url("http://10.0.0.5").unwrap(),
            ("http".to_string(), "10.0.0.5".to_string(), 8888)
        );
        assert!(parse_panel_url("ftp://127.0.0.1:8888").is_err());
    }

    #[test]
    fn test_port_validation_and_protection() {
        assert_eq!(validate_port_spec("8080").unwrap(), "8080");
        assert_eq!(validate_port_spec("8000-8010").unwrap(), "8000-8010");
        assert!(validate_port_spec("0").is_err());
        assert!(validate_port_spec("9000-8000").is_err());
        assert!(validate_port_spec("80;rm").is_err());

        assert!(check_protected_port("22", 22, Some(8888)).is_some());
        assert!(check_protected_port("8800-8900", 22, Some(8888)).is_some());
        assert!(check_protected_port("8080", 22, Some(8888)).is_none());
    }

    #[test]
    fn test_parse_ss_listening_and_merge() {
        let raw = r#"
Netid State  Recv-Q Send-Q Local Address:Port Peer Address:Port Process
tcp   LISTEN 0      511    0.0.0.0:80         0.0.0.0:*         users:(("nginx",pid=1024,fd=6))
tcp   LISTEN 0      128    127.0.0.1:3306     0.0.0.0:*         users:(("mysqld",pid=2048,fd=21))
tcp   LISTEN 0      128    127.0.0.53:53      0.0.0.0:*         users:(("systemd-resolve",pid=300,fd=1))
udp   UNCONN 0      0      127.0.0.53:53      *:*               users:(("systemd-resolve",pid=300,fd=2))
tcp   LISTEN 0      128    [::]:22            [::]:*            users:(("sshd",pid=512,fd=3))
udp   UNCONN 0      0      *:5353             *:*               users:(("avahi",pid=300,fd=12))
"#;
        let listening = parse_ss_listening_ports(raw);
        assert_eq!(listening.len(), 6);
        assert_eq!(listening[0].port, 80);
        assert_eq!(listening[0].process_name, "nginx");
        assert!(listening[0].is_public);
        assert!(!listening[1].is_public); // 127.0.0.1
        assert!(!listening[2].is_public); // 127.0.0.53

        let rules = vec![
            BaotaFirewallRule {
                id: "1".to_string(),
                port: "80".to_string(),
                protocol: "tcp".to_string(),
                strategy: "accept".to_string(),
                family: "ipv4".to_string(),
                address: "所有IP".to_string(),
                chain: "INPUT".to_string(),
                remark: "Web".to_string(),
                addtime: "".to_string(),
                api_flavor: "v2_safe".to_string(),
            },
            BaotaFirewallRule {
                id: "1b".to_string(),
                port: "80".to_string(),
                protocol: "tcp".to_string(),
                strategy: "accept".to_string(),
                family: "ipv6".to_string(),
                address: "所有IP".to_string(),
                chain: "INPUT".to_string(),
                remark: "Web".to_string(),
                addtime: "".to_string(),
                api_flavor: "v2_safe".to_string(),
            },
            BaotaFirewallRule {
                id: "2".to_string(),
                port: "22".to_string(),
                protocol: "tcp".to_string(),
                strategy: "accept".to_string(),
                family: "ipv4".to_string(),
                address: "所有IP".to_string(),
                chain: "INPUT".to_string(),
                remark: "SSH".to_string(),
                addtime: "".to_string(),
                api_flavor: "v2_safe".to_string(),
            },
            BaotaFirewallRule {
                id: "3a".to_string(),
                port: "6099".to_string(),
                protocol: "tcp".to_string(),
                strategy: "accept".to_string(),
                family: "ipv4".to_string(),
                address: "所有IP".to_string(),
                chain: "INPUT".to_string(),
                remark: "测试".to_string(),
                addtime: "".to_string(),
                api_flavor: "v2_safe".to_string(),
            },
            BaotaFirewallRule {
                id: "3b".to_string(),
                port: "6099".to_string(),
                protocol: "tcp".to_string(),
                strategy: "accept".to_string(),
                family: "ipv6".to_string(),
                address: "所有IP".to_string(),
                chain: "INPUT".to_string(),
                remark: "测试".to_string(),
                addtime: "".to_string(),
                api_flavor: "v2_safe".to_string(),
            },
        ];

        let merged = merge_ports_and_rules(listening, &rules, true, 22, Some(8888));
        // 验证同一端口绝无重复行
        let unique_ports: std::collections::HashSet<&str> =
            merged.iter().map(|i| i.port_spec.as_str()).collect();
        assert_eq!(unique_ports.len(), merged.len());

        let p80 = merged.iter().find(|i| i.port_spec == "80").unwrap();
        assert_eq!(p80.status, "listening_open");
        assert_eq!(p80.bt_rule_ids, vec!["1", "1b"]);
        assert_eq!(p80.families, vec!["ipv4", "ipv6"]);

        let p22 = merged.iter().find(|i| i.port_spec == "22").unwrap();
        assert_eq!(p22.status, "listening_open");
        assert!(p22.protected);

        let p3306 = merged.iter().find(|i| i.port_spec == "3306").unwrap();
        assert_eq!(p3306.status, "listening_local");

        // 53 TCP + 53 UDP 合并为 1 条 tcp/udp
        let p53 = merged.iter().find(|i| i.port_spec == "53").unwrap();
        assert_eq!(p53.status, "listening_local");
        assert_eq!(p53.protocol, "tcp/udp");

        let p5353 = merged.iter().find(|i| i.port_spec == "5353").unwrap();
        assert_eq!(p5353.status, "listening_closed");

        // 6099 IPv4 + IPv6 合并为 1 条 open_unused，携带 2 个规则 ID
        let p6099 = merged.iter().find(|i| i.port_spec == "6099").unwrap();
        assert_eq!(p6099.status, "open_unused");
        assert_eq!(p6099.bt_rule_ids, vec!["3a", "3b"]);
        assert_eq!(p6099.families, vec!["ipv4", "ipv6"]);
    }

    #[test]
    fn test_flexible_bt_rules_parsing() {
        let nested = serde_json::json!({
            "status": true,
            "data": {
                "data": [
                    {
                        "id": 101,
                        "Protocol": "tcp",
                        "Port": "8899 (ipv6)",
                        "Strategy": "allow",
                        "Brief": "测试备注",
                        "Address": "所有IP",
                        "Chain": "INPUT",
                        "addtime": "2026-11-17 15:31:30"
                    },
                    {
                        "id": 102,
                        "protocol": "tcp",
                        "ports": "26739",
                        "types": "accept",
                        "ps": "redis"
                    }
                ]
            }
        });
        let parsed = parse_bt_rules_flexible(&nested, "v2_api").unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].port, "8899");
        assert_eq!(parsed[0].family, "ipv6");
        assert_eq!(parsed[0].strategy, "accept");
        assert_eq!(parsed[0].remark, "测试备注");
        assert_eq!(parsed[1].port, "26739");
        assert_eq!(parsed[1].family, "ipv4");
        assert_eq!(parsed[1].remark, "redis");
        assert!(port_spec_covers("8899 (ipv6)", 8899));
    }

    #[test]
    fn test_error_chain_and_https_fallback_detection() {
        let io_err = std::io::Error::new(std::io::ErrorKind::ConnectionReset, "connection reset");
        assert!(format_error_chain(&io_err).contains("connection reset"));

        let v400 = serde_json::json!({ "_raw": "The plain HTTP request was sent to HTTPS port" });
        assert!(should_retry_opposite_scheme("http", 400, &v400));
        assert!(!should_retry_opposite_scheme("https", 400, &v400));
        assert!(!should_retry_opposite_scheme("http", 200, &v400));
    }

    #[test]
    fn test_v2_firewall_flavor_and_error_detection() {
        assert!(is_v2_firewall_flavor("v2_api"));
        assert!(is_v2_firewall_flavor("v2_safe"));
        assert!(is_v2_firewall_flavor("v2_table"));
        assert!(!is_v2_firewall_flavor("v1_classic"));

        assert_eq!(normalize_bt_rule_address("所有IP"), "");
        assert_eq!(normalize_bt_rule_address("all"), "");
        assert_eq!(normalize_bt_rule_address("10.0.0.1"), "10.0.0.1");

        assert!(check_bt_error_msg(&serde_json::json!({ "status": true })).is_none());
        assert!(check_bt_error_msg(&serde_json::json!({ "status": false, "msg": "失败" })).is_some());
        assert!(check_bt_error_msg(&serde_json::json!({ "status": -1, "msg": "参数错误" })).is_some());
        assert!(check_bt_error_msg(&serde_json::json!({ "_raw": "404 Not Found" })).is_some());
    }

    #[test]
    fn test_bt_safe_json_payloads() {
        let remove_json = build_bt_safe_remove_data_json("12", "", "tcp", "18666", "accept");
        assert!(remove_json.len() <= 256);
        let parsed_rm: Value = serde_json::from_str(&remove_json).unwrap();
        assert_eq!(parsed_rm.get("id").and_then(|v| v.as_i64()), Some(12));
        assert_eq!(parsed_rm.get("address").and_then(|v| v.as_str()), Some(""));
        assert_eq!(parsed_rm.get("protocol").and_then(|v| v.as_str()), Some("tcp"));
        assert_eq!(parsed_rm.get("ports").and_then(|v| v.as_str()), Some("18666"));
        assert_eq!(parsed_rm.get("types").and_then(|v| v.as_str()), Some("accept"));

        let long_remark = "测试超长备注".repeat(40);
        let create_json = build_bt_safe_create_data_json("tcp", "18666", &long_remark);
        assert!(create_json.len() <= 240);
        let parsed_cr: Value = serde_json::from_str(&create_json).unwrap();
        assert_eq!(parsed_cr.get("protocol").and_then(|v| v.as_str()), Some("tcp"));
        assert_eq!(parsed_cr.get("ports").and_then(|v| v.as_str()), Some("18666"));
        assert_eq!(parsed_cr.get("types").and_then(|v| v.as_str()), Some("accept"));
        assert_eq!(parsed_cr.get("choose").and_then(|v| v.as_str()), Some("all"));

        let list_json = build_bt_safe_list_data_json(1);
        let parsed_ls: Value = serde_json::from_str(&list_json).unwrap();
        assert_eq!(parsed_ls.get("p").and_then(|v| v.as_u64()), Some(1));
        assert_eq!(parsed_ls.get("limit").and_then(|v| v.as_u64()), Some(200));
        assert_eq!(parsed_ls.get("query").and_then(|v| v.as_str()), Some(""));
    }
}
