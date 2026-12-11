//! 窗口外观：无边框客户区 + 圆角（Windows 专属）。
//!
//! 两件事：
//!
//! 1. **客户区铺满整个窗口**。`decorations: false` 只是关掉标题栏，`WS_THICKFRAME` 留下的
//!    非客户区边框仍由系统绘制，而且是浅灰色——深色主题下就是那一圈「白边」。
//!    改背景刷、清 `WS_CAPTION`、关 DWM 非客户区渲染都试过，边框照画。
//!    所以子类化窗口过程，在 `WM_NCCALCSIZE` 里把客户区直接定成整个窗口：
//!    边框不再存在，而 `WS_THICKFRAME` 还在，边缘拖拽缩放仍由系统完成。
//!
//! 2. **圆角**。Windows 11 走 DWM 原生圆角（平滑），Windows 10 没有该属性，
//!    退化为区域裁剪：`CreateRoundRectRgn` + `SetWindowRgn`，二值裁剪无抗锯齿，
//!    所以半径取保守的 10 逻辑像素。
//!
//! 客户区铺满之后，窗口矩形就是可见矩形，圆角裁剪的是应用内容本身，不会再有边框露出来。

use std::sync::atomic::{AtomicIsize, AtomicU32, AtomicU8, Ordering};
use std::sync::Mutex;

use tauri::WebviewWindow;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows_sys::Win32::Graphics::Gdi::{
    CreateRoundRectRgn, DeleteObject, GetMonitorInfoW, MonitorFromWindow, SetWindowRgn,
    MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, DefWindowProcW, GetWindowRect, IsZoomed, SetWindowLongPtrW,
    SetWindowPos, GWLP_WNDPROC, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCLIENT, HTLEFT, HTRIGHT,
    HTTOP, HTTOPLEFT, HTTOPRIGHT, NCCALCSIZE_PARAMS, SWP_FRAMECHANGED, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, WM_NCCALCSIZE, WM_NCHITTEST, WNDPROC,
};

/// 圆角半径（逻辑像素），按窗口 DPI 缩放成物理像素。
const RADIUS_LOGICAL: f64 = 10.0;

const MODE_UNKNOWN: u8 = 0;
const MODE_DWM: u8 = 1;
const MODE_REGION: u8 = 2;

type RawHwnd = *mut core::ffi::c_void;

/// 当前采用的圆角方案；只在第一次调用时探测。
static MODE: AtomicU8 = AtomicU8::new(MODE_UNKNOWN);

/// 上一次成功设置的形状（宽、高、半径）；`None` 表示当前是直角。
/// 拖拽缩放会连续触发 Resized，尺寸没变就不重复建区域。
static APPLIED: Mutex<Option<(u32, u32, i32)>> = Mutex::new(None);

/// 被我们替换掉的原始窗口过程；0 表示还没装。
static ORIGINAL_WNDPROC: AtomicIsize = AtomicIsize::new(0);

/// 窗口缩放因子 ×1000。窗口过程里拿不到 tauri 的 Window，用它换算缩放边框宽度。
static SCALE_MILLI: AtomicU32 = AtomicU32::new(1000);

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

/// 给窗口加上圆角与铺满的客户区（幂等，可以在 Resized / ScaleFactorChanged 里反复调用）。
pub fn apply(window: &WebviewWindow) {
    let Ok(handle) = window.hwnd() else {
        return;
    };
    let hwnd: HWND = handle.0 as RawHwnd;

    install_frame_less(hwnd);

    // 探测一次：Win11 设置成功，Win10 返回 E_INVALIDARG
    let mode = match MODE.load(Ordering::Relaxed) {
        MODE_UNKNOWN => {
            let detected = if dwm_rounding(hwnd) {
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

    // 最大化 / 全屏不该有圆角：区域会把屏幕边角裁掉
    let square = window.is_maximized().unwrap_or(false) || window.is_fullscreen().unwrap_or(false);
    let size = window.outer_size().unwrap_or_default();
    let scale = window.scale_factor().unwrap_or(1.0);
    SCALE_MILLI.store((scale * 1000.0) as u32, Ordering::Relaxed);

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
        Some((width, height, radius)) => unsafe { set_round_region(hwnd, width, height, radius) },
        None => unsafe { clear_region(hwnd) },
    };
    if changed {
        *applied = target;
    }
}

/// 让客户区覆盖整个窗口：非客户区边框不再被绘制。
///
/// 只换一次；重复调用直接返回。装完后主动触发一次 `WM_NCCALCSIZE`，
/// 否则要等到下一次尺寸变化客户区才会铺满。
fn install_frame_less(hwnd: HWND) -> bool {
    if ORIGINAL_WNDPROC.load(Ordering::Relaxed) != 0 {
        return true;
    }
    let entry: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT = frame_less_proc;
    let new_proc = entry as usize as isize;
    let previous = unsafe { SetWindowLongPtrW(hwnd, GWLP_WNDPROC, new_proc) };
    if previous == 0 {
        return false;
    }
    ORIGINAL_WNDPROC.store(previous, Ordering::Relaxed);
    unsafe {
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER,
        );
    }
    true
}

/// 替换后的窗口过程：只拦 `WM_NCCALCSIZE`，其余原样转给 Tauri 的处理。
unsafe extern "system" fn frame_less_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCALCSIZE && wparam != 0 {
        normalize_client_rect(hwnd, lparam);
        return 0;
    }
    if msg == WM_NCHITTEST {
        return hit_test(hwnd, lparam);
    }
    let original = ORIGINAL_WNDPROC.load(Ordering::Relaxed);
    if original == 0 {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let previous: WNDPROC = std::mem::transmute::<isize, WNDPROC>(original);
    CallWindowProcW(previous, hwnd, msg, wparam, lparam)
}

/// 决定客户区矩形（屏幕坐标）。
///
/// 常规：客户区 = 整个窗口；最大化：对齐显示器工作区——
/// 最大化时系统会把窗口向外撑出边框厚度，不校正的话内容会顶出屏幕。
unsafe fn normalize_client_rect(hwnd: HWND, lparam: LPARAM) {
    let params = lparam as *mut NCCALCSIZE_PARAMS;
    if params.is_null() {
        return;
    }
    if IsZoomed(hwnd) != 0 {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut info = std::mem::zeroed::<MONITORINFO>();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(monitor, &mut info) != 0 {
            (*params).rgrc[0] = info.rcWork;
            return;
        }
    }
    let mut rect = std::mem::zeroed::<RECT>();
    if GetWindowRect(hwnd, &mut rect) != 0 {
        (*params).rgrc[0] = rect;
    }
}

/// 客户区铺满之后，系统不再自己划分缩放边框，所以这里手动还原：
/// 贴近窗口四边 8 逻辑像素内返回对应的 HT*，让系统照常发起缩放。
unsafe fn hit_test(hwnd: HWND, lparam: LPARAM) -> LRESULT {
    // 最大化时不该还能拖边
    if IsZoomed(hwnd) != 0 {
        return HTCLIENT as LRESULT;
    }
    let mut rect = std::mem::zeroed::<RECT>();
    if GetWindowRect(hwnd, &mut rect) == 0 {
        return HTCLIENT as LRESULT;
    }
    // lParam 的低/高 16 位是带符号的屏幕坐标
    let x = (lparam & 0xFFFF) as u16 as i16 as i32;
    let y = ((lparam >> 16) & 0xFFFF) as u16 as i16 as i32;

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
    code as LRESULT
}

/// 让 DWM 画圆角；返回是否被系统接受。
fn dwm_rounding(hwnd: HWND) -> bool {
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
unsafe fn set_round_region(hwnd: HWND, width: u32, height: u32, radius: i32) -> bool {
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
unsafe fn clear_region(hwnd: HWND) -> bool {
    SetWindowRgn(hwnd, std::ptr::null_mut(), 1) != 0
}

#[cfg(test)]
mod tests {
    use super::radius_px;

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
}
