//! 窗口状态记忆：保存/恢复窗口位置、尺寸、最大化状态。

use serde::{Deserialize, Serialize};
use tauri::{Manager, PhysicalPosition, PhysicalSize, WebviewWindow};

use crate::database::repositories::settings_repo;
use crate::state::AppState;

const KEY_WINDOW_STATE: &str = "window_state";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowState {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
}

/// 保存当前窗口状态到数据库（最小化态或离屏图标坐标直接跳过，避免覆盖正常几何状态）
pub fn save_window_state(window: &WebviewWindow, state: &AppState) {
    if window.is_minimized().unwrap_or(false) {
        return;
    }
    let Ok(pos) = window.outer_position() else { return };
    let Ok(size) = window.outer_size() else { return };
    if size.width < 400 || size.height < 300 || pos.x <= -30_000 || pos.y <= -30_000 {
        return;
    }
    let maximized = window.is_maximized().unwrap_or(false);
    let ws = WindowState {
        x: pos.x, y: pos.y,
        width: size.width, height: size.height,
        maximized,
    };
    if let Ok(json) = serde_json::to_string(&ws) {
        if let Ok(conn) = state.db.conn.lock() {
            let _ = settings_repo::set(&conn, KEY_WINDOW_STATE, &json);
        }
    }
}

/// 从数据库恢复窗口状态（若存在）
pub fn restore_window_state(window: &WebviewWindow, state: &AppState) {
    let json = {
        let Ok(conn) = state.db.conn.lock() else { return };
        match settings_repo::get(&conn, KEY_WINDOW_STATE) {
            Ok(v) => v,
            Err(_) => return,
        }
    };
    let Some(json) = json else { return };
    let Ok(ws) = serde_json::from_str::<WindowState>(&json) else { return };
    // 尺寸有效性检查
    if ws.width >= 400 && ws.height >= 300 {
        let _ = window.set_size(PhysicalSize::new(ws.width, ws.height));
        let _ = window.set_position(PhysicalPosition::new(ws.x, ws.y));
        if ws.maximized {
            let _ = window.maximize();
        }
    }
}

/// 供前端调用：主动保存窗口状态（传入 label 为 main）
pub fn save_main_window(app: &tauri::AppHandle, state: &AppState) {
    if let Some(window) = app.get_webview_window("main") {
        save_window_state(&window, state);
    }
}
