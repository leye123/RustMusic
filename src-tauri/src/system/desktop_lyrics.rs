//! 桌面悬浮歌词独立窗口管理（置顶、透明、无边框、拖动、多屏位置记忆、锁定与鼠标穿透）。
//!
//! 设计要点：
//! - 懒创建：默认关闭时不建 WebView，零常驻内存；若用户上次退出时开启，则启动后恢复显示；
//! - 跨平台窗口能力：通过 Tauri 2 `always_on_top` / `transparent` / `decorations(false)` /
//!   `set_ignore_cursor_events` 实现，Windows 下补充 `WS_EX_TOOLWINDOW` + `focused(false)`
//!   避免进任务栏与抢焦点；
//! - 低内存回收：关闭后立即切入 WebView2 `LOW` 内存级别，持续隐藏超过 60 秒后自动销毁独立
//!   WebView 彻底归还渲染进程与透明 GPU 交换链，再次开启时后台异步重建零卡顿；
//! - 多显示器适配：恢复位置前用 `available_monitors()` 校验目标矩形是否落入当前在线屏幕，
//!   副屏拔掉或分辨率变更时自动平滑回正到主屏底部居中；
//! - 穿透兜底：开启鼠标穿透后，用户随时可通过系统托盘菜单、主窗口按钮或全局快捷键
//!   `Ctrl+Alt+Shift+L` 解锁交互，绝不会陷入「点不到无法关闭」的死胡同。

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, WebviewUrl, WebviewWindowBuilder};

use crate::database::repositories::settings_repo;
use crate::state::AppState;

pub const LABEL: &str = "desktop-lyrics";
const KEY_DESKTOP_CONFIG: &str = "desktop_lyrics_config";
const KEY_DISPLAY_SETTINGS: &str = "lyric_display_settings";

const MIN_WIDTH: u32 = 120;
const MAX_WIDTH: u32 = 1600;
const MIN_HEIGHT: u32 = 88;
const MAX_HEIGHT: u32 = 1200;

static VISIBLE: AtomicBool = AtomicBool::new(false);
static CREATING: Mutex<bool> = Mutex::new(false);
/// 隐藏/关闭代际号：短时间内重新打开时自动取消 60 秒后的窗口销毁任务
static HIDE_GEN: AtomicU64 = AtomicU64::new(0);
/// 窗口拖动/缩放位置保存去抖代际号：避免拖拽过程中每一像素移动都同步加锁读写 SQLite
static GEOM_SAVE_GEN: AtomicU64 = AtomicU64::new(0);
const GEOM_SAVE_DEBOUNCE: Duration = Duration::from_millis(360);
/// 桌面悬浮歌词隐藏后自动释放独立 WebView 进程的宽限时间
const AUTO_DESTROY_AFTER_HIDE: Duration = Duration::from_secs(60);

/// 桌面悬浮歌词完整持久化配置
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DesktopLyricsConfig {
    pub enabled: bool,
    /// 锁定位置与尺寸（禁止拖动/缩放，但仍允许悬停顶部小工具条控制，除非同时开启鼠标穿透）
    pub locked: bool,
    /// 鼠标穿透模式（Windows `WS_EX_TRANSPARENT` / Tauri `set_ignore_cursor_events(true)`）
    pub click_through: bool,
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub width: u32,
    pub height: u32,
    pub font_family: String,
    pub font_size: u32,
    pub translation_font_size: u32,
    pub text_color: String,
    pub highlight_color: String,
    pub translation_color: String,
    /// 背景不透明度 `0.0..=0.95`
    pub bg_opacity: f32,
    pub shadow_enabled: bool,
    pub stroke_enabled: bool,
    pub stroke_color: String,
    /// `"left"` | `"center"` | `"right"`
    pub alignment: String,
    /// 行间距（px）
    pub line_spacing: u32,
    /// 展示行数：`1`（仅当前行）| `2`（当前 + 下一行）| `3`（上/当前/下一行）
    pub display_lines: u8,
    /// 双语布局：`"original"` | `"translation"` | `"originalTop"` | `"translationTop"` | `"dual"`
    pub bilingual_mode: String,
    pub show_song_info: bool,
    pub show_progress: bool,
    /// 逐字动画风格：`"karaoke"` | `"glow"` | `"step"`
    pub animation_style: String,
    /// 动画过渡速度倍率 `0.5..=2.0`
    pub animation_speed: f32,
    /// 排版方向：`"horizontal"`（横排）| `"vertical"`（竖排）
    pub orientation: String,
}

impl Default for DesktopLyricsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            locked: false,
            click_through: false,
            x: None,
            y: None,
            width: 780,
            height: 168,
            font_family: "system-ui, \"Microsoft YaHei UI\", sans-serif".to_string(),
            font_size: 28,
            translation_font_size: 16,
            text_color: "#ffffff".to_string(),
            highlight_color: "#38e8ff".to_string(),
            translation_color: "#f1f5f9".to_string(),
            bg_opacity: 0.0,
            shadow_enabled: true,
            stroke_enabled: true,
            stroke_color: "#05070d".to_string(),
            alignment: "center".to_string(),
            line_spacing: 8,
            display_lines: 2,
            bilingual_mode: "originalTop".to_string(),
            show_song_info: true,
            show_progress: true,
            animation_style: "karaoke".to_string(),
            animation_speed: 1.0,
            orientation: "horizontal".to_string(),
        }
    }
}

impl DesktopLyricsConfig {
    pub fn sanitize(&mut self) {
        if !matches!(self.orientation.as_str(), "horizontal" | "vertical") {
            self.orientation = "horizontal".to_string();
        }
        let (min_w, min_h) = if self.orientation == "vertical" {
            (160, 360)
        } else {
            (320, 88)
        };
        self.width = self.width.clamp(min_w, MAX_WIDTH);
        self.height = self.height.clamp(min_h, MAX_HEIGHT);
        self.font_size = self.font_size.clamp(14, 64);
        self.translation_font_size = self.translation_font_size.clamp(11, 42);
        self.bg_opacity = if self.bg_opacity.is_finite() {
            self.bg_opacity.clamp(0.0, 0.95)
        } else {
            0.0
        };
        self.line_spacing = self.line_spacing.clamp(0, 32);
        self.display_lines = self.display_lines.clamp(1, 3);
        self.animation_speed = if self.animation_speed.is_finite() {
            self.animation_speed.clamp(0.5, 2.0)
        } else {
            1.0
        };
        if !matches!(self.alignment.as_str(), "left" | "center" | "right") {
            self.alignment = "center".to_string();
        }
        if !matches!(
            self.bilingual_mode.as_str(),
            "original" | "translation" | "originalTop" | "translationTop" | "dual"
        ) {
            self.bilingual_mode = "originalTop".to_string();
        }
        if !matches!(self.animation_style.as_str(), "karaoke" | "glow" | "step") {
            self.animation_style = "karaoke".to_string();
        }
        if self.font_family.trim().is_empty() {
            self.font_family = DesktopLyricsConfig::default().font_family;
        }
    }
}

/// 应用内歌词页（双语、逐字与样式）持久化设置
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LyricDisplaySettings {
    /// `"original"` | `"translation"` | `"originalTop"` | `"translationTop"` | `"dual"`
    pub bilingual_mode: String,
    pub show_translation: bool,
    pub preferred_lang: String,
    pub original_font_size: u32,
    pub translation_font_size: u32,
    pub original_font_family: String,
    pub translation_font_family: String,
    pub original_color: String,
    pub highlight_color: String,
    pub translation_color: String,
    pub original_opacity: f32,
    pub translation_opacity: f32,
    pub line_spacing: u32,
    /// `"left"` | `"center"` | `"right"`
    pub alignment: String,
    /// `"karaoke"` | `"glow"` | `"step"`
    pub animation_style: String,
    pub animation_speed: f32,
    pub word_by_word_enabled: bool,
}

impl Default for LyricDisplaySettings {
    fn default() -> Self {
        Self {
            bilingual_mode: "originalTop".to_string(),
            show_translation: true,
            preferred_lang: "zh".to_string(),
            original_font_size: 20,
            translation_font_size: 14,
            original_font_family: "inherit".to_string(),
            translation_font_family: "inherit".to_string(),
            original_color: "".to_string(),
            highlight_color: "".to_string(),
            translation_color: "".to_string(),
            original_opacity: 0.92,
            translation_opacity: 0.72,
            line_spacing: 14,
            alignment: "left".to_string(),
            animation_style: "karaoke".to_string(),
            animation_speed: 1.0,
            word_by_word_enabled: true,
        }
    }
}

impl LyricDisplaySettings {
    pub fn sanitize(&mut self) {
        self.original_font_size = self.original_font_size.clamp(13, 42);
        self.translation_font_size = self.translation_font_size.clamp(11, 32);
        self.original_opacity = if self.original_opacity.is_finite() {
            self.original_opacity.clamp(0.25, 1.0)
        } else {
            0.92
        };
        self.translation_opacity = if self.translation_opacity.is_finite() {
            self.translation_opacity.clamp(0.2, 1.0)
        } else {
            0.72
        };
        self.line_spacing = self.line_spacing.clamp(4, 36);
        self.animation_speed = if self.animation_speed.is_finite() {
            self.animation_speed.clamp(0.5, 2.0)
        } else {
            1.0
        };
        if !matches!(self.alignment.as_str(), "left" | "center" | "right") {
            self.alignment = "left".to_string();
        }
        if !matches!(
            self.bilingual_mode.as_str(),
            "original" | "translation" | "originalTop" | "translationTop" | "dual"
        ) {
            self.bilingual_mode = "originalTop".to_string();
        }
        if !matches!(self.animation_style.as_str(), "karaoke" | "glow" | "step") {
            self.animation_style = "karaoke".to_string();
        }
    }
}

pub fn load_config(state: &AppState) -> DesktopLyricsConfig {
    let mut cfg = state
        .db
        .conn
        .lock()
        .ok()
        .and_then(|conn| settings_repo::get(&conn, KEY_DESKTOP_CONFIG).ok().flatten())
        .and_then(|json| serde_json::from_str::<DesktopLyricsConfig>(&json).ok())
        .unwrap_or_default();
    cfg.sanitize();
    cfg
}

pub fn save_config(state: &AppState, cfg: &DesktopLyricsConfig) -> Result<(), String> {
    let json = serde_json::to_string(cfg).map_err(|e| e.to_string())?;
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    settings_repo::set(&conn, KEY_DESKTOP_CONFIG, &json).map_err(|e| e.to_string())
}

pub fn load_display_settings(state: &AppState) -> LyricDisplaySettings {
    let mut cfg = state
        .db
        .conn
        .lock()
        .ok()
        .and_then(|conn| settings_repo::get(&conn, KEY_DISPLAY_SETTINGS).ok().flatten())
        .and_then(|json| serde_json::from_str::<LyricDisplaySettings>(&json).ok())
        .unwrap_or_default();
    cfg.sanitize();
    cfg
}

pub fn save_display_settings(state: &AppState, cfg: &LyricDisplaySettings) -> Result<(), String> {
    let json = serde_json::to_string(cfg).map_err(|e| e.to_string())?;
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    settings_repo::set(&conn, KEY_DISPLAY_SETTINGS, &json).map_err(|e| e.to_string())
}

pub fn is_visible() -> bool {
    VISIBLE.load(Ordering::Relaxed)
}

/// 矩形结构体（供纯函数多屏裁剪测试与运行时共用）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitorRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// 将目标窗口 `(x, y, w, h)` 约束在当前在线显示器集合内。
///
/// - 若保存的位置中心点落在任意在线显示器内，则仅夹紧到该显示器边界（避免窗口大部分飘到屏外）；
/// - 若上次保存位置所在副屏已断开或从未保存过位置，则默认放在主屏（`monitors[0]`）底部居中留出任务栏边距。
pub fn resolve_rect_for_monitors(
    saved_x: Option<i32>,
    saved_y: Option<i32>,
    width: u32,
    height: u32,
    monitors: &[MonitorRect],
) -> (i32, i32) {
    if monitors.is_empty() {
        return (saved_x.unwrap_or(180), saved_y.unwrap_or(620));
    }

    let w = width as i32;
    let h = height as i32;

    if let (Some(sx), Some(sy)) = (saved_x, saved_y) {
        if sx > -25_000 && sy > -25_000 {
            let cx = sx + w / 2;
            let cy = sy + h / 2;
            if let Some(m) = monitors.iter().find(|m| {
                cx >= m.x
                    && cx <= m.x + m.width as i32
                    && cy >= m.y
                    && cy <= m.y + m.height as i32
            }) {
                let max_x = (m.x + m.width as i32 - w).max(m.x);
                let max_y = (m.y + m.height as i32 - h).max(m.y);
                return (sx.clamp(m.x, max_x), sy.clamp(m.y, max_y));
            }
        }
    }

    // 默认或副屏失效回退：主屏底部居中（避开底部任务栏 ~72px）
    let primary = monitors[0];
    let x = primary.x + ((primary.width as i32 - w) / 2).max(0);
    let y = primary.y + (primary.height as i32 - h - 76).max(24);
    (x, y)
}

fn query_monitors(app: &AppHandle) -> Vec<MonitorRect> {
    let mut out = Vec::new();
    if let Ok(Some(primary)) = app.primary_monitor() {
        let p = primary.position();
        let s = primary.size();
        out.push(MonitorRect {
            x: p.x,
            y: p.y,
            width: s.width,
            height: s.height,
        });
    }
    if let Ok(all) = app.available_monitors() {
        for m in all {
            let r = MonitorRect {
                x: m.position().x,
                y: m.position().y,
                width: m.size().width,
                height: m.size().height,
            };
            if !out.contains(&r) {
                out.push(r);
            }
        }
    }
    out
}

#[cfg(target_os = "windows")]
fn apply_windows_floating_style(win: &tauri::WebviewWindow) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_TOOLWINDOW,
    };
    let Ok(hwnd) = win.hwnd() else { return };
    let hwnd = hwnd.0 as _;
    unsafe {
        // 仅设 WS_EX_TOOLWINDOW（不进任务栏与 Alt+Tab）；不加 WS_EX_NOACTIVATE，
        // 避免 Windows 11 下拦截 startDragging / startResizeDragging 的鼠标捕获导致无法拖动。
        // 首次显示不抢焦点已由 WebviewWindowBuilder::focused(false) 保证。
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let next = style | (WS_EX_TOOLWINDOW as isize);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
    }
}

fn ensure_window(app: &AppHandle, cfg: &DesktopLyricsConfig) -> Result<tauri::WebviewWindow, String> {
    if let Some(win) = app.get_webview_window(LABEL) {
        return Ok(win);
    }
    let mut guard = CREATING.lock().map_err(|e| e.to_string())?;
    if *guard {
        if let Some(win) = app.get_webview_window(LABEL) {
            return Ok(win);
        }
        return Err("桌面歌词窗口正在初始化".to_string());
    }
    *guard = true;

    let built = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("desktop-lyrics.html".into()))
        .title("RustMusic 桌面歌词")
        .inner_size(cfg.width as f64, cfg.height as f64)
        .min_inner_size(MIN_WIDTH as f64, MIN_HEIGHT as f64)
        .decorations(false)
        .transparent(true)
        .background_color(tauri::window::Color(0, 0, 0, 0))
        .shadow(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(!cfg.locked)
        .focused(false)
        .visible(false)
        .build();

    *guard = false;
    let win = built.map_err(|e| format!("创建桌面歌词窗口失败：{}", e))?;

    #[cfg(target_os = "windows")]
    apply_windows_floating_style(&win);

    // 监听窗口移动、缩放与关闭事件：自动记忆位置并在关闭时释放前台广播
    let app_handle = app.clone();
    let win_clone = win.clone();
    win.on_window_event(move |event| match event {
        tauri::WindowEvent::Moved(_) | tauri::WindowEvent::Resized(_) => {
            if !VISIBLE.load(Ordering::Relaxed) {
                return;
            }
            schedule_save_geometry(&app_handle, &win_clone);
        }
        tauri::WindowEvent::CloseRequested { api, .. } => {
            // 隐藏并标记关闭，避免销毁重建开销同时停止 4Hz 事件推送
            api.prevent_close();
            let _ = set_visible(&app_handle, false);
        }
        tauri::WindowEvent::Destroyed => {
            VISIBLE.store(false, Ordering::Relaxed);
        }
        _ => {}
    });

    Ok(win)
}

/// 拖拽/缩放窗口时的去抖落盘：停手 360ms 后在阻塞线程池写入一次 SQLite，消除 UI 线程高频写库卡顿
fn schedule_save_geometry(app: &AppHandle, win: &tauri::WebviewWindow) {
    let gen = GEOM_SAVE_GEN.fetch_add(1, Ordering::AcqRel) + 1;
    let app_bg = app.clone();
    let win_bg = win.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(GEOM_SAVE_DEBOUNCE).await;
        if GEOM_SAVE_GEN.load(Ordering::Acquire) != gen || !VISIBLE.load(Ordering::Relaxed) {
            return;
        }
        let _ = tauri::async_runtime::spawn_blocking(move || {
            if let Some(state) = app_bg.try_state::<AppState>() {
                save_geometry_from_window(&win_bg, &state);
            }
        })
        .await;
    });
}

pub fn save_geometry_from_window(win: &tauri::WebviewWindow, state: &AppState) {
    if win.is_minimized().unwrap_or(false) {
        return;
    }
    let Ok(pos) = win.outer_position() else { return };
    let Ok(size) = win.outer_size() else { return };
    let scale = win.scale_factor().unwrap_or(1.0).max(0.5);
    let logical_w = (size.width as f64 / scale).round() as u32;
    let logical_h = (size.height as f64 / scale).round() as u32;
    if pos.x <= -25_000
        || pos.y <= -25_000
        || logical_w < MIN_WIDTH
        || logical_h < MIN_HEIGHT
    {
        return;
    }
    let mut cfg = load_config(state);
    if cfg.x == Some(pos.x)
        && cfg.y == Some(pos.y)
        && cfg.width == logical_w
        && cfg.height == logical_h
    {
        return;
    }
    cfg.x = Some(pos.x);
    cfg.y = Some(pos.y);
    cfg.width = logical_w;
    cfg.height = logical_h;
    cfg.sanitize();
    let _ = save_config(state, &cfg);
}

fn apply_runtime_window_props(app: &AppHandle, win: &tauri::WebviewWindow, cfg: &DesktopLyricsConfig) {
    let _ = win.set_always_on_top(true);
    let _ = win.set_resizable(!cfg.locked);
    if let Err(e) = win.set_ignore_cursor_events(cfg.click_through) {
        eprintln!("[desktop-lyrics] 切换鼠标穿透状态失败（可能当前平台不支持）: {}", e);
    }
    crate::system::tray::update_desktop_lyrics_menu(app, VISIBLE.load(Ordering::Relaxed), cfg.click_through);
}

/// 显示或隐藏桌面悬浮歌词窗口，并持久化 `enabled` 状态
pub fn set_visible(app: &AppHandle, visible: bool) -> Result<DesktopLyricsConfig, String> {
    let state = app
        .try_state::<AppState>()
        .ok_or_else(|| "应用状态尚未就绪".to_string())?;
    let mut cfg = load_config(&state);
    cfg.enabled = visible;
    save_config(&state, &cfg)?;

    if visible {
        HIDE_GEN.fetch_add(1, Ordering::AcqRel);
        let win = ensure_window(app, &cfg)?;
        let scale = win.scale_factor().unwrap_or(1.0).max(0.5);
        let phys_w = (cfg.width as f64 * scale).round() as u32;
        let phys_h = (cfg.height as f64 * scale).round() as u32;
        let monitors = query_monitors(app);
        let (x, y) = resolve_rect_for_monitors(cfg.x, cfg.y, phys_w, phys_h, &monitors);
        let _ = win.set_size(tauri::LogicalSize::new(cfg.width as f64, cfg.height as f64));
        let _ = win.set_position(PhysicalPosition::new(x, y));
        VISIBLE.store(true, Ordering::Relaxed);
        apply_runtime_window_props(app, &win, &cfg);
        crate::system::lifecycle::of(crate::system::lifecycle::DESKTOP_LYRICS).ensure_awake(app);
        let _ = win.show();
        // 立刻推送一帧最新播放状态与配置，避免刚弹出时等待下一帧
        let ps = state.player_state();
        let _ = app.emit_to(LABEL, "player-state", ps);
        let _ = app.emit_to(LABEL, "desktop-lyrics-config", cfg.clone());
    } else {
        VISIBLE.store(false, Ordering::Relaxed);
        let gen = HIDE_GEN.fetch_add(1, Ordering::AcqRel) + 1;
        if let Some(win) = app.get_webview_window(LABEL) {
            save_geometry_from_window(&win, &state);
            let _ = win.hide();
            let lc = crate::system::lifecycle::of(crate::system::lifecycle::DESKTOP_LYRICS);
            lc.on_hidden();
            lc.enter_low(app);
            // 持续隐藏超过 60 秒后销毁独立 WebView，彻底释放约 25-50 MB 渲染进程与透明 GPU 交换链
            let app_destroy = app.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(AUTO_DESTROY_AFTER_HIDE).await;
                if HIDE_GEN.load(Ordering::Acquire) != gen || VISIBLE.load(Ordering::Relaxed) {
                    return;
                }
                if let Some(w) = app_destroy.get_webview_window(LABEL) {
                    eprintln!(
                        "[desktop-lyrics] 已隐藏超过 {}s，释放独立 WebView 以回收内存",
                        AUTO_DESTROY_AFTER_HIDE.as_secs()
                    );
                    let _ = w.destroy();
                }
            });
        }
        crate::system::tray::update_desktop_lyrics_menu(app, false, cfg.click_through);
    }

    let _ = app.emit("desktop-lyrics-config", cfg.clone());
    Ok(cfg)
}

pub fn toggle(app: &AppHandle) -> Result<DesktopLyricsConfig, String> {
    set_visible(app, !is_visible())
}

/// 应用并持久化桌面悬浮歌词配置（字体、颜色、透明度、锁定、穿透、尺寸等）。
///
/// 关键约束：
/// - 默认（`apply_size = false`）只更新样式/交互属性，**绝不读取前端可能过期的 `x/y/width/height`**
///   去覆盖或移动当前窗口，彻底消除“点击切换样式/透明度/双语导致窗口乱跳”的问题；
/// - 仅当 `apply_size = true`（拖动宽高滑块或切换横/竖排）时才调整窗口尺寸，且保持窗口当前所在位置不变
///   （仅在扩大后超出当前屏幕边缘时做最小边界夹紧）。
pub fn update_config(
    app: &AppHandle,
    mut next: DesktopLyricsConfig,
    apply_size: bool,
) -> Result<DesktopLyricsConfig, String> {
    let state = app
        .try_state::<AppState>()
        .ok_or_else(|| "应用状态尚未就绪".to_string())?;
    let prev = load_config(&state);

    // 始终以当前真实窗口（或 DB 已存最新位置）为准，绝不用前端旧坐标覆盖位置
    if let Some(win) = app.get_webview_window(LABEL) {
        if let Ok(pos) = win.outer_position() {
            if pos.x > -25_000 && pos.y > -25_000 {
                next.x = Some(pos.x);
                next.y = Some(pos.y);
            } else {
                next.x = prev.x;
                next.y = prev.y;
            }
        } else {
            next.x = prev.x;
            next.y = prev.y;
        }
        if !apply_size {
            if let Ok(size) = win.outer_size() {
                let scale = win.scale_factor().unwrap_or(1.0).max(0.5);
                let lw = (size.width as f64 / scale).round() as u32;
                let lh = (size.height as f64 / scale).round() as u32;
                if lw >= MIN_WIDTH && lh >= MIN_HEIGHT {
                    next.width = lw;
                    next.height = lh;
                } else {
                    next.width = prev.width;
                    next.height = prev.height;
                }
            } else {
                next.width = prev.width;
                next.height = prev.height;
            }
        }
    } else {
        next.x = prev.x;
        next.y = prev.y;
        if !apply_size {
            next.width = prev.width;
            next.height = prev.height;
        }
    }

    next.sanitize();
    save_config(&state, &next)?;

    if next.enabled != VISIBLE.load(Ordering::Relaxed) {
        return set_visible(app, next.enabled);
    }

    if let Some(win) = app.get_webview_window(LABEL) {
        if apply_size && (prev.width != next.width || prev.height != next.height) {
            let _ = win.set_size(tauri::LogicalSize::new(next.width as f64, next.height as f64));
            // 仅在调整尺寸后超出屏幕边缘时才做最小边界夹紧，正常情况保持原地不动
            if let (Some(x), Some(y)) = (next.x, next.y) {
                let scale = win.scale_factor().unwrap_or(1.0).max(0.5);
                let phys_w = (next.width as f64 * scale).round() as u32;
                let phys_h = (next.height as f64 * scale).round() as u32;
                let monitors = query_monitors(app);
                let (cx, cy) = resolve_rect_for_monitors(Some(x), Some(y), phys_w, phys_h, &monitors);
                if cx != x || cy != y {
                    let _ = win.set_position(PhysicalPosition::new(cx, cy));
                    next.x = Some(cx);
                    next.y = Some(cy);
                    let _ = save_config(&state, &next);
                }
            }
        }
        apply_runtime_window_props(app, &win, &next);
    } else {
        crate::system::tray::update_desktop_lyrics_menu(app, false, next.click_through);
    }

    let _ = app.emit("desktop-lyrics-config", next.clone());
    Ok(next)
}

pub fn set_locked(app: &AppHandle, locked: bool) -> Result<DesktopLyricsConfig, String> {
    let state = app
        .try_state::<AppState>()
        .ok_or_else(|| "应用状态尚未就绪".to_string())?;
    let mut cfg = load_config(&state);
    cfg.locked = locked;
    if !locked && cfg.click_through {
        // 解锁时顺带关闭鼠标穿透，符合用户「解锁后立即拖动」直觉
        cfg.click_through = false;
    }
    update_config(app, cfg, false)
}

pub fn set_click_through(app: &AppHandle, click_through: bool) -> Result<DesktopLyricsConfig, String> {
    let state = app
        .try_state::<AppState>()
        .ok_or_else(|| "应用状态尚未就绪".to_string())?;
    let mut cfg = load_config(&state);
    cfg.click_through = click_through;
    if click_through {
        cfg.locked = true;
    }
    update_config(app, cfg, false)
}

pub fn toggle_click_through(app: &AppHandle) -> Result<DesktopLyricsConfig, String> {
    let state = app
        .try_state::<AppState>()
        .ok_or_else(|| "应用状态尚未就绪".to_string())?;
    let cfg = load_config(&state);
    set_click_through(app, !cfg.click_through)
}

/// 在后台线程执行窗口开关/建窗操作：避免 Windows 上在主 UI 线程同步调用
/// `WebviewWindowBuilder::build()` 引发 WebView2 消息泵重入卡死。
pub fn spawn_toggle(app: &AppHandle) {
    let handle = app.clone();
    std::thread::Builder::new()
        .name("rustmusic-desktop-lyrics-toggle".into())
        .spawn(move || {
            let _ = toggle(&handle);
        })
        .ok();
}

pub fn spawn_toggle_click_through(app: &AppHandle) {
    let handle = app.clone();
    std::thread::Builder::new()
        .name("rustmusic-desktop-lyrics-through".into())
        .spawn(move || {
            let _ = toggle_click_through(&handle);
        })
        .ok();
}

/// 应用启动时若用户上次开启了桌面歌词，则异步懒恢复（不阻塞主窗口首屏渲染）
pub fn restore_on_startup(app: &AppHandle) {
    let should_open = app
        .try_state::<AppState>()
        .map(|s| load_config(&s).enabled)
        .unwrap_or(false);
    if !should_open {
        return;
    }
    let handle = app.clone();
    std::thread::Builder::new()
        .name("rustmusic-desktop-lyrics-restore".into())
        .spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(600));
            let _ = set_visible(&handle, true);
        })
        .ok();
}

/// 进程退出前保存几何位置并释放状态
pub fn shutdown(app: &AppHandle) {
    VISIBLE.store(false, Ordering::Relaxed);
    if let (Some(win), Some(state)) = (app.get_webview_window(LABEL), app.try_state::<AppState>()) {
        save_geometry_from_window(&win, &state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi_monitor_resolution_keeps_valid_secondary_and_recovers_disconnected() {
        let monitors = vec![
            MonitorRect { x: 0, y: 0, width: 1920, height: 1080 },
            MonitorRect { x: 1920, y: 0, width: 2560, height: 1440 },
        ];

        // 副屏内合法位置：保留在副屏内
        let (x1, y1) = resolve_rect_for_monitors(Some(2400), Some(1100), 780, 168, &monitors);
        assert_eq!((x1, y1), (2400, 1100));

        // 副屏被拔掉后（仅剩主屏）：自动回正到主屏底部居中
        let primary_only = vec![monitors[0]];
        let (x2, y2) = resolve_rect_for_monitors(Some(2400), Some(1100), 780, 168, &primary_only);
        assert_eq!(x2, (1920 - 780) / 2);
        assert_eq!(y2, 1080 - 168 - 76);

        // 最小化离屏脏坐标：同样自动回正
        let (x3, y3) = resolve_rect_for_monitors(Some(-32000), Some(-32000), 780, 168, &primary_only);
        assert_eq!(x3, (1920 - 780) / 2);
        assert_eq!(y3, 1080 - 168 - 76);
    }

    #[test]
    fn config_sanitize_clamps_invalid_values() {
        let mut cfg = DesktopLyricsConfig {
            width: 50,
            height: 9999,
            font_size: 200,
            bg_opacity: f32::NAN,
            display_lines: 9,
            alignment: "invalid".into(),
            bilingual_mode: "bogus".into(),
            animation_style: "weird".into(),
            ..Default::default()
        };
        cfg.sanitize();
        assert_eq!(cfg.width, 320);
        assert_eq!(cfg.height, MAX_HEIGHT);
        assert_eq!(cfg.font_size, 64);
        assert!((cfg.bg_opacity - 0.0).abs() < 1e-6);
        assert_eq!(cfg.display_lines, 3);
        assert_eq!(cfg.alignment, "center");
        assert_eq!(cfg.bilingual_mode, "originalTop");
        assert_eq!(cfg.animation_style, "karaoke");
    }
}
