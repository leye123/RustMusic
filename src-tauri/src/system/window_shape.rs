//! 窗口圆角（Windows 专属）。
//!
//! 两条路径：
//! - **Windows 11**：系统自带圆角，调用 DWM 的 `DWMWA_WINDOW_CORNER_PREFERENCE` 交给系统做，
//!   平滑、无锯齿，最大化/还原由 DWM 自己处理；
//! - **Windows 10**：没有该属性（调用返回 E_INVALIDARG），退化为「窗口区域裁剪」——
//!   用 `CreateRoundRectRgn` 描述圆角矩形，`SetWindowRgn` 把四个角裁掉。
//!
//! 区域裁剪是二值裁剪、没有抗锯齿，这是 Win10 的机制限制，不是实现遗漏，
//! 所以半径取保守的 10 逻辑像素，锯齿在四角只有几像素。
//!
//! 只改外观：可缩放边框（`WS_THICKFRAME`）、拖拽、关闭到托盘、最大化行为都不受影响。

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Mutex;

use tauri::WebviewWindow;
use windows_sys::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows_sys::Win32::Graphics::Gdi::{CreateRoundRectRgn, DeleteObject, SetWindowRgn};

/// 圆角半径（逻辑像素），按窗口 DPI 缩放成物理像素。
const RADIUS_LOGICAL: f64 = 10.0;

const MODE_UNKNOWN: u8 = 0;
const MODE_DWM: u8 = 1;
const MODE_REGION: u8 = 2;

/// 当前采用的圆角方案；只在第一次调用时探测。
static MODE: AtomicU8 = AtomicU8::new(MODE_UNKNOWN);

/// 上一次成功设置的形状（宽、高、半径）；`None` 表示当前是直角。
/// 拖拽缩放会连续触发 Resized，尺寸没变就不重复建区域。
static APPLIED: Mutex<Option<(u32, u32, i32)>> = Mutex::new(None);

type RawHwnd = *mut core::ffi::c_void;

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

/// 给窗口加上圆角（幂等，可以在 Resized / ScaleFactorChanged 里反复调用）。
pub fn apply(window: &WebviewWindow) {
    let Ok(handle) = window.hwnd() else {
        return;
    };
    let hwnd: RawHwnd = handle.0 as RawHwnd;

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
        // 脏缩放值退回默认半径，而不是 0（0 会让 CreateRoundRectRgn 画出直角）
        assert_eq!(radius_px(f64::NAN), 10);
        assert_eq!(radius_px(f64::INFINITY), 10);
    }
}
