pub mod config_import;
pub mod parser;
pub mod proxy;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use russh::client::{self, AuthResult, Config, Handle};
use russh::keys::{decode_secret_key, load_secret_key, ssh_key, HashAlg, PrivateKeyWithHashAlg};
use russh::ChannelMsg;
use tokio::sync::Mutex as AsyncMutex;

use crate::models::{CommandExecResult, ServerConfig, SshTestResult};

/// 统一的 SSH 认证材料：支持密码、本机私钥文件与内存解密的托管私钥 PEM（不落盘明文），
/// 并可选携带节点自定义代理密码。
#[derive(Clone)]
pub enum SshAuthKind {
    Password(String),
    KeyFile {
        path: String,
        passphrase: Option<String>,
    },
    KeyPem {
        pem: String,
        passphrase: Option<String>,
    },
}

#[derive(Clone)]
pub struct SshAuthMaterial {
    pub kind: SshAuthKind,
    pub proxy_password: Option<String>,
}

pub struct TofuHandler {
    expected_fingerprint: String,
    observed_fingerprint: Arc<Mutex<Option<String>>>,
}

impl TofuHandler {
    fn new(expected_fingerprint: String) -> (Self, Arc<Mutex<Option<String>>>) {
        let holder = Arc::new(Mutex::new(None));
        (
            Self {
                expected_fingerprint,
                observed_fingerprint: holder.clone(),
            },
            holder,
        )
    }
}

impl client::Handler for TofuHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &ssh_key::PublicKey,
    ) -> Result<bool, Self::Error> {
        let fp = server_public_key.fingerprint(HashAlg::Sha256).to_string();
        if let Ok(mut guard) = self.observed_fingerprint.lock() {
            *guard = Some(fp.clone());
        }
        if self.expected_fingerprint.is_empty() {
            return Ok(true);
        }
        Ok(self.expected_fingerprint == fp)
    }
}

pub struct ConnectOutcome {
    pub handle: Handle<TofuHandler>,
    pub observed_fingerprint: String,
    pub used_proxy: Option<String>,
}

/// 建立一次 SSH 连接并完成认证（纯连接，未入池）。
pub async fn establish_connection(
    server: &ServerConfig,
    auth: &SshAuthMaterial,
) -> Result<ConnectOutcome, String> {
    let mut cfg = Config::default();
    cfg.keepalive_interval = Some(Duration::from_secs(server.keepalive_sec.max(10)));
    cfg.keepalive_max = 3;
    let cfg = Arc::new(cfg);

    let (handler, fp_holder) = TofuHandler::new(server.host_fingerprint.clone());
    let timeout = Duration::from_secs(server.connect_timeout_sec.max(3));

    let (mut handle, used_proxy) = tokio::time::timeout(timeout, async {
        let (stream, used_proxy) =
            proxy::connect_tcp_stream(server, auth.proxy_password.as_deref()).await?;
        let handle = client::connect_stream(cfg, stream, handler)
            .await
            .map_err(|e| {
                let msg = e.to_string();
                let observed = fp_holder
                    .lock()
                    .ok()
                    .and_then(|g| g.clone())
                    .unwrap_or_default();
                if !server.host_fingerprint.is_empty()
                    && !observed.is_empty()
                    && observed != server.host_fingerprint
                {
                    return format!(
                        "FINGERPRINT_MISMATCH: 主机公钥指纹变更！期望 {}，实际 {}。若服务器重装过系统，请在节点配置中重置指纹",
                        server.host_fingerprint, observed
                    );
                }
                if let Some(ref p) = used_proxy {
                    format!("经代理 {} SSH 握手失败: {}", p, msg)
                } else {
                    format!("SSH 连接失败: {}", msg)
                }
            })?;
        Ok::<_, String>((handle, used_proxy))
    })
    .await
    .map_err(|_| {
        let mode = proxy::normalize_proxy_mode(&server.proxy_mode);
        match mode {
            "custom" => format!(
                "经自定义代理 {} 连接 {}:{} 超时 ({}s)",
                server.proxy_url.trim(),
                server.host,
                server.port,
                timeout.as_secs()
            ),
            "system" => {
                if let Some(ep) = proxy::detect_system_proxy(&server.host) {
                    format!(
                        "经系统代理 {} 连接 {}:{} 超时 ({}s)",
                        ep.display_addr(),
                        server.host,
                        server.port,
                        timeout.as_secs()
                    )
                } else {
                    format!(
                        "连接 {}:{} 超时 ({}s)",
                        server.host,
                        server.port,
                        timeout.as_secs()
                    )
                }
            }
            _ => {
                if let Some(sys_proxy) = proxy::describe_active_system_proxy() {
                    format!(
                        "连接 {}:{} 超时 ({}s)（检测到本机已开启系统代理 {}，若直连受阻可在节点配置中开启「跟随系统代理」）",
                        server.host,
                        server.port,
                        timeout.as_secs(),
                        sys_proxy
                    )
                } else {
                    format!(
                        "连接 {}:{} 超时 ({}s)",
                        server.host,
                        server.port,
                        timeout.as_secs()
                    )
                }
            }
        }
    })??;

    let observed_fp = fp_holder
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .unwrap_or_default();

    let auth_res = match &auth.kind {
        SshAuthKind::KeyPem { pem, passphrase } => {
            if pem.trim().is_empty() {
                return Err("AUTH_FAILED: 托管私钥内容为空".to_string());
            }
            let pass = passphrase.as_deref().filter(|s| !s.is_empty());
            let key_pair = decode_secret_key(pem, pass)
                .map_err(|e| format!("AUTH_FAILED: 解密或解析托管私钥失败: {}", e))?;
            let best_hash = handle
                .best_supported_rsa_hash()
                .await
                .map_err(|e| format!("协商 RSA 算法失败: {}", e))?
                .flatten();
            let key_with_alg = PrivateKeyWithHashAlg::new(Arc::new(key_pair), best_hash);
            handle
                .authenticate_publickey(&server.username, key_with_alg)
                .await
                .map_err(|e| format!("公钥认证过程出错: {}", e))?
        }
        SshAuthKind::KeyFile { path, passphrase } => {
            if path.trim().is_empty() {
                return Err("AUTH_FAILED: 未指定私钥文件路径".to_string());
            }
            let pass = passphrase.as_deref().filter(|s| !s.is_empty());
            let key_pair = load_secret_key(path.trim(), pass)
                .map_err(|e| format!("AUTH_FAILED: 读取或解密私钥失败: {}", e))?;
            let best_hash = handle
                .best_supported_rsa_hash()
                .await
                .map_err(|e| format!("协商 RSA 算法失败: {}", e))?
                .flatten();
            let key_with_alg = PrivateKeyWithHashAlg::new(Arc::new(key_pair), best_hash);
            handle
                .authenticate_publickey(&server.username, key_with_alg)
                .await
                .map_err(|e| format!("公钥认证过程出错: {}", e))?
        }
        SshAuthKind::Password(pwd) => {
            if pwd.is_empty() {
                return Err("AUTH_FAILED: 未提供 SSH 登录密码".to_string());
            }
            handle
                .authenticate_password(&server.username, pwd.as_str())
                .await
                .map_err(|e| format!("密码认证过程出错: {}", e))?
        }
    };

    if !matches!(auth_res, AuthResult::Success) {
        return Err(format!(
            "AUTH_FAILED: 账号 {} 认证被拒绝（已暂停自动重连以防触发宝塔 Fail2Ban 封禁）",
            server.username
        ));
    }

    Ok(ConnectOutcome {
        handle,
        observed_fingerprint: observed_fp,
        used_proxy,
    })
}

pub async fn run_exec_on_handle(
    handle: &Handle<TofuHandler>,
    command: &str,
    timeout_sec: u64,
) -> Result<CommandExecResult, String> {
    let started = Instant::now();
    let timeout = Duration::from_secs(timeout_sec.max(5));

    let fut = async {
        let mut channel = handle
            .channel_open_session()
            .await
            .map_err(|e| format!("CHANNEL_ERROR: 打开会话通道失败: {}", e))?;
        channel
            .exec(true, command.as_bytes())
            .await
            .map_err(|e| format!("CHANNEL_ERROR: 执行命令失败: {}", e))?;

        let mut stdout_buf = Vec::new();
        let mut stderr_buf = Vec::new();
        let mut exit_code: i32 = 0;

        loop {
            match channel.wait().await {
                Some(ChannelMsg::Data { data }) => {
                    stdout_buf.extend_from_slice(&data);
                }
                Some(ChannelMsg::ExtendedData { data, ext }) => {
                    if ext == 1 {
                        stderr_buf.extend_from_slice(&data);
                    }
                }
                Some(ChannelMsg::ExitStatus { exit_status }) => {
                    exit_code = exit_status as i32;
                }
                Some(ChannelMsg::Close) | None => break,
                _ => {}
            }
        }

        Ok::<CommandExecResult, String>(CommandExecResult {
            exit_code,
            stdout: String::from_utf8_lossy(&stdout_buf).to_string(),
            stderr: String::from_utf8_lossy(&stderr_buf).to_string(),
            duration_ms: started.elapsed().as_millis() as u64,
        })
    };

    tokio::time::timeout(timeout, fut)
        .await
        .map_err(|_| format!("命令执行超时 (>{}s)", timeout.as_secs()))?
}

/// 复用的 SSH 长连接池，避免每次轮询新建握手触发服务器安全策略。
pub struct SshPool {
    handles: AsyncMutex<HashMap<i64, Arc<AsyncMutex<Handle<TofuHandler>>>>>,
}

impl SshPool {
    pub fn new() -> Self {
        Self {
            handles: AsyncMutex::new(HashMap::new()),
        }
    }

    pub async fn invalidate(&self, server_id: i64) {
        let mut map = self.handles.lock().await;
        map.remove(&server_id);
    }

    /// 在已有或新建的长连接上执行命令；返回结果及首次连接观察到的主机指纹。
    pub async fn exec_command(
        &self,
        server: &ServerConfig,
        auth: &SshAuthMaterial,
        command: &str,
        timeout_sec: u64,
    ) -> Result<(CommandExecResult, Option<String>), String> {
        let existing = {
            let map = self.handles.lock().await;
            map.get(&server.id).cloned()
        };

        if let Some(handle_lock) = existing {
            let guard = handle_lock.lock().await;
            match run_exec_on_handle(&guard, command, timeout_sec).await {
                Ok(res) => return Ok((res, None)),
                Err(err) if err.starts_with("CHANNEL_ERROR:") => {
                    drop(guard);
                    self.invalidate(server.id).await;
                }
                Err(err) => return Err(err),
            }
        }

        let outcome = establish_connection(server, auth).await?;
        let new_fp = if server.host_fingerprint.is_empty() && !outcome.observed_fingerprint.is_empty() {
            Some(outcome.observed_fingerprint)
        } else {
            None
        };
        let handle_arc = Arc::new(AsyncMutex::new(outcome.handle));
        {
            let mut map = self.handles.lock().await;
            map.insert(server.id, handle_arc.clone());
        }
        let guard = handle_arc.lock().await;
        let res = run_exec_on_handle(&guard, command, timeout_sec).await?;
        Ok((res, new_fp))
    }

    /// 复用长连接打开独立 SFTP 会话（打开通道后立即释放锁，不阻塞后台监控采集）。
    pub async fn open_sftp_session(
        &self,
        server: &ServerConfig,
        auth: &SshAuthMaterial,
    ) -> Result<(russh_sftp::client::SftpSession, Option<String>), String> {
        let existing = {
            let map = self.handles.lock().await;
            map.get(&server.id).cloned()
        };

        if let Some(handle_lock) = existing {
            let chan_res = {
                let guard = handle_lock.lock().await;
                tokio::time::timeout(Duration::from_secs(12), guard.channel_open_session()).await
            };
            match chan_res {
                Ok(Ok(channel)) => {
                    return Self::init_sftp_on_channel(channel, None).await;
                }
                _ => {
                    self.invalidate(server.id).await;
                }
            }
        }

        let outcome = establish_connection(server, auth).await?;
        let new_fp = if server.host_fingerprint.is_empty() && !outcome.observed_fingerprint.is_empty() {
            Some(outcome.observed_fingerprint)
        } else {
            None
        };
        let handle_arc = Arc::new(AsyncMutex::new(outcome.handle));
        {
            let mut map = self.handles.lock().await;
            map.insert(server.id, handle_arc.clone());
        }
        let channel = {
            let guard = handle_arc.lock().await;
            tokio::time::timeout(Duration::from_secs(12), guard.channel_open_session())
                .await
                .map_err(|_| "打开 SSH 会话通道超时".to_string())?
                .map_err(|e| format!("打开 SSH 会话通道失败: {}", e))?
        };
        Self::init_sftp_on_channel(channel, new_fp).await
    }

    async fn init_sftp_on_channel(
        channel: russh::Channel<russh::client::Msg>,
        new_fp: Option<String>,
    ) -> Result<(russh_sftp::client::SftpSession, Option<String>), String> {
        tokio::time::timeout(
            Duration::from_secs(12),
            channel.request_subsystem(true, "sftp"),
        )
        .await
        .map_err(|_| "请求 SFTP 子系统超时".to_string())?
        .map_err(|e| {
            format!(
                "目标服务器未开启 SSH SFTP 子系统或连接已断开: {}",
                e
            )
        })?;

        let sftp = tokio::time::timeout(
            Duration::from_secs(15),
            russh_sftp::client::SftpSession::new(channel.into_stream()),
        )
        .await
        .map_err(|_| "初始化 SFTP 会话超时".to_string())?
        .map_err(|e| format!("初始化 SFTP 会话失败: {}", e))?;
        Ok((sftp, new_fp))
    }

    /// 复用长连接打开独立交互式 Shell 通道（打开通道后立即释放锁，不阻塞监控采集）。
    pub async fn open_shell_channel(
        &self,
        server: &ServerConfig,
        auth: &SshAuthMaterial,
    ) -> Result<(russh::Channel<russh::client::Msg>, Option<String>), String> {
        let existing = {
            let map = self.handles.lock().await;
            map.get(&server.id).cloned()
        };

        if let Some(handle_lock) = existing {
            let chan_res = {
                let guard = handle_lock.lock().await;
                tokio::time::timeout(Duration::from_secs(12), guard.channel_open_session()).await
            };
            if let Ok(Ok(channel)) = chan_res {
                return Ok((channel, None));
            }
            self.invalidate(server.id).await;
        }

        let outcome = establish_connection(server, auth).await?;
        let new_fp = if server.host_fingerprint.is_empty() && !outcome.observed_fingerprint.is_empty() {
            Some(outcome.observed_fingerprint)
        } else {
            None
        };
        let handle_arc = Arc::new(AsyncMutex::new(outcome.handle));
        {
            let mut map = self.handles.lock().await;
            map.insert(server.id, handle_arc.clone());
        }
        let channel = {
            let guard = handle_arc.lock().await;
            tokio::time::timeout(Duration::from_secs(12), guard.channel_open_session())
                .await
                .map_err(|_| "打开 SSH 终端会话通道超时".to_string())?
                .map_err(|e| format!("打开 SSH 终端会话通道失败: {}", e))?
        };
        Ok((channel, new_fp))
    }

    /// 复用长连接建立一次性本地 TCP 端口转发，用于安全穿透调用远端 127.0.0.1 宝塔 API。
    pub async fn start_ephemeral_forward(
        &self,
        server: &ServerConfig,
        auth: &SshAuthMaterial,
        remote_host: &str,
        remote_port: u16,
    ) -> Result<(u16, tokio::task::JoinHandle<()>, Option<String>), String> {
        let mut new_fp = None;
        let mut handle_arc = {
            let map = self.handles.lock().await;
            map.get(&server.id).cloned()
        };

        if handle_arc.is_none() {
            let outcome = establish_connection(server, auth).await?;
            if server.host_fingerprint.is_empty() && !outcome.observed_fingerprint.is_empty() {
                new_fp = Some(outcome.observed_fingerprint);
            }
            let hl = Arc::new(AsyncMutex::new(outcome.handle));
            let mut map = self.handles.lock().await;
            map.insert(server.id, hl.clone());
            handle_arc = Some(hl);
        }

        let target_host = remote_host.to_string();
        let target_port = remote_port as u32;

        // 预建首条转发通道：若旧长连接已失效则自动重连一次；若远端明确拒绝则立即给出诊断。
        let mut current_handle = handle_arc.expect("handle_arc initialized");
        let first_chan_try = {
            let guard = current_handle.lock().await;
            tokio::time::timeout(
                Duration::from_secs(10),
                guard.channel_open_direct_tcpip(target_host.clone(), target_port, "127.0.0.1", 0),
            )
            .await
        };

        let first_channel = match first_chan_try {
            Ok(Ok(ch)) => ch,
            Ok(Err(e)) if Self::is_channel_open_rejection(&e.to_string()) => {
                return Err(Self::format_forward_error(remote_host, remote_port, &e.to_string()));
            }
            _ => {
                // 可能是池内长连接空闲断开，失效缓存并重连一次
                self.invalidate(server.id).await;
                let outcome = establish_connection(server, auth).await?;
                if new_fp.is_none()
                    && server.host_fingerprint.is_empty()
                    && !outcome.observed_fingerprint.is_empty()
                {
                    new_fp = Some(outcome.observed_fingerprint);
                }
                let hl = Arc::new(AsyncMutex::new(outcome.handle));
                {
                    let mut map = self.handles.lock().await;
                    map.insert(server.id, hl.clone());
                }
                current_handle = hl;
                let guard = current_handle.lock().await;
                tokio::time::timeout(
                    Duration::from_secs(10),
                    guard.channel_open_direct_tcpip(
                        target_host.clone(),
                        target_port,
                        "127.0.0.1",
                        0,
                    ),
                )
                .await
                .map_err(|_| format!("SSH 转发连接 {}:{} 超时", remote_host, remote_port))?
                .map_err(|e| Self::format_forward_error(remote_host, remote_port, &e.to_string()))?
            }
        };

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| format!("绑定本地临时转发端口失败: {}", e))?;
        let local_port = listener
            .local_addr()
            .map_err(|e| format!("读取本地端口失败: {}", e))?
            .port();

        let join = tokio::spawn(async move {
            let mut preopened = Some(first_channel);
            while let Ok((mut tcp_stream, _)) = listener.accept().await {
                let first = preopened.take();
                let h_clone = current_handle.clone();
                let r_host = target_host.clone();
                tokio::spawn(async move {
                    let chan_opt = if let Some(ch) = first {
                        Some(ch)
                    } else {
                        let guard = h_clone.lock().await;
                        tokio::time::timeout(
                            Duration::from_secs(10),
                            guard.channel_open_direct_tcpip(r_host, target_port, "127.0.0.1", 0),
                        )
                        .await
                        .ok()
                        .and_then(Result::ok)
                    };
                    if let Some(channel) = chan_opt {
                        let mut ssh_stream = channel.into_stream();
                        let _ = tokio::io::copy_bidirectional(&mut tcp_stream, &mut ssh_stream).await;
                    }
                });
            }
        });

        Ok((local_port, join, new_fp))
    }

    fn is_channel_open_rejection(msg: &str) -> bool {
        let lower = msg.to_ascii_lowercase();
        lower.contains("refused")
            || lower.contains("prohibited")
            || lower.contains("connectfailed")
            || lower.contains("openfailure")
    }

    fn format_forward_error(remote_host: &str, remote_port: u16, raw: &str) -> String {
        let lower = raw.to_ascii_lowercase();
        if lower.contains("refused") || lower.contains("connectfailed") {
            return format!(
                "SSH_FORWARD_REFUSED: 转发到远端 {}:{} 被拒绝：请核对宝塔面板端口号是否为 {}（可在服务器执行 bt 14 查看）",
                remote_host, remote_port, remote_port
            );
        }
        if lower.contains("prohibited") {
            return "SSH_FORWARD_PROHIBITED: 服务器 sshd 禁用了 TCP 转发 (AllowTcpForwarding no)：请取消勾选「通过 SSH 本地回环转发」改用直连，或在 sshd_config 开启转发".to_string();
        }
        format!("SSH 转发到远端 {}:{} 失败: {}", remote_host, remote_port, raw)
    }

    /// 保存前或手动测试 SSH 连接（探测 OS 与 Docker）。
    pub async fn test_connection(
        server: &ServerConfig,
        auth: &SshAuthMaterial,
    ) -> SshTestResult {
        let started = Instant::now();
        match establish_connection(server, auth).await {
            Ok(outcome) => {
                let probe_cmd = "sh -c 'uname -sr; (cat /etc/os-release 2>/dev/null | grep -E \"^PRETTY_NAME=\" | head -n 1 | cut -d= -f2- | tr -d \"\\\"\"); command -v docker >/dev/null 2>&1 && echo __HAS_DOCKER__ || true'";
                let (os_info, has_docker) = match run_exec_on_handle(&outcome.handle, probe_cmd, 10).await {
                    Ok(res) => {
                        let mut lines: Vec<&str> = res
                            .stdout
                            .lines()
                            .map(|l| l.trim())
                            .filter(|l| !l.is_empty())
                            .collect();
                        let docker = lines.iter().any(|l| *l == "__HAS_DOCKER__");
                        lines.retain(|l| *l != "__HAS_DOCKER__");
                        let os = if lines.len() >= 2 {
                            format!("{} ({})", lines[1], lines[0])
                        } else {
                            lines.join(" ")
                        };
                        (os, docker)
                    }
                    Err(_) => (String::new(), false),
                };
                let message = match outcome.used_proxy {
                    Some(ref p) => format!("SSH 连接与认证成功（经代理 {}）", p),
                    None => "SSH 连接与认证成功".to_string(),
                };
                SshTestResult {
                    ok: true,
                    message,
                    fingerprint: outcome.observed_fingerprint,
                    os_info,
                    has_docker,
                    latency_ms: started.elapsed().as_millis() as u64,
                }
            }
            Err(err) => SshTestResult {
                ok: false,
                message: err,
                fingerprint: String::new(),
                os_info: String::new(),
                has_docker: false,
                latency_ms: started.elapsed().as_millis() as u64,
            },
        }
    }
}
