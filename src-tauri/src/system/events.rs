//! 系统事件转发。
//!
//! 托盘菜单、任务栏缩略图按钮、SMTC 按钮/进度条都会把用户操作转成 `SystemCommand`，
//! 再由这里统一交给 `PlayerController`。系统模块之间不直接调用音频接口。

use tauri::AppHandle;

use crate::services::player_controller;

/// 系统级播放控制命令（与具体平台无关）
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SystemCommand {
    Play,
    Pause,
    TogglePlayback,
    Previous,
    Next,
    /// 跳转到指定秒数
    Seek(f64),
    /// 音量 0..=100
    SetVolume(u32),
    /// 静音开关
    SetMuted(bool),
}

/// 分发系统命令：所有系统入口的唯一落点
pub fn dispatch(app: &AppHandle, cmd: SystemCommand) {
    match cmd {
        SystemCommand::Play => player_controller::play(app),
        SystemCommand::Pause => player_controller::pause(app),
        SystemCommand::TogglePlayback => player_controller::toggle_playback(app),
        SystemCommand::Previous => player_controller::previous(app),
        SystemCommand::Next => player_controller::next(app),
        SystemCommand::Seek(sec) => player_controller::seek(app, sec),
        SystemCommand::SetVolume(v) => player_controller::set_volume(app, v),
        SystemCommand::SetMuted(m) => player_controller::set_muted(app, m),
    }
}
