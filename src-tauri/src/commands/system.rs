//! 系统功能命令：设置、窗口控制、托盘。

use tauri::{Manager, State};

use crate::database::repositories::settings_repo;
use crate::error::AppError;
use crate::state::AppState;
use crate::system::window::save_main_window;

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    pub theme: String,
    pub exit_behavior: String,
    pub minimize_to_tray: bool,
    /// 窗口隐藏时是否挂起 WebView2（省内存，默认关闭）
    pub suspend_on_hide: bool,
}

fn get_settings(state: &AppState) -> Result<AppSettings, AppError> {
    let conn = state.db.conn.lock().map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
    Ok(AppSettings {
        theme: settings_repo::get_or(&conn, "theme", "system").map_err(|e| AppError::new("DB_ERROR", e.to_string()))?,
        exit_behavior: settings_repo::get_or(&conn, "exit_behavior", "quit").map_err(|e| AppError::new("DB_ERROR", e.to_string()))?,
        minimize_to_tray: settings_repo::get_or(&conn, "minimize_to_tray", "true").map_err(|e| AppError::new("DB_ERROR", e.to_string()))? == "true",
        suspend_on_hide: settings_repo::get_or(&conn, "suspend_on_hide", "false").map_err(|e| AppError::new("DB_ERROR", e.to_string()))? == "true",
    })
}

#[tauri::command]
pub fn get_app_settings(state: State<'_, AppState>) -> Result<AppSettings, AppError> {
    get_settings(&state)
}

#[tauri::command]
pub fn set_theme(state: State<'_, AppState>, theme: String) -> Result<(), AppError> {
    let conn = state.db.conn.lock().map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
    settings_repo::set(&conn, "theme", &theme).map_err(|e| AppError::new("DB_ERROR", e.to_string()))
}

#[tauri::command]
pub fn set_exit_behavior(state: State<'_, AppState>, behavior: String) -> Result<(), AppError> {
    let conn = state.db.conn.lock().map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
    settings_repo::set(&conn, "exit_behavior", &behavior).map_err(|e| AppError::new("DB_ERROR", e.to_string()))
}

/// 窗口隐藏时挂起 WebView2：写库 + 立即切换运行时开关（无需重启）。
#[tauri::command]
pub fn set_suspend_on_hide(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<(), AppError> {
    {
        let conn = state.db.conn.lock().map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
        settings_repo::set(&conn, "suspend_on_hide", if enabled { "true" } else { "false" })
            .map_err(|e| AppError::new("DB_ERROR", e.to_string()))?;
    }
    let _ = app; // 目前不需要额外广播，前端已自行更新本地状态
    crate::system::lifecycle::set_suspend_enabled(crate::system::lifecycle::MAIN, enabled);
    Ok(())
}

#[tauri::command]
pub fn set_minimize_to_tray(state: State<'_, AppState>, enabled: bool) -> Result<(), AppError> {
    let conn = state.db.conn.lock().map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
    settings_repo::set(&conn, "minimize_to_tray", &enabled.to_string())
        .map_err(|e| AppError::new("DB_ERROR", e.to_string()))
}

/// 主动保存窗口状态
#[tauri::command]
pub fn save_window_state(app: tauri::AppHandle, state: State<'_, AppState>) -> Result<(), AppError> {
    save_main_window(&app, &state);
    Ok(())
}

/// 显示主窗口：迷你面板双击、托盘菜单共用同一路径（挂起态会先唤醒再显示）
#[tauri::command]
pub fn show_main_window(app: tauri::AppHandle) {
    // 面板本来就悬在主窗口上方，不收起会挡住刚显示出来的窗口
    crate::system::mini::hide(&app);
    crate::system::lifecycle::show_main_window(&app);
}

/// 设置睡眠定时器（minutes = null/0 表示取消），返回剩余秒数
#[tauri::command]
pub fn set_sleep_timer(app: tauri::AppHandle, minutes: Option<u32>) -> u64 {
    crate::system::sleep_timer::set(&app, minutes);
    crate::system::sleep_timer::remaining_secs()
}

/// 查询睡眠定时器剩余秒数（0 表示未启用）
#[tauri::command]
pub fn get_sleep_timer() -> u64 {
    crate::system::sleep_timer::remaining_secs()
}

/// 最小化到托盘
#[tauri::command]
pub fn minimize_to_tray(app: tauri::AppHandle) -> Result<(), AppError> {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.hide();
    }
    Ok(())
}
