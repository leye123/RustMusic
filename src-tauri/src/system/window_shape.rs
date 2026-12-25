//! 窗口外观与原生消息修复：无边框客户区 + 圆角 + 恢复/唤醒通知（Windows 专属）。
//!
//! 三件事：
//!
//! 1. **客户区铺满整个窗口**。`decorations: false` 只是关掉标题栏，`WS_THICKFRAME` 留下的
//!    非客户区边框仍由系统绘制，而且是浅灰色——深色主题下就是那一圈「白边」。
//!    通过官方可组合的 `SetWindowSubclass`（避免 `SetWindowLongPtrW` 与 wry / taskbar 冲突）
//!    在 `WM_NCCALCSIZE` 中保持系统传入的**目标建议矩形**不变（最大化时按目标矩形所在显示器
//!    对齐工作区；最小化态直接透传给默认过程，绝不用旧的 `GetWindowRect` 覆盖，否则从最小化
//!    恢复时会把 `(-32000, -32000)` 写进客户区导致黑框占位）。
//!
//! 2. **圆角**。Windows 11 走 DWM 原生圆角（平滑），Windows 10 没有该属性，
//!    退化为区域裁剪：`CreateRoundRectRgn` + `SetWindowRgn`，半径取保守的 10 逻辑像素。
//!
//! 3. **最小化/隐藏恢复与系统唤醒信号**。监听 `WM_SIZE`、`WM_SHOWWINDOW`、`WM_ACTIVATE`、
//!    `WM_POWERBROADCAST`、`WM_DISPLAYCHANGE`，在窗口从长时间最小化/托盘隐藏/锁屏休眠
//!    恢复时触发 WebView2 表面刷新，防止 Windows 11 下 DirectComposition 表面被回收后出现黑框。

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::Mutex;

use tauri::WebviewWindow;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromRect, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::Shell::{
    DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass, SHAppBarMessage, ABE_BOTTOM,
    ABE_LEFT, ABE_RIGHT, ABE_TOP, ABM_GETAUTOHIDEBAR, APPBARDATA,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, IsIconic, IsWindowVisible, IsZoomed, SetWindowPos, HTBOTTOM, HTBOTTOMLEFT,
    HTBOTTOMRIGHT, HTCLIENT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, NCCALCSIZE_PARAMS,
    SIZE_MAXIMIZED, SIZE_MINIMIZED, SIZE_RESTORED, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, WA_INACTIVE, WM_ACTIVATE, WM_DISPLAYCHANGE, WM_ERASEBKGND,
    WM_NCCALCSIZE, WM_NCDESTROY, WM_NCHITTEST, WM_SHOWWINDOW, WM_SIZE,
};
use windows_sys::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows_sys::Win32::Graphics::Gdi::{
    CreateRoundRectRgn, CreateSolidBrush, DeleteObject, FillRect, SetWindowRgn,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetClientRect, GetWindowLongPtrW, SetWindowLongPtrW, GWL_STYLE, WS_CLIPCHILDREN,
};

/// 圆角半径（逻辑像素），按窗口 DPI 缩放成物理像素。
const RADIUS_LOGICAL: f64 = 10.0;

const MODE_UNKNOWN: u8 = 0;
const MODE_DWM: u8 = 1;
const MODE_REGION: u8 = 2;

/// 与 taskbar (`0x5253`)、wry (`WM_USER + 0x64`) 区分的独立子类化 ID。
const SUBCLASS_ID: usize = 0x5254;

/// 电源恢复消息常量（避免额外引入 Win32_System_Power feature）。
const WM_POWERBROADCAST: u32 = 0x0218;
const PBT_APMRESUMESUSPEND: usize = 0x0007;
const PBT_APMRESUMEAUTOMATIC: usize = 0x0012;
const PBT_POWERSETTINGCHANGE: usize = 0x8013;

type RawHwnd = *mut core::ffi::c_void;

/// 当前采用的圆角方案；只在第一次调用时探测。
static MODE: AtomicU8 = AtomicU8::new(MODE_UNKNOWN);

/// 上一次成功设置的形状（宽、高、半径）；`None` 表示当前是直角。
/// 拖拽缩放会连续触发 Resized，尺寸没变就不重复建区域。
static APPLIED: Mutex<Option<(u32, u32, i32)>> = Mutex::new(None);

/// 是否已经安装 `SetWindowSubclass`（避免重复安装）。
static SUBCLASS_INSTALLED: AtomicBool = AtomicBool::new(false);

/// 窗口缩放因子 ×1000。窗口过程里拿不到 tauri 的 Window，用它换算缩放边框宽度。
static SCALE_MILLI: AtomicU32 = AtomicU32::new(1000);

/// 与前端当前主题/皮肤 `--shell-solid` 同步的底层 RGB（`0x00RRGGBB`，默认深色 `#0d1017`）。
/// 用于 `WM_ERASEBKGND` 与 WebView2 `SetDefaultBackgroundColor`，彻底消除缩放时露出黑白框。
static THEME_BG_RGB: AtomicU32 = AtomicU32::new(0x000D_1017);

/// 是否已经把默认底色应用到 WebView2 控制器
static DEFAULT_BG_INIT: AtomicBool = AtomicBool::new(false);

/// 同步设置主窗口原生底色与 WebView2 `DefaultBackgroundColor`，
/// 拖拽缩放露出新区域时以主题同色无缝过渡，避免闪出刺眼白块或黑框。
pub fn set_bg_color(window: &WebviewWindow, r: u8, g: u8, b: u8) {
    let packed = ((r as u32) << 16) | ((g as u32) << 8) | (b as u32);
    THEME_BG_RGB.store(packed, Ordering::Relaxed);
    DEFAULT_BG_INIT.store(true, Ordering::Relaxed);
    apply_webview_default_bg(window, r, g, b);
}

fn apply_webview_default_bg(window: &WebviewWindow, r: u8, g: u8, b: u8) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2Controller2, COREWEBVIEW2_COLOR,
    };
    use windows::core::Interface;

    let _ = window.with_webview(move |wv| {
        let controller = wv.controller();
        if let Ok(c2) = controller.cast::<ICoreWebView2Controller2>() {
            let color = COREWEBVIEW2_COLOR {
                A: 255,
                R: r,
                G: g,
                B: b,
            };
            let _ = unsafe { c2.SetDefaultBackgroundColor(color) };
        }
    });
}

/// 逻辑半径 → 物理半径。
fn radius_px(scale: f64) -> i32 {
    let scaled = RADIUS_LOGICAL * scale;
    if !scaled.is_finite() {
        // 脏缩放值（NaN / 无穷）退回默认半径：直接强转会得到 0，
        // 0 半径会让 CreateRoundRectRgn 画出直角，圆角悄悄消失。
        return RADIUS_LOGICAL as i32;
    }
    (scaled.round() as i32).clamp(1, 48)
}

/// 计算最大化时的客户区矩形：对齐显示器工作区，并在存在自动隐藏任务栏的边留 1px，
/// 避免全屏遮住自动隐藏任务栏的唤醒热区。
fn compute_maximized_client_rect(
    work: RECT,
    autohide_edges: (bool, bool, bool, bool),
) -> RECT {
    let (left, top, right, bottom) = autohide_edges;
    let mut r = work;
    if left && r.right - r.left > 1 {
        r.left += 1;
    }
    if top && r.bottom - r.top > 1 {
        r.top += 1;
    }
    if right && r.right - r.left > 1 {
        r.right -= 1;
    }
    if bottom && r.bottom - r.top > 1 {
        r.bottom -= 1;
    }
    r
}

/// 给窗口加上圆角与铺满的客户区（幂等，可以在 Resized / ScaleFactorChanged 里反复调用）。
pub fn apply(window: &WebviewWindow) {
    let Ok(handle) = window.hwnd() else {
        return;
    };
    let raw_hwnd: RawHwnd = handle.0 as RawHwnd;
    let hwnd = HWND(raw_hwnd);

    // 无论 Win11（DWM）还是 Win10（Region），都要更新缩放因子，否则高 DPI 下缩放热区偏小
    let scale = window.scale_factor().unwrap_or(1.0);
    if scale.is_finite() && scale > 0.0 {
        SCALE_MILLI.store((scale * 1000.0).round() as u32, Ordering::Relaxed);
    }

    install_frame_less(hwnd);
    if !DEFAULT_BG_INIT.swap(true, Ordering::Relaxed) {
        let rgb = THEME_BG_RGB.load(Ordering::Relaxed);
        apply_webview_default_bg(
            window,
            ((rgb >> 16) & 0xFF) as u8,
            ((rgb >> 8) & 0xFF) as u8,
            (rgb & 0xFF) as u8,
        );
    }

    // 探测一次：Win11 设置成功，Win10 返回 E_INVALIDARG
    let mode = match MODE.load(Ordering::Relaxed) {
        MODE_UNKNOWN => {
            let detected = if dwm_rounding(raw_hwnd) {
                MODE_DWM
            } else {
                MODE_REGION
            };
            MODE.store(detected, Ordering::Relaxed);
            detected
        }
        known => known,
    };
    if mode == MODE_DWM {
        return;
    }

    // 最小化时不改动窗口区域（外框尺寸为 160×28 图标尺寸）
    if window.is_minimized().unwrap_or(false) {
        return;
    }

    // 最大化 / 全屏不该有圆角：区域会把屏幕边角裁掉
    let square = window.is_maximized().unwrap_or(false) || window.is_fullscreen().unwrap_or(false);
    let size = window.outer_size().unwrap_or_default();

    let target = if square || size.width == 0 || size.height == 0 {
        None
    } else {
        Some((size.width, size.height, radius_px(scale)))
    };

    let mut applied = match APPLIED.lock() {
        Ok(guard) => guard,
        // 毒锁：这里只存外观状态，坏了也不该阻止窗口继续用
        Err(poisoned) => poisoned.into_inner(),
    };
    if *applied == target {
        return;
    }

    let changed = match target {
        Some((width, height, radius)) => unsafe {
            set_round_region(raw_hwnd, width, height, radius)
        },
        None => unsafe { clear_region(raw_hwnd) },
    };
    if changed {
        *applied = target;
    }
}

/// 通过 `SetWindowSubclass` 挂载无边框与生命周期消息拦截：
/// 可与 wry / taskbar 的子类链安全组合，不破坏彼此的 WndProc。
fn install_frame_less(hwnd: HWND) -> bool {
    if SUBCLASS_INSTALLED.load(Ordering::Relaxed) {
        return true;
    }
    let ok = unsafe { SetWindowSubclass(hwnd, Some(frame_less_proc), SUBCLASS_ID, 0).as_bool() };
    if !ok {
        return false;
    }
    SUBCLASS_INSTALLED.store(true, Ordering::Relaxed);
    unsafe {
        // 确保父窗口启用 WS_CLIPCHILDREN，避免父背景擦除覆画到 WebView2 子窗口表面上造成闪烁
        let raw = hwnd.0 as windows_sys::Win32::Foundation::HWND;
        let cur_style = GetWindowLongPtrW(raw, GWL_STYLE);
        if (cur_style & (WS_CLIPCHILDREN as isize)) == 0 {
            SetWindowLongPtrW(raw, GWL_STYLE, cur_style | (WS_CLIPCHILDREN as isize));
        }
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
    true
}

/// 子类窗口过程：处理无边框客户区、缩放命中以及恢复/唤醒事件通知。
unsafe extern "system" fn frame_less_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    match msg {
        WM_NCCALCSIZE => {
            // 最小化态交给系统默认处理，绝不改动最小化矩形
            if IsIconic(hwnd).as_bool() {
                return DefSubclassProc(hwnd, msg, wparam, lparam);
            }
            // 同时兼容 wparam == 0 (RECT) 与 wparam != 0 (NCCALCSIZE_PARAMS.rgrc[0])：
            // 系统已经把「即将生效的目标窗口矩形」放在里面；
            // 常规态原样保留即可铺满客户区（绝不能调 GetWindowRect 拿旧的 (-32000,-32000) 覆盖！）。
            normalize_client_rect(hwnd, wparam, lparam);
            return LRESULT(0);
        }
        WM_ERASEBKGND => {
            // 用当前主题/皮肤的 `--shell-solid` 实色填充拖拽缩放时短暂露出的新客户区边缘，
            // 取代系统默认纯白/纯黑画刷，消除缩放过程中的黑白框。
            let hdc = wparam.0 as windows_sys::Win32::Graphics::Gdi::HDC;
            if !hdc.is_null() {
                let mut rc = std::mem::zeroed::<windows_sys::Win32::Foundation::RECT>();
                let raw = hwnd.0 as windows_sys::Win32::Foundation::HWND;
                if GetClientRect(raw, &mut rc) != 0 {
                    let rgb = THEME_BG_RGB.load(Ordering::Relaxed);
                    let r = (rgb >> 16) & 0xFF;
                    let g = (rgb >> 8) & 0xFF;
                    let b = rgb & 0xFF;
                    // Win32 COLORREF 字节序为 0x00BBGGRR
                    let colorref = r | (g << 8) | (b << 16);
                    let brush = CreateSolidBrush(colorref);
                    if !brush.is_null() {
                        FillRect(hdc, &rc, brush);
                        DeleteObject(brush as _);
                    }
                }
            }
            return LRESULT(1);
        }
        WM_NCHITTEST => {
            return hit_test(hwnd, lparam);
        }
        WM_SIZE => {
            // 先让 wry / tao 完成自身 WM_SIZE（同步子容器与 Bounds），再做恢复刷新
            let res = DefSubclassProc(hwnd, msg, wparam, lparam);
            let kind = wparam.0 as u32;
            if kind == SIZE_MINIMIZED {
                crate::system::lifecycle::on_main_hidden_native();
            } else if kind == SIZE_RESTORED || kind == SIZE_MAXIMIZED {
                let w = (lparam.0 & 0xFFFF) as u32;
                let h = ((lparam.0 >> 16) & 0xFFFF) as u32;
                if w > 0 && h > 0 && IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() {
                    crate::system::lifecycle::on_main_restored_native();
                }
            }
            return res;
        }
        WM_SHOWWINDOW => {
            let res = DefSubclassProc(hwnd, msg, wparam, lparam);
            if wparam.0 == 0 {
                crate::system::lifecycle::on_main_hidden_native();
            } else if !IsIconic(hwnd).as_bool() {
                crate::system::lifecycle::on_main_restored_native();
            }
            return res;
        }
        WM_ACTIVATE => {
            let res = DefSubclassProc(hwnd, msg, wparam, lparam);
            let state = (wparam.0 & 0xFFFF) as u32;
            if state != WA_INACTIVE && IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool()
            {
                crate::system::lifecycle::on_main_activated_native();
            }
            return res;
        }
        WM_POWERBROADCAST => {
            let res = DefSubclassProc(hwnd, msg, wparam, lparam);
            if matches!(
                wparam.0,
                PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND | PBT_POWERSETTINGCHANGE
            ) {
                let visible_now = IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool();
                crate::system::lifecycle::on_system_wake_native(visible_now);
            }
            return res;
        }
        WM_DISPLAYCHANGE => {
            let res = DefSubclassProc(hwnd, msg, wparam, lparam);
            let visible_now = IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool();
            crate::system::lifecycle::on_system_wake_native(visible_now);
            return res;
        }
        WM_NCDESTROY => {
            SUBCLASS_INSTALLED.store(false, Ordering::Relaxed);
            let _ = RemoveWindowSubclass(hwnd, Some(frame_less_proc), SUBCLASS_ID);
            return DefSubclassProc(hwnd, msg, wparam, lparam);
        }
        _ => {}
    }

    DefSubclassProc(hwnd, msg, wparam, lparam)
}

/// 决定客户区矩形（屏幕坐标）。
///
/// - 常规：保留系统传入的目标窗口矩形不变（`client_rect == proposed_window_rect`），
///   不再错误调用 `GetWindowRect` 拿到切换前的旧矩形；
/// - 最大化：按**目标矩形**所在显示器的工作区裁剪，避免最大化时内容顶出屏幕或盖住自动隐藏任务栏。
unsafe fn normalize_client_rect(hwnd: HWND, wparam: WPARAM, lparam: LPARAM) {
    let client_rect: *mut RECT = if wparam.0 == 0 {
        lparam.0 as *mut RECT
    } else {
        let params = lparam.0 as *mut NCCALCSIZE_PARAMS;
        if params.is_null() {
            return;
        }
        &mut (*params).rgrc[0]
    };
    if client_rect.is_null() {
        return;
    }
    if IsZoomed(hwnd).as_bool() {
        // 用目标矩形（而非可能还停在 -32000 的旧 HWND 位置）查找所属显示器
        let monitor = MonitorFromRect(client_rect, MONITOR_DEFAULTTONEAREST);
        let mut info = std::mem::zeroed::<MONITORINFO>();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(monitor, &mut info).as_bool() {
            let edges = (
                has_autohide_taskbar(ABE_LEFT),
                has_autohide_taskbar(ABE_TOP),
                has_autohide_taskbar(ABE_RIGHT),
                has_autohide_taskbar(ABE_BOTTOM),
            );
            *client_rect = compute_maximized_client_rect(info.rcWork, edges);
        }
    }
}

unsafe fn has_autohide_taskbar(edge: u32) -> bool {
    let mut data = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        uEdge: edge,
        ..Default::default()
    };
    SHAppBarMessage(ABM_GETAUTOHIDEBAR, &mut data) != 0
}

/// 客户区铺满之后，系统不再自己划分缩放边框，所以这里手动还原：
/// 贴近窗口四边 8 逻辑像素内返回对应的 HT*，让系统照常发起缩放。
unsafe fn hit_test(hwnd: HWND, lparam: LPARAM) -> LRESULT {
    // 最大化或最小化时不该还能拖边
    if IsZoomed(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
        return LRESULT(HTCLIENT as isize);
    }
    let mut rect = RECT::default();
    if GetWindowRect(hwnd, &mut rect).is_err() {
        return LRESULT(HTCLIENT as isize);
    }
    // lParam 的低/高 16 位是带符号的屏幕坐标
    let x = (lparam.0 & 0xFFFF) as u16 as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;

    let scale_milli = SCALE_MILLI.load(Ordering::Relaxed) as i32;
    let border = (8 * scale_milli / 1000).max(3);
    let near_left = x <= rect.left + border;
    let near_right = x >= rect.right - border;
    let near_top = y <= rect.top + border;
    let near_bottom = y >= rect.bottom - border;

    let code = match (near_left, near_right, near_top, near_bottom) {
        (true, _, true, _) => HTTOPLEFT,
        (_, true, true, _) => HTTOPRIGHT,
        (true, _, _, true) => HTBOTTOMLEFT,
        (_, true, _, true) => HTBOTTOMRIGHT,
        (true, _, _, _) => HTLEFT,
        (_, true, _, _) => HTRIGHT,
        (_, _, true, _) => HTTOP,
        (_, _, _, true) => HTBOTTOM,
        _ => HTCLIENT,
    };
    LRESULT(code as isize)
}

/// 让 DWM 画圆角；返回是否被系统接受。
fn dwm_rounding(hwnd: RawHwnd) -> bool {
    let preference: i32 = DWMWCP_ROUND;
    let hr = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            &preference as *const i32 as *const core::ffi::c_void,
            std::mem::size_of::<i32>() as u32,
        )
    };
    hr >= 0
}

/// 用圆角矩形区域裁剪窗口四角。
unsafe fn set_round_region(hwnd: RawHwnd, width: u32, height: u32, radius: i32) -> bool {
    let (width, height) = (width as i32, height as i32);
    // CreateRoundRectRgn 的右/下边界是开区间，+1 保证铺满整个窗口
    let region = CreateRoundRectRgn(0, 0, width + 1, height + 1, radius * 2, radius * 2);
    if region.is_null() {
        return false;
    }
    if SetWindowRgn(hwnd, region, 1) == 0 {
        // 设置失败时区域仍归调用方，必须自己释放，否则句柄泄漏
        let _ = DeleteObject(region as _);
        return false;
    }
    // 成功后区域由系统接管，不能再释放
    true
}

/// 恢复直角（最大化、全屏）。
unsafe fn clear_region(hwnd: RawHwnd) -> bool {
    SetWindowRgn(hwnd, std::ptr::null_mut(), 1) != 0
}

#[cfg(test)]
mod tests {
    use super::{compute_maximized_client_rect, radius_px};
    use windows::Win32::Foundation::RECT;

    #[test]
    fn radius_scales_with_dpi() {
        assert_eq!(radius_px(1.0), 10);
        assert_eq!(radius_px(1.25), 13); // 125% 缩放
        assert_eq!(radius_px(1.5), 15);
        assert_eq!(radius_px(2.0), 20);
    }

    #[test]
    fn radius_is_clamped() {
        // 异常缩放值不该把半径放大到把窗口裁成圆
        assert_eq!(radius_px(0.0), 1);
        assert_eq!(radius_px(-3.0), 1);
        assert_eq!(radius_px(10.0), 48);
        // 脏缩放值退回默认半径，而不是 0（0 会让 CreateRoundRectRgn 画直角）
        assert_eq!(radius_px(f64::NAN), 10);
        assert_eq!(radius_px(f64::INFINITY), 10);
    }

    #[test]
    fn maximized_client_rect_respects_autohide_taskbar_edges() {
        let work = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let plain = compute_maximized_client_rect(work, (false, false, false, false));
        assert_eq!((plain.left, plain.top, plain.right, plain.bottom), (0, 0, 1920, 1080));

        let bottom_bar = compute_maximized_client_rect(work, (false, false, false, true));
        assert_eq!(
            (bottom_bar.left, bottom_bar.top, bottom_bar.right, bottom_bar.bottom),
            (0, 0, 1920, 1079)
        );
    }
}
