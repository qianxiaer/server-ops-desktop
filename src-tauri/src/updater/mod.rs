//! 免令牌更新引擎（GitHub Releases 单源）：
//! - 主源 https://github.com/qianxiaer/server-ops-desktop/releases/latest/download/latest.json
//! - 本项目无老客户端包袱，只接 GitHub 单源；`UpdateSource` 枚举保留为兜底扩展点，
//!   日后要加第二源时新增变体并在 `check_for_updates` 里按版本取高者即可，
//!   资产与校验清单必须同源、同 Tag，禁止跨源拼接。
//! - 严格 HTTPS / Host / 端口 / 路径与每一跳重定向白名单；资产 URL 必须绑定目标 Tag 与文件名
//! - 严格数值 SemVer（3/4 段）只升不降
//! - 流式下载限额 + SHA256SUMS.txt 强制校验 + Windows PE / VS_FIXEDFILEINFO 校验
//! - Windows 同目录原子换名热替换 + --wait-pid 协作退出与残留清理
//! - 后端下载会话制 apply：前端只回传 session_id，路径/版本/摘要全取后端会话
//!
//! 模式复用 lite-office（qianxiaer/lite-office main 721c28b 的 updater）。

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, State};

/// 便携版资产名（发版 workflow 把构建出的 exe 复制为此名上传）。
pub const PORTABLE_ASSET_NAME: &str = "server-ops-desktop.exe";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateAssetInfo {
    pub name: String,
    pub size: u64,
    #[serde(default)]
    pub sha256: Option<String>,
    pub download_url: String,
    /// "portable_exe" | "installer"
    pub kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub latest_version: String,
    pub tag_name: String,
    pub release_name: String,
    pub notes: String,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub html_url: Option<String>,
    pub has_update: bool,
    pub can_hot_swap: bool,
    #[serde(default)]
    pub writable_reason: Option<String>,
    #[serde(default)]
    pub preferred_asset: Option<UpdateAssetInfo>,
    #[serde(default)]
    pub fallback_installer: Option<UpdateAssetInfo>,
    #[serde(default)]
    pub sha256sums_url: Option<String>,
    pub is_dev_build: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadUpdateRequest {
    pub target_version: String,
    pub asset_name: String,
    pub asset_kind: String,
    pub download_url: String,
    #[serde(default)]
    pub expected_sha256: Option<String>,
    pub sha256sums_url: String,
    pub expected_size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProgressEvent {
    /// "fetching_sums" | "downloading" | "verifying" | "ready"
    pub stage: String,
    pub downloaded: u64,
    pub total: u64,
    pub percent: f64,
    pub speed_bps: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadedUpdateInfo {
    pub session_id: String,
    pub target_version: String,
    pub asset_name: String,
    pub asset_kind: String,
    pub sha256: String,
    pub size: u64,
}

/// apply 只认后端下载会话，前端只回传会话 ID。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyUpdateRequest {
    pub session_id: String,
}

pub const GITHUB_HOST: &str = "github.com";
pub const GITHUB_DL_PREFIX: &str = "/qianxiaer/server-ops-desktop/releases/download/";
pub const GITHUB_LATEST_PREFIX: &str = "/qianxiaer/server-ops-desktop/releases/latest/download/";
pub const GITHUB_HTML_PREFIX: &str = "/qianxiaer/server-ops-desktop/releases/tag/";
/// GitHub Release 资产下载会 302 到带签名的资产域名，仅重定向跳允许这两个主机。
pub const GITHUB_ASSET_HOSTS: [&str; 2] = [
    "release-assets.githubusercontent.com",
    "objects.githubusercontent.com",
];
pub const UPDATE_LATEST_URL: &str =
    "https://github.com/qianxiaer/server-ops-desktop/releases/latest/download/latest.json";

/// 更新来源。当前只有 GitHub 单源；枚举保留为兜底扩展点——
/// 日后加第二源时新增变体并补齐 host/dl_prefix/html_prefix，
/// 资产与校验清单必须同源、同 Tag，禁止跨源拼接。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateSource {
    GitHub,
}

impl UpdateSource {
    pub fn host(self) -> &'static str {
        match self {
            UpdateSource::GitHub => GITHUB_HOST,
        }
    }
    pub fn dl_prefix(self) -> &'static str {
        match self {
            UpdateSource::GitHub => GITHUB_DL_PREFIX,
        }
    }
    pub fn html_prefix(self) -> &'static str {
        match self {
            UpdateSource::GitHub => GITHUB_HTML_PREFIX,
        }
    }
}

const MAX_MANIFEST_BYTES: u64 = 1024 * 1024; // 1 MiB
const MAX_SHA256SUMS_BYTES: u64 = 64 * 1024; // 64 KiB
const MAX_UPDATE_ASSET_BYTES: u64 = 128 * 1024 * 1024; // 128 MiB
const MAX_REDIRECTS: usize = 5;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const DOWNLOAD_CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const DOWNLOAD_READ_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_DOWNLOAD_RETRIES: usize = 2;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
const UPDATE_TMP_PREFIX: &str = ".server-ops-update-";

struct StagedFileGuard {
    path: PathBuf,
    armed: bool,
}

impl StagedFileGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for StagedFileGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// 后端下载会话：下载校验通过后由后端持有暂存路径/目标版本/摘要，
/// 前端 apply 时只回传会话 ID，不再传路径与哈希，避免前端被篡改时替换任意文件。
#[derive(Debug, Clone)]
struct StagedSession {
    id: String,
    staged_path: PathBuf,
    target_version: ParsedVersion,
    asset_name: String,
    asset_kind: String,
    sha256: String,
    size: u64,
}

/// 全局下载互斥、协作取消与已暂存下载会话状态。
#[derive(Default)]
pub struct UpdaterState {
    downloading: AtomicBool,
    cancel_flag: AtomicBool,
    session: Mutex<Option<StagedSession>>,
    session_counter: AtomicU64,
}

fn new_session_id(counter: u64) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut hasher = Sha256::new();
    hasher.update(nanos.to_le_bytes());
    hasher.update(std::process::id().to_le_bytes());
    hasher.update(counter.to_le_bytes());
    format!("{:x}", hasher.finalize())[..32].to_string()
}

struct DownloadingGuard<'a>(&'a AtomicBool);
impl Drop for DownloadingGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// 兼容 3 段（X.Y.Z）与 4 段（X.Y.Z.W）纯数字版本号，严格禁止预发布后缀与非数字字符。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ParsedVersion(pub u64, pub u64, pub u64, pub u64);

impl ParsedVersion {
    pub fn parse_plain(raw: &str) -> Result<Self, String> {
        let s = raw.trim();
        if s.is_empty() {
            return Err("版本号为空".to_string());
        }
        let parts: Vec<&str> = s.split('.').collect();
        if parts.len() != 3 && parts.len() != 4 {
            return Err(format!("版本号格式无效（仅支持 3 或 4 段数字）: {}", s));
        }
        let mut nums = [0u64; 4];
        for (i, part) in parts.iter().enumerate() {
            if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
                return Err(format!("版本号包含非法字符: {}", s));
            }
            nums[i] = part
                .parse::<u64>()
                .map_err(|_| format!("版本号数值溢出: {}", s))?;
        }
        Ok(Self(nums[0], nums[1], nums[2], nums[3]))
    }

    pub fn parse_tag(raw: &str) -> Result<Self, String> {
        let s = raw.trim();
        let plain = s.strip_prefix('v').unwrap_or(s);
        Self::parse_plain(plain)
    }

    pub fn canonical_string(self) -> String {
        if self.3 == 0 {
            format!("{}.{}.{}", self.0, self.1, self.2)
        } else {
            format!("{}.{}.{}.{}", self.0, self.1, self.2, self.3)
        }
    }
}

#[derive(Debug, Deserialize)]
struct ReleaseManifest {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<ManifestAsset>,
}

#[derive(Debug, Deserialize)]
struct ManifestAsset {
    name: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    sha256: Option<String>,
    browser_download_url: String,
}

fn percent_decode_once(input: &str) -> Result<String, String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err("URL 包含不完整的百分号编码".to_string());
            }
            let hi = (bytes[i + 1] as char)
                .to_digit(16)
                .ok_or_else(|| "URL 包含非法百分号编码".to_string())?;
            let lo = (bytes[i + 2] as char)
                .to_digit(16)
                .ok_or_else(|| "URL 包含非法百分号编码".to_string())?;
            out.push(((hi << 4) | lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| "URL 解码后不是有效 UTF-8".to_string())
}

/// 严格 URL 白名单校验（初始请求 URL）：
/// - 仅允许 https、443 端口、无 userinfo、无查询参数/锚点
/// - 主机必须与来源一致（github.com）
/// - 路径及解码后路径以该来源的 allowed_prefix 开头，无 `..`、`.`、`\`、NUL 及编码斜杠/点穿越
pub fn validate_update_url(
    raw: &str,
    source: UpdateSource,
    allowed_prefix: &str,
) -> Result<url::Url, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("更新 URL 为空".to_string());
    }
    if trimmed
        .bytes()
        .any(|b| b == 0 || b == b'\\' || b < 0x20 || b == 0x7f)
    {
        return Err("更新 URL 包含非法字符".to_string());
    }
    // url 库会把 .. 规范化掉，须在解析前对原始串拦截穿越段
    if trimmed.contains("/../") || trimmed.ends_with("/..") || trimmed.contains("/./") {
        return Err("更新 URL 不允许路径穿越".to_string());
    }
    let parsed = url::Url::parse(trimmed).map_err(|e| format!("更新 URL 解析失败: {}", e))?;
    if parsed.scheme() != "https" {
        return Err("仅允许 HTTPS 更新地址".to_string());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("更新 URL 不允许包含认证信息".to_string());
    }
    if parsed.host_str() != Some(source.host()) {
        return Err(format!("更新地址主机不在白名单内: {:?}", parsed.host_str()));
    }
    if parsed.port_or_known_default() != Some(443) {
        return Err("更新地址仅允许 443 端口".to_string());
    }
    if let Some(p) = parsed.port() {
        if p != 443 {
            return Err("更新地址仅允许 443 端口".to_string());
        }
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err("更新 URL 不允许包含查询参数或锚点".to_string());
    }

    let raw_path = parsed.path();
    let lower_path = raw_path.to_ascii_lowercase();
    for forbidden in ["%2e", "%2f", "%5c", "%00"] {
        if lower_path.contains(forbidden) {
            return Err("更新 URL 路径包含禁止的编码序列".to_string());
        }
    }
    if !raw_path.starts_with(allowed_prefix) {
        return Err(format!("更新 URL 路径超出允许范围: {}", raw_path));
    }

    let decoded = percent_decode_once(raw_path)?;
    if decoded.contains('\0') || decoded.contains('\\') || !decoded.starts_with(allowed_prefix) {
        return Err("更新 URL 解码后路径不合法".to_string());
    }
    if decoded.contains('%') {
        let double_lower = decoded.to_ascii_lowercase();
        for forbidden in ["%2e", "%2f", "%5c", "%00"] {
            if double_lower.contains(forbidden) {
                return Err("更新 URL 包含双重编码穿越序列".to_string());
            }
        }
    }
    for seg in decoded.split('/') {
        if seg == ".." || seg == "." {
            return Err("更新 URL 不允许路径穿越".to_string());
        }
    }
    if let Some(segs) = parsed.path_segments() {
        for seg in segs {
            if seg == ".." || seg == "." {
                return Err("更新 URL 不允许路径穿越".to_string());
            }
        }
    }

    Ok(parsed)
}

/// 校验资产/清单 URL 精确绑定 `<prefix><tag>/<filename>`，防止拿旧 Tag 的
/// 安装包+旧 SHA256SUMS 拼出降级包，或跨源拼接。
pub fn validate_asset_url(
    raw: &str,
    source: UpdateSource,
    tag_name: &str,
    file_name: &str,
) -> Result<url::Url, String> {
    let parsed = validate_update_url(raw, source, source.dl_prefix())?;
    let expected_path = format!("{}{}/{}", source.dl_prefix(), tag_name, file_name);
    if parsed.path() != expected_path {
        return Err(format!(
            "更新资产 URL 与目标版本/文件名不绑定: {}（期望 {}）",
            parsed.path(),
            expected_path
        ));
    }
    Ok(parsed)
}

/// 由资产 URL 反推来源（主机决定），未知主机拒绝。
pub fn source_of_url(raw: &str) -> Result<UpdateSource, String> {
    let parsed = url::Url::parse(raw.trim()).map_err(|e| format!("更新 URL 解析失败: {}", e))?;
    match parsed.host_str() {
        Some(GITHUB_HOST) => Ok(UpdateSource::GitHub),
        other => Err(format!("更新地址主机不在白名单内: {:?}", other)),
    }
}

/// 每一跳重定向校验：只允许 GET 下载链路上的
/// - 同源初始白名单 URL（github.com 下载前缀，无查询参数），或
/// - GitHub 资产域名（release-assets / objects.githubusercontent.com，https/443，
///   允许签名查询参数，但路径无穿越、无 userinfo）。
pub fn validate_redirect_url(raw: &str) -> Result<(), String> {
    let trimmed = raw.trim();
    if trimmed
        .bytes()
        .any(|b| b == 0 || b == b'\\' || b < 0x20 || b == 0x7f)
    {
        return Err("重定向 URL 包含非法字符".to_string());
    }
    if trimmed.contains("/../") || trimmed.ends_with("/..") || trimmed.contains("/./") {
        return Err("重定向不允许路径穿越".to_string());
    }
    let parsed = url::Url::parse(trimmed).map_err(|e| format!("重定向 URL 解析失败: {}", e))?;
    if parsed.scheme() != "https" {
        return Err("仅允许 HTTPS 重定向".to_string());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("重定向 URL 不允许包含认证信息".to_string());
    }
    if parsed.port_or_known_default() != Some(443) || parsed.port().is_some_and(|p| p != 443) {
        return Err("重定向仅允许 443 端口".to_string());
    }
    match parsed.host_str() {
        Some(GITHUB_HOST) => {
            // latest 入口与按 Tag 下载入口都允许；validate_update_url 负责无查询/穿越校验
            validate_update_url(trimmed, UpdateSource::GitHub, GITHUB_DL_PREFIX)
                .or_else(|_| {
                    validate_update_url(trimmed, UpdateSource::GitHub, GITHUB_LATEST_PREFIX)
                })
                .map(|_| ())
        }
        Some(host) if GITHUB_ASSET_HOSTS.contains(&host) => {
            let lower_path = parsed.path().to_ascii_lowercase();
            for forbidden in ["%2e", "%2f", "%5c", "%00"] {
                if lower_path.contains(forbidden) {
                    return Err("重定向路径包含禁止的编码序列".to_string());
                }
            }
            let decoded = percent_decode_once(parsed.path())?;
            if decoded.contains('\0') || decoded.contains('\\') {
                return Err("重定向解码后路径不合法".to_string());
            }
            for seg in decoded.split('/') {
                if seg == ".." || seg == "." {
                    return Err("重定向不允许路径穿越".to_string());
                }
            }
            if parsed.fragment().is_some() {
                return Err("重定向 URL 不允许包含锚点".to_string());
            }
            Ok(())
        }
        other => Err(format!("重定向主机不在白名单内: {:?}", other)),
    }
}

fn build_http_client(
    total_timeout: Option<Duration>,
    read_timeout: Duration,
    allow_redirects: bool,
) -> Result<reqwest::Client, String> {
    let policy = if allow_redirects {
        reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= MAX_REDIRECTS {
                return attempt.error("更新地址重定向次数过多");
            }
            if let Err(err) = validate_redirect_url(attempt.url().as_str()) {
                return attempt.error(format!("已拦截不安全的重定向: {}", err));
            }
            attempt.follow()
        })
    } else {
        reqwest::redirect::Policy::none()
    };

    let mut builder = reqwest::Client::builder()
        .user_agent(format!("ServerOps/{}", env!("CARGO_PKG_VERSION")))
        .connect_timeout(DOWNLOAD_CONNECT_TIMEOUT)
        .read_timeout(read_timeout)
        .redirect(policy);
    if let Some(total) = total_timeout {
        builder = builder.timeout(total);
    }
    builder
        .build()
        .map_err(|e| format!("初始化 HTTP 客户端失败: {}", e))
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

fn format_network_error(prefix: &str, err: &reqwest::Error) -> String {
    let detail = format_error_chain(err);
    if err.is_timeout() {
        format!(
            "{}: 网络响应超时（请检查网络或代理设置；{}）",
            prefix, detail
        )
    } else if err.is_connect() {
        format!(
            "{}: 无法连接到更新服务器（请检查网络或代理设置；{}）",
            prefix, detail
        )
    } else {
        format!("{}: {}", prefix, detail)
    }
}

fn content_range_matches_offset(resp: &reqwest::Response, expected_start: u64) -> bool {
    let Some(raw) = resp
        .headers()
        .get(reqwest::header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    let trimmed = raw.trim();
    let Some(rest) = trimmed.strip_prefix("bytes ") else {
        return false;
    };
    let Some((range_part, _total_part)) = rest.split_once('/') else {
        return false;
    };
    let Some((start_str, _end_str)) = range_part.split_once('-') else {
        return false;
    };
    start_str.trim().parse::<u64>().ok() == Some(expected_start)
}

fn is_valid_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn normalize_sha256(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().to_ascii_lowercase();
    if !is_valid_sha256_hex(&trimmed) {
        return Err(format!("SHA-256 摘要格式无效: {}", raw.trim()));
    }
    Ok(trimmed)
}

/// 解析 SHA256SUMS.txt，支持 `<hash>  <name>`、`<hash> *<name>` 及 `./<name>` 前缀。
pub fn parse_sha256sums(content: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.splitn(2, |c: char| c.is_ascii_whitespace());
        let Some(hash_raw) = parts.next() else {
            continue;
        };
        let Some(rest) = parts.next() else {
            continue;
        };
        let hash = hash_raw.trim().to_ascii_lowercase();
        if !is_valid_sha256_hex(&hash) {
            continue;
        }
        let mut name = rest.trim();
        if let Some(stripped) = name.strip_prefix('*') {
            name = stripped.trim();
        }
        if let Some(stripped) = name.strip_prefix("./") {
            name = stripped;
        }
        if name.is_empty() || name.contains('/') || name.contains('\\') || name.contains("..") {
            continue;
        }
        map.insert(name.to_string(), hash);
    }
    map
}

fn is_safe_asset_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..")
        && !name.contains('\0')
        && !name.contains(':')
        && !name.ends_with('.')
        && !name.ends_with(' ')
}

fn classify_asset_kind(name: &str) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    if !lower.ends_with(".exe") {
        return None;
    }
    if lower.contains("setup") || lower.contains("installer") {
        Some("installer")
    } else {
        Some("portable_exe")
    }
}

fn probe_dir_writable(dir: &Path) -> Result<(), String> {
    if !dir.is_dir() {
        return Err(format!("目标目录不存在: {}", dir.display()));
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let probe_path = dir.join(format!(
        "{}probe-{}-{}.tmp",
        UPDATE_TMP_PREFIX,
        std::process::id(),
        stamp
    ));
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe_path)
        .map_err(|e| format!("当前程序所在目录不可写（{}），请改用安装包更新", e))?;
    drop(file);
    let _ = fs::remove_file(&probe_path);
    Ok(())
}

fn current_exe_path() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("获取当前程序路径失败: {}", e))?;
    if !exe.is_file() {
        return Err("当前程序路径不是有效文件".to_string());
    }
    Ok(exe)
}

fn installer_cache_dir() -> Result<PathBuf, String> {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let dir = base.join("ServerOps").join("updates");
    fs::create_dir_all(&dir).map_err(|e| format!("创建更新缓存目录失败: {}", e))?;
    Ok(dir)
}

fn old_backup_path(current_exe: &Path) -> PathBuf {
    let name = current_exe
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(PORTABLE_ASSET_NAME);
    current_exe.with_file_name(format!("{}.old", name))
}

fn is_html_content_type(resp: &reqwest::Response) -> bool {
    resp.headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|ct| ct.to_ascii_lowercase().contains("text/html"))
        .unwrap_or(false)
}

async fn fetch_bytes_limited(
    client: &reqwest::Client,
    url: &url::Url,
    limit: u64,
    what: &str,
) -> Result<Vec<u8>, String> {
    let resp = client
        .get(url.clone())
        .header(reqwest::header::CACHE_CONTROL, "no-store")
        .send()
        .await
        .map_err(|e| format_network_error(&format!("请求{}失败", what), &e))?;

    if !resp.status().is_success() {
        return Err(format!(
            "获取{}失败（HTTP {}）",
            what,
            resp.status().as_u16()
        ));
    }
    if is_html_content_type(&resp) {
        return Err(format!("获取{}失败：服务器返回了网页而非预期文件", what));
    }
    if let Some(len) = resp.content_length() {
        if len > limit {
            return Err(format!("{}超出大小上限（{} 字节）", what, len));
        }
    }

    let mut stream = resp.bytes_stream();
    let mut buf = Vec::new();
    while let Some(chunk_res) = stream.next().await {
        let chunk = chunk_res.map_err(|e| format_network_error(&format!("读取{}失败", what), &e))?;
        if (buf.len() as u64).saturating_add(chunk.len() as u64) > limit {
            return Err(format!("{}超出大小上限（{} 字节）", what, limit));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

fn sha256_of_file(path: &Path) -> Result<(String, u64), String> {
    let mut file = File::open(path).map_err(|e| format!("打开更新文件失败: {}", e))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("读取更新文件失败: {}", e))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total = total.saturating_add(n as u64);
        if total > MAX_UPDATE_ASSET_BYTES {
            return Err("更新文件超出大小上限".to_string());
        }
    }
    let hex = format!("{:x}", hasher.finalize());
    Ok((hex, total))
}

fn read_u16_le(data: &[u8], off: usize) -> Option<u16> {
    let b = data.get(off..off.checked_add(2)?)?;
    Some(u16::from_le_bytes([b[0], b[1]]))
}

fn read_u32_le(data: &[u8], off: usize) -> Option<u32> {
    let b = data.get(off..off.checked_add(4)?)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

struct PeSection {
    virtual_address: u32,
    virtual_size: u32,
    raw_offset: u32,
    raw_size: u32,
}

fn rva_to_offset(rva: u32, sections: &[PeSection]) -> Option<usize> {
    for s in sections {
        let span = s.virtual_size.max(s.raw_size);
        if rva >= s.virtual_address {
            let delta = rva - s.virtual_address;
            if delta < span && delta < s.raw_size {
                return s.raw_offset.checked_add(delta).map(|v| v as usize);
            }
        }
    }
    None
}

/// 纯 Rust 校验 Windows PE 文件头及内嵌 RT_VERSION (VS_FIXEDFILEINFO) 文件版本号。
pub fn verify_pe_bytes_version(data: &[u8], expected: ParsedVersion) -> Result<(), String> {
    if data.len() < 64 || &data[0..2] != b"MZ" {
        return Err("更新包不是有效的 Windows 可执行文件（缺少 MZ 头）".to_string());
    }
    let pe_offset = read_u32_le(data, 0x3C).ok_or_else(|| "PE 头偏移无效".to_string())? as usize;
    if pe_offset < 64 || data.get(pe_offset..pe_offset.saturating_add(4)) != Some(b"PE\0\0") {
        return Err("更新包不是有效的 Windows PE 文件（缺少 PE 签名）".to_string());
    }

    let coff_off = pe_offset + 4;
    let machine = read_u16_le(data, coff_off).ok_or_else(|| "COFF 头不完整".to_string())?;
    if machine != 0x8664 && machine != 0x014C {
        return Err(format!("不支持的 PE 目标架构: 0x{:04x}", machine));
    }
    let num_sections =
        read_u16_le(data, coff_off + 2).ok_or_else(|| "COFF 节数量缺失".to_string())? as usize;
    if num_sections == 0 || num_sections > 96 {
        return Err("PE 节数量异常".to_string());
    }
    let opt_hdr_size =
        read_u16_le(data, coff_off + 16).ok_or_else(|| "COFF 可选头大小缺失".to_string())? as usize;

    let opt_off = coff_off + 20;
    let opt_end = opt_off
        .checked_add(opt_hdr_size)
        .ok_or_else(|| "PE 可选头溢出".to_string())?;
    if opt_end > data.len() {
        return Err("PE 可选头超出文件边界".to_string());
    }

    let opt_magic = read_u16_le(data, opt_off).ok_or_else(|| "PE 可选头魔数缺失".to_string())?;
    let (data_dir_off, num_rva_off) = match opt_magic {
        0x20B => (opt_off + 112, opt_off + 108), // PE32+
        0x10B => (opt_off + 96, opt_off + 92),   // PE32
        _ => {
            return Err(format!(
                "不支持的 PE Optional Header 魔数: 0x{:04x}",
                opt_magic
            ))
        }
    };
    if num_rva_off + 4 > opt_end {
        return Err("PE DataDirectory 计数越界".to_string());
    }
    let num_rva = read_u32_le(data, num_rva_off).unwrap_or(0) as usize;
    if num_rva <= 2 {
        return Err("PE 文件缺少资源表（无法校验版本号）".to_string());
    }
    let rsrc_dir_entry_off = data_dir_off + 2 * 8;
    if rsrc_dir_entry_off + 8 > opt_end {
        return Err("PE 资源表目录项越界".to_string());
    }
    let rsrc_rva = read_u32_le(data, rsrc_dir_entry_off).unwrap_or(0);
    let rsrc_size = read_u32_le(data, rsrc_dir_entry_off + 4).unwrap_or(0);
    if rsrc_rva == 0 || rsrc_size == 0 {
        return Err("PE 文件不包含资源表（缺少版本信息）".to_string());
    }

    let mut sections = Vec::with_capacity(num_sections);
    for i in 0..num_sections {
        let s_off = opt_end + i * 40;
        if s_off + 40 > data.len() {
            return Err("PE 节表越界".to_string());
        }
        sections.push(PeSection {
            virtual_size: read_u32_le(data, s_off + 8).unwrap_or(0),
            virtual_address: read_u32_le(data, s_off + 12).unwrap_or(0),
            raw_size: read_u32_le(data, s_off + 16).unwrap_or(0),
            raw_offset: read_u32_le(data, s_off + 20).unwrap_or(0),
        });
    }

    let rsrc_base = rva_to_offset(rsrc_rva, &sections)
        .ok_or_else(|| "无法映射 PE 资源表文件偏移".to_string())?;

    // 在资源目录树中查找 Type=16 (RT_VERSION) -> 第一项 ID -> 第一项语言
    let dir_entries = |dir_rel: usize| -> Result<Vec<(u32, u32)>, String> {
        let abs = rsrc_base
            .checked_add(dir_rel)
            .ok_or_else(|| "资源目录偏移溢出".to_string())?;
        let named = read_u16_le(data, abs + 12).ok_or_else(|| "资源目录越界".to_string())? as usize;
        let ids = read_u16_le(data, abs + 14).ok_or_else(|| "资源目录越界".to_string())? as usize;
        let total = named.saturating_add(ids).min(256);
        let mut out = Vec::with_capacity(total);
        for i in 0..total {
            let e_off = abs + 16 + i * 8;
            let name_or_id = read_u32_le(data, e_off).ok_or_else(|| "资源项越界".to_string())?;
            let off_to_data =
                read_u32_le(data, e_off + 4).ok_or_else(|| "资源项越界".to_string())?;
            out.push((name_or_id, off_to_data));
        }
        Ok(out)
    };

    const RT_VERSION: u32 = 16;
    let type_entries = dir_entries(0)?;
    let (_, ver_sub_raw) = type_entries
        .into_iter()
        .find(|(id, off)| *id == RT_VERSION && (*off & 0x8000_0000) != 0)
        .ok_or_else(|| "PE 文件缺少 RT_VERSION 版本资源".to_string())?;

    let name_entries = dir_entries((ver_sub_raw & 0x7FFF_FFFF) as usize)?;
    let (_, lang_sub_raw) = name_entries
        .into_iter()
        .find(|(_, off)| (*off & 0x8000_0000) != 0)
        .ok_or_else(|| "RT_VERSION 资源条目缺失".to_string())?;

    let lang_entries = dir_entries((lang_sub_raw & 0x7FFF_FFFF) as usize)?;
    let (_, data_entry_rel) = lang_entries
        .into_iter()
        .find(|(_, off)| (*off & 0x8000_0000) == 0)
        .ok_or_else(|| "RT_VERSION 语言条目缺失".to_string())?;

    let de_abs = rsrc_base
        .checked_add(data_entry_rel as usize)
        .ok_or_else(|| "资源数据项偏移溢出".to_string())?;
    let ver_data_rva = read_u32_le(data, de_abs).ok_or_else(|| "版本资源 RVA 缺失".to_string())?;
    let ver_data_size =
        read_u32_le(data, de_abs + 4).ok_or_else(|| "版本资源长度缺失".to_string())? as usize;
    if !(52..=1024 * 1024).contains(&ver_data_size) {
        return Err("版本资源长度异常".to_string());
    }
    let ver_data_off = rva_to_offset(ver_data_rva, &sections)
        .ok_or_else(|| "无法映射版本资源文件偏移".to_string())?;
    let ver_end = ver_data_off
        .checked_add(ver_data_size)
        .ok_or_else(|| "版本资源范围溢出".to_string())?;
    let ver_slice = data
        .get(ver_data_off..ver_end)
        .ok_or_else(|| "版本资源超出文件边界".to_string())?;

    // 在 VS_VERSION_INFO 块中定位 VS_FIXEDFILEINFO 签名 0xFEEF04BD（4 字节对齐扫描）
    const VS_FFI_SIGNATURE: u32 = 0xFEEF_04BD;
    let mut found_ver = None;
    let mut off = 0usize;
    while off + 52 <= ver_slice.len() {
        if read_u32_le(ver_slice, off) == Some(VS_FFI_SIGNATURE) {
            let file_ver_ms = read_u32_le(ver_slice, off + 8).unwrap_or(0);
            let file_ver_ls = read_u32_le(ver_slice, off + 12).unwrap_or(0);
            let major = (file_ver_ms >> 16) as u64;
            let minor = (file_ver_ms & 0xFFFF) as u64;
            let patch = (file_ver_ls >> 16) as u64;
            let build = (file_ver_ls & 0xFFFF) as u64;
            found_ver = Some(ParsedVersion(major, minor, patch, build));
            break;
        }
        off += 4;
    }

    let actual = found_ver.ok_or_else(|| "PE 版本资源中未找到 VS_FIXEDFILEINFO".to_string())?;
    if actual != expected {
        return Err(format!(
            "下载的可执行文件版本不匹配：期望 {}，实际嵌入 {}",
            expected.canonical_string(),
            actual.canonical_string()
        ));
    }
    Ok(())
}

pub fn verify_pe_file_and_version(path: &Path, expected: ParsedVersion) -> Result<(), String> {
    let meta = fs::metadata(path).map_err(|e| format!("读取更新文件元数据失败: {}", e))?;
    if meta.len() > MAX_UPDATE_ASSET_BYTES {
        return Err("更新文件超出大小上限".to_string());
    }
    let bytes = fs::read(path).map_err(|e| format!("读取更新文件失败: {}", e))?;
    verify_pe_bytes_version(&bytes, expected)
}

fn emit_progress(app: &AppHandle, stage: &str, downloaded: u64, total: u64, speed_bps: u64) {
    let percent = if total > 0 {
        ((downloaded as f64 / total as f64) * 100.0).clamp(0.0, 100.0)
    } else {
        0.0
    };
    let _ = app.emit(
        "update://progress",
        UpdateProgressEvent {
            stage: stage.to_string(),
            downloaded,
            total,
            percent,
            speed_bps,
        },
    );
}

#[tauri::command]
pub fn get_app_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

async fn fetch_manifest(
    client: &reqwest::Client,
    source: UpdateSource,
    latest_url: &str,
    latest_prefix: &str,
) -> Result<(ReleaseManifest, ParsedVersion), String> {
    let url = validate_update_url(latest_url, source, latest_prefix)?;
    let bytes =
        fetch_bytes_limited(client, &url, MAX_MANIFEST_BYTES, "更新清单 latest.json").await?;
    let manifest: ReleaseManifest =
        serde_json::from_slice(&bytes).map_err(|e| format!("解析 latest.json 失败: {}", e))?;
    if manifest.draft || manifest.prerelease {
        return Err("更新清单为草稿/预发布，已忽略".to_string());
    }
    let ver = ParsedVersion::parse_tag(&manifest.tag_name)?;
    Ok((manifest, ver))
}

#[tauri::command]
pub async fn check_for_updates() -> Result<UpdateCheckResult, String> {
    let current_raw = env!("CARGO_PKG_VERSION");
    let current_ver = ParsedVersion::parse_plain(current_raw)?;
    let client = build_http_client(Some(REQUEST_TIMEOUT), REQUEST_TIMEOUT, true)?;

    // GitHub Releases 单源。兜底扩展点：日后加第二源时在此并行拉取、
    // 取版本更高者（同版本优先 GitHub），其余校验逻辑不用改。
    let (source, manifest, latest_ver) = match fetch_manifest(
        &client,
        UpdateSource::GitHub,
        UPDATE_LATEST_URL,
        GITHUB_LATEST_PREFIX,
    )
    .await
    {
        Ok((manifest, ver)) => (UpdateSource::GitHub, manifest, ver),
        Err(err) => return Err(format!("检查更新失败：GitHub 源（{}）", err)),
    };

    let html_url = manifest
        .html_url
        .as_deref()
        .and_then(|u| validate_update_url(u, source, source.html_prefix()).ok())
        .map(|u| u.to_string());

    let mut sha256sums_url: Option<String> = None;
    let mut portable_candidates: Vec<UpdateAssetInfo> = Vec::new();
    let mut installer_candidates: Vec<UpdateAssetInfo> = Vec::new();

    for asset in manifest.assets {
        if !is_safe_asset_name(&asset.name) {
            continue;
        }
        // 资产 URL 必须同源且精确绑定 <tag>/<文件名>，旧 Tag 资产混入直接丢弃
        let Ok(validated_url) = validate_asset_url(
            &asset.browser_download_url,
            source,
            &manifest.tag_name,
            &asset.name,
        ) else {
            continue;
        };
        if asset.name.eq_ignore_ascii_case("SHA256SUMS.txt") {
            sha256sums_url = Some(validated_url.to_string());
            continue;
        }
        let Some(kind) = classify_asset_kind(&asset.name) else {
            continue;
        };
        if asset.size > MAX_UPDATE_ASSET_BYTES {
            continue;
        }
        let sha256 = asset.sha256.and_then(|s| normalize_sha256(&s).ok());
        let info = UpdateAssetInfo {
            name: asset.name,
            size: asset.size,
            sha256,
            download_url: validated_url.to_string(),
            kind: kind.to_string(),
        };
        if kind == "portable_exe" {
            portable_candidates.push(info);
        } else {
            installer_candidates.push(info);
        }
    }

    // 优先精确匹配便携版资产名
    portable_candidates.sort_by_key(|a| {
        if a.name.eq_ignore_ascii_case(PORTABLE_ASSET_NAME) {
            0
        } else {
            1
        }
    });
    let portable = portable_candidates.into_iter().next();
    let installer = installer_candidates.into_iter().next();

    let (can_hot_swap, writable_reason) = match current_exe_path().and_then(|p| {
        p.parent()
            .ok_or_else(|| "无法定位当前程序所在目录".to_string())
            .and_then(probe_dir_writable)
    }) {
        Ok(()) => (true, None),
        Err(reason) => (false, Some(reason)),
    };

    let has_update = latest_ver > current_ver;
    let preferred_asset = if can_hot_swap && portable.is_some() {
        portable
    } else {
        installer.clone().or(portable)
    };
    let fallback_installer = installer;

    Ok(UpdateCheckResult {
        current_version: current_ver.canonical_string(),
        latest_version: latest_ver.canonical_string(),
        tag_name: manifest.tag_name,
        release_name: manifest
            .name
            .unwrap_or_else(|| format!("ServerOps {}", latest_ver.canonical_string())),
        notes: manifest.body.unwrap_or_default(),
        published_at: manifest.published_at,
        html_url,
        has_update,
        can_hot_swap,
        writable_reason,
        preferred_asset,
        fallback_installer,
        sha256sums_url,
        is_dev_build: cfg!(debug_assertions),
    })
}

#[tauri::command]
pub async fn download_update(
    app: AppHandle,
    state: State<'_, UpdaterState>,
    req: DownloadUpdateRequest,
) -> Result<DownloadedUpdateInfo, String> {
    if state
        .downloading
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("已有更新任务正在下载中，请稍候".to_string());
    }
    let _guard = DownloadingGuard(&state.downloading);
    state.cancel_flag.store(false, Ordering::SeqCst);

    let current_ver = ParsedVersion::parse_plain(env!("CARGO_PKG_VERSION"))?;
    let target_ver = ParsedVersion::parse_plain(&req.target_version)?;
    if target_ver <= current_ver {
        return Err(format!(
            "禁止降级或重复安装：目标版本 {} 不高于当前版本 {}",
            target_ver.canonical_string(),
            current_ver.canonical_string()
        ));
    }
    if !is_safe_asset_name(&req.asset_name) {
        return Err("更新资产文件名不合法".to_string());
    }
    if req.asset_kind != "portable_exe" && req.asset_kind != "installer" {
        return Err("未知的更新资产类型".to_string());
    }
    if req.expected_size > MAX_UPDATE_ASSET_BYTES {
        return Err("更新资产超过允许的大小上限".to_string());
    }

    // 资产与校验清单必须同源、且 URL 精确绑定目标 Tag 与文件名，
    // 防止前端传入旧 Tag 安装包 + 旧 SHA256SUMS 拼出降级包。
    let source = source_of_url(&req.download_url)?;
    if source_of_url(&req.sha256sums_url)? != source {
        return Err("更新资产与 SHA256SUMS.txt 来源不一致，已中止下载".to_string());
    }
    let tag_name = format!("v{}", target_ver.canonical_string());
    let asset_url = validate_asset_url(&req.download_url, source, &tag_name, &req.asset_name)?;
    let sums_url = validate_asset_url(&req.sha256sums_url, source, &tag_name, "SHA256SUMS.txt")?;

    // 1. 拉取并解析 SHA256SUMS.txt（小文件使用总超时 20s）
    emit_progress(&app, "fetching_sums", 0, req.expected_size, 0);
    let meta_client = build_http_client(Some(REQUEST_TIMEOUT), REQUEST_TIMEOUT, true)?;
    let sums_bytes = fetch_bytes_limited(
        &meta_client,
        &sums_url,
        MAX_SHA256SUMS_BYTES,
        "校验清单 SHA256SUMS.txt",
    )
    .await?;
    let sums_text = String::from_utf8(sums_bytes)
        .map_err(|_| "SHA256SUMS.txt 不是有效的 UTF-8 文本".to_string())?;
    let sums_map = parse_sha256sums(&sums_text);
    let expected_hash = sums_map
        .get(&req.asset_name)
        .cloned()
        .ok_or_else(|| format!("SHA256SUMS.txt 中未找到资产 {} 的摘要", req.asset_name))?;

    if let Some(manifest_hash_raw) = req.expected_sha256.as_deref() {
        let manifest_hash = normalize_sha256(manifest_hash_raw)?;
        if manifest_hash != expected_hash {
            return Err("latest.json 与 SHA256SUMS.txt 中的摘要不一致，已中止下载".to_string());
        }
    }

    if state.cancel_flag.load(Ordering::SeqCst) {
        return Err("已取消下载".to_string());
    }

    // 2. 确定落盘路径：portable_exe 同目录暂存确保同卷原子 rename
    let staged_path = if req.asset_kind == "portable_exe" {
        let exe = current_exe_path()?;
        let parent = exe
            .parent()
            .ok_or_else(|| "无法定位当前程序所在目录".to_string())?;
        probe_dir_writable(parent)?;
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        parent.join(format!(
            "{}{}-{}.tmp",
            UPDATE_TMP_PREFIX,
            target_ver.canonical_string(),
            stamp
        ))
    } else {
        let dir = installer_cache_dir()?;
        dir.join(&req.asset_name)
    };

    let mut temp_guard = StagedFileGuard::new(staged_path.clone());
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&staged_path)
        .map_err(|e| format!("创建临时更新文件失败: {}", e))?;

    // 3. 流式下载（无总生命周期超时，仅 30s 空闲读超时）并支持最多 2 次 Range 断点续传
    let download_client = build_http_client(None, DOWNLOAD_READ_TIMEOUT, true)?;
    let mut hasher = Sha256::new();
    let mut downloaded = 0u64;
    let mut total = req.expected_size;
    let started = Instant::now();
    let mut last_emit = Instant::now() - PROGRESS_INTERVAL;
    let mut attempt = 0usize;

    loop {
        if state.cancel_flag.load(Ordering::SeqCst) {
            return Err("已取消下载".to_string());
        }

        let mut req_builder = download_client
            .get(asset_url.clone())
            .header(reqwest::header::CACHE_CONTROL, "no-store");
        let requested_resume = downloaded > 0;
        if requested_resume {
            req_builder =
                req_builder.header(reqwest::header::RANGE, format!("bytes={}-", downloaded));
        }

        let resp = match req_builder.send().await {
            Ok(r) => r,
            Err(e) => {
                if attempt < MAX_DOWNLOAD_RETRIES && !state.cancel_flag.load(Ordering::SeqCst) {
                    attempt += 1;
                    let _ = tauri::async_runtime::spawn_blocking(|| {
                        std::thread::sleep(Duration::from_millis(800));
                    })
                    .await;
                    continue;
                }
                return Err(format_network_error("连接下载源失败", &e));
            }
        };

        let status = resp.status();
        if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE && requested_resume {
            // 服务端认为已读到末尾，跳出交给 SHA-256 严格核验
            break;
        }
        if !status.is_success() {
            return Err(format!("下载更新失败（HTTP {}）", status.as_u16()));
        }
        if is_html_content_type(&resp) {
            return Err("下载失败：服务器返回了 HTML 页面而非更新包".to_string());
        }

        if requested_resume && status == reqwest::StatusCode::PARTIAL_CONTENT {
            if !content_range_matches_offset(&resp, downloaded) {
                return Err("续传响应范围与本地偏移不一致，已中止下载".to_string());
            }
            if let Some(len) = resp.content_length() {
                let candidate_total = downloaded.saturating_add(len);
                if candidate_total > MAX_UPDATE_ASSET_BYTES {
                    return Err("更新包超过大小上限".to_string());
                }
                if total == 0 {
                    total = candidate_total;
                }
            }
        } else {
            // 首次下载或服务器不支持 Range 返回了 200：重置文件与摘要状态
            if requested_resume {
                file.set_len(0)
                    .map_err(|e| format!("重置临时更新文件失败: {}", e))?;
                file.seek(SeekFrom::Start(0))
                    .map_err(|e| format!("重置临时更新文件指针失败: {}", e))?;
                hasher = Sha256::new();
                downloaded = 0;
            }
            let content_len = resp.content_length().unwrap_or(0);
            if content_len > MAX_UPDATE_ASSET_BYTES {
                return Err("更新包超过大小上限".to_string());
            }
            if content_len > 0 {
                total = content_len;
            }
        }

        let mut stream = resp.bytes_stream();
        let mut interrupted_err: Option<String> = None;

        while let Some(chunk_res) = stream.next().await {
            if state.cancel_flag.load(Ordering::SeqCst) {
                return Err("已取消下载".to_string());
            }
            let chunk = match chunk_res {
                Ok(c) => c,
                Err(e) => {
                    interrupted_err = Some(format_network_error("下载数据流中断", &e));
                    break;
                }
            };
            downloaded = downloaded.saturating_add(chunk.len() as u64);
            if downloaded > MAX_UPDATE_ASSET_BYTES {
                return Err("更新包超出大小上限，已中止下载".to_string());
            }
            hasher.update(&chunk);
            file.write_all(&chunk)
                .map_err(|e| format!("写入临时更新文件失败: {}", e))?;

            let now = Instant::now();
            if now.duration_since(last_emit) >= PROGRESS_INTERVAL
                || (total > 0 && downloaded >= total)
            {
                let elapsed = now.duration_since(started).as_secs_f64().max(0.05);
                let speed = (downloaded as f64 / elapsed) as u64;
                emit_progress(&app, "downloading", downloaded, total, speed);
                last_emit = now;
            }
        }

        if let Some(err_msg) = interrupted_err {
            if attempt < MAX_DOWNLOAD_RETRIES && !state.cancel_flag.load(Ordering::SeqCst) {
                attempt += 1;
                let _ = tauri::async_runtime::spawn_blocking(|| {
                    std::thread::sleep(Duration::from_millis(800));
                })
                .await;
                continue;
            }
            return Err(err_msg);
        }

        break;
    }

    file.flush()
        .map_err(|e| format!("刷新临时更新文件失败: {}", e))?;
    file.sync_all()
        .map_err(|e| format!("同步临时更新文件失败: {}", e))?;
    drop(file);

    // 4. 校验 SHA-256 与 Windows PE 头/版本号
    emit_progress(&app, "verifying", downloaded, total.max(downloaded), 0);
    let actual_hash = format!("{:x}", hasher.finalize());
    if actual_hash != expected_hash {
        return Err(format!(
            "SHA-256 校验失败：期望 {}，实际 {}。已删除损坏文件",
            expected_hash, actual_hash
        ));
    }

    // 便携版与安装包都必须做 PE / VS_FIXEDFILEINFO 版本校验且等于目标版本：
    // 只验便携版时，旧安装包 + 与之匹配的旧 SHA256SUMS 能绕过只升不降。
    verify_pe_file_and_version(&staged_path, target_ver)?;

    // 全部校验通过后才保留文件，并登记后端下载会话；前端只拿到会话 ID。
    temp_guard.disarm();
    let counter = state.session_counter.fetch_add(1, Ordering::SeqCst);
    let session = StagedSession {
        id: new_session_id(counter),
        staged_path: staged_path.clone(),
        target_version: target_ver,
        asset_name: req.asset_name.clone(),
        asset_kind: req.asset_kind.clone(),
        sha256: actual_hash.clone(),
        size: downloaded,
    };
    let session_id = session.id.clone();
    if let Ok(mut slot) = state.session.lock() {
        if let Some(old) = slot.replace(session) {
            if old.staged_path != staged_path {
                let _ = fs::remove_file(&old.staged_path);
            }
        }
    } else {
        return Err("更新会话状态异常，请重试".to_string());
    }
    emit_progress(&app, "ready", downloaded, total.max(downloaded), 0);

    Ok(DownloadedUpdateInfo {
        session_id,
        target_version: target_ver.canonical_string(),
        asset_name: req.asset_name,
        asset_kind: req.asset_kind,
        sha256: actual_hash,
        size: downloaded,
    })
}

#[tauri::command]
pub fn cancel_update_download(state: State<'_, UpdaterState>) {
    state.cancel_flag.store(true, Ordering::SeqCst);
}

#[tauri::command]
pub fn apply_update_and_restart(
    app: AppHandle,
    state: State<'_, UpdaterState>,
    req: ApplyUpdateRequest,
) -> Result<(), String> {
    if cfg!(debug_assertions) {
        return Err(
            "当前为开发调试构建（debug），已拦截原地替换重启以免覆盖调试二进制；请使用 Release 构建测试热更新。"
                .to_string(),
        );
    }

    // 只认后端下载会话：路径/目标版本/类型/摘要全部取自下载时登记的会话，
    // 前端只回传会话 ID，无法指定任意文件或伪造期望哈希。
    let session = {
        let slot = state
            .session
            .lock()
            .map_err(|_| "更新会话状态异常，请重新下载更新".to_string())?;
        match slot.as_ref() {
            Some(s) if s.id == req.session_id => s.clone(),
            _ => return Err("更新会话不存在或已失效，请重新下载更新".to_string()),
        }
    };
    let clear_session = |state: &UpdaterState| {
        if let Ok(mut slot) = state.session.lock() {
            *slot = None;
        }
    };

    let current_ver = ParsedVersion::parse_plain(env!("CARGO_PKG_VERSION"))?;
    let target_ver = session.target_version;
    if target_ver <= current_ver {
        return Err("禁止降级或同版本替换".to_string());
    }
    let staged_path = session.staged_path.clone();
    if !staged_path.is_file() {
        clear_session(&state);
        return Err("更新暂存文件不存在，请重新下载更新".to_string());
    }

    // 安装前强制二次校验 SHA-256 与 PE 版本（便携版与安装包都验）
    let (actual_hash, actual_size) = sha256_of_file(&staged_path)?;
    if actual_size != session.size || actual_hash != session.sha256 {
        let _ = fs::remove_file(&staged_path);
        clear_session(&state);
        return Err(format!(
            "更新文件 {} 校验未通过（可能已被外部改动），请重新下载",
            session.asset_name
        ));
    }
    verify_pe_file_and_version(&staged_path, target_ver)?;

    if session.asset_kind == "installer" {
        let cache_dir = installer_cache_dir()?;
        let staged_canon = staged_path
            .canonicalize()
            .map_err(|e| format!("无法校验安装包路径: {}", e))?;
        let cache_canon = cache_dir
            .canonicalize()
            .map_err(|e| format!("无法校验更新缓存目录: {}", e))?;
        if !staged_canon.starts_with(&cache_canon) {
            return Err("安装包路径不在受信任的更新缓存目录内".to_string());
        }
        let ext = staged_canon
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        if ext != "exe" {
            return Err("安装包扩展名无效".to_string());
        }
        Command::new(&staged_canon)
            .spawn()
            .map_err(|e| format!("启动安装程序失败: {}", e))?;
        clear_session(&state);
        app.exit(0);
        return Ok(());
    }

    if session.asset_kind != "portable_exe" {
        return Err("未知的更新资产类型".to_string());
    }

    let current_exe = current_exe_path()?;
    let exe_dir = current_exe
        .parent()
        .ok_or_else(|| "无法定位当前程序所在目录".to_string())?;
    let staged_dir = staged_path
        .parent()
        .ok_or_else(|| "无法定位暂存文件所在目录".to_string())?;
    if exe_dir.canonicalize().ok() != staged_dir.canonicalize().ok() {
        return Err("热替换暂存文件必须与当前程序位于同一目录".to_string());
    }

    let old_exe = old_backup_path(&current_exe);
    let _ = fs::remove_file(&old_exe);

    // 1. 重命名运行中的旧 exe 为 .old（Windows 支持）
    fs::rename(&current_exe, &old_exe)
        .map_err(|e| format!("无法备份当前程序文件（可能无写入权限）: {}", e))?;

    // 2. 移入已校验的新 exe，失败立即回滚
    if let Err(e) = fs::rename(&staged_path, &current_exe) {
        let _ = fs::rename(&old_exe, &current_exe);
        return Err(format!("替换新版本程序失败，已自动回滚: {}", e));
    }

    // 3. 拉起新进程携带 --wait-pid，等旧进程退出后清理 .old 残留
    let mut cmd = Command::new(&current_exe);
    cmd.arg("--wait-pid").arg(std::process::id().to_string());

    if let Err(e) = cmd.spawn() {
        // 拉起新进程失败时尽量回滚旧 exe
        let _ = fs::rename(&current_exe, &staged_path);
        let _ = fs::rename(&old_exe, &current_exe);
        return Err(format!("启动新版本程序失败，已回滚旧版本: {}", e));
    }

    clear_session(&state);
    app.exit(0);
    Ok(())
}

fn parse_wait_pid_from_iter<I, S>(args: I) -> Option<u32>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        let s = arg.as_ref();
        if s == "--wait-pid" {
            return iter.next().and_then(|v| v.as_ref().parse::<u32>().ok());
        }
        if let Some(rest) = s.strip_prefix("--wait-pid=") {
            return rest.parse::<u32>().ok();
        }
    }
    None
}

/// 从命令行参数解析 `--wait-pid <PID>`。
pub fn parse_wait_pid_from_args() -> Option<u32> {
    parse_wait_pid_from_iter(std::env::args().skip(1))
}

#[cfg(target_os = "windows")]
extern "system" {
    fn OpenProcess(dw_desired_access: u32, b_inherit_handle: i32, dw_process_id: u32) -> isize;
    fn WaitForSingleObject(h_handle: isize, dw_milliseconds: u32) -> u32;
    fn CloseHandle(h_object: isize) -> i32;
}

#[cfg(target_os = "windows")]
fn wait_for_process_exit(pid: u32, timeout_ms: u32) {
    const SYNCHRONIZE: u32 = 0x0010_0000;
    unsafe {
        let handle = OpenProcess(SYNCHRONIZE, 0, pid);
        if handle != 0 {
            let _ = WaitForSingleObject(handle, timeout_ms);
            let _ = CloseHandle(handle);
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn wait_for_process_exit(_pid: u32, _timeout_ms: u32) {}

fn cleanup_update_leftovers() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let old_exe = old_backup_path(&exe);
    if old_exe.exists() {
        let _ = fs::remove_file(&old_exe);
    }
    if let Some(dir) = exe.parent() {
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name_str = name.to_string_lossy();
                if name_str.starts_with(UPDATE_TMP_PREFIX) && name_str.ends_with(".tmp") {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
    }
}

/// 热更新重启时同步等待旧进程退出（最多 10 秒），避免与 single-instance 互斥锁竞态；
/// 普通冷启动未携带 `--wait-pid` 时直接返回、零阻塞。
pub fn wait_for_old_instance_if_needed(wait_pid: Option<u32>) {
    if let Some(pid) = wait_pid {
        if pid != 0 && pid != std::process::id() {
            wait_for_process_exit(pid, 10_000);
        }
    }
}

/// 启动后在后台线程清理 `.old` 与临时残留（热更新后隔 400ms 再重试一次）。
pub fn spawn_post_update_cleanup(had_wait_pid: bool) {
    std::thread::spawn(move || {
        cleanup_update_leftovers();
        if had_wait_pid {
            std::thread::sleep(Duration::from_millis(400));
            cleanup_update_leftovers();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_whitelist_allows_valid_urls() {
        // GitHub 主源
        assert!(validate_update_url(
            UPDATE_LATEST_URL,
            UpdateSource::GitHub,
            GITHUB_LATEST_PREFIX
        )
        .is_ok());
        assert!(validate_asset_url(
            "https://github.com/qianxiaer/server-ops-desktop/releases/download/v0.2.0/server-ops-desktop.exe",
            UpdateSource::GitHub,
            "v0.2.0",
            PORTABLE_ASSET_NAME
        )
        .is_ok());
        assert!(validate_update_url(
            "https://github.com/qianxiaer/server-ops-desktop/releases/tag/v0.2.0",
            UpdateSource::GitHub,
            GITHUB_HTML_PREFIX
        )
        .is_ok());
    }

    #[test]
    fn asset_url_must_bind_tag_and_filename() {
        // 旧 Tag 安装包冒充新版本、latest 入口、文件名不符、错仓库都拒绝
        for (url, source) in [
            (
                "https://github.com/qianxiaer/server-ops-desktop/releases/download/v0.1.2/ServerOps_0.1.2_x64-setup.exe",
                UpdateSource::GitHub,
            ),
            (
                "https://github.com/qianxiaer/server-ops-desktop/releases/download/v0.2.0/other.exe",
                UpdateSource::GitHub,
            ),
            (
                "https://github.com/qianxiaer/server-ops-desktop/releases/latest/download/server-ops-desktop.exe",
                UpdateSource::GitHub,
            ),
            (
                "https://github.com/qianxiaer/other-repo/releases/download/v0.2.0/server-ops-desktop.exe",
                UpdateSource::GitHub,
            ),
        ] {
            assert!(
                validate_asset_url(url, source, "v0.2.0", PORTABLE_ASSET_NAME).is_err(),
                "should reject: {}",
                url
            );
        }
    }

    #[test]
    fn redirect_whitelist_allows_github_asset_hosts_only() {
        for ok in [
            "https://github.com/qianxiaer/server-ops-desktop/releases/download/v0.2.0/server-ops-desktop.exe",
            "https://release-assets.githubusercontent.com/github-production-release-asset/123/abc?sp=r&sig=xyz",
            "https://objects.githubusercontent.com/github-production-release-asset/123/abc?X-Amz-Signature=xyz",
        ] {
            assert!(validate_redirect_url(ok).is_ok(), "should allow: {}", ok);
        }
        for bad in [
            "http://release-assets.githubusercontent.com/a/b?sig=x",
            "https://evil.githubusercontent.com/a/b?sig=x",
            "https://release-assets.githubusercontent.com.evil.example/a?sig=x",
            "https://github.com/qianxiaer/other/releases/download/v0.2.0/a.exe",
            "https://github.com/qianxiaer/server-ops-desktop/releases/download/v0.2.0/a.exe?token=x",
            "https://objects.githubusercontent.com/../etc/passwd?sig=x",
            "https://user:pass@objects.githubusercontent.com/a?sig=x",
            "https://objects.githubusercontent.com:8443/a?sig=x",
        ] {
            assert!(validate_redirect_url(bad).is_err(), "should reject: {}", bad);
        }
    }

    #[test]
    fn url_whitelist_rejects_unsafe_urls() {
        let cases = [
            "http://github.com/qianxiaer/server-ops-desktop/releases/latest/download/latest.json",
            "https://evil.example/qianxiaer/server-ops-desktop/releases/latest/download/latest.json",
            "https://github.com:8443/qianxiaer/server-ops-desktop/releases/latest/download/latest.json",
            "https://user:pass@github.com/qianxiaer/server-ops-desktop/releases/latest/download/latest.json",
            "https://github.com/qianxiaer/other-repo/releases/latest/download/latest.json",
            "https://github.com/qianxiaer/server-ops-desktop/releases/download/../other/a.exe",
            "https://github.com/qianxiaer/server-ops-desktop/releases/download/%2e%2e/other/a.exe",
            "https://github.com/qianxiaer/server-ops-desktop/releases/download/v0.1.0\\a.exe",
            "https://github.com/qianxiaer/server-ops-desktop/releases/latest/download/latest.json?token=abc",
            // 资产域名只允许出现在重定向跳，不允许作为初始请求 URL
            "https://release-assets.githubusercontent.com/a/b?sig=x",
            "https://objects.githubusercontent.com/a/b",
        ];
        for bad in cases {
            assert!(
                validate_update_url(bad, UpdateSource::GitHub, GITHUB_DL_PREFIX).is_err()
                    && validate_update_url(bad, UpdateSource::GitHub, GITHUB_LATEST_PREFIX)
                        .is_err(),
                "should reject: {}",
                bad
            );
        }
    }

    #[test]
    fn version_parsing_and_ordering() {
        let v1 = ParsedVersion::parse_tag("v0.1.0").unwrap();
        let v2 = ParsedVersion::parse_tag("v0.1.1").unwrap();
        let v3 = ParsedVersion::parse_tag("v0.1.1.2").unwrap();
        let v4 = ParsedVersion::parse_plain("0.2.0").unwrap();
        assert!(v1 < v2);
        assert!(v2 < v3);
        assert!(v3 < v4);
        assert_eq!(
            ParsedVersion::parse_tag("v1.2.3.0").unwrap(),
            ParsedVersion::parse_plain("1.2.3").unwrap()
        );
        assert!(ParsedVersion::parse_tag("vv1.0.0").is_err());
        assert!(ParsedVersion::parse_tag("v1.0.0-beta.1").is_err());
        assert!(ParsedVersion::parse_tag("1.0").is_err());
        assert!(ParsedVersion::parse_plain("1.a.0").is_err());
    }

    #[test]
    fn sha256sums_parser_handles_formats() {
        let h1 = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let h2 = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
        let content = format!(
            "# comment\n{}  server-ops-desktop.exe\n{} *./ServerOps_0.2.0_x64-setup.exe\nbadhash  foo.exe\n{}  ../evil.exe\n",
            h1.to_ascii_uppercase(),
            h2,
            h1
        );
        let map = parse_sha256sums(&content);
        assert_eq!(map.get(PORTABLE_ASSET_NAME).map(String::as_str), Some(h1));
        assert_eq!(
            map.get("ServerOps_0.2.0_x64-setup.exe").map(String::as_str),
            Some(h2)
        );
        assert!(!map.contains_key("foo.exe"));
        assert!(!map.contains_key("../evil.exe"));
    }

    fn build_minimal_pe_with_version(major: u16, minor: u16, patch: u16, build: u16) -> Vec<u8> {
        let mut pe = vec![0u8; 0x600];
        // DOS header
        pe[0] = b'M';
        pe[1] = b'Z';
        pe[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        // PE signature + COFF header (x64, 1 section, opt header size 0xF0)
        pe[0x80..0x84].copy_from_slice(b"PE\0\0");
        pe[0x84..0x86].copy_from_slice(&0x8664u16.to_le_bytes());
        pe[0x86..0x88].copy_from_slice(&1u16.to_le_bytes());
        pe[0x94..0x96].copy_from_slice(&0xF0u16.to_le_bytes());
        // Optional header PE32+
        let opt = 0x98;
        pe[opt..opt + 2].copy_from_slice(&0x20Bu16.to_le_bytes());
        pe[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes()); // NumberOfRvaAndSizes
                                                                        // Resource table DataDirectory[2] -> RVA 0x1000, size 0x200
        pe[opt + 112 + 16..opt + 112 + 20].copy_from_slice(&0x1000u32.to_le_bytes());
        pe[opt + 112 + 20..opt + 112 + 24].copy_from_slice(&0x200u32.to_le_bytes());
        // Section header #0 (.rsrc) at 0x98 + 0xF0 = 0x188
        let sec = 0x188;
        pe[sec..sec + 5].copy_from_slice(b".rsrc");
        pe[sec + 8..sec + 12].copy_from_slice(&0x200u32.to_le_bytes()); // VirtualSize
        pe[sec + 12..sec + 16].copy_from_slice(&0x1000u32.to_le_bytes()); // VirtualAddress
        pe[sec + 16..sec + 20].copy_from_slice(&0x200u32.to_le_bytes()); // SizeOfRawData
        pe[sec + 20..sec + 24].copy_from_slice(&0x200u32.to_le_bytes()); // PointerToRawData

        // .rsrc layout starting at file offset 0x200 (RVA 0x1000)
        let r = 0x200;
        // Root dir (rel 0): 1 ID entry -> RT_VERSION (16), subdir at rel 0x20
        pe[r + 14..r + 16].copy_from_slice(&1u16.to_le_bytes());
        pe[r + 16..r + 20].copy_from_slice(&16u32.to_le_bytes());
        pe[r + 20..r + 24].copy_from_slice(&(0x8000_0020u32).to_le_bytes());
        // Name dir (rel 0x20): 1 ID entry -> ID 1, subdir at rel 0x40
        pe[r + 0x20 + 14..r + 0x20 + 16].copy_from_slice(&1u16.to_le_bytes());
        pe[r + 0x20 + 16..r + 0x20 + 20].copy_from_slice(&1u32.to_le_bytes());
        pe[r + 0x20 + 20..r + 0x20 + 24].copy_from_slice(&(0x8000_0040u32).to_le_bytes());
        // Lang dir (rel 0x40): 1 ID entry -> lang 0x0409, data entry at rel 0x60
        pe[r + 0x40 + 14..r + 0x40 + 16].copy_from_slice(&1u16.to_le_bytes());
        pe[r + 0x40 + 16..r + 0x40 + 20].copy_from_slice(&0x0409u32.to_le_bytes());
        pe[r + 0x40 + 20..r + 0x40 + 24].copy_from_slice(&0x60u32.to_le_bytes());
        // Data entry (rel 0x60): RVA 0x1080, size 0x80
        pe[r + 0x60..r + 0x64].copy_from_slice(&0x1080u32.to_le_bytes());
        pe[r + 0x64..r + 0x68].copy_from_slice(&0x80u32.to_le_bytes());
        // VS_VERSION_INFO payload at rel 0x80 with VS_FIXEDFILEINFO at rel 0xA8
        let ffi = r + 0xA8;
        let ms = ((major as u32) << 16) | (minor as u32);
        let ls = ((patch as u32) << 16) | (build as u32);
        pe[ffi..ffi + 4].copy_from_slice(&0xFEEF_04BDu32.to_le_bytes());
        pe[ffi + 8..ffi + 12].copy_from_slice(&ms.to_le_bytes());
        pe[ffi + 12..ffi + 16].copy_from_slice(&ls.to_le_bytes());
        pe
    }

    #[test]
    fn pe_version_verification_works() {
        let pe = build_minimal_pe_with_version(0, 2, 3, 0);
        assert!(verify_pe_bytes_version(&pe, ParsedVersion(0, 2, 3, 0)).is_ok());
        assert!(verify_pe_bytes_version(&pe, ParsedVersion(0, 2, 4, 0)).is_err());
        assert!(verify_pe_bytes_version(b"<html>login</html>", ParsedVersion(0, 2, 3, 0)).is_err());
    }

    #[test]
    fn wait_pid_arg_parsing_works() {
        assert_eq!(parse_wait_pid_from_iter(["--wait-pid", "12345"]), Some(12345));
        assert_eq!(parse_wait_pid_from_iter(["--foo", "--wait-pid=67890"]), Some(67890));
        assert_eq!(parse_wait_pid_from_iter(["--wait-pid", "abc"]), None);
        assert_eq!(parse_wait_pid_from_iter(["--wait-pid"]), None);
        assert_eq!(parse_wait_pid_from_iter(["--wait-pid=0"]), Some(0));
        assert_eq!(parse_wait_pid_from_iter::<[&str; 0], &str>([]), None);

        // 传入 None、0 或当前自身 PID 均应直接返回且不阻塞
        wait_for_old_instance_if_needed(None);
        wait_for_old_instance_if_needed(Some(0));
        wait_for_old_instance_if_needed(Some(std::process::id()));
    }

    #[test]
    fn format_error_chain_flattens_nested_sources() {
        use std::fmt;

        #[derive(Debug)]
        struct Inner(&'static str);
        impl fmt::Display for Inner {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.0)
            }
        }
        impl std::error::Error for Inner {}

        #[derive(Debug)]
        struct Outer(&'static str, Inner);
        impl fmt::Display for Outer {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.0)
            }
        }
        impl std::error::Error for Outer {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                Some(&self.1)
            }
        }

        let err = Outer("request failed", Inner("tcp connect timeout"));
        assert_eq!(
            format_error_chain(&err),
            "request failed -> tcp connect timeout"
        );
        // 相同错误文本去重
        let dup = Outer("same", Inner("same"));
        assert_eq!(format_error_chain(&dup), "same");
    }

    #[test]
    #[ignore]
    fn live_check_for_updates_via_system_proxy() {
        let rt = tokio::runtime::Runtime::new().expect("创建 tokio runtime 失败");
        let res = rt
            .block_on(check_for_updates())
            .expect("通过 Windows 系统代理检查更新失败");
        println!(
            "live check ok: current={} latest={} tag={} has_update={}",
            res.current_version, res.latest_version, res.tag_name, res.has_update
        );
        assert!(!res.latest_version.is_empty());
        assert!(res.sha256sums_url.is_some());
    }
}
