//! 托盘悬浮迷你播放器。
//!
//! 鼠标移入托盘图标时，在任务栏上方弹出一个小窗（无边框、置顶、不进任务栏、
//! 不抢焦点）；鼠标离开小窗后自动隐藏。窗内可以播放/暂停、上一首/下一首、
//! 点击或拖动进度条。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager, PhysicalPosition, WebviewUrl, WebviewWindowBuilder};

pub const LABEL: &str = "mini";
/// 窗口含四周 10px 透明阴影留白，避免无边框透明窗口裁切卡片投影
const WIDTH: f64 = 396.0;
const HEIGHT: f64 = 224.0;
/// 鼠标离开面板多久后自动隐藏（更从容，避免移入过程误关）
const HIDE_DELAY_MS: u64 = 750;
/// 底部过渡桥接余量（px）：鼠标从任务栏托盘图标向上移向面板时不易中途消失
const BOTTOM_BRIDGE_PX: f64 = 18.0;

pub struct MiniPanel {
    visible: Arc<AtomicBool>,
    /// 用户正在拖动进度条/音量或按着鼠标：此时不做自动隐藏
    interacting: Arc<AtomicBool>,
    /// 用户主动固定在桌面：不自动隐藏，且悬停托盘不强行重置位置
    pinned: Arc<AtomicBool>,
}

/// 建窗互斥：托盘 Enter 可能连发，保证只建一个窗口。
static CREATING: Mutex<bool> = Mutex::new(false);

/// 懒创建：第一次真正需要面板时才建窗口。
///
/// 旧实现是启动就建一个 `visible(false)` 的窗口，等于为「鼠标移入托盘」这种
/// 低频交互常驻一个完整 WebView：实测多一个渲染进程、约 26 MB 私有内存。
/// 现在改为首次悬停时创建，创建完立刻显示。
pub fn ensure_created(app: &AppHandle) -> tauri::Result<()> {
    if app.get_webview_window(LABEL).is_some() {
        ensure_state(app);
        return Ok(());
    }

    let Ok(mut creating) = CREATING.lock() else {
        return Ok(());
    };
    if *creating {
        return Ok(());
    }
    *creating = true;
    let built = build(app);
    *creating = false;

    if built.is_ok() {
        ensure_state(app);
        spawn_watcher(app.clone());
    }
    built
}

fn build(app: &AppHandle) -> tauri::Result<()> {
    let win = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("mini.html".into()))
        .title("RustMusic Mini")
        .inner_size(WIDTH, HEIGHT)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .focused(false)
        .visible(false)
        .build()?;

    // 关键：悬浮面板不能抢走当前应用的焦点
    #[cfg(target_os = "windows")]
    set_no_activate(&win);

    // 迷你面板是低频使用的辅助 WebView：交给统一生命周期管理，
    // 常态降到 LOW，长时间隐藏后会被挂起，重新悬停时自动恢复。
    crate::system::lifecycle::of(crate::system::lifecycle::MINI).enter_low(app);
    Ok(())
}

/// 状态只托管一次；懒创建路径可能被重复进入。
fn ensure_state(app: &AppHandle) {
    if app.try_state::<MiniPanel>().is_some() {
        return;
    }
    app.manage(MiniPanel {
        visible: Arc::new(AtomicBool::new(false)),
        interacting: Arc::new(AtomicBool::new(false)),
        pinned: Arc::new(AtomicBool::new(false)),
    });
}

#[cfg(target_os = "windows")]
fn set_no_activate(win: &tauri::WebviewWindow) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    };

    let Ok(hwnd) = win.hwnd() else {
        return;
    };
    let hwnd = hwnd.0 as _;
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let next = style
            | (WS_EX_NOACTIVATE as isize)
            | (WS_EX_TOOLWINDOW as isize);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
    }
}

/// 在托盘图标正上方显示面板；首次调用时才建窗口。
pub fn show_at_cursor(app: &AppHandle) {
    if app.get_webview_window(LABEL).is_none() {
        // WebView2 初始化要几百毫秒，放后台线程，别卡住托盘事件所在的 UI 线程。
        let handle = app.clone();
        std::thread::Builder::new()
            .name("rustmusic-mini-first".into())
            .spawn(move || {
                if let Err(e) = ensure_created(&handle) {
                    eprintln!("[mini] 懒创建迷你播放器失败: {e}");
                    return;
                }
                show_at_cursor_now(&handle);
            })
            .ok();
        return;
    }
    show_at_cursor_now(app);
}

fn show_at_cursor_now(app: &AppHandle) {
    let Some(win) = app.get_webview_window(LABEL) else {
        return;
    };
    let already_pinned_visible = app
        .try_state::<MiniPanel>()
        .map(|p| p.pinned.load(Ordering::Relaxed) && p.visible.load(Ordering::Relaxed))
        .unwrap_or(false);

    if let Some(panel) = app.try_state::<MiniPanel>() {
        panel.visible.store(true, Ordering::Relaxed);
        panel.interacting.store(false, Ordering::Relaxed);
    }

    // 已固定并显示时保留用户拖拽后的位置，不再拉回托盘上方
    if !already_pinned_visible {
        if let (Ok(cursor), Ok(size)) = (app.cursor_position(), win.outer_size()) {
            let w = size.width as f64;
            let h = size.height as f64;
            let mut x = cursor.x - w / 2.0;
            // 留白已包含 10px 阴影，贴近托盘上方减少鼠标跨越死区
            let mut y = cursor.y - h - 4.0;

            // 限制在当前屏幕内，避免贴边时跑到屏幕外
            if let Ok(monitors) = app.available_monitors() {
                if let Some(monitor) = monitors.into_iter().find(|m| {
                    let p = m.position();
                    let s = m.size();
                    cursor.x >= p.x as f64
                        && cursor.x <= (p.x + s.width as i32) as f64
                        && cursor.y >= p.y as f64
                        && cursor.y <= (p.y + s.height as i32) as f64
                }) {
                    let p = monitor.position();
                    let s = monitor.size();
                    x = x.clamp(
                        p.x as f64 + 4.0,
                        (p.x + s.width as i32) as f64 - w - 4.0,
                    );
                    y = y.clamp(
                        p.y as f64 + 4.0,
                        (p.y + s.height as i32) as f64 - h - 4.0,
                    );
                }
            }

            let _ = win.set_position(PhysicalPosition::new(x.round() as i32, y.round() as i32));
        }
    }

    // 显示前先唤醒：挂起状态下直接 show 会看到空白面板
    let lc = crate::system::lifecycle::of(crate::system::lifecycle::MINI);
    lc.ensure_awake(app);
    let _ = win.show();
    let _ = win.set_always_on_top(true);
}

pub fn hide(app: &AppHandle) {
    if let Some(panel) = app.try_state::<MiniPanel>() {
        panel.visible.store(false, Ordering::Relaxed);
        panel.interacting.store(false, Ordering::Relaxed);
        panel.pinned.store(false, Ordering::Relaxed);
    }
    crate::system::lifecycle::of(crate::system::lifecycle::MINI).on_hidden();
    if let Some(win) = app.get_webview_window(LABEL) {
        let _ = win.hide();
    }
}

pub fn toggle(app: &AppHandle) {
    if is_visible(app) {
        hide(app);
    } else {
        show_at_cursor(app);
    }
}

pub fn is_visible(app: &AppHandle) -> bool {
    app.try_state::<MiniPanel>()
        .map(|p| p.visible.load(Ordering::Relaxed))
        .unwrap_or(false)
}

pub fn is_pinned(app: &AppHandle) -> bool {
    app.try_state::<MiniPanel>()
        .map(|p| p.pinned.load(Ordering::Relaxed))
        .unwrap_or(false)
}

/// 后台线程：鼠标离开面板（且未固定、不在交互中）一段时间后自动隐藏
fn spawn_watcher(app: AppHandle) {
    std::thread::Builder::new()
        .name("rustmusic-mini-watch".into())
        .spawn(move || {
            let mut last_inside = Instant::now();
            loop {
                std::thread::sleep(Duration::from_millis(90));

                let (visible, interacting, pinned) = match app.try_state::<MiniPanel>() {
                    Some(panel) => (
                        panel.visible.load(Ordering::Relaxed),
                        panel.interacting.load(Ordering::Relaxed),
                        panel.pinned.load(Ordering::Relaxed),
                    ),
                    None => continue,
                };
                if !visible || interacting || pinned {
                    last_inside = Instant::now();
                    continue;
                }

                let Some(win) = app.get_webview_window(LABEL) else {
                    continue;
                };
                let (Ok(pos), Ok(size), Ok(cursor)) =
                    (win.outer_position(), win.outer_size(), app.cursor_position())
                else {
                    continue;
                };

                let inside = cursor.x >= pos.x as f64 - 4.0
                    && cursor.x <= (pos.x + size.width as i32) as f64 + 4.0
                    && cursor.y >= pos.y as f64 - 4.0
                    && cursor.y <= (pos.y + size.height as i32) as f64 + BOTTOM_BRIDGE_PX;

                if inside {
                    last_inside = Instant::now();
                    continue;
                }
                if last_inside.elapsed() >= Duration::from_millis(HIDE_DELAY_MS) {
                    hide(&app);
                }
            }
        })
        .ok();
}

/// 前端在拖动进度条/音量或按住鼠标时调用，避免拖到窗口外被自动隐藏
#[tauri::command]
pub fn mini_set_interacting(app: AppHandle, interacting: bool) {
    if let Some(panel) = app.try_state::<MiniPanel>() {
        panel.interacting.store(interacting, Ordering::Relaxed);
    }
}

/// 固定/取消固定迷你播放器：固定后保持桌面悬浮置顶，鼠标离开不再自动隐藏
#[tauri::command]
pub fn mini_set_pinned(app: AppHandle, pinned: bool) -> bool {
    if let Some(panel) = app.try_state::<MiniPanel>() {
        panel.pinned.store(pinned, Ordering::Relaxed);
        return pinned;
    }
    false
}

/// 主动隐藏迷你播放器（点右上角关闭按钮时调用）
#[tauri::command]
pub fn mini_hide(app: AppHandle) {
    hide(&app);
}
