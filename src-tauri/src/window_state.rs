use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use tauri::{PhysicalPosition, PhysicalSize, Position, Size, WebviewWindow, Window};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WindowState {
    pub maximized: bool,
    pub width: u32,
    pub height: u32,
    pub x: Option<i32>,
    pub y: Option<i32>,
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            maximized: true, // 首次启动默认最大化铺满工作区
            width: 1280,
            height: 820,
            x: None,
            y: None,
        }
    }
}

pub struct WindowStateManager {
    path: PathBuf,
    state: Mutex<WindowState>,
    ready: AtomicBool,
}

impl WindowStateManager {
    pub fn open_default() -> Self {
        let path = dirs::data_dir()
            .map(|d| d.join("server-ops-desktop").join("window_state.json"))
            .unwrap_or_else(|| PathBuf::from("window_state.json"));
        Self::open_at(path)
    }

    pub fn open_at(path: PathBuf) -> Self {
        let initial = load_state_from_path(&path).unwrap_or_default();
        Self {
            path,
            state: Mutex::new(initial),
            ready: AtomicBool::new(false),
        }
    }

    pub fn apply_to_window(&self, win: &WebviewWindow) {
        let snap = self.state.lock().map(|g| g.clone()).unwrap_or_default();

        if snap.width >= 600 && snap.height >= 400 {
            let _ = win.set_size(Size::Physical(PhysicalSize::new(snap.width, snap.height)));
        }

        if let (Some(x), Some(y)) = (snap.x, snap.y) {
            if is_position_on_any_monitor(win, x, y, snap.width, snap.height) {
                let _ = win.set_position(Position::Physical(PhysicalPosition::new(x, y)));
            }
        }

        if snap.maximized {
            let _ = win.maximize();
        }

        let _ = win.show();
        let _ = win.set_focus();
        self.ready.store(true, Ordering::SeqCst);
    }

    pub fn record_from_window(&self, win: &Window) {
        if !self.ready.load(Ordering::SeqCst) || win.is_minimized().unwrap_or(false) {
            return;
        }
        self.update_metrics(
            win.is_maximized().unwrap_or(false),
            win.inner_size().ok().map(|s| (s.width, s.height)),
            win.outer_position().ok().map(|p| (p.x, p.y)),
        );
    }

    pub fn record_from_webview(&self, win: &WebviewWindow) {
        if !self.ready.load(Ordering::SeqCst) || win.is_minimized().unwrap_or(false) {
            return;
        }
        self.update_metrics(
            win.is_maximized().unwrap_or(false),
            win.inner_size().ok().map(|s| (s.width, s.height)),
            win.outer_position().ok().map(|p| (p.x, p.y)),
        );
    }

    pub fn update_metrics(
        &self,
        is_maximized: bool,
        size: Option<(u32, u32)>,
        pos: Option<(i32, i32)>,
    ) {
        let Ok(mut guard) = self.state.lock() else {
            return;
        };
        let mut changed = false;

        if is_maximized {
            if !guard.maximized {
                guard.maximized = true;
                changed = true;
            }
        } else {
            if guard.maximized {
                guard.maximized = false;
                changed = true;
            }
            if let Some((w, h)) = size {
                if w >= 600 && h >= 400 && (guard.width != w || guard.height != h) {
                    guard.width = w;
                    guard.height = h;
                    changed = true;
                }
            }
            if let Some((x, y)) = pos {
                // 过滤 Windows 最小化时的 -32000 异常坐标
                if x > -10000 && y > -10000 && (guard.x != Some(x) || guard.y != Some(y)) {
                    guard.x = Some(x);
                    guard.y = Some(y);
                    changed = true;
                }
            }
        }

        if changed {
            let snapshot = guard.clone();
            drop(guard);
            let _ = save_state_to_path(&self.path, &snapshot);
        }
    }
}

fn is_position_on_any_monitor(win: &WebviewWindow, x: i32, y: i32, w: u32, h: u32) -> bool {
    if x <= -10000 || y <= -10000 {
        return false;
    }
    let Ok(monitors) = win.available_monitors() else {
        return true;
    };
    if monitors.is_empty() {
        return true;
    }
    let win_right = x.saturating_add(w as i32);
    let win_bottom = y.saturating_add(h as i32);
    monitors.iter().any(|m| {
        let mp = m.position();
        let ms = m.size();
        let m_right = mp.x.saturating_add(ms.width as i32);
        let m_bottom = mp.y.saturating_add(ms.height as i32);
        win_right > mp.x + 80 && x < m_right - 80 && win_bottom > mp.y + 60 && y < m_bottom - 60
    })
}

fn load_state_from_path(path: &Path) -> Option<WindowState> {
    let raw = std::fs::read_to_string(path).ok()?;
    let mut parsed: WindowState = serde_json::from_str(&raw).ok()?;
    if parsed.width < 600 || parsed.height < 400 {
        parsed.width = 1280;
        parsed.height = 820;
    }
    Some(parsed)
}

fn save_state_to_path(path: &Path, state: &WindowState) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    let json = serde_json::to_string_pretty(state).map_err(|e| e.to_string())?;
    std::fs::write(path, json).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_window_state_default_update_and_persistence() {
        let path = std::env::temp_dir().join(format!("serverops_win_state_{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);

        // 首次默认最大化
        let mgr = WindowStateManager::open_at(path.clone());
        assert_eq!(mgr.state.lock().unwrap().maximized, true);

        // 模拟用户还原并拖动调整到 1440x900 @ (100, 80)
        mgr.update_metrics(false, Some((1440, 900)), Some((100, 80)));
        {
            let s = mgr.state.lock().unwrap();
            assert!(!s.maximized);
            assert_eq!(s.width, 1440);
            assert_eq!(s.height, 900);
            assert_eq!(s.x, Some(100));
            assert_eq!(s.y, Some(80));
        }

        // 模拟用户再次最大化：应保留非最大化尺寸 (1440x900)，仅改 maximized = true
        mgr.update_metrics(true, Some((1920, 1080)), Some((0, 0)));
        {
            let s = mgr.state.lock().unwrap();
            assert!(s.maximized);
            assert_eq!(s.width, 1440);
            assert_eq!(s.height, 900);
        }

        // 过滤最小化异常坐标 (-32000) 与过小尺寸
        mgr.update_metrics(false, Some((160, 28)), Some((-32000, -32000)));
        {
            let s = mgr.state.lock().unwrap();
            assert_eq!(s.width, 1440);
            assert_eq!(s.height, 900);
            assert_eq!(s.x, Some(100));
            assert_eq!(s.y, Some(80));
        }

        // 重新加载磁盘验证持久化往返一致
        let reloaded = WindowStateManager::open_at(path.clone());
        let s2 = reloaded.state.lock().unwrap();
        assert!(!s2.maximized);
        assert_eq!(s2.width, 1440);
        assert_eq!(s2.height, 900);
        assert_eq!(s2.x, Some(100));
        assert_eq!(s2.y, Some(80));

        let _ = std::fs::remove_file(&path);
    }
}
