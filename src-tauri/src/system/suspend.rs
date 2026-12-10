//! 窗口隐藏时挂起 WebView2，重新可见时恢复。
//!
//! 为什么需要：WebView2（Chromium）在窗口隐藏后仍保留渲染进程与 GPU 侧资源，
//! 实测最小化到托盘后仍有上百 MB 常驻。`ICoreWebView2_3::TrySuspend` 会让
//! Chromium 释放大部分渲染资源，`Resume` 后恢复。
//!
//! 安全边界：
//! - 音频解码/播放、托盘、任务栏缩略图、SMTC、全局快捷键全部在 Rust 原生侧，
//!   挂起 WebView 不影响它们，所以「隐藏后继续播放」不受影响；
//! - 只有窗口真正隐藏（is_visible=false）超过 HIDE_GRACE 才挂起，
//!   最小化但仍可见、或快速收起/展开都不会触发；
//! - 可见性用轮询判断而不是只挂在事件回调上：任何恢复路径（托盘、命令、
//!   系统还原）都会自动唤醒，不会出现「窗口显示了但页面还挂着」的状态。

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager};

/// 当前是否已挂起（避免重复调用）
static SUSPENDED: AtomicBool = AtomicBool::new(false);
/// 隐藏后多久才挂起：给窗口动画和「刚隐藏就恢复」留余量
const HIDE_GRACE: Duration = Duration::from_millis(1200);
/// 轮询间隔（只为读一个可见性标志，开销可忽略）
const POLL: Duration = Duration::from_millis(400);

/// 启动可见性观察线程（在 `system::init` 里调用一次）
pub fn spawn_watcher(app: AppHandle) {
    std::thread::Builder::new()
        .name("rustmusic-webview-suspend".into())
        .spawn(move || {
            eprintln!("[suspend] 可见性观察线程已启动");
            let mut hidden_at: Option<Instant> = None;
            loop {
                std::thread::sleep(POLL);
                let Some(win) = app.get_webview_window("main") else {
                    continue;
                };
                // 注意：不能用 win.is_visible()——它读的是 Tauri 自己缓存的窗口状态，
                // 窗口被系统层面隐藏（ShowWindow(SW_HIDE)、被其它程序收起）时它仍返回 true，
                // 观察线程就永远不会触发。这里直接问 Win32。
                let visible = is_window_visible(&win);

                if visible {
                    hidden_at = None;
                    if SUSPENDED.load(Ordering::Relaxed) {
                        resume(&app);
                    }
                    continue;
                }

                let Some(since) = hidden_at else {
                    eprintln!("[suspend] 检测到主窗口隐藏，等待 {}ms 后挂起", HIDE_GRACE.as_millis());
                    hidden_at = Some(Instant::now());
                    continue;
                };
                if !SUSPENDED.load(Ordering::Relaxed) && since.elapsed() >= HIDE_GRACE {
                    suspend(&app);
                }
            }
        })
        .ok();
}

/// 把指定 WebView 的内存目标级别设为 LOW / NORMAL。
///
/// 这是 Microsoft 对「长期隐藏或低频使用的辅助 WebView」推荐的做法：
/// 降低 Chromium 内部缓存与预留，代价是极端情况下可能掉帧。
/// 需要 ICoreWebView2_19（本机 WebView2 运行时 158.0.4370.61 满足要求）。
/// 设置失败只记录日志——这是优化提示，不是功能依赖。
#[cfg(windows)]
pub fn set_memory_target_level(app: &AppHandle, label: &str, low: bool) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2_19, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
    };
    use windows::core::Interface;

    let label_owned = label.to_string();
    let label_in = label_owned.clone();
    let Some(win) = app.get_webview_window(label) else {
        return;
    };
    let result = win.with_webview(move |wv| {
        let controller = wv.controller();
        let Ok(core) = (unsafe { controller.CoreWebView2() }) else {
            return;
        };
        let Ok(core19) = core.cast::<ICoreWebView2_19>() else {
            eprintln!("[mem] {label_in} 的 WebView2 不支持 ICoreWebView2_19，跳过内存目标级别");
            return;
        };
        let level = if low {
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
        } else {
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
        };
        match unsafe { core19.SetMemoryUsageTargetLevel(level) } {
            Ok(()) => eprintln!(
                "[mem] {label_in} 内存目标级别 -> {}",
                if low { "LOW" } else { "NORMAL" }
            ),
            Err(e) => eprintln!("[mem] {label_in} 设置内存目标级别失败: {e:?}"),
        }
    });
    if let Err(e) = result {
        eprintln!("[mem] 无法访问 {label_owned} 的 WebView2: {e}");
    }
}

#[cfg(not(windows))]
pub fn set_memory_target_level(_app: &AppHandle, _label: &str, _low: bool) {}

/// 直接查询 Win32 的窗口可见性，避免依赖框架缓存的状态。
#[cfg(windows)]
fn is_window_visible(win: &tauri::WebviewWindow) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible;

    match win.hwnd() {
        Ok(hwnd) => unsafe { IsWindowVisible(hwnd.0 as _) != 0 },
        // 拿不到句柄（窗口正在销毁）时按可见处理，避免误挂起
        Err(_) => true,
    }
}

#[cfg(windows)]
fn suspend(app: &AppHandle) {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_3;
    use webview2_com::TrySuspendCompletedHandler;
    use windows::core::Interface;

    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    let result = win.with_webview(|wv| {
        let controller = wv.controller();
        // SAFETY: 闭包由 Tauri 投递到持有 WebView2 的 UI 线程执行，COM 对象有效。
        let core = match unsafe { controller.CoreWebView2() } {
            Ok(core) => core,
            Err(e) => {
                eprintln!("[suspend] 取 CoreWebView2 失败: {e:?}");
                return;
            }
        };
        let Ok(core3) = core.cast::<ICoreWebView2_3>() else {
            eprintln!("[suspend] 当前 WebView2 运行时不支持挂起，跳过");
            return;
        };
        // WebView2 要求挂起前先把 WebView 标记为不可见，否则 TrySuspend 直接返回
        // E_ILLEGAL_METHOD_CALL(0x8007139F)。这一步必须显式做：
        // 窗口被系统层面隐藏（或被其它程序收起）时，控制器里的 IsVisible 仍是 TRUE。
        let _ = unsafe { controller.SetIsVisible(false) };
        // TrySuspend 是异步的：真正的结果在完成回调里
        let handler = TrySuspendCompletedHandler::create(Box::new(|_hr, successful| {
            if successful {
                SUSPENDED.store(true, Ordering::Relaxed);
                eprintln!("[suspend] 窗口已隐藏，WebView2 已挂起");
            } else {
                eprintln!("[suspend] WebView2 拒绝挂起（可能挂着 DevTools 或有活动下载）");
            }
            Ok(())
        }));
        if let Err(e) = unsafe { core3.TrySuspend(&handler) } {
            eprintln!("[suspend] 发起挂起失败: {e:?}");
        }
    });
    if let Err(e) = result {
        eprintln!("[suspend] 无法访问 WebView2: {e}");
    }
}

#[cfg(windows)]
fn resume(app: &AppHandle) {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_3;
    use windows::core::Interface;

    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    let result = win.with_webview(|wv| {
        let controller = wv.controller();
        let core = match unsafe { controller.CoreWebView2() } {
            Ok(core) => core,
            Err(e) => {
                eprintln!("[resume] 取 CoreWebView2 失败: {e:?}");
                return;
            }
        };
        let Ok(core3) = core.cast::<ICoreWebView2_3>() else {
            return;
        };
        match unsafe { core3.Resume() } {
            Ok(()) => {
                SUSPENDED.store(false, Ordering::Relaxed);
                // 恢复可见性，否则窗口显示出来了页面还是空白
                let _ = unsafe { controller.SetIsVisible(true) };
                eprintln!("[resume] 窗口重新可见，WebView2 已恢复");
            }
            Err(e) => eprintln!("[resume] 恢复失败: {e:?}"),
        }
    });
    if let Err(e) = result {
        eprintln!("[resume] 无法访问 WebView2: {e}");
    }
}

#[cfg(not(windows))]
fn suspend(_app: &AppHandle) {}

#[cfg(not(windows))]
fn resume(_app: &AppHandle) {}
