//! 全局快捷键注册、冲突诊断与持久化自定义管理。
//!
//! 历史故障根因与架构约束：
//! 1. **禁止依赖 `Shortcut::to_string()` 做原始配置串匹配**：
//!    `global-hotkey 0.8` 的 `Display` 固定把 `"Ctrl+Alt+Space"` 序列化为 `"control+alt+Space"`，
//!    把 `"Ctrl+Alt+Shift+KeyL"` 序列化为 `"shift+control+alt+KeyL"`。
//!    这里改为按强类型 `HotkeyAction` 逐条调用 `on_shortcut` 并在闭包内直接捕获 `action`，
//!    底层通过整型 `HotKey::id()` 分发，彻底消除字符串反序列化失配问题。
//! 2. **逐条独立注册，拒绝批量连坐失败**：
//!    Windows `RegisterHotKey` 全局排他（如 Intel 核显驱动常占用 `Ctrl+Alt+方向键`，
//!    微信/QQ/词典常占用 `Ctrl+Alt+字母`）。逐条注册可保证单个热键冲突只标记该项为冲突，
//!    绝不中断其余快捷键注册，同时把真实占用状态暴露给设置页供用户一键改键。

use std::collections::HashMap;
use std::str::FromStr;
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_global_shortcut::{
    Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutEvent, ShortcutState,
};

use crate::audio::PlayerCommand;
use crate::database::repositories::{settings_repo, song_repo};
use crate::error::AppError;
use crate::services::player_controller;
use crate::state::AppState;
use crate::system::events::{dispatch, SystemCommand};

const SETTINGS_KEY: &str = "global_shortcuts_config";

/// 支持绑定的全部全局快捷键动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HotkeyAction {
    TogglePlayback,
    Previous,
    Next,
    VolumeUp,
    VolumeDown,
    ToggleDesktopLyrics,
    ToggleLyricsClickThrough,
}

impl HotkeyAction {
    pub const ALL: [Self; 7] = [
        Self::TogglePlayback,
        Self::Previous,
        Self::Next,
        Self::VolumeUp,
        Self::VolumeDown,
        Self::ToggleDesktopLyrics,
        Self::ToggleLyricsClickThrough,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::TogglePlayback => "togglePlayback",
            Self::Previous => "previous",
            Self::Next => "next",
            Self::VolumeUp => "volumeUp",
            Self::VolumeDown => "volumeDown",
            Self::ToggleDesktopLyrics => "toggleDesktopLyrics",
            Self::ToggleLyricsClickThrough => "toggleLyricsClickThrough",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.id() == id)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::TogglePlayback => "播放 / 暂停",
            Self::Previous => "上一首",
            Self::Next => "下一首",
            Self::VolumeUp => "音量增加",
            Self::VolumeDown => "音量降低",
            Self::ToggleDesktopLyrics => "显示 / 隐藏桌面悬浮歌词",
            Self::ToggleLyricsClickThrough => "切换桌面歌词鼠标穿透",
        }
    }

    pub const fn default_accelerator(self) -> &'static str {
        match self {
            Self::TogglePlayback => "Ctrl+Alt+Space",
            Self::Previous => "Ctrl+Alt+ArrowLeft",
            Self::Next => "Ctrl+Alt+ArrowRight",
            Self::VolumeUp => "Ctrl+Alt+ArrowUp",
            Self::VolumeDown => "Ctrl+Alt+ArrowDown",
            Self::ToggleDesktopLyrics => "Ctrl+Alt+KeyL",
            Self::ToggleLyricsClickThrough => "Ctrl+Alt+Shift+KeyL",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredHotkeyConfig {
    #[serde(default = "default_enabled")]
    enabled: bool,
    #[serde(default)]
    bindings: HashMap<String, String>,
}

const fn default_enabled() -> bool {
    true
}

impl Default for StoredHotkeyConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            bindings: HashMap::new(),
        }
    }
}

impl StoredHotkeyConfig {
    fn accelerator_for(&self, action: HotkeyAction) -> String {
        match self.bindings.get(action.id()) {
            Some(v) => v.trim().to_string(),
            None => action.default_accelerator().to_string(),
        }
    }
}

/// 单项快捷键的当前配置与系统注册诊断结果。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HotkeyBindingStatus {
    pub id: String,
    pub label: String,
    /// 规范化加速键表达式（空串表示已清空解绑）
    pub accelerator: String,
    /// 面向界面展示的友好按键文本（如 `Ctrl + Alt + Space`）
    pub display_keys: String,
    pub default_accelerator: String,
    pub default_display_keys: String,
    /// 当前是否已在操作系统成功注册生效
    pub registered: bool,
    /// 注册失败或被其他进程占用时的诊断说明
    pub error: Option<String>,
}

/// 全局快捷键整体状态快照。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GlobalShortcutsStatus {
    pub enabled: bool,
    pub items: Vec<HotkeyBindingStatus>,
}

static LAST_STATUS: OnceLock<Mutex<Option<GlobalShortcutsStatus>>> = OnceLock::new();

fn status_cache() -> &'static Mutex<Option<GlobalShortcutsStatus>> {
    LAST_STATUS.get_or_init(|| Mutex::new(None))
}

/// 把播放状态立即推送给所有当前可见窗口，保证快捷键暂停/调音量零延迟反馈。
fn emit_visible_player_state(app: &AppHandle, state: &AppState) {
    let ps = state.player_state();
    if crate::system::lifecycle::main_window_visible() {
        let _ = app.emit_to(crate::system::lifecycle::MAIN, "player-state", ps.clone());
    }
    if crate::system::mini::is_visible(app) {
        let _ = app.emit_to(crate::system::mini::LABEL, "player-state", ps.clone());
    }
    if crate::system::desktop_lyrics::is_visible() {
        let _ = app.emit_to(crate::system::desktop_lyrics::LABEL, "player-state", ps.clone());
    }
    crate::system::state_sync::notify(ps);
}

/// 快捷键调音量：原子更新引擎音量并异步落库，绝不在 Win32 `WM_HOTKEY` UI 线程上阻塞等待 SQLite 锁。
fn adjust_volume_fast(app: &AppHandle, delta: i32) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let Some(engine) = &state.audio else {
        return;
    };
    let volume = engine.adjust_volume(delta);
    // 调大音量时若原先处于静音态，自动解除静音以符合直觉
    if delta > 0 && state.player_state().muted {
        let _ = state.send_audio(PlayerCommand::SetMuted(false));
    }
    let _ = state.send_audio(PlayerCommand::SetVolume(volume));
    emit_visible_player_state(app, &state);

    let db = state.db.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if let Ok(conn) = db.conn.lock() {
            let _ = crate::services::playback_state::save_volume(&conn, volume);
        }
    });
}

/// 执行具体的全局快捷键动作（由各自绑定的强类型闭包直接调用）。
fn execute_action(app: &AppHandle, action: HotkeyAction) {
    match action {
        HotkeyAction::TogglePlayback => {
            let snap = player_controller::snapshot(app);
            if !snap.playing && snap.queue_len == 0 && snap.current_song_id.is_none() {
                // 空队列兜底：首次打开尚未选歌时按下播放热键，自动载入本地曲库开播
                let handle = app.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    let Some(st) = handle.try_state::<AppState>() else {
                        return;
                    };
                    let songs = st
                        .db
                        .conn
                        .lock()
                        .ok()
                        .and_then(|conn| song_repo::list_all_local_songs(&conn).ok())
                        .unwrap_or_default();
                    if !songs.is_empty() {
                        st.set_queue(songs.clone());
                        let _ = st.send_audio(PlayerCommand::PlayQueue {
                            songs,
                            start_index: 0,
                        });
                        emit_visible_player_state(&handle, &st);
                    }
                });
                return;
            }
            dispatch(app, SystemCommand::TogglePlayback);
            if let Some(state) = app.try_state::<AppState>() {
                emit_visible_player_state(app, &state);
            }
        }
        HotkeyAction::Previous => dispatch(app, SystemCommand::Previous),
        HotkeyAction::Next => dispatch(app, SystemCommand::Next),
        HotkeyAction::VolumeUp => adjust_volume_fast(app, 5),
        HotkeyAction::VolumeDown => adjust_volume_fast(app, -5),
        HotkeyAction::ToggleDesktopLyrics => {
            crate::system::desktop_lyrics::spawn_toggle(app);
        }
        HotkeyAction::ToggleLyricsClickThrough => {
            crate::system::desktop_lyrics::spawn_toggle_click_through(app);
        }
    }
}

/// 判断按键是否允许无需 Ctrl/Alt/Win 单独作为系统级全局快捷键（仅限 F1–F24 与独立多媒体键）。
fn is_standalone_safe_key(code: Code) -> bool {
    matches!(
        code,
        Code::F1
            | Code::F2
            | Code::F3
            | Code::F4
            | Code::F5
            | Code::F6
            | Code::F7
            | Code::F8
            | Code::F9
            | Code::F10
            | Code::F11
            | Code::F12
            | Code::F13
            | Code::F14
            | Code::F15
            | Code::F16
            | Code::F17
            | Code::F18
            | Code::F19
            | Code::F20
            | Code::F21
            | Code::F22
            | Code::F23
            | Code::F24
            | Code::MediaPlayPause
            | Code::MediaPlay
            | Code::MediaPause
            | Code::MediaStop
            | Code::MediaTrackNext
            | Code::MediaTrackPrevious
            | Code::AudioVolumeUp
            | Code::AudioVolumeDown
            | Code::AudioVolumeMute
    )
}

fn preprocess_tokens(raw: &str) -> String {
    raw.split('+')
        .map(|tok| match tok.trim() {
            "←" => "ArrowLeft",
            "→" => "ArrowRight",
            "↑" => "ArrowUp",
            "↓" => "ArrowDown",
            "Win" | "WIN" | "win" | "Meta" | "META" | "meta" => "Super",
            "Esc" | "ESC" => "Escape",
            "PgUp" => "PageUp",
            "PgDn" => "PageDown",
            other => other,
        })
        .collect::<Vec<_>>()
        .join("+")
}

/// 校验并规范化快捷键字符串，返回解析后的 `Shortcut` 与统一存储串（如 `"Ctrl+Alt+Space"`）。
pub fn validate_and_canonicalize(raw: &str) -> Result<(Shortcut, String), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("快捷键不能为空".to_string());
    }
    let normalized = preprocess_tokens(trimmed);
    let shortcut = Shortcut::from_str(&normalized)
        .map_err(|_| format!("无法识别的快捷键组合「{}」", trimmed))?;

    let has_primary_mod = shortcut
        .mods
        .intersects(Modifiers::CONTROL | Modifiers::ALT | Modifiers::SUPER);
    if !has_primary_mod && !is_standalone_safe_key(shortcut.key) {
        return Err(
            "普通按键需搭配 Ctrl、Alt 或 Win 修饰键，避免全局拦截系统正常打字输入".to_string(),
        );
    }

    Ok((shortcut, canonical_accelerator(&shortcut)))
}

pub fn canonical_accelerator(shortcut: &Shortcut) -> String {
    let mut parts: Vec<String> = Vec::with_capacity(5);
    if shortcut.mods.contains(Modifiers::CONTROL) {
        parts.push("Ctrl".to_string());
    }
    if shortcut.mods.contains(Modifiers::ALT) {
        parts.push("Alt".to_string());
    }
    if shortcut.mods.contains(Modifiers::SHIFT) {
        parts.push("Shift".to_string());
    }
    if shortcut.mods.contains(Modifiers::SUPER) {
        parts.push("Super".to_string());
    }
    parts.push(shortcut.key.to_string());
    parts.join("+")
}

pub fn format_display_keys(shortcut: &Shortcut) -> String {
    let mut parts: Vec<String> = Vec::with_capacity(5);
    if shortcut.mods.contains(Modifiers::CONTROL) {
        parts.push("Ctrl".to_string());
    }
    if shortcut.mods.contains(Modifiers::ALT) {
        parts.push("Alt".to_string());
    }
    if shortcut.mods.contains(Modifiers::SHIFT) {
        parts.push("Shift".to_string());
    }
    if shortcut.mods.contains(Modifiers::SUPER) {
        parts.push("Win".to_string());
    }

    let key_raw = shortcut.key.to_string();
    let key_display = match shortcut.key {
        Code::ArrowLeft => "←".to_string(),
        Code::ArrowRight => "→".to_string(),
        Code::ArrowUp => "↑".to_string(),
        Code::ArrowDown => "↓".to_string(),
        Code::Space => "Space".to_string(),
        Code::Escape => "Esc".to_string(),
        Code::PageUp => "PgUp".to_string(),
        Code::PageDown => "PgDn".to_string(),
        Code::Backquote => "`".to_string(),
        Code::Minus => "-".to_string(),
        Code::Equal => "=".to_string(),
        Code::BracketLeft => "[".to_string(),
        Code::BracketRight => "]".to_string(),
        Code::Backslash => "\\".to_string(),
        Code::Semicolon => ";".to_string(),
        Code::Quote => "'".to_string(),
        Code::Comma => ",".to_string(),
        Code::Period => ".".to_string(),
        Code::Slash => "/".to_string(),
        Code::MediaPlayPause => "MediaPlayPause".to_string(),
        Code::MediaTrackNext => "MediaNext".to_string(),
        Code::MediaTrackPrevious => "MediaPrev".to_string(),
        _ => {
            if let Some(letter) = key_raw.strip_prefix("Key") {
                if letter.len() == 1 {
                    letter.to_string()
                } else {
                    key_raw
                }
            } else if let Some(digit) = key_raw.strip_prefix("Digit") {
                if digit.len() == 1 {
                    digit.to_string()
                } else {
                    key_raw
                }
            } else if let Some(num) = key_raw.strip_prefix("Numpad") {
                format!("Num{}", num)
            } else {
                key_raw
            }
        }
    };
    parts.push(key_display);
    parts.join(" + ")
}

fn friendly_register_error(err: &tauri_plugin_global_shortcut::Error) -> String {
    let text = err.to_string();
    let lower = text.to_ascii_lowercase();
    if lower.contains("already registered") || lower.contains("1409") {
        "已被系统或其他运行中软件占用（如核显驱动、微信/QQ、词典等），点击右侧可修改组合键"
            .to_string()
    } else {
        format!("系统注册失败：{}", text)
    }
}

fn load_config(state: &AppState) -> StoredHotkeyConfig {
    let Ok(conn) = state.db.conn.lock() else {
        return StoredHotkeyConfig::default();
    };
    settings_repo::get(&conn, SETTINGS_KEY)
        .ok()
        .flatten()
        .filter(|s| !s.trim().is_empty())
        .and_then(|raw| serde_json::from_str::<StoredHotkeyConfig>(&raw).ok())
        .unwrap_or_default()
}

fn save_config(state: &AppState, cfg: &StoredHotkeyConfig) -> Result<(), AppError> {
    let conn = state
        .db
        .conn
        .lock()
        .map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
    let json = serde_json::to_string(cfg)
        .map_err(|e| AppError::new("SERDE_ERROR", e.to_string()))?;
    settings_repo::set(&conn, SETTINGS_KEY, &json)
        .map_err(|e| AppError::new("DB_ERROR", e.to_string()))
}

/// 按给定配置重新向操作系统注册全部全局快捷键，并缓存每一项的真实注册结果。
fn apply_config(app: &AppHandle, cfg: &StoredHotkeyConfig) -> GlobalShortcutsStatus {
    if let Err(e) = app.global_shortcut().unregister_all() {
        eprintln!("[hotkey] 清理旧全局快捷键时返回提示：{}", e);
    }

    let mut items = Vec::with_capacity(HotkeyAction::ALL.len());
    let mut registered_count = 0usize;
    let mut conflict_count = 0usize;

    for action in HotkeyAction::ALL {
        let default_acc = action.default_accelerator().to_string();
        let default_display = Shortcut::from_str(&default_acc)
            .map(|s| format_display_keys(&s))
            .unwrap_or_else(|_| default_acc.clone());

        let raw_acc = cfg.accelerator_for(action);
        if raw_acc.is_empty() {
            items.push(HotkeyBindingStatus {
                id: action.id().to_string(),
                label: action.label().to_string(),
                accelerator: String::new(),
                display_keys: "未绑定".to_string(),
                default_accelerator: default_acc,
                default_display_keys: default_display,
                registered: false,
                error: None,
            });
            continue;
        }

        match validate_and_canonicalize(&raw_acc) {
            Ok((shortcut, canonical)) => {
                let display = format_display_keys(&shortcut);
                if !cfg.enabled {
                    items.push(HotkeyBindingStatus {
                        id: action.id().to_string(),
                        label: action.label().to_string(),
                        accelerator: canonical,
                        display_keys: display,
                        default_accelerator: default_acc,
                        default_display_keys: default_display,
                        registered: false,
                        error: None,
                    });
                    continue;
                }

                // 逐项独立注册并直接在闭包中捕获强类型 `action`（Copy），绝不依赖字符串反查
                let reg_res = app.global_shortcut().on_shortcut(
                    shortcut,
                    move |app: &AppHandle, _shortcut: &Shortcut, event: ShortcutEvent| {
                        if event.state() == ShortcutState::Pressed {
                            execute_action(app, action);
                        }
                    },
                );

                match reg_res {
                    Ok(()) => {
                        registered_count += 1;
                        items.push(HotkeyBindingStatus {
                            id: action.id().to_string(),
                            label: action.label().to_string(),
                            accelerator: canonical,
                            display_keys: display,
                            default_accelerator: default_acc,
                            default_display_keys: default_display,
                            registered: true,
                            error: None,
                        });
                    }
                    Err(err) => {
                        conflict_count += 1;
                        let msg = friendly_register_error(&err);
                        eprintln!(
                            "[hotkey] 全局快捷键注册冲突/失败 {} ({}): {}",
                            action.id(),
                            canonical,
                            err
                        );
                        items.push(HotkeyBindingStatus {
                            id: action.id().to_string(),
                            label: action.label().to_string(),
                            accelerator: canonical,
                            display_keys: display,
                            default_accelerator: default_acc,
                            default_display_keys: default_display,
                            registered: false,
                            error: Some(msg),
                        });
                    }
                }
            }
            Err(parse_err) => {
                conflict_count += 1;
                eprintln!(
                    "[hotkey] 快捷键格式无效 {} ({}): {}",
                    action.id(),
                    raw_acc,
                    parse_err
                );
                items.push(HotkeyBindingStatus {
                    id: action.id().to_string(),
                    label: action.label().to_string(),
                    accelerator: raw_acc.clone(),
                    display_keys: raw_acc,
                    default_accelerator: default_acc,
                    default_display_keys: default_display,
                    registered: false,
                    error: Some(parse_err),
                });
            }
        }
    }

    if cfg.enabled {
        eprintln!(
            "[hotkey] 全局快捷键加载完成：已生效 {} 项，冲突/失败 {} 项",
            registered_count, conflict_count
        );
    } else {
        eprintln!("[hotkey] 全局快捷键当前处于关闭状态");
    }

    let status = GlobalShortcutsStatus {
        enabled: cfg.enabled,
        items,
    };
    if let Ok(mut guard) = status_cache().lock() {
        *guard = Some(status.clone());
    }
    status
}

/// 应用启动时调用：按数据库持久化配置（无配置则用默认）逐项注册全局快捷键。
pub fn register_hotkeys(app: &AppHandle) -> GlobalShortcutsStatus {
    let cfg = app
        .try_state::<AppState>()
        .map(|s| load_config(&s))
        .unwrap_or_default();
    apply_config(app, &cfg)
}

/// 查询当前全局快捷键配置及每一项在系统中的真实注册状态。
pub fn current_status(app: &AppHandle, state: &AppState) -> GlobalShortcutsStatus {
    if let Ok(guard) = status_cache().lock() {
        if let Some(cached) = guard.as_ref() {
            return cached.clone();
        }
    }
    let cfg = load_config(state);
    apply_config(app, &cfg)
}

/// 开启或关闭全局快捷键总开关（立即生效并持久化）。
pub fn set_enabled(
    app: &AppHandle,
    state: &AppState,
    enabled: bool,
) -> Result<GlobalShortcutsStatus, AppError> {
    let mut cfg = load_config(state);
    cfg.enabled = enabled;
    save_config(state, &cfg)?;
    Ok(apply_config(app, &cfg))
}

/// 修改或清空单项快捷键（`accelerator` 传空串表示解绑该项），校验应用内重键后立即重注册并返回最新状态。
pub fn update_shortcut(
    app: &AppHandle,
    state: &AppState,
    action_id: &str,
    accelerator: &str,
) -> Result<GlobalShortcutsStatus, AppError> {
    let Some(target_action) = HotkeyAction::from_id(action_id) else {
        return Err(AppError::new(
            "INVALID_ACTION",
            format!("未知的快捷键动作：{}", action_id),
        ));
    };

    let mut cfg = load_config(state);
    let trimmed = accelerator.trim();

    if trimmed.is_empty() {
        cfg.bindings.insert(target_action.id().to_string(), String::new());
    } else {
        let (new_sc, canonical) = validate_and_canonicalize(trimmed)
            .map_err(|msg| AppError::new("INVALID_SHORTCUT", msg))?;

        // 检查是否与本应用内其他动作重复
        for other in HotkeyAction::ALL {
            if other == target_action {
                continue;
            }
            let other_raw = cfg.accelerator_for(other);
            if other_raw.is_empty() {
                continue;
            }
            if let Ok((other_sc, _)) = validate_and_canonicalize(&other_raw) {
                if other_sc.id() == new_sc.id() {
                    return Err(AppError::new(
                        "DUPLICATE_SHORTCUT",
                        format!("该组合键已绑定到「{}」，请先解绑或换用其他按键", other.label()),
                    ));
                }
            }
        }

        cfg.bindings.insert(target_action.id().to_string(), canonical);
    }

    save_config(state, &cfg)?;
    Ok(apply_config(app, &cfg))
}

/// 一键恢复全部默认快捷键并重新向系统注册。
pub fn reset_defaults(
    app: &AppHandle,
    state: &AppState,
) -> Result<GlobalShortcutsStatus, AppError> {
    let cfg = StoredHotkeyConfig::default();
    save_config(state, &cfg)?;
    Ok(apply_config(app, &cfg))
}

/// 设置页录制按键期间临时挂起系统热键捕获（防止按下已注册组合键被系统 `WM_HOTKEY` 截走而无法录入 WebView）。
pub fn set_recording_paused(app: &AppHandle, state: &AppState, paused: bool) {
    if paused {
        let _ = app.global_shortcut().unregister_all();
    } else {
        let cfg = load_config(state);
        let _ = apply_config(app, &cfg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn proves_underlying_shortcut_display_is_lowercase_and_canonical_roundtrips() {
        // 回归证明：global-hotkey 的 Display 输出为小写 `control+alt+Space` 与 `shift+control+alt+KeyL`，
        // 不能在事件回调中用 `"Ctrl+Alt+Space"` 或 `contains("Shift")` 做字符串匹配。
        let play_sc = Shortcut::from_str("Ctrl+Alt+Space").expect("parse Ctrl+Alt+Space");
        assert_eq!(play_sc.to_string(), "control+alt+Space");

        let lyrics_lock_sc =
            Shortcut::from_str("Ctrl+Alt+Shift+KeyL").expect("parse Ctrl+Alt+Shift+KeyL");
        assert_eq!(lyrics_lock_sc.to_string(), "shift+control+alt+KeyL");

        // 我们自己的 canonical_accelerator 与 format_display_keys 可稳定往返
        let (parsed, canonical) =
            validate_and_canonicalize("Ctrl+Alt+Shift+KeyL").expect("canonicalize");
        assert_eq!(canonical, "Ctrl+Alt+Shift+KeyL");
        assert_eq!(parsed.id(), lyrics_lock_sc.id());
        assert_eq!(format_display_keys(&parsed), "Ctrl + Alt + Shift + L");
    }

    #[test]
    fn all_default_hotkeys_are_valid_and_have_distinct_ids() {
        let mut ids = HashSet::new();
        for action in HotkeyAction::ALL {
            let (sc, canonical) = validate_and_canonicalize(action.default_accelerator())
                .unwrap_or_else(|e| panic!("default {} invalid: {}", action.id(), e));
            assert_eq!(canonical, action.default_accelerator());
            assert!(
                ids.insert(sc.id()),
                "duplicate shortcut id for {}",
                action.id()
            );
            assert!(!format_display_keys(&sc).is_empty());
        }
    }

    #[test]
    fn rejects_unsafe_unmodified_typing_keys_and_allows_function_or_media_keys() {
        assert!(validate_and_canonicalize("KeyA").is_err());
        assert!(validate_and_canonicalize("Space").is_err());
        assert!(validate_and_canonicalize("Shift+KeyA").is_err());
        assert!(validate_and_canonicalize("Shift+ArrowLeft").is_err());

        assert!(validate_and_canonicalize("F8").is_ok());
        assert!(validate_and_canonicalize("Shift+F8").is_ok());
        assert!(validate_and_canonicalize("MediaPlayPause").is_ok());
        assert_eq!(
            validate_and_canonicalize("Ctrl+Alt+←")
                .expect("arrow alias")
                .1,
            "Ctrl+Alt+ArrowLeft"
        );
    }

    #[test]
    fn stored_config_supports_unbound_empty_string_override() {
        let mut cfg = StoredHotkeyConfig::default();
        assert_eq!(
            cfg.accelerator_for(HotkeyAction::TogglePlayback),
            "Ctrl+Alt+Space"
        );
        cfg.bindings
            .insert(HotkeyAction::TogglePlayback.id().to_string(), String::new());
        assert_eq!(cfg.accelerator_for(HotkeyAction::TogglePlayback), "");
    }
}
