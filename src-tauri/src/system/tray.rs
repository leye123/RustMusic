//! 系统托盘：图标、动态菜单（歌曲信息 + 播放控制 + 窗口/队列/设置/退出）。
//!
//! 菜单项不直接操作音频引擎，统一通过 `system::events::dispatch` 进入播放控制器。
//! 托盘句柄在创建后交给 Tauri 托管，避免重复创建图标、也方便状态同步时更新文案。

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager};

use crate::system::events::{dispatch, SystemCommand};

const TRAY_ID: &str = "rustmusic-tray";

/// 托盘菜单句柄：状态同步时需要改文案/启用状态
pub struct TrayHandles {
    pub tray: TrayIcon<tauri::Wry>,
    now_playing: MenuItem<tauri::Wry>,
    artist: MenuItem<tauri::Wry>,
    play_pause: MenuItem<tauri::Wry>,
    prev: MenuItem<tauri::Wry>,
    next: MenuItem<tauri::Wry>,
}

pub fn setup_tray(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    // 第一项作为品牌标题（禁用态只作展示）
    let header = MenuItem::with_id(app, "header", "RustMusic", false, None::<&str>)?;
    let now_playing = MenuItem::with_id(app, "now_playing", "未在播放", false, None::<&str>)?;
    let artist = MenuItem::with_id(app, "artist", "—", false, None::<&str>)?;
    let prev = MenuItem::with_id(app, "prev", "上一首", false, None::<&str>)?;
    let play_pause = MenuItem::with_id(app, "play_pause", "播放", false, None::<&str>)?;
    let next = MenuItem::with_id(app, "next", "下一首", false, None::<&str>)?;
    let show = MenuItem::with_id(app, "show", "显示主窗口", true, None::<&str>)?;
    let mini = MenuItem::with_id(app, "mini", "迷你播放器", true, None::<&str>)?;
    let queue = MenuItem::with_id(app, "queue", "播放队列", true, None::<&str>)?;
    let settings = MenuItem::with_id(app, "settings", "设置", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "退出 RustMusic", true, None::<&str>)?;

    let menu = Menu::with_items(
        app,
        &[
            &header,
            &now_playing,
            &artist,
            &PredefinedMenuItem::separator(app)?,
            &prev,
            &play_pause,
            &next,
            &PredefinedMenuItem::separator(app)?,
            &show,
            &mini,
            &queue,
            &settings,
            &PredefinedMenuItem::separator(app)?,
            &quit,
        ],
    )?;

    let icon_bytes = include_bytes!("../../icons/icon.png");
    let decoded = image::load_from_memory(icon_bytes)?.to_rgba8();
    let (w, h) = decoded.dimensions();
    let icon = tauri::image::Image::new_owned(decoded.into_raw(), w, h);

    let tray = TrayIconBuilder::with_id(TRAY_ID)
        .icon(icon)
        .tooltip("RustMusic")
        .menu(&menu)
        // 左键单击用于显示/隐藏主窗口，菜单走右键
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, event| {
            match event.id().as_ref() {
                "play_pause" => dispatch(app, SystemCommand::TogglePlayback),
                "prev" => dispatch(app, SystemCommand::Previous),
                "next" => dispatch(app, SystemCommand::Next),
                "show" => show_window(app),
                "mini" => crate::system::mini::toggle(app),
                "queue" => {
                    show_window(app);
                    // 主窗口自己决定"队列"是面板还是页面，这里只发意图
                    let _ = app.emit("nav-request", "queue");
                }
                "settings" => {
                    show_window(app);
                    let _ = app.emit("nav-request", "settings");
                }
                "quit" => {
                    if let Some(state) = app.try_state::<crate::state::AppState>() {
                        crate::system::window::save_main_window(app, &state);
                    }
                    app.exit(0);
                }
                _ => {}
            }
        })
        .on_tray_icon_event(|tray, event| {
            let app = tray.app_handle();
            match event {
                // 悬浮托盘图标：在任务栏上方弹出迷你播放器（不抢焦点）
                TrayIconEvent::Enter { .. } => {
                    crate::system::mini::show_at_cursor(app);
                }
                // 移出图标后交给后台线程判断：鼠标若已移到面板上则不隐藏
                TrayIconEvent::Leave { .. } => {}
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } => {
                    if !crate::system::mini::is_pinned(app) {
                        crate::system::mini::hide(app);
                    }
                    toggle_window(app);
                }
                _ => {}
            }
        })
        .build(app)?;

    app.manage(TrayHandles {
        tray,
        now_playing,
        artist,
        play_pause,
        prev,
        next,
    });

    Ok(())
}

/// 用当前播放状态刷新托盘菜单/提示（只在歌曲或播放状态变化时调用）
pub fn update_now_playing(app: &AppHandle, title: &str, artist: &str, playing: bool, has_queue: bool) {
    let Some(handles) = app.try_state::<TrayHandles>() else { return };

    let title = title.trim();
    let artist = artist.trim();
    let title = if title.is_empty() { "未在播放" } else { title };
    let artist = if artist.is_empty() { "—" } else { artist };

    let _ = handles.now_playing.set_text(title);
    let _ = handles.artist.set_text(artist);
    let _ = handles.play_pause.set_text(if playing { "暂停" } else { "播放" });
    for item in [&handles.prev, &handles.next, &handles.play_pause] {
        let _ = item.set_enabled(has_queue);
    }
    let tip = if title == "未在播放" {
        "RustMusic".to_string()
    } else {
        format!("RustMusic · {}", title)
    };
    let _ = handles.tray.set_tooltip(Some(tip));
}

pub fn show_window(app: &AppHandle) {
    // 统一入口：挂起态下会先在工作线程唤醒，再回主线程显示（不能在主线程同步唤醒，会自锁）
    crate::system::lifecycle::show_main_window(app);
}

/// 显示/隐藏主窗口（托盘左键单击）
pub fn toggle_window(app: &AppHandle) {
    let Some(window) = app.get_webview_window("main") else { return };
    let visible = window.is_visible().unwrap_or(false);
    let minimized = window.is_minimized().unwrap_or(false);
    if visible && !minimized {
        let _ = window.hide();
    } else {
        // 同 show_window：先唤醒再显示
        crate::system::lifecycle::show_main_window(app);
    }
}
