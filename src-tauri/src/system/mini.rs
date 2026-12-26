//! 迷你播放器与「灵动岛」模式窗口管理。
//!
//! 两种形态共用同一个懒创建透明 WebView（默认不启用，不占内存）：
//! 1. **灵动岛模式（主动点击「迷你播放器」按钮进入）**：
//!    - 隐藏主窗口（主窗立刻进入 0% CPU 停帧 + 低内存模式），屏幕顶部居中保留一枚精致灵动岛胶囊
//!      （`296×58` 逻辑像素，支持整面自由拖动并记忆位置）；
//!    - 点击展开按钮时，以当前水平中心为锚点对称平滑展开为完整迷你播放器卡片（`396×224`）；
//!    - 鼠标离开后自动收起回胶囊形态；点击「返回主界面」或托盘图标则退出灵动岛并恢复主窗口。
//! 2. **托盘悬停弹窗（可选，默认关闭）**：
//!    - 需在「设置 → 窗口与系统」中手动开启后，悬停托盘图标才会在任务栏上方弹出。
//! 3. **零残留回收**：隐藏持续超过 60 秒后自动销毁独立 WebView 进程释放全部内存。

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, WebviewUrl, WebviewWindowBuilder};

pub const LABEL: &str = "mini";

/// 灵动岛收起态（胶囊）逻辑尺寸：含四周 8px 透明阴影留白，不遮挡底层窗口点击
const PILL_WIDTH: f64 = 296.0;
const PILL_HEIGHT: f64 = 58.0;

/// 展开态完整迷你播放器逻辑尺寸：含四周 10px 透明阴影留白
const FULL_WIDTH: f64 = 396.0;
const FULL_HEIGHT: f64 = 224.0;

/// 鼠标离开展开卡片多久后自动收起回胶囊（或托盘模式下隐藏）
const HIDE_DELAY_MS: u64 = 650;
/// 底部过渡桥接余量（px）
const BOTTOM_BRIDGE_PX: f64 = 18.0;
/// 隐藏超过 60 秒后销毁独立 WebView 彻底归还内存
const AUTO_DESTROY_AFTER_HIDE: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MiniModeState {
    /// 是否处于灵动岛模式（主窗口隐藏，仅保留顶部灵动岛）
    pub island: bool,
    /// 灵动岛当前是否处于展开卡片态（非灵动岛模式恒为 true）
    pub expanded: bool,
}

pub struct MiniPanel {
    visible: Arc<AtomicBool>,
    /// 用户正在拖动进度条/音量或按着鼠标：此时不做自动收起/隐藏
    interacting: Arc<AtomicBool>,
    /// 固定展开：灵动岛下保持展开不自动收起；托盘模式下不自动隐藏
    pinned: Arc<AtomicBool>,
    /// 是否处于灵动岛模式
    island_mode: Arc<AtomicBool>,
    /// 当前是否展开为完整迷你播放器卡片
    expanded: Arc<AtomicBool>,
}

/// 建窗互斥
static CREATING: Mutex<bool> = Mutex::new(false);
/// 观察线程仅启动一次（避免销毁重建后出现多条观察线程）
static WATCHER_SPAWNED: AtomicBool = AtomicBool::new(false);
/// 托盘悬停自动弹出迷你播放器开关（**默认关闭**）
static HOVER_ENABLED: AtomicBool = AtomicBool::new(false);
/// 隐藏代际号：短时间内重新打开时自动取消 60 秒后的销毁任务
static HIDE_GEN: AtomicU64 = AtomicU64::new(0);
/// 记住用户在灵动岛模式下拖动后的锚点 `(center_x_phys, top_y_phys)`
static ISLAND_ANCHOR: Mutex<Option<(i32, i32)>> = Mutex::new(None);
/// 最近一次程序化设置窗口几何位置的截止时刻（毫秒）：覆盖跨线程异步派发的 Win32 `WM_MOVE`，防止误覆写用户锚点
static SUPPRESS_MOVE_UNTIL_MS: AtomicU64 = AtomicU64::new(0);

fn monotonic_ms() -> u64 {
    static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_millis() as u64
}

fn suppress_programmatic_move_for(ms: u64) {
    SUPPRESS_MOVE_UNTIL_MS.store(monotonic_ms().saturating_add(ms), Ordering::Release);
}

fn is_programmatic_move_suppressed() -> bool {
    monotonic_ms() <= SUPPRESS_MOVE_UNTIL_MS.load(Ordering::Acquire)
}

/// 启动时从设置表加载「托盘悬停弹出迷你窗」开关（默认关闭）
pub fn load_from_settings(app: &AppHandle) {
    let enabled = app
        .try_state::<crate::state::AppState>()
        .and_then(|s| {
            let conn = s.db.conn.lock().ok()?;
            crate::database::repositories::settings_repo::get_or(&conn, "mini_hover_enabled", "false").ok()
        })
        .map(|v| v == "true")
        .unwrap_or(false);
    HOVER_ENABLED.store(enabled, Ordering::Relaxed);
}

pub fn is_hover_enabled() -> bool {
    HOVER_ENABLED.load(Ordering::Relaxed)
}

pub fn set_hover_enabled(enabled: bool) {
    HOVER_ENABLED.store(enabled, Ordering::Relaxed);
}

pub fn is_island_mode(app: &AppHandle) -> bool {
    app.try_state::<MiniPanel>()
        .map(|p| p.island_mode.load(Ordering::Relaxed) && p.visible.load(Ordering::Relaxed))
        .unwrap_or(false)
}

pub fn mode_state(app: &AppHandle) -> MiniModeState {
    match app.try_state::<MiniPanel>() {
        Some(p) => {
            let island = p.island_mode.load(Ordering::Relaxed);
            let expanded = !island || p.expanded.load(Ordering::Relaxed);
            MiniModeState { island, expanded }
        }
        None => MiniModeState {
            island: false,
            expanded: true,
        },
    }
}

/// 懒创建迷你播放器窗口（首次真正需要时才构建）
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
        if !WATCHER_SPAWNED.swap(true, Ordering::AcqRel) {
            spawn_watcher(app.clone());
        }
    }
    built
}

fn build(app: &AppHandle) -> tauri::Result<()> {
    let win = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("mini.html".into()))
        .title("RustMusic Mini")
        .inner_size(PILL_WIDTH, PILL_HEIGHT)
        .decorations(false)
        .transparent(true)
        .background_color(tauri::window::Color(0, 0, 0, 0))
        .shadow(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .focused(false)
        .visible(false)
        .build()?;

    #[cfg(target_os = "windows")]
    apply_toolwindow_style(&win);

    // 监听用户拖动灵动岛后的新位置，用于展开/收起时稳定锚定水平中心与顶部坐标
    let app_ev = app.clone();
    let win_ev = win.clone();
    win.on_window_event(move |event| {
        if let tauri::WindowEvent::Moved(_) = event {
            if is_programmatic_move_suppressed() {
                return;
            }
            if !is_island_mode(&app_ev) {
                return;
            }
            if let (Ok(pos), Ok(size)) = (win_ev.outer_position(), win_ev.outer_size()) {
                if pos.x > -25_000 && pos.y > -25_000 && size.width > 0 {
                    let center_x = pos.x + (size.width as i32) / 2;
                    if let Ok(mut slot) = ISLAND_ANCHOR.lock() {
                        *slot = Some((center_x, pos.y));
                    }
                }
            }
        }
    });

    crate::system::lifecycle::of(crate::system::lifecycle::MINI).enter_low(app);
    Ok(())
}

fn ensure_state(app: &AppHandle) {
    if app.try_state::<MiniPanel>().is_some() {
        return;
    }
    app.manage(MiniPanel {
        visible: Arc::new(AtomicBool::new(false)),
        interacting: Arc::new(AtomicBool::new(false)),
        pinned: Arc::new(AtomicBool::new(false)),
        island_mode: Arc::new(AtomicBool::new(false)),
        expanded: Arc::new(AtomicBool::new(false)),
    });
}

#[cfg(target_os = "windows")]
fn apply_toolwindow_style(win: &tauri::WebviewWindow) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_TOOLWINDOW,
    };

    let Ok(hwnd) = win.hwnd() else {
        return;
    };
    let hwnd = hwnd.0 as _;
    unsafe {
        // 仅设 WS_EX_TOOLWINDOW（不进任务栏与 Alt+Tab），不加 WS_EX_NOACTIVATE，
        // 避免 Windows 11 下拦截 startDragging() 导致灵动岛无法拖动。
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let next = style | (WS_EX_TOOLWINDOW as isize);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
    }
}

/// 计算以 `(center_x, top_y)` 为顶部中心锚点的窗口物理左上角坐标，并夹紧到所在显示器内
#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_anchored_position(
    center_x: i32,
    top_y: i32,
    phys_w: i32,
    phys_h: i32,
    mon_x: i32,
    mon_y: i32,
    mon_w: i32,
    mon_h: i32,
) -> (i32, i32) {
    let min_x = mon_x + 4;
    let max_x = (mon_x + mon_w - phys_w - 4).max(min_x);
    let min_y = mon_y + 4;
    let max_y = (mon_y + mon_h - phys_h - 4).max(min_y);
    let x = (center_x - phys_w / 2).clamp(min_x, max_x);
    let y = top_y.clamp(min_y, max_y);
    (x, y)
}

fn find_monitor_for(app: &AppHandle, px: i32, py: i32) -> Option<(i32, i32, i32, i32)> {
    if let Ok(monitors) = app.available_monitors() {
        for m in monitors {
            let p = m.position();
            let s = m.size();
            let mx = p.x;
            let my = p.y;
            let mw = s.width as i32;
            let mh = s.height as i32;
            if px >= mx && px <= mx + mw && py >= my && py <= my + mh {
                return Some((mx, my, mw, mh));
            }
        }
    }
    if let Ok(Some(primary)) = app.primary_monitor() {
        let p = primary.position();
        let s = primary.size();
        return Some((p.x, p.y, s.width as i32, s.height as i32));
    }
    None
}

fn default_island_anchor(app: &AppHandle) -> (i32, i32) {
    if let Ok(Some(primary)) = app.primary_monitor() {
        let p = primary.position();
        let s = primary.size();
        let scale = primary.scale_factor().max(1.0);
        let top_margin = (8.0 * scale).round() as i32;
        return (p.x + (s.width as i32) / 2, p.y + top_margin);
    }
    (960, 12)
}

fn apply_island_geometry(app: &AppHandle, win: &tauri::WebviewWindow, expanded: bool) {
    let (lw, lh) = if expanded {
        (FULL_WIDTH, FULL_HEIGHT)
    } else {
        (PILL_WIDTH, PILL_HEIGHT)
    };
    let scale = win.scale_factor().unwrap_or(1.0).max(0.5);
    let phys_w = (lw * scale).round() as i32;
    let phys_h = (lh * scale).round() as i32;

    let (cx, ty) = ISLAND_ANCHOR
        .lock()
        .ok()
        .and_then(|g| *g)
        .filter(|(x, y)| {
            // 校验锚点所在显示器仍在线，断屏时回到主屏顶部居中
            find_monitor_for(app, *x, *y)
                .map(|(mx, my, mw, mh)| *x >= mx && *x <= mx + mw && *y >= my && *y <= my + mh)
                .unwrap_or(false)
        })
        .unwrap_or_else(|| {
            let def = default_island_anchor(app);
            if let Ok(mut g) = ISLAND_ANCHOR.lock() {
                *g = Some(def);
            }
            def
        });

    let (x, y) = if let Some((mx, my, mw, mh)) = find_monitor_for(app, cx, ty) {
        compute_anchored_position(cx, ty, phys_w, phys_h, mx, my, mw, mh)
    } else {
        (cx - phys_w / 2, ty)
    };

    suppress_programmatic_move_for(160);
    let _ = win.set_size(LogicalSize::new(lw, lh));
    let _ = win.set_position(PhysicalPosition::new(x, y));
}

fn emit_sync_to_mini(app: &AppHandle) {
    let mode = mode_state(app);
    let _ = app.emit_to(LABEL, "mini-mode", mode);
    if let Some(state) = app.try_state::<crate::state::AppState>() {
        let _ = app.emit_to(LABEL, "player-state", state.player_state());
    }
}

/// 进入「灵动岛迷你播放器」模式：隐藏主窗口，在屏幕顶部居中显示灵动岛胶囊
pub fn enter_island_mode_blocking(app: &AppHandle) -> Result<MiniModeState, String> {
    HIDE_GEN.fetch_add(1, Ordering::AcqRel);
    ensure_created(app).map_err(|e| format!("创建灵动岛迷你播放器失败：{}", e))?;
    let Some(win) = app.get_webview_window(LABEL) else {
        return Err("迷你播放器窗口不可用".into());
    };

    // 先隐藏主窗口并通知生命周期停帧降内存
    if let Some(main_win) = app.get_webview_window(crate::system::lifecycle::MAIN) {
        if let Some(state) = app.try_state::<crate::state::AppState>() {
            crate::system::window::save_main_window(app, &state);
        }
        let _ = main_win.hide();
    }
    crate::system::lifecycle::on_main_hidden_native();

    if let Some(panel) = app.try_state::<MiniPanel>() {
        panel.island_mode.store(true, Ordering::Relaxed);
        panel.expanded.store(false, Ordering::Relaxed);
        panel.pinned.store(false, Ordering::Relaxed);
        panel.interacting.store(false, Ordering::Relaxed);
        panel.visible.store(true, Ordering::Relaxed);
    }

    apply_island_geometry(app, &win, false);
    crate::system::lifecycle::of(crate::system::lifecycle::MINI).ensure_awake(app);
    let _ = win.show();
    let _ = win.set_always_on_top(true);
    emit_sync_to_mini(app);
    Ok(mode_state(app))
}

/// 后台线程切入灵动岛模式（供托盘菜单等同步回调使用，绝不阻塞 UI 线程）
pub fn spawn_enter_island(app: &AppHandle) {
    let handle = app.clone();
    std::thread::Builder::new()
        .name("rustmusic-mini-island".into())
        .spawn(move || {
            if let Err(e) = enter_island_mode_blocking(&handle) {
                eprintln!("[mini] 进入灵动岛模式失败: {e}");
            }
        })
        .ok();
}

/// 切换灵动岛展开/收起形态（以顶部水平中心为锚点对称缩放）
pub fn set_island_expanded(app: &AppHandle, expanded: bool) -> MiniModeState {
    let Some(panel) = app.try_state::<MiniPanel>() else {
        return mode_state(app);
    };
    if !panel.island_mode.load(Ordering::Relaxed) || !panel.visible.load(Ordering::Relaxed) {
        return mode_state(app);
    }
    let prev = panel.expanded.swap(expanded, Ordering::Relaxed);
    if let Some(win) = app.get_webview_window(LABEL) {
        if prev != expanded {
            apply_island_geometry(app, &win, expanded);
        }
    }
    if !expanded {
        panel.pinned.store(false, Ordering::Relaxed);
        panel.interacting.store(false, Ordering::Relaxed);
    }
    let st = mode_state(app);
    let _ = app.emit_to(LABEL, "mini-mode", st);
    st
}

/// 退出灵动岛模式：隐藏灵动岛，并按需唤回主窗口
pub fn exit_island_mode(app: &AppHandle, show_main: bool) {
    if let Some(panel) = app.try_state::<MiniPanel>() {
        panel.island_mode.store(false, Ordering::Relaxed);
        panel.expanded.store(false, Ordering::Relaxed);
    }
    hide(app);
    if show_main {
        crate::system::lifecycle::show_main_window(app);
    }
}

/// 主窗口重新显示时调用：若当前处于灵动岛模式则平滑收起灵动岛，避免两个播放器并存打架
pub fn on_main_shown(app: &AppHandle) {
    if is_island_mode(app) {
        exit_island_mode(app, false);
    }
}

/// 在托盘图标正上方显示面板（仅在用户手动开启「托盘悬停弹出迷你窗」时生效）
pub fn show_at_cursor(app: &AppHandle) {
    if !is_hover_enabled() {
        return;
    }
    if is_island_mode(app) {
        return;
    }
    if app.get_webview_window(LABEL).is_none() {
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
    HIDE_GEN.fetch_add(1, Ordering::AcqRel);
    let Some(win) = app.get_webview_window(LABEL) else {
        return;
    };
    let already_pinned_visible = app
        .try_state::<MiniPanel>()
        .map(|p| p.pinned.load(Ordering::Relaxed) && p.visible.load(Ordering::Relaxed))
        .unwrap_or(false);

    if let Some(panel) = app.try_state::<MiniPanel>() {
        panel.island_mode.store(false, Ordering::Relaxed);
        panel.expanded.store(true, Ordering::Relaxed);
        panel.visible.store(true, Ordering::Relaxed);
        panel.interacting.store(false, Ordering::Relaxed);
    }

    if !already_pinned_visible {
        let _ = win.set_size(LogicalSize::new(FULL_WIDTH, FULL_HEIGHT));
        if let (Ok(cursor), Ok(size)) = (app.cursor_position(), win.outer_size()) {
            let w = size.width as f64;
            let h = size.height as f64;
            let mut x = cursor.x - w / 2.0;
            let mut y = cursor.y - h - 4.0;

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

    let lc = crate::system::lifecycle::of(crate::system::lifecycle::MINI);
    lc.ensure_awake(app);
    let _ = win.show();
    let _ = win.set_always_on_top(true);
    emit_sync_to_mini(app);
}

pub fn hide(app: &AppHandle) {
    let gen = HIDE_GEN.fetch_add(1, Ordering::AcqRel) + 1;
    if let Some(panel) = app.try_state::<MiniPanel>() {
        panel.visible.store(false, Ordering::Relaxed);
        panel.interacting.store(false, Ordering::Relaxed);
        panel.pinned.store(false, Ordering::Relaxed);
        panel.island_mode.store(false, Ordering::Relaxed);
        panel.expanded.store(false, Ordering::Relaxed);
    }
    let lc = crate::system::lifecycle::of(crate::system::lifecycle::MINI);
    lc.on_hidden();
    lc.enter_low(app);
    if let Some(win) = app.get_webview_window(LABEL) {
        let _ = win.hide();
        // 持续隐藏超过 60 秒后销毁独立 WebView，回收全部内存
        let app_destroy = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(AUTO_DESTROY_AFTER_HIDE).await;
            if HIDE_GEN.load(Ordering::Acquire) != gen || is_visible(&app_destroy) {
                return;
            }
            if let Some(w) = app_destroy.get_webview_window(LABEL) {
                eprintln!("[mini] 已隐藏超过 {}s，销毁迷你播放器窗口回收内存", AUTO_DESTROY_AFTER_HIDE.as_secs());
                let _ = w.destroy();
            }
        });
    }
}

pub fn toggle(app: &AppHandle) {
    if is_island_mode(app) {
        exit_island_mode(app, true);
    } else {
        spawn_enter_island(app);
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

/// 后台线程：
/// - 灵动岛展开态：鼠标离开卡片 650ms 后自动折叠回顶部胶囊（除非已固定或正在拖动滑块）；
/// - 托盘悬停模式：鼠标离开面板 650ms 后自动隐藏。
fn spawn_watcher(app: AppHandle) {
    std::thread::Builder::new()
        .name("rustmusic-mini-watch".into())
        .spawn(move || {
            let mut last_inside = Instant::now();
            loop {
                std::thread::sleep(Duration::from_millis(90));

                let (visible, interacting, pinned, island, expanded) =
                    match app.try_state::<MiniPanel>() {
                        Some(panel) => (
                            panel.visible.load(Ordering::Relaxed),
                            panel.interacting.load(Ordering::Relaxed),
                            panel.pinned.load(Ordering::Relaxed),
                            panel.island_mode.load(Ordering::Relaxed),
                            panel.expanded.load(Ordering::Relaxed),
                        ),
                        None => continue,
                    };

                // 灵动岛收起态（胶囊）常驻顶栏不自动隐藏；固定/交互中不自动收起
                if !visible || interacting || pinned || (island && !expanded) {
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

                let extra_bottom = if island { 8.0 } else { BOTTOM_BRIDGE_PX };
                let inside = cursor.x >= pos.x as f64 - 6.0
                    && cursor.x <= (pos.x + size.width as i32) as f64 + 6.0
                    && cursor.y >= pos.y as f64 - 6.0
                    && cursor.y <= (pos.y + size.height as i32) as f64 + extra_bottom;

                if inside {
                    last_inside = Instant::now();
                    continue;
                }
                if last_inside.elapsed() >= Duration::from_millis(HIDE_DELAY_MS) {
                    if island {
                        set_island_expanded(&app, false);
                    } else {
                        hide(&app);
                    }
                    last_inside = Instant::now();
                }
            }
        })
        .ok();
}

/// 切入灵动岛迷你播放器模式（关闭/隐藏主界面，仅保留顶部灵动岛胶囊）
#[tauri::command]
pub async fn mini_enter_island(app: AppHandle) -> Result<MiniModeState, String> {
    tauri::async_runtime::spawn_blocking(move || enter_island_mode_blocking(&app))
        .await
        .map_err(|e| e.to_string())?
}

/// 退出灵动岛模式（`show_main=true` 时同步恢复主界面）
#[tauri::command]
pub fn mini_exit_island(app: AppHandle, show_main: bool) {
    exit_island_mode(&app, show_main);
}

/// 展开或收起灵动岛卡片
#[tauri::command]
pub fn mini_set_expanded(app: AppHandle, expanded: bool) -> MiniModeState {
    set_island_expanded(&app, expanded)
}

/// 查询当前迷你播放器模式（供前端初始化同步）
#[tauri::command]
pub fn mini_get_mode(app: AppHandle) -> MiniModeState {
    mode_state(&app)
}

/// 前端在拖动进度条/音量或按住鼠标时调用，避免拖到窗口外被自动收起/隐藏
#[tauri::command]
pub fn mini_set_interacting(app: AppHandle, interacting: bool) {
    if let Some(panel) = app.try_state::<MiniPanel>() {
        panel.interacting.store(interacting, Ordering::Relaxed);
    }
}

/// 固定/取消固定展开态
#[tauri::command]
pub fn mini_set_pinned(app: AppHandle, pinned: bool) -> bool {
    if let Some(panel) = app.try_state::<MiniPanel>() {
        panel.pinned.store(pinned, Ordering::Relaxed);
        return pinned;
    }
    false
}

/// 主动隐藏迷你播放器
#[tauri::command]
pub fn mini_hide(app: AppHandle) {
    hide(&app);
}

#[cfg(test)]
mod tests {
    use super::compute_anchored_position;

    #[test]
    fn anchored_position_centers_horizontally_and_clamps_to_monitor() {
        // 居中展开：锚点 960，宽 396 -> x = 960 - 198 = 762
        assert_eq!(
            compute_anchored_position(960, 12, 396, 224, 0, 0, 1920, 1080),
            (762, 12)
        );
        // 贴近左边缘时自动夹紧到显示器内
        assert_eq!(
            compute_anchored_position(80, 0, 396, 224, 0, 0, 1920, 1080),
            (4, 4)
        );
        // 贴近右边缘时自动夹紧
        assert_eq!(
            compute_anchored_position(1900, 12, 396, 224, 0, 0, 1920, 1080),
            (1920 - 396 - 4, 12)
        );
    }
}
