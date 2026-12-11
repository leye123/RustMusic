//! 系统功能命令：设置、窗口控制、托盘。

use tauri::{Manager, State};

use crate::audio::eq::{EqSettings, BANDS_HZ, MAX_GAIN_DB};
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
    /// 音乐目录变化时是否自动增量扫描（默认开启）
    pub watch_music_dirs: bool,
    /// 点播某一首时是否恢复上次进度（默认开启）
    pub resume_position: bool,
}

fn get_settings(state: &AppState) -> Result<AppSettings, AppError> {
    let conn = state.db.conn.lock().map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
    Ok(AppSettings {
        theme: settings_repo::get_or(&conn, "theme", "system").map_err(|e| AppError::new("DB_ERROR", e.to_string()))?,
        exit_behavior: settings_repo::get_or(&conn, "exit_behavior", "quit").map_err(|e| AppError::new("DB_ERROR", e.to_string()))?,
        minimize_to_tray: settings_repo::get_or(&conn, "minimize_to_tray", "true").map_err(|e| AppError::new("DB_ERROR", e.to_string()))? == "true",
        suspend_on_hide: settings_repo::get_or(&conn, "suspend_on_hide", "false").map_err(|e| AppError::new("DB_ERROR", e.to_string()))? == "true",
        watch_music_dirs: settings_repo::get_or(&conn, "watch_music_dirs", "true").map_err(|e| AppError::new("DB_ERROR", e.to_string()))? == "true",
        resume_position: settings_repo::get_or(&conn, "resume_position", "true").map_err(|e| AppError::new("DB_ERROR", e.to_string()))? == "true",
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

/// 目录变化自动扫描开关（监听线程 10 秒内自行生效，不需要重启）
#[tauri::command]
pub fn set_watch_music_dirs(state: State<'_, AppState>, enabled: bool) -> Result<(), AppError> {
    let conn = state.db.conn.lock().map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
    settings_repo::set(&conn, "watch_music_dirs", if enabled { "true" } else { "false" })
        .map_err(|e| AppError::new("DB_ERROR", e.to_string()))
}

/// 续播开关：点播某一首时是否跳回上次进度
#[tauri::command]
pub fn set_resume_position(state: State<'_, AppState>, enabled: bool) -> Result<(), AppError> {
    let conn = state.db.conn.lock().map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
    settings_repo::set(&conn, "resume_position", if enabled { "true" } else { "false" })
        .map_err(|e| AppError::new("DB_ERROR", e.to_string()))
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

/// 均衡器的频段中心频率与最大增益（前端画滑块时用，避免两边各写一份常量）
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EqMeta {
    pub bands: Vec<f32>,
    pub max_gain_db: f32,
}

#[tauri::command]
pub fn get_eq_meta() -> EqMeta {
    EqMeta { bands: BANDS_HZ.to_vec(), max_gain_db: MAX_GAIN_DB }
}

/// 当前均衡器设置
#[tauri::command]
pub fn get_eq_settings(state: State<'_, AppState>) -> Result<EqSettings, AppError> {
    Ok(state
        .audio
        .as_ref()
        .map(|e| e.eq_settings())
        .unwrap_or_default())
}

/// 保存并立即应用均衡器设置（含开关），返回规整后的实际值
#[tauri::command]
pub fn set_eq_settings(
    state: State<'_, AppState>,
    settings: EqSettings,
) -> Result<EqSettings, AppError> {
    let settings = settings.sanitized();
    {
        let conn = state
            .db
            .conn
            .lock()
            .map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
        let text = serde_json::to_string(&settings)
            .map_err(|e| AppError::new("DB_ERROR", e.to_string()))?;
        settings_repo::set(&conn, "eq_settings", &text)
            .map_err(|e| AppError::new("DB_ERROR", e.to_string()))?;
    }
    if let Some(engine) = &state.audio {
        engine.set_eq(settings.clone());
    }
    Ok(settings)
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
