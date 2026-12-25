//! 全局快捷键注册。
//! 默认：Ctrl+Alt+Space 播放/暂停，左右切歌，上下调音量。
//!
//! 所有动作都走 `system::events::dispatch` / `PlayerController`，与托盘、
//! 任务栏按钮和 SMTC 共用同一套播放控制逻辑。

use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutEvent, ShortcutState};

use crate::services::player_controller;
use crate::state::AppState;
use crate::system::events::{dispatch, SystemCommand};

/// 快捷键调音量：先在引擎上做原子步进，再交给控制器落库 + 下发。
/// 旧实现只发命令不保存，用快捷键调完音量重启就会回到旧值。
fn adjust_volume(app: &AppHandle, state: &AppState, delta: i32) {
    let Some(engine) = &state.audio else { return };
    let volume = engine.adjust_volume(delta);
    player_controller::set_volume(app, volume);
}

pub fn register_hotkeys(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let shortcuts = [
        "Ctrl+Alt+Space",
        "Ctrl+Alt+ArrowRight",
        "Ctrl+Alt+ArrowLeft",
        "Ctrl+Alt+ArrowUp",
        "Ctrl+Alt+ArrowDown",
    ];

    // 统一处理所有快捷键按下事件
    app.global_shortcut().on_shortcuts(
        shortcuts,
        |app: &AppHandle, shortcut: &Shortcut, event: ShortcutEvent| {
            if event.state() != ShortcutState::Pressed {
                return;
            }
            let id = shortcut.to_string();
            match id.as_str() {
                "Ctrl+Alt+Space" => dispatch(app, SystemCommand::TogglePlayback),
                "Ctrl+Alt+ArrowRight" => dispatch(app, SystemCommand::Next),
                "Ctrl+Alt+ArrowLeft" => dispatch(app, SystemCommand::Previous),
                "Ctrl+Alt+ArrowUp" | "Ctrl+Alt+ArrowDown" => {
                    let Some(state) = app.try_state::<AppState>() else { return };
                    let delta = if id.ends_with("Up") { 5 } else { -5 };
                    adjust_volume(app, &state, delta);
                }
                _ => {}
            }
        },
    )?;
    // 单独注册桌面歌词快捷键（可选，冲突时不影响核心播放快捷键）
    let _ = app.global_shortcut().on_shortcuts(
        ["Ctrl+Alt+KeyL", "Ctrl+Alt+Shift+KeyL"],
        |app: &AppHandle, shortcut: &Shortcut, event: ShortcutEvent| {
            if event.state() != ShortcutState::Pressed {
                return;
            }
            let id = shortcut.to_string();
            if id.contains("Shift") {
                crate::system::desktop_lyrics::spawn_toggle_click_through(app);
            } else {
                crate::system::desktop_lyrics::spawn_toggle(app);
            }
        },
    );
    Ok(())
}
