use std::net::{Ipv4Addr, Ipv6Addr};

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use url::Url;

use crate::models::ServerConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyScheme {
    Http,
    Socks5,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyEndpoint {
    pub scheme: ProxyScheme,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<String>,
    pub source_label: String,
}

impl ProxyEndpoint {
    pub fn display_addr(&self) -> String {
        let proto = match self.scheme {
            ProxyScheme::Http => "http",
            ProxyScheme::Socks5 => "socks5",
        };
        if self.host.contains(':') && !self.host.starts_with('[') {
            format!("{}://[{}]:{}", proto, self.host, self.port)
        } else {
            format!("{}://{}:{}", proto, self.host, self.port)
        }
    }

    fn socket_host(&self) -> &str {
        self.host.trim_start_matches('[').trim_end_matches(']')
    }
}

pub fn normalize_proxy_mode(raw: &str) -> &'static str {
    match raw.trim() {
        "system" => "system",
        "custom" => "custom",
        _ => "direct",
    }
}

pub fn validate_custom_proxy_url(raw: &str) -> Result<(), String> {
    parse_custom_proxy_url(raw, "", None).map(|_| ())
}

/// 解析用户填写的自定义代理地址（支持 http:// 与 socks5://，省略协议头时默认 http://）。
pub fn parse_custom_proxy_url(
    raw: &str,
    username: &str,
    password: Option<&str>,
) -> Result<ProxyEndpoint, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("自定义代理地址不能为空".to_string());
    }
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("http://{}", trimmed)
    };
    let parsed = Url::parse(&with_scheme)
        .map_err(|e| format!("代理地址格式无效（示例 http://127.0.0.1:7897）: {}", e))?;

    if parsed.password().is_some() {
        return Err(
            "代理地址中请勿直接内嵌密码，请填写到下方代理密码框中以加密保存".to_string(),
        );
    }

    let scheme = match parsed.scheme().to_ascii_lowercase().as_str() {
        "http" => ProxyScheme::Http,
        "socks5" | "socks5h" | "socks" => ProxyScheme::Socks5,
        other => {
            return Err(format!(
                "不支持的代理协议 \"{}\"，请使用 http:// 或 socks5://",
                other
            ))
        }
    };

    let host = parsed
        .host_str()
        .map(|h| h.trim_start_matches('[').trim_end_matches(']').trim())
        .filter(|h| !h.is_empty())
        .ok_or_else(|| "代理地址缺少主机名或 IP".to_string())?
        .to_string();

    let port = parsed
        .port()
        .filter(|&p| p > 0)
        .ok_or_else(|| "代理地址缺少端口号（例如 http://127.0.0.1:7897）".to_string())?;

    let final_user = if !username.trim().is_empty() {
        Some(username.trim().to_string())
    } else if !parsed.username().is_empty() {
        Some(parsed.username().to_string())
    } else {
        None
    };

    let final_pass = password.filter(|p| !p.is_empty()).map(str::to_string);

    Ok(ProxyEndpoint {
        scheme,
        host,
        port,
        username: final_user,
        password: final_pass,
        source_label: "自定义代理".to_string(),
    })
}

fn parse_lenient_proxy_entry(raw: &str, default_scheme: ProxyScheme, source_label: &str) -> Option<ProxyEndpoint> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        let prefix = match default_scheme {
            ProxyScheme::Http => "http",
            ProxyScheme::Socks5 => "socks5",
        };
        format!("{}://{}", prefix, trimmed)
    };
    let parsed = Url::parse(&with_scheme).ok()?;
    let scheme = match parsed.scheme().to_ascii_lowercase().as_str() {
        "http" | "https" => ProxyScheme::Http,
        "socks" | "socks4" | "socks5" | "socks5h" => ProxyScheme::Socks5,
        _ => return None,
    };
    let host = parsed
        .host_str()
        .map(|h| h.trim_start_matches('[').trim_end_matches(']').trim())
        .filter(|h| !h.is_empty())?
        .to_string();
    let port = parsed.port().filter(|&p| p > 0)?;
    let username = (!parsed.username().is_empty()).then(|| parsed.username().to_string());
    let password = parsed.password().filter(|p| !p.is_empty()).map(str::to_string);
    Some(ProxyEndpoint {
        scheme,
        host,
        port,
        username,
        password,
        source_label: source_label.to_string(),
    })
}

/// 解析 Windows `ProxyServer` 字符串（支持单一地址及 `http=...;https=...;socks=...` 分协议格式）。
pub fn parse_proxy_server_str(raw: &str) -> Option<ProxyEndpoint> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if !trimmed.contains('=') {
        return parse_lenient_proxy_entry(trimmed, ProxyScheme::Http, "Windows 系统代理");
    }

    let mut http_ep: Option<ProxyEndpoint> = None;
    let mut https_ep: Option<ProxyEndpoint> = None;
    let mut socks_ep: Option<ProxyEndpoint> = None;

    for part in trimmed.split(';') {
        let item = part.trim();
        let Some((k, v)) = item.split_once('=') else {
            continue;
        };
        let key = k.trim().to_ascii_lowercase();
        let val = v.trim();
        match key.as_str() {
            "socks" | "socks5" => {
                if socks_ep.is_none() {
                    socks_ep = parse_lenient_proxy_entry(val, ProxyScheme::Socks5, "Windows 系统代理");
                }
            }
            "https" => {
                if https_ep.is_none() {
                    https_ep = parse_lenient_proxy_entry(val, ProxyScheme::Http, "Windows 系统代理");
                }
            }
            "http" => {
                if http_ep.is_none() {
                    http_ep = parse_lenient_proxy_entry(val, ProxyScheme::Http, "Windows 系统代理");
                }
            }
            _ => {}
        }
    }

    socks_ep.or(https_ep).or(http_ep)
}

fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_p, mut star_t) = (None, 0usize);

    while ti < t.len() {
        if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_p = Some(pi);
            star_t = ti;
            pi += 1;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// 判断目标主机是否命中代理绕过列表（Windows `ProxyOverride` 与 `NO_PROXY`）。
pub fn should_bypass(target_host: &str, override_list: &str) -> bool {
    let host = target_host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase();
    if host.is_empty() {
        return true;
    }
    if host == "localhost" || host == "127.0.0.1" || host == "::1" {
        return true;
    }

    for raw_pat in override_list.split(|c| c == ';' || c == ',') {
        let pat = raw_pat.trim().to_ascii_lowercase();
        if pat.is_empty() {
            continue;
        }
        if pat == "<local>" {
            if !host.contains('.') {
                return true;
            }
            continue;
        }
        if pat == "*" {
            return true;
        }
        // 去掉模式中的可选端口后缀（如 192.168.1.*:8080 -> 192.168.1.*）
        let pat_host = if let Some(idx) = pat.rfind(':') {
            let after = &pat[idx + 1..];
            if !pat.starts_with('[') && !after.is_empty() && after.chars().all(|c| c.is_ascii_digit())
            {
                &pat[..idx]
            } else {
                pat.as_str()
            }
        } else {
            pat.as_str()
        };
        let pat_clean = pat_host.trim_start_matches('.').trim_start_matches('[').trim_end_matches(']');
        if pat_clean.contains('*') {
            if wildcard_match(pat_clean, &host) {
                return true;
            }
        } else if host == pat_clean {
            return true;
        } else if pat_host.starts_with('.') && host.ends_with(pat_host) {
            return true;
        }
    }
    false
}

#[cfg(windows)]
fn read_windows_system_proxy() -> Option<(String, String)> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let key = hkcu
        .open_subkey("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings")
        .ok()?;
    let enabled: u32 = key.get_value("ProxyEnable").unwrap_or(0);
    if enabled != 1 {
        return None;
    }
    let server: String = key.get_value("ProxyServer").unwrap_or_default();
    if server.trim().is_empty() {
        return None;
    }
    let override_list: String = key.get_value("ProxyOverride").unwrap_or_default();
    Some((server, override_list))
}

#[cfg(not(windows))]
fn read_windows_system_proxy() -> Option<(String, String)> {
    None
}

fn detect_env_proxy(target_host: &str) -> Option<ProxyEndpoint> {
    let no_proxy = std::env::var("NO_PROXY")
        .or_else(|_| std::env::var("no_proxy"))
        .unwrap_or_default();
    if should_bypass(target_host, &no_proxy) {
        return None;
    }

    for var in [
        "ALL_PROXY",
        "all_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
    ] {
        if let Ok(val) = std::env::var(var) {
            if let Some(ep) = parse_lenient_proxy_entry(
                &val,
                ProxyScheme::Http,
                &format!("环境变量 {}", var),
            ) {
                return Some(ep);
            }
        }
    }
    None
}

/// 探测当前生效的系统代理（Windows 注册表优先，其次环境变量）。
pub fn detect_system_proxy(target_host: &str) -> Option<ProxyEndpoint> {
    if let Some((server, override_list)) = read_windows_system_proxy() {
        if should_bypass(target_host, &override_list) {
            return None;
        }
        if let Some(ep) = parse_proxy_server_str(&server) {
            return Some(ep);
        }
    }
    detect_env_proxy(target_host)
}

/// 返回当前激活的系统代理描述字符串（供直连超时提示诊断用）。
pub fn describe_active_system_proxy() -> Option<String> {
    if let Some((server, _)) = read_windows_system_proxy() {
        if let Some(ep) = parse_proxy_server_str(&server) {
            return Some(ep.display_addr());
        }
    }
    for var in [
        "ALL_PROXY",
        "all_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
    ] {
        if let Ok(val) = std::env::var(var) {
            if let Some(ep) = parse_lenient_proxy_entry(&val, ProxyScheme::Http, var) {
                return Some(ep.display_addr());
            }
        }
    }
    None
}

/// 统一根据节点代理策略建立到达 SSH 目标端口的 TCP 流。
pub async fn connect_tcp_stream(
    server: &ServerConfig,
    proxy_password: Option<&str>,
) -> Result<(TcpStream, Option<String>), String> {
    let mode = normalize_proxy_mode(&server.proxy_mode);
    match mode {
        "custom" => {
            let ep =
                parse_custom_proxy_url(&server.proxy_url, &server.proxy_username, proxy_password)?;
            let desc = ep.display_addr();
            let stream = connect_via_endpoint(&ep, &server.host, server.port).await?;
            Ok((stream, Some(desc)))
        }
        "system" => {
            if let Some(ep) = detect_system_proxy(&server.host) {
                let desc = ep.display_addr();
                let stream = connect_via_endpoint(&ep, &server.host, server.port).await?;
                Ok((stream, Some(desc)))
            } else {
                let stream = TcpStream::connect((server.host.as_str(), server.port))
                    .await
                    .map_err(|e| format!("直连 {}:{} 失败: {}", server.host, server.port, e))?;
                Ok((stream, None))
            }
        }
        _ => {
            let stream = TcpStream::connect((server.host.as_str(), server.port))
                .await
                .map_err(|e| format!("SSH 连接失败: {}", e))?;
            Ok((stream, None))
        }
    }
}

async fn connect_via_endpoint(
    proxy: &ProxyEndpoint,
    target_host: &str,
    target_port: u16,
) -> Result<TcpStream, String> {
    match proxy.scheme {
        ProxyScheme::Http => connect_via_http_proxy(proxy, target_host, target_port).await,
        ProxyScheme::Socks5 => connect_via_socks5_proxy(proxy, target_host, target_port).await,
    }
}

fn format_authority(host: &str, port: u16) -> String {
    let clean = host.trim().trim_start_matches('[').trim_end_matches(']');
    if clean.contains(':') {
        format!("[{}]:{}", clean, port)
    } else {
        format!("{}:{}", clean, port)
    }
}

/// 通过 HTTP CONNECT 隧道建连。严格逐字节读到 `\r\n\r\n`，避免预读吞掉服务端先发的 SSH Banner。
pub async fn connect_via_http_proxy(
    proxy: &ProxyEndpoint,
    target_host: &str,
    target_port: u16,
) -> Result<TcpStream, String> {
    let mut stream = TcpStream::connect((proxy.socket_host(), proxy.port))
        .await
        .map_err(|e| {
            format!(
                "连接{} ({}) 失败: {}",
                proxy.source_label,
                proxy.display_addr(),
                e
            )
        })?;

    let authority = format_authority(target_host, target_port);
    let mut req = format!(
        "CONNECT {0} HTTP/1.1\r\nHost: {0}\r\nProxy-Connection: keep-alive\r\n",
        authority
    );
    if let Some(ref user) = proxy.username {
        let pass = proxy.password.as_deref().unwrap_or("");
        let token = B64.encode(format!("{}:{}", user, pass).as_bytes());
        req.push_str(&format!("Proxy-Authorization: Basic {}\r\n", token));
    }
    req.push_str("\r\n");

    stream
        .write_all(req.as_bytes())
        .await
        .map_err(|e| format!("向代理 {} 发送 CONNECT 请求失败: {}", proxy.display_addr(), e))?;
    stream
        .flush()
        .await
        .map_err(|e| format!("刷新代理 {} 请求失败: {}", proxy.display_addr(), e))?;

    let mut header_buf = Vec::with_capacity(256);
    let mut byte = [0u8; 1];
    loop {
        if header_buf.len() >= 8192 {
            return Err(format!("代理 {} 返回响应头过长", proxy.display_addr()));
        }
        let n = stream
            .read(&mut byte)
            .await
            .map_err(|e| format!("读取代理 {} 响应失败: {}", proxy.display_addr(), e))?;
        if n == 0 {
            return Err(format!("代理 {} 在握手完成前关闭了连接", proxy.display_addr()));
        }
        header_buf.push(byte[0]);
        if header_buf.ends_with(b"\r\n\r\n") {
            break;
        }
    }

    let resp_text = String::from_utf8_lossy(&header_buf);
    let status_line = resp_text.lines().next().unwrap_or("").trim();
    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| {
            format!(
                "代理 {} 返回了无法解析的响应: {}",
                proxy.display_addr(),
                status_line
            )
        })?;

    if !(200..300).contains(&status_code) {
        if status_code == 407 {
            return Err(format!(
                "代理 {} 认证失败 (HTTP 407)：请检查代理用户名和密码",
                proxy.display_addr()
            ));
        }
        return Err(format!(
            "代理 {} 拒绝连接到 {} ({})",
            proxy.display_addr(),
            authority,
            status_line
        ));
    }

    Ok(stream)
}

/// 通过 SOCKS5（RFC 1928 / RFC 1929）建立到达目标主机端口的隧道。
pub async fn connect_via_socks5_proxy(
    proxy: &ProxyEndpoint,
    target_host: &str,
    target_port: u16,
) -> Result<TcpStream, String> {
    let mut stream = TcpStream::connect((proxy.socket_host(), proxy.port))
        .await
        .map_err(|e| {
            format!(
                "连接{} ({}) 失败: {}",
                proxy.source_label,
                proxy.display_addr(),
                e
            )
        })?;

    // 1. 认证方法协商
    let has_user = proxy.username.as_deref().is_some_and(|u| !u.is_empty());
    if has_user {
        stream
            .write_all(&[0x05, 0x02, 0x00, 0x02])
            .await
            .map_err(|e| format!("SOCKS5 {} 协商发送失败: {}", proxy.display_addr(), e))?;
    } else {
        stream
            .write_all(&[0x05, 0x01, 0x00])
            .await
            .map_err(|e| format!("SOCKS5 {} 协商发送失败: {}", proxy.display_addr(), e))?;
    }

    let mut method_resp = [0u8; 2];
    stream
        .read_exact(&mut method_resp)
        .await
        .map_err(|e| format!("读取 SOCKS5 {} 协商响应失败: {}", proxy.display_addr(), e))?;
    if method_resp[0] != 0x05 {
        return Err(format!(
            "代理 {} 返回了非 SOCKS5 协议版本 ({})",
            proxy.display_addr(),
            method_resp[0]
        ));
    }

    match method_resp[1] {
        0x00 => {}
        0x02 => {
            let user = proxy.username.as_deref().unwrap_or("");
            let pass = proxy.password.as_deref().unwrap_or("");
            let ub = user.as_bytes();
            let pb = pass.as_bytes();
            if ub.len() > 255 || pb.len() > 255 {
                return Err("SOCKS5 代理用户名或密码长度超过 255 字节".to_string());
            }
            let mut auth_pkt = Vec::with_capacity(3 + ub.len() + pb.len());
            auth_pkt.push(0x01);
            auth_pkt.push(ub.len() as u8);
            auth_pkt.extend_from_slice(ub);
            auth_pkt.push(pb.len() as u8);
            auth_pkt.extend_from_slice(pb);
            stream
                .write_all(&auth_pkt)
                .await
                .map_err(|e| format!("发送 SOCKS5 {} 认证信息失败: {}", proxy.display_addr(), e))?;
            let mut auth_resp = [0u8; 2];
            stream
                .read_exact(&mut auth_resp)
                .await
                .map_err(|e| format!("读取 SOCKS5 {} 认证结果失败: {}", proxy.display_addr(), e))?;
            if auth_resp[1] != 0x00 {
                return Err(format!(
                    "SOCKS5 代理 {} 用户名或密码认证失败",
                    proxy.display_addr()
                ));
            }
        }
        0xFF => {
            return Err(format!(
                "SOCKS5 代理 {} 不支持当前认证方式（可能需要配置用户名密码）",
                proxy.display_addr()
            ));
        }
        other => {
            return Err(format!(
                "SOCKS5 代理 {} 返回了未知认证方式 (0x{:02x})",
                proxy.display_addr(),
                other
            ));
        }
    }

    // 2. 发送 CONNECT 请求
    let clean_host = target_host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']');
    let mut req = Vec::with_capacity(10 + clean_host.len());
    req.push(0x05); // VER
    req.push(0x01); // CMD = CONNECT
    req.push(0x00); // RSV

    if let Ok(ip4) = clean_host.parse::<Ipv4Addr>() {
        req.push(0x01);
        req.extend_from_slice(&ip4.octets());
    } else if let Ok(ip6) = clean_host.parse::<Ipv6Addr>() {
        req.push(0x04);
        req.extend_from_slice(&ip6.octets());
    } else {
        let host_bytes = clean_host.as_bytes();
        if host_bytes.is_empty() || host_bytes.len() > 255 {
            return Err("目标主机名长度无效".to_string());
        }
        req.push(0x03);
        req.push(host_bytes.len() as u8);
        req.extend_from_slice(host_bytes);
    }
    req.extend_from_slice(&target_port.to_be_bytes());

    stream
        .write_all(&req)
        .await
        .map_err(|e| format!("发送 SOCKS5 {} CONNECT 请求失败: {}", proxy.display_addr(), e))?;

    // 3. 读取 CONNECT 响应头（精确消费掉 BIND_ADDR + BIND_PORT，不留残余字节）
    let mut head = [0u8; 4];
    stream
        .read_exact(&mut head)
        .await
        .map_err(|e| format!("读取 SOCKS5 {} 连接响应失败: {}", proxy.display_addr(), e))?;
    if head[0] != 0x05 {
        return Err(format!("SOCKS5 {} 响应版本异常", proxy.display_addr()));
    }
    if head[1] != 0x00 {
        let reason = match head[1] {
            0x01 => "代理服务器内部错误",
            0x02 => "代理规则禁止连接",
            0x03 => "网络不可达",
            0x04 => "目标主机不可达",
            0x05 => "目标端口拒绝连接",
            0x06 => "TTL 超时",
            0x07 => "不支持的命令",
            0x08 => "不支持的地址类型",
            _ => "未知错误",
        };
        return Err(format!(
            "SOCKS5 代理 {} 连接 {}:{} 失败: {} (code={})",
            proxy.display_addr(),
            clean_host,
            target_port,
            reason,
            head[1]
        ));
    }

    match head[3] {
        0x01 => {
            let mut rest = [0u8; 6];
            stream
                .read_exact(&mut rest)
                .await
                .map_err(|e| format!("读取 SOCKS5 IPv4 绑定地址失败: {}", e))?;
        }
        0x04 => {
            let mut rest = [0u8; 18];
            stream
                .read_exact(&mut rest)
                .await
                .map_err(|e| format!("读取 SOCKS5 IPv6 绑定地址失败: {}", e))?;
        }
        0x03 => {
            let mut len_buf = [0u8; 1];
            stream
                .read_exact(&mut len_buf)
                .await
                .map_err(|e| format!("读取 SOCKS5 域名长度失败: {}", e))?;
            let mut rest = vec![0u8; len_buf[0] as usize + 2];
            stream
                .read_exact(&mut rest)
                .await
                .map_err(|e| format!("读取 SOCKS5 域名绑定地址失败: {}", e))?;
        }
        other => {
            return Err(format!("SOCKS5 代理返回了未知地址类型 (0x{:02x})", other));
        }
    }

    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[test]
    fn test_parse_proxy_server_str() {
        let ep = parse_proxy_server_str("127.0.0.1:7897").unwrap();
        assert_eq!(ep.scheme, ProxyScheme::Http);
        assert_eq!(ep.host, "127.0.0.1");
        assert_eq!(ep.port, 7897);

        let ep2 = parse_proxy_server_str("http=127.0.0.1:7897;https=127.0.0.1:7898;socks=127.0.0.1:7899").unwrap();
        assert_eq!(ep2.scheme, ProxyScheme::Socks5);
        assert_eq!(ep2.port, 7899);

        let ep3 = parse_proxy_server_str("http=127.0.0.1:7897;https=127.0.0.1:7898").unwrap();
        assert_eq!(ep3.scheme, ProxyScheme::Http);
        assert_eq!(ep3.port, 7898);

        assert!(parse_proxy_server_str("").is_none());
    }

    #[test]
    fn test_should_bypass() {
        let list = "localhost;127.*;10.*;*.corp.local;<local>";
        assert!(should_bypass("127.0.0.1", list));
        assert!(should_bypass("localhost", list));
        assert!(should_bypass("myserver", list)); // <local>
        assert!(should_bypass("10.20.30.40", list));
        assert!(should_bypass("db.corp.local", list));
        assert!(!should_bypass("173.254.247.68", list));
        assert!(!should_bypass("example.com", list));
    }

    #[test]
    fn test_parse_custom_proxy_url() {
        let ep = parse_custom_proxy_url("127.0.0.1:7897", "", None).unwrap();
        assert_eq!(ep.scheme, ProxyScheme::Http);
        assert_eq!(ep.host, "127.0.0.1");
        assert_eq!(ep.port, 7897);

        let ep2 = parse_custom_proxy_url("socks5://127.0.0.1:1080", "alice", Some("secret")).unwrap();
        assert_eq!(ep2.scheme, ProxyScheme::Socks5);
        assert_eq!(ep2.username.as_deref(), Some("alice"));
        assert_eq!(ep2.password.as_deref(), Some("secret"));

        let err = parse_custom_proxy_url("http://user:pass@127.0.0.1:7897", "", None).unwrap_err();
        assert!(err.contains("内嵌密码"));
    }

    #[tokio::test]
    async fn test_http_connect_preserves_banner_and_handles_407() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let srv = tokio::spawn(async move {
            // 1. 第一次连接返回 200 并立即发送模拟 SSH Banner
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 512];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(req.starts_with("CONNECT 173.254.247.68:22 HTTP/1.1"));
            sock.write_all(b"HTTP/1.1 200 Connection established\r\n\r\nSSH-2.0-Test\r\n")
                .await
                .unwrap();
            drop(sock);

            // 2. 第二次连接模拟 407
            let (mut sock2, _) = listener.accept().await.unwrap();
            let _ = sock2.read(&mut buf).await.unwrap();
            sock2
                .write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n")
                .await
                .unwrap();
        });

        let ep = ProxyEndpoint {
            scheme: ProxyScheme::Http,
            host: addr.ip().to_string(),
            port: addr.port(),
            username: None,
            password: None,
            source_label: "测试代理".to_string(),
        };
        let mut client_stream = connect_via_http_proxy(&ep, "173.254.247.68", 22)
            .await
            .unwrap();
        let mut banner = [0u8; 14];
        client_stream.read_exact(&mut banner).await.unwrap();
        assert_eq!(&banner, b"SSH-2.0-Test\r\n");

        let err = connect_via_http_proxy(&ep, "173.254.247.68", 22)
            .await
            .unwrap_err();
        assert!(err.contains("407"));

        srv.await.unwrap();
    }

    #[tokio::test]
    async fn test_socks5_connect_auth_and_banner() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let srv = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            // 1. 协商
            let mut neg = [0u8; 4];
            sock.read_exact(&mut neg).await.unwrap();
            assert_eq!(neg, [0x05, 0x02, 0x00, 0x02]);
            sock.write_all(&[0x05, 0x02]).await.unwrap();

            // 2. 账密认证
            let mut auth_head = [0u8; 2];
            sock.read_exact(&mut auth_head).await.unwrap();
            assert_eq!(auth_head[0], 0x01);
            let mut uname = vec![0u8; auth_head[1] as usize];
            sock.read_exact(&mut uname).await.unwrap();
            let mut plen = [0u8; 1];
            sock.read_exact(&mut plen).await.unwrap();
            let mut pass = vec![0u8; plen[0] as usize];
            sock.read_exact(&mut pass).await.unwrap();
            assert_eq!(uname, b"ops");
            assert_eq!(pass, b"pw123");
            sock.write_all(&[0x01, 0x00]).await.unwrap();

            // 3. CONNECT (IPv4 173.254.247.68:22 -> 4 + 4 + 2 = 10 字节)
            let mut req = [0u8; 10];
            sock.read_exact(&mut req).await.unwrap();
            assert_eq!(&req[..4], &[0x05, 0x01, 0x00, 0x01]);
            assert_eq!(&req[4..8], &[173, 254, 247, 68]);
            assert_eq!(u16::from_be_bytes([req[8], req[9]]), 22);

            // 返回成功并紧跟 SSH Banner
            let mut resp = vec![0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0];
            resp.extend_from_slice(b"SSH-2.0-Socks5\r\n");
            sock.write_all(&resp).await.unwrap();
        });

        let ep = ProxyEndpoint {
            scheme: ProxyScheme::Socks5,
            host: addr.ip().to_string(),
            port: addr.port(),
            username: Some("ops".to_string()),
            password: Some("pw123".to_string()),
            source_label: "测试代理".to_string(),
        };
        let mut client_stream = connect_via_socks5_proxy(&ep, "173.254.247.68", 22)
            .await
            .unwrap();
        let mut banner = [0u8; 16];
        client_stream.read_exact(&mut banner).await.unwrap();
        assert_eq!(&banner, b"SSH-2.0-Socks5\r\n");

        srv.await.unwrap();
    }
}
