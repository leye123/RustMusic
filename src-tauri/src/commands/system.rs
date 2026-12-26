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
    /// 极致低内存模式：启动时向 WebView2 传入禁用 GPU 加速参数（大幅压低前台内存，需重启生效）
    pub low_memory_mode: bool,
    /// 当前运行进程是否实际运行在极致低内存模式下（用于界面提示是否需要重启生效）
    pub low_memory_active: bool,
    /// 鼠标悬停系统托盘图标时是否弹出迷你播放器（默认关闭）
    pub mini_hover_enabled: bool,
    /// 音乐目录变化时是否自动增量扫描（默认开启）
    pub watch_music_dirs: bool,
    /// 点播某一首时是否恢复上次进度（默认开启）
    pub resume_position: bool,
    /// 选中的输出设备 id（空串 = 系统默认）
    pub output_device: String,
    /// ReplayGain 模式：off / track / album
    pub replaygain_mode: String,
    /// 酷狗云端默认播放音质：128（标准）/ 320（高品质）/ flac（无损）/ high（Hi-Res）
    pub audio_quality: String,
    /// 网易云端默认播放音质：128（标准）/ 320（极高）/ flac（无损）/ high（Hi-Res）
    pub netease_audio_quality: String,
}

fn get_settings(state: &AppState) -> Result<AppSettings, AppError> {
    let conn = state.db.conn.lock().map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
    Ok(AppSettings {
        theme: settings_repo::get_or(&conn, "theme", "system").map_err(|e| AppError::new("DB_ERROR", e.to_string()))?,
        exit_behavior: settings_repo::get_or(&conn, "exit_behavior", "quit").map_err(|e| AppError::new("DB_ERROR", e.to_string()))?,
        minimize_to_tray: settings_repo::get_or(&conn, "minimize_to_tray", "true").map_err(|e| AppError::new("DB_ERROR", e.to_string()))? == "true",
        suspend_on_hide: settings_repo::get_or(&conn, "suspend_on_hide", "false").map_err(|e| AppError::new("DB_ERROR", e.to_string()))? == "true",
        low_memory_mode: settings_repo::get_or(&conn, "low_memory_mode", "true").map_err(|e| AppError::new("DB_ERROR", e.to_string()))? == "true",
        low_memory_active: crate::system::lifecycle::is_low_memory_mode_active(),
        mini_hover_enabled: settings_repo::get_or(&conn, "mini_hover_enabled", "false").map_err(|e| AppError::new("DB_ERROR", e.to_string()))? == "true",
        watch_music_dirs: settings_repo::get_or(&conn, "watch_music_dirs", "true").map_err(|e| AppError::new("DB_ERROR", e.to_string()))? == "true",
        resume_position: settings_repo::get_or(&conn, "resume_position", "true").map_err(|e| AppError::new("DB_ERROR", e.to_string()))? == "true",
        output_device: settings_repo::get_or(&conn, "output_device", "").map_err(|e| AppError::new("DB_ERROR", e.to_string()))?,
        replaygain_mode: settings_repo::get_or(&conn, "replaygain_mode", "off").map_err(|e| AppError::new("DB_ERROR", e.to_string()))?,
        audio_quality: crate::providers::kugou::playback::normalize_audio_quality(
            &settings_repo::get_or(&conn, "audio_quality", "128")
                .map_err(|e| AppError::new("DB_ERROR", e.to_string()))?,
        )
        .to_string(),
        netease_audio_quality: crate::providers::netease::playback::preferred_netease_quality(&conn),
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

/// 极致低内存模式（禁用 WebView2 GPU 硬件加速）：写库 + 写启动标记文件，重启应用后生效。
#[tauri::command]
pub fn set_low_memory_mode(state: State<'_, AppState>, enabled: bool) -> Result<(), AppError> {
    {
        let conn = state.db.conn.lock().map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
        settings_repo::set(&conn, "low_memory_mode", if enabled { "true" } else { "false" })
            .map_err(|e| AppError::new("DB_ERROR", e.to_string()))?;
    }
    crate::system::lifecycle::persist_low_memory_flag(enabled);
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

/// 托盘悬停弹出迷你播放器开关（默认关闭，立即生效）
#[tauri::command]
pub fn set_mini_hover_enabled(state: State<'_, AppState>, enabled: bool) -> Result<(), AppError> {
    {
        let conn = state.db.conn.lock().map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
        settings_repo::set(&conn, "mini_hover_enabled", if enabled { "true" } else { "false" })
            .map_err(|e| AppError::new("DB_ERROR", e.to_string()))?;
    }
    crate::system::mini::set_hover_enabled(enabled);
    Ok(())
}

/// 同步主窗口原生背景色与 WebView2 DefaultBackgroundColor（消除缩放时的黑白框）
#[tauri::command]
pub fn set_window_bg_color(app: tauri::AppHandle, r: u8, g: u8, b: u8) {
    #[cfg(windows)]
    {
        if let Some(win) = app.get_webview_window(crate::system::lifecycle::MAIN) {
            crate::system::window_shape::set_bg_color(&win, r, g, b);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (app, r, g, b);
    }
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

/// 枚举可用的音频输出设备
#[tauri::command]
pub fn list_output_devices() -> Result<Vec<crate::audio::OutputDevice>, AppError> {
    crate::audio::AudioEngine::list_output_devices().map_err(|e| AppError::new("AUDIO", e))
}

/// 设置 ReplayGain 模式（off / track / album），对当前曲目立即生效
#[tauri::command]
pub fn set_replaygain_mode(
    state: State<'_, AppState>,
    mode: String,
) -> Result<String, AppError> {
    let parsed = crate::audio::replaygain::RgMode::from_key(&mode);
    {
        let conn = state
            .db
            .conn
            .lock()
            .map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
        settings_repo::set(&conn, "replaygain_mode", parsed.as_key())
            .map_err(|e| AppError::new("DB_ERROR", e.to_string()))?;
    }
    if let Some(engine) = &state.audio {
        engine.set_replaygain_mode(parsed);
    }
    Ok(parsed.as_key().to_string())
}

/// 设置酷狗云端播放音质档位（128 / 320 / flac / high），下一次解析酷狗曲目时生效
#[tauri::command]
pub fn set_audio_quality(
    state: State<'_, AppState>,
    quality: String,
) -> Result<String, AppError> {
    let normalized = crate::providers::kugou::playback::normalize_audio_quality(&quality);
    {
        let conn = state
            .db
            .conn
            .lock()
            .map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
        settings_repo::set(&conn, "audio_quality", normalized)
            .map_err(|e| AppError::new("DB_ERROR", e.to_string()))?;
    }
    state.clear_failed_cache();
    Ok(normalized.to_string())
}

/// 设置网易云端播放音质档位（128 / 320 / flac / high），下一次解析网易云曲目时生效
#[tauri::command]
pub fn set_netease_audio_quality(
    state: State<'_, AppState>,
    quality: String,
) -> Result<String, AppError> {
    let normalized = crate::providers::kugou::playback::normalize_audio_quality(&quality);
    {
        let conn = state
            .db
            .conn
            .lock()
            .map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
        settings_repo::set(&conn, "netease_audio_quality", normalized)
            .map_err(|e| AppError::new("DB_ERROR", e.to_string()))?;
    }
    state.clear_failed_cache();
    Ok(normalized.to_string())
}

/// 当前实际生效的输出设备（设备被拔掉时可能与保存值不同）
#[tauri::command]
pub fn get_output_device(
    state: State<'_, AppState>,
) -> Result<crate::audio::OutputDevice, AppError> {
    state
        .audio
        .as_ref()
        .map(|engine| engine.current_output_device())
        .ok_or_else(|| AppError::new("NO_AUDIO", "音频设备不可用"))
}

/// 切换音频输出设备（id = null 表示系统默认）。
///
/// 换设备会让输出采样率/声道变化，所以播放中切换时：暂停 → 换流 → 重开当前曲 → 跳回原位置。
/// 不重开的话重采样器还按旧采样率走，声音会变调。
#[tauri::command]
pub fn set_output_device(
    state: State<'_, AppState>,
    id: Option<String>,
) -> Result<crate::audio::OutputDevice, AppError> {
    let Some(engine) = &state.audio else {
        return Err(AppError::new("NO_AUDIO", "音频设备不可用"));
    };
    // 先落库：即使切换失败，下次启动也会再试一次
    {
        let conn = state
            .db
            .conn
            .lock()
            .map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
        settings_repo::set(&conn, "output_device", id.as_deref().unwrap_or(""))
            .map_err(|e| AppError::new("DB_ERROR", e.to_string()))?;
    }

    let snapshot = state.player_state();
    let index = state.queue().iter().position(|s| Some(s.id) == snapshot.current_song_id);
    if snapshot.playing {
        let _ = state.send_audio_sync(crate::audio::PlayerCommand::Pause);
    }
    let actual = engine
        .set_output_device(id)
        .map_err(|e| AppError::new("AUDIO", e))?;
    // 新设备的采样率可能不同：均衡器系数是按采样率算的，必须重算一次
    engine.set_eq(engine.eq_settings());
    if snapshot.playing {
        if let Some(idx) = index {
            let songs = state.queue();
            let _ = state.send_audio_sync(crate::audio::PlayerCommand::PlayQueue {
                songs,
                start_index: idx,
            });
            if snapshot.position_ms > 0 {
                let _ = state.send_audio_sync(crate::audio::PlayerCommand::Seek(
                    snapshot.position_ms as f64 / 1000.0,
                ));
            }
        }
    }
    Ok(actual)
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

/// 获取全局快捷键配置及每一项在当前系统中的注册状态（是否生效 / 是否与其他软件冲突）
#[tauri::command]
pub fn get_global_shortcuts(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<crate::system::hotkey::GlobalShortcutsStatus, AppError> {
    Ok(crate::system::hotkey::current_status(&app, &state))
}

/// 切换全局快捷键总开关（立即生效并持久化）
#[tauri::command]
pub fn set_global_shortcuts_enabled(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<crate::system::hotkey::GlobalShortcutsStatus, AppError> {
    crate::system::hotkey::set_enabled(&app, &state, enabled)
}

/// 修改或解绑单项全局快捷键（`accelerator` 为空串表示清空解绑），立即重注册并返回最新冲突状态
#[tauri::command]
pub fn update_global_shortcut(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    id: String,
    accelerator: String,
) -> Result<crate::system::hotkey::GlobalShortcutsStatus, AppError> {
    crate::system::hotkey::update_shortcut(&app, &state, &id, &accelerator)
}

/// 一键恢复默认全局快捷键并重新注册
#[tauri::command]
pub fn reset_global_shortcuts(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<crate::system::hotkey::GlobalShortcutsStatus, AppError> {
    crate::system::hotkey::reset_defaults(&app, &state)
}

/// 设置页录制新快捷键期间临时暂停/恢复系统热键捕获
#[tauri::command]
pub fn set_global_shortcuts_recording(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    recording: bool,
) {
    crate::system::hotkey::set_recording_paused(&app, &state, recording);
}
