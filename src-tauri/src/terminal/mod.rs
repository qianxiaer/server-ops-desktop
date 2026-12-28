use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use russh::client::Msg;
use russh::{ChannelMsg, ChannelWriteHalf};
use tauri::{AppHandle, Emitter};
use tokio::sync::Mutex as AsyncMutex;

use crate::models::{TermClosedEvent, TermOpenResult, TermOutputEvent};
use crate::monitor::AppState;

const OUTPUT_BATCH_MAX_BYTES: usize = 16 * 1024;
const OUTPUT_BATCH_DELAY_MS: u64 = 12;
const INPUT_CHUNK_SIZE: usize = 4096;

struct TerminalSession {
    write_half: Arc<AsyncMutex<ChannelWriteHalf<Msg>>>,
    reader_task: tokio::task::JoinHandle<()>,
}

/// 交互式 SSH PTY 会话管理器。
pub struct TerminalManager {
    sessions: Arc<AsyncMutex<HashMap<String, TerminalSession>>>,
    seq: AtomicU64,
}

impl TerminalManager {
    pub fn new() -> Self {
        Self {
            sessions: Arc::new(AsyncMutex::new(HashMap::new())),
            seq: AtomicU64::new(1),
        }
    }

    pub async fn open_session(
        &self,
        app: &AppHandle,
        state: &AppState,
        server_id: i64,
        cols: u32,
        rows: u32,
        initial_dir: Option<String>,
    ) -> Result<TermOpenResult, String> {
        let srv = state
            .db
            .get_server(server_id)?
            .ok_or_else(|| "服务器节点不存在".to_string())?;
        let auth = state.resolve_server_auth(&srv, None)?;

        let (channel, new_fp) = state
            .ssh_pool
            .open_shell_channel(&srv, &auth)
            .await?;
        if let Some(fp) = new_fp {
            let _ = state.db.update_server_fingerprint(server_id, &fp);
        }

        let (cols, rows) = clamp_pty_size(cols, rows);
        tokio::time::timeout(
            Duration::from_secs(12),
            channel.request_pty(true, "xterm-256color", cols, rows, 0, 0, &[]),
        )
        .await
        .map_err(|_| "请求远端 PTY 伪终端超时".to_string())?
        .map_err(|e| format!("请求远端 PTY 伪终端失败: {}", e))?;

        tokio::time::timeout(Duration::from_secs(12), channel.request_shell(true))
            .await
            .map_err(|_| "启动远端交互 Shell 超时".to_string())?
            .map_err(|e| format!("启动远端交互 Shell 失败: {}", e))?;

        let (mut read_half, write_half) = channel.split();
        let write_arc = Arc::new(AsyncMutex::new(write_half));

        if let Some(dir) = initial_dir.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
            let cmd = format!("cd {} && clear\r", shell_quote_posix(dir));
            let guard = write_arc.lock().await;
            let _ = guard.data(cmd.as_bytes()).await;
        }

        let seq_no = self.seq.fetch_add(1, Ordering::Relaxed);
        let session_id = format!("term-{}-{}", server_id, seq_no);

        let sessions_ref = self.sessions.clone();
        let app_handle = app.clone();
        let sid = session_id.clone();

        let reader_task = tokio::spawn(async move {
            let mut batch: Vec<u8> = Vec::with_capacity(4096);
            let close_reason: String;
            let mut exit_code: Option<u32> = None;

            loop {
                let wait_fut = read_half.wait();
                let msg_opt = if batch.is_empty() {
                    wait_fut.await
                } else {
                    match tokio::time::timeout(
                        Duration::from_millis(OUTPUT_BATCH_DELAY_MS),
                        wait_fut,
                    )
                    .await
                    {
                        Ok(inner) => inner,
                        Err(_) => {
                            emit_output_chunk(&app_handle, &sid, &mut batch);
                            continue;
                        }
                    }
                };

                match msg_opt {
                    Some(ChannelMsg::Data { data }) => {
                        batch.extend_from_slice(&data);
                        if batch.len() >= OUTPUT_BATCH_MAX_BYTES {
                            emit_output_chunk(&app_handle, &sid, &mut batch);
                        }
                    }
                    Some(ChannelMsg::ExtendedData { data, .. }) => {
                        batch.extend_from_slice(&data);
                        if batch.len() >= OUTPUT_BATCH_MAX_BYTES {
                            emit_output_chunk(&app_handle, &sid, &mut batch);
                        }
                    }
                    Some(ChannelMsg::ExitStatus { exit_status }) => {
                        exit_code = Some(exit_status);
                    }
                    Some(ChannelMsg::Eof) => {
                        close_reason = match exit_code {
                            Some(code) => format!("远端 Shell 已退出 (exit {})", code),
                            None => "远端连接到达 EOF".to_string(),
                        };
                        break;
                    }
                    Some(ChannelMsg::Close) | None => {
                        close_reason = match exit_code {
                            Some(code) => format!("终端通道已关闭 (exit {})", code),
                            None => "终端通道已关闭".to_string(),
                        };
                        break;
                    }
                    _ => {}
                }
            }

            if !batch.is_empty() {
                emit_output_chunk(&app_handle, &sid, &mut batch);
            }

            {
                let mut map = sessions_ref.lock().await;
                map.remove(&sid);
            }

            let _ = app_handle.emit(
                "terminal-closed",
                TermClosedEvent {
                    session_id: sid,
                    reason: close_reason,
                },
            );
        });

        {
            let mut map = self.sessions.lock().await;
            map.insert(
                session_id.clone(),
                TerminalSession {
                    write_half: write_arc,
                    reader_task,
                },
            );
        }

        Ok(TermOpenResult {
            session_id,
            server_id,
            server_name: srv.name,
        })
    }

    pub async fn write_input(&self, session_id: &str, data: &str) -> Result<(), String> {
        let write_half = {
            let map = self.sessions.lock().await;
            map.get(session_id)
                .map(|s| s.write_half.clone())
                .ok_or_else(|| "终端会话不存在或已关闭".to_string())?
        };
        let guard = write_half.lock().await;
        for chunk in chunk_input_bytes(data.as_bytes(), INPUT_CHUNK_SIZE) {
            guard
                .data(chunk)
                .await
                .map_err(|e| format!("写入终端输入失败: {}", e))?;
        }
        Ok(())
    }

    pub async fn resize(&self, session_id: &str, cols: u32, rows: u32) -> Result<(), String> {
        let write_half = {
            let map = self.sessions.lock().await;
            map.get(session_id)
                .map(|s| s.write_half.clone())
                .ok_or_else(|| "终端会话不存在或已关闭".to_string())?
        };
        let (cols, rows) = clamp_pty_size(cols, rows);
        let guard = write_half.lock().await;
        guard
            .window_change(cols, rows, 0, 0)
            .await
            .map_err(|e| format!("同步终端窗口尺寸失败: {}", e))
    }

    pub async fn close_session(&self, session_id: &str) -> Result<(), String> {
        let session = {
            let mut map = self.sessions.lock().await;
            map.remove(session_id)
        };
        if let Some(sess) = session {
            {
                let guard = sess.write_half.lock().await;
                let _ = guard.eof().await;
                let _ = guard.close().await;
            }
            sess.reader_task.abort();
        }
        Ok(())
    }

    pub async fn close_all(&self) {
        let all: Vec<TerminalSession> = {
            let mut map = self.sessions.lock().await;
            map.drain().map(|(_, v)| v).collect()
        };
        for sess in all {
            {
                let guard = sess.write_half.lock().await;
                let _ = guard.eof().await;
                let _ = guard.close().await;
            }
            sess.reader_task.abort();
        }
    }
}

fn emit_output_chunk(app: &AppHandle, session_id: &str, batch: &mut Vec<u8>) {
    if batch.is_empty() {
        return;
    }
    let data_b64 = STANDARD.encode(&batch[..]);
    batch.clear();
    let _ = app.emit(
        "terminal-output",
        TermOutputEvent {
            session_id: session_id.to_string(),
            data_b64,
        },
    );
}

pub fn clamp_pty_size(cols: u32, rows: u32) -> (u32, u32) {
    (cols.clamp(20, 500), rows.clamp(5, 200))
}

pub fn shell_quote_posix(raw: &str) -> String {
    let escaped = raw.replace('\'', "'\"'\"'");
    format!("'{}'", escaped)
}

pub fn chunk_input_bytes(bytes: &[u8], chunk_size: usize) -> Vec<&[u8]> {
    if bytes.is_empty() {
        return Vec::new();
    }
    bytes.chunks(chunk_size.max(1)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_clamp_pty_size() {
        assert_eq!(clamp_pty_size(0, 1), (20, 5));
        assert_eq!(clamp_pty_size(120, 36), (120, 36));
        assert_eq!(clamp_pty_size(999, 999), (500, 200));
    }

    #[test]
    fn test_shell_quote_posix() {
        assert_eq!(shell_quote_posix("/www/wwwroot"), "'/www/wwwroot'");
        assert_eq!(
            shell_quote_posix("/var/my app/测试'目录"),
            "'/var/my app/测试'\"'\"'目录'"
        );
    }

    #[test]
    fn test_chunk_input_bytes() {
        assert!(chunk_input_bytes(&[], 4096).is_empty());
        let payload = vec![b'a'; 9000];
        let chunks = chunk_input_bytes(&payload, 4096);
        assert_eq!(chunks.len(), 3);
        assert_eq!(chunks[0].len(), 4096);
        assert_eq!(chunks[1].len(), 4096);
        assert_eq!(chunks[2].len(), 808);
    }
}
