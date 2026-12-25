//! 系统集成层：托盘、任务栏缩略图、SMTC 与统一状态同步。
//!
//! 平台隔离：`taskbar` 与 `media_controls` 是 Windows 专属实现，其他平台不参与编译；
//! 托盘与事件分发使用 Tauri 跨平台 API。

pub mod events;
pub mod hotkey;
pub mod secure;
pub mod sleep_timer;
pub mod mini;
pub mod desktop_lyrics;
pub mod lifecycle;
pub mod state_sync;
pub mod tray;
pub mod updater;
pub mod window;

#[cfg(windows)]
pub mod media_controls;
#[cfg(windows)]
pub mod taskbar;
#[cfg(windows)]
pub mod window_shape;

pub use tray::show_window;

use tauri::AppHandle;

/// 初始化所有系统级控制入口（在主窗口与托盘创建后调用）
pub fn init(app: &AppHandle) {
    // 先把任务栏按钮与 SMTC 建好，再启动状态同步线程：
    // 否则工作线程收到的第一帧状态会落空，导致首屏没有歌曲信息/封面。
    #[cfg(windows)]
    {
        taskbar::init(app);
        media_controls::init(app);
    }

    // 统一的生命周期观察线程：隐藏挂起 / 可见恢复，主窗口与迷你面板共用一套状态。
    // 挂起能力先按设置项初始化（默认关闭）。
    lifecycle::load_from_settings(app);
    lifecycle::spawn_watcher(app.clone());

    // 状态同步线程最后起来，后续系统模块的更新都经由它分发
    state_sync::init(app);
}

/// 进程退出前释放系统资源（COM / 事件订阅）
pub fn shutdown() {
    #[cfg(windows)]
    {
        media_controls::shutdown();
        taskbar::shutdown();
    }
}
