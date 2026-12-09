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
}

fn get_settings(state: &AppState) -> Result<AppSettings, AppError> {
    let conn = state.db.conn.lock().map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
    Ok(AppSettings {
        theme: settings_repo::get_or(&conn, "theme", "system").map_err(|e| AppError::new("DB_ERROR", e.to_string()))?,
        exit_behavior: settings_repo::get_or(&conn, "exit_behavior", "quit").map_err(|e| AppError::new("DB_ERROR", e.to_string()))?,
        minimize_to_tray: settings_repo::get_or(&conn, "minimize_to_tray", "true").map_err(|e| AppError::new("DB_ERROR", e.to_string()))? == "true",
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

/// 最小化到托盘
#[tauri::command]
pub fn minimize_to_tray(app: tauri::AppHandle) -> Result<(), AppError> {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.hide();
    }
    Ok(())
}
