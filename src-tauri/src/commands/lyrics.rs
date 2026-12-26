//! 歌词生态与桌面悬浮歌词 Tauri IPC 命令集合。

use serde::Deserialize;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::lyrics::manager::{
    clear_binding_for_song, import_lyric_for_song, import_translation_for_song,
    refresh_platform_lyrics_for_song, resolve_song_ref, save_manual_translations_for_song,
    search_local_lyric_files, LocalLyricCandidate,
};
use crate::lyrics::model::{AudioTagSummary, Lyrics};
use crate::state::AppState;
use crate::system::desktop_lyrics::{
    self, DesktopLyricsConfig, LyricDisplaySettings,
};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManualTranslationEdit {
    pub line_index: usize,
    pub time_ms: u64,
    pub text: String,
}

fn emit_lyrics_updated(app: &AppHandle, song_id: i64) {
    let _ = app.emit("lyrics-updated", song_id);
}

/// 导入并绑定指定歌曲的主歌词（支持直接本地路径或前端文件选择器读取的文本内容）
#[tauri::command]
pub async fn import_song_lyrics(
    app: AppHandle,
    state: State<'_, AppState>,
    song_id: i64,
    file_path: Option<String>,
    file_name: Option<String>,
    content: Option<String>,
) -> Result<Lyrics, String> {
    let res = import_lyric_for_song(&state, song_id, file_path, file_name, content).await?;
    emit_lyrics_updated(&app, song_id);
    Ok(res)
}

/// 导入并关联指定歌曲的翻译歌词文件
#[tauri::command]
pub async fn import_song_translation(
    app: AppHandle,
    state: State<'_, AppState>,
    song_id: i64,
    lang: Option<String>,
    file_path: Option<String>,
    file_name: Option<String>,
    content: Option<String>,
) -> Result<Lyrics, String> {
    let res = import_translation_for_song(
        &state,
        song_id,
        lang.unwrap_or_else(|| "zh".to_string()),
        file_path,
        file_name,
        content,
    )
    .await?;
    emit_lyrics_updated(&app, song_id);
    Ok(res)
}

/// 保存用户手动编辑的单行/多行翻译（最高优先级，绝不被在线歌词覆盖）
#[tauri::command]
pub async fn save_song_translations(
    app: AppHandle,
    state: State<'_, AppState>,
    song_id: i64,
    lang: Option<String>,
    edits: Vec<ManualTranslationEdit>,
) -> Result<Lyrics, String> {
    let mapped: Vec<(usize, u64, String)> = edits
        .into_iter()
        .map(|e| (e.line_index, e.time_ms, e.text))
        .collect();
    let res = save_manual_translations_for_song(
        &state,
        song_id,
        lang.unwrap_or_else(|| "zh".to_string()),
        mapped,
    )
    .await?;
    emit_lyrics_updated(&app, song_id);
    Ok(res)
}

/// 主动从平台（酷狗 KRC / 网易云 v1 YRC+双语）拉取逐字与双语歌词并保存到本地
#[tauri::command]
pub async fn fetch_platform_lyrics(
    app: AppHandle,
    state: State<'_, AppState>,
    song_id: i64,
    save_next_to_audio: Option<bool>,
) -> Result<Lyrics, String> {
    let res = refresh_platform_lyrics_for_song(&state, song_id, save_next_to_audio.unwrap_or(false)).await?;
    emit_lyrics_updated(&app, song_id);
    Ok(res)
}

/// 解除歌曲的自定义歌词/翻译绑定并回退默认自动源
#[tauri::command]
pub async fn clear_song_lyric_binding(
    app: AppHandle,
    state: State<'_, AppState>,
    song_id: i64,
    clear_lyric: Option<bool>,
    clear_translation: Option<bool>,
    clear_manual: Option<bool>,
) -> Result<Lyrics, String> {
    let res = clear_binding_for_song(
        &state,
        song_id,
        clear_lyric.unwrap_or(true),
        clear_translation.unwrap_or(false),
        clear_manual.unwrap_or(false),
    )
    .await?;
    emit_lyrics_updated(&app, song_id);
    Ok(res)
}

/// 只读解析本地歌曲音频标签与内嵌歌词摘要（绝不修改原音频）
#[tauri::command]
pub async fn read_song_audio_tags(
    state: State<'_, AppState>,
    song_id: i64,
) -> Result<Option<AudioTagSummary>, String> {
    let Some(song_ref) = resolve_song_ref(&state, song_id)? else {
        return Ok(None);
    };
    let Some(local_path) = song_ref.local_path else {
        return Ok(None);
    };
    tauri::async_runtime::spawn_blocking(move || {
        crate::lyrics::tags::read_audio_tag_summary(&local_path)
    })
    .await
    .map_err(|e| format!("读取音频标签失败：{}", e))?
    .map(Some)
}

/// 搜索已配置本地音乐目录与导入目录下的本地歌词文件（`.lrc`/`.elrc`/`.ttml`/`.yrc`/`.krc`）
#[tauri::command]
pub async fn search_local_lyrics(
    app: AppHandle,
    query: String,
    limit: Option<usize>,
) -> Result<Vec<LocalLyricCandidate>, String> {
    let lim = limit.unwrap_or(40);
    tauri::async_runtime::spawn_blocking(move || {
        let st = app.state::<AppState>();
        search_local_lyric_files(&st, &query, lim)
    })
    .await
    .map_err(|e| format!("搜索本地歌词任务异常：{}", e))?
}

/// 读取应用内歌词展示设置（双语模式、字体、配色、逐字动效）
#[tauri::command]
pub fn get_lyric_display_settings(state: State<'_, AppState>) -> LyricDisplaySettings {
    desktop_lyrics::load_display_settings(&state)
}

/// 保存并广播应用内歌词展示设置
#[tauri::command]
pub fn set_lyric_display_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    mut settings: LyricDisplaySettings,
) -> Result<LyricDisplaySettings, String> {
    settings.sanitize();
    desktop_lyrics::save_display_settings(&state, &settings)?;
    let _ = app.emit("lyric-display-settings", settings.clone());
    Ok(settings)
}

/// 读取桌面悬浮歌词完整配置
#[tauri::command]
pub fn get_desktop_lyrics_config(state: State<'_, AppState>) -> DesktopLyricsConfig {
    desktop_lyrics::load_config(&state)
}

/// 更新并持久化桌面悬浮歌词配置（异步执行；默认不改动窗口位置与尺寸，仅在 `apply_size=true` 时调整尺寸）
#[tauri::command]
pub async fn set_desktop_lyrics_config(
    app: AppHandle,
    config: DesktopLyricsConfig,
    apply_size: Option<bool>,
) -> Result<DesktopLyricsConfig, String> {
    tauri::async_runtime::spawn_blocking(move || {
        desktop_lyrics::update_config(&app, config, apply_size.unwrap_or(false))
    })
    .await
    .map_err(|e| format!("更新桌面歌词配置失败：{}", e))?
}

/// 切换桌面悬浮歌词显示/隐藏（异步后台建窗，彻底根治首次打开卡顿卡死）
#[tauri::command]
pub async fn toggle_desktop_lyrics(app: AppHandle) -> Result<DesktopLyricsConfig, String> {
    tauri::async_runtime::spawn_blocking(move || desktop_lyrics::toggle(&app))
        .await
        .map_err(|e| format!("切换桌面歌词失败：{}", e))?
}

/// 显式设置桌面悬浮歌词显示或隐藏（异步后台建窗）
#[tauri::command]
pub async fn set_desktop_lyrics_visible(
    app: AppHandle,
    visible: bool,
) -> Result<DesktopLyricsConfig, String> {
    tauri::async_runtime::spawn_blocking(move || desktop_lyrics::set_visible(&app, visible))
        .await
        .map_err(|e| format!("设置桌面歌词显隐失败：{}", e))?
}

/// 锁定或解锁桌面悬浮歌词窗口位置与尺寸
#[tauri::command]
pub async fn set_desktop_lyrics_locked(
    app: AppHandle,
    locked: bool,
) -> Result<DesktopLyricsConfig, String> {
    tauri::async_runtime::spawn_blocking(move || desktop_lyrics::set_locked(&app, locked))
        .await
        .map_err(|e| format!("设置桌面歌词锁定状态失败：{}", e))?
}

/// 切换桌面悬浮歌词鼠标穿透模式
#[tauri::command]
pub async fn set_desktop_lyrics_click_through(
    app: AppHandle,
    click_through: bool,
) -> Result<DesktopLyricsConfig, String> {
    tauri::async_runtime::spawn_blocking(move || {
        desktop_lyrics::set_click_through(&app, click_through)
    })
    .await
    .map_err(|e| format!("切换桌面歌词鼠标穿透失败：{}", e))?
}

/// 查询桌面悬浮歌词当前是否处于显示状态
#[tauri::command]
pub fn is_desktop_lyrics_visible() -> bool {
    desktop_lyrics::is_visible()
}

/// 从悬浮歌词窗口唤出主窗口并直达「设置」页（歌词配置区）
#[tauri::command]
pub fn open_lyrics_settings(app: AppHandle) {
    crate::system::tray::show_window(&app);
    let _ = app.emit("nav-request", "settings");
}
