//! 统一播放控制器。
//!
//! 系统托盘、任务栏缩略图按钮、Windows SMTC、全局快捷键都必须经由这里下发命令，
//! 保证所有系统级入口共用同一个音频引擎与同一份播放状态（不复制播放逻辑、
//! 不创建额外解码器/输出设备）。
//!
//! 控制器本身不持有状态：状态始终以 `AppState::player_state()`（音频引擎原子量）
//! 为唯一事实来源；状态变化由引擎的 250ms 事件线程统一广播。

use tauri::{AppHandle, Manager};

use crate::audio::{PlayMode, PlayerCommand, PlayerState};
use crate::state::AppState;

/// 无音频设备时的兜底状态（与引擎默认值保持一致）
fn fallback_state() -> PlayerState {
    PlayerState {
        playing: false,
        position_ms: 0,
        duration_ms: 0,
        volume: 80,
        muted: false,
        mode: PlayMode::ListLoop,
        current_song_id: None,
        current_song_title: String::new(),
        current_song_artist: String::new(),
        queue_len: 0,
        sample_rate: 0,
        bits_per_sample: 0,
    }
}

fn with_state<R>(app: &AppHandle, f: impl FnOnce(&AppState) -> R) -> Option<R> {
    app.try_state::<AppState>().map(|s| f(&s))
}

/// 读取当前播放状态（系统模块的唯一状态来源）
pub fn snapshot(app: &AppHandle) -> PlayerState {
    with_state(app, |s| s.player_state()).unwrap_or_else(fallback_state)
}

/// 异步下发命令：系统入口（托盘/任务栏/SMTC）可能运行在 UI 线程或 WinRT 线程，
/// 使用非阻塞发送，避免音频线程正在解析云端歌曲时把界面卡住。
fn send(app: &AppHandle, cmd: PlayerCommand) -> Result<(), String> {
    match with_state(app, |s| s.send_audio(cmd)) {
        Some(r) => r,
        None => Err("应用状态尚未就绪".into()),
    }
}

pub fn play(app: &AppHandle) {
    let _ = send(app, PlayerCommand::Play);
}

pub fn pause(app: &AppHandle) {
    let _ = send(app, PlayerCommand::Pause);
}

/// 播放/暂停切换：以当前引擎状态为准，避免各系统入口各自维护一份标志
pub fn toggle_playback(app: &AppHandle) {
    if snapshot(app).playing {
        pause(app);
    } else {
        play(app);
    }
}

pub fn previous(app: &AppHandle) {
    let _ = send(app, PlayerCommand::Previous);
}

pub fn next(app: &AppHandle) {
    let _ = send(app, PlayerCommand::Next);
}

pub fn stop(app: &AppHandle) {
    let _ = send(app, PlayerCommand::Stop);
}

/// 跳转到指定秒数（SMTC 时间轴拖动也走这里）
pub fn seek(app: &AppHandle, seconds: f64) {
    if !seconds.is_finite() || seconds < 0.0 {
        return;
    }
    let _ = send(app, PlayerCommand::Seek(seconds));
}

/// 设置音量：先落库再下发，保证系统入口调音量与播放栏调的持久化行为一致。
pub fn set_volume(app: &AppHandle, volume: u32) {
    let volume = volume.min(100);
    let _ = with_state(app, |s| {
        if let Ok(conn) = s.db.conn.lock() {
            let _ = crate::services::playback_state::save_volume(&conn, volume);
        }
        let _ = s.send_audio(PlayerCommand::SetVolume(volume));
    });
}

pub fn set_muted(app: &AppHandle, muted: bool) {
    let _ = send(app, PlayerCommand::SetMuted(muted));
}
