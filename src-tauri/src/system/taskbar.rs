//! Windows 任务栏缩略图工具栏（ITaskbarList3）。
//!
//! 在任务栏预览缩略图上提供「上一首 / 播放暂停 / 下一首」三个原生按钮：
//! - 通过 `SetWindowSubclass` 子类化主窗口过程，捕获 `TaskbarButtonCreated`
//!   与 `WM_COMMAND`（`THBN_CLICKED`），不覆盖窗口原有 WndProc；
//! - COM 在 UI 线程按 STA 初始化，所有 ITaskbarList3 调用都必须在 UI 线程执行；
//! - 图标由内置的 32x32 PNG 现场转成 HICON，不依赖网络/外部资源；
//! - 资源管理器重启会重新发送 `TaskbarButtonCreated`，此时重建实例与按钮。

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;

use tauri::{AppHandle, Manager};
use windows::core::HSTRING;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, GetDC, ReleaseDC, BITMAPV5HEADER, BI_BITFIELDS,
    DIB_RGB_COLORS, HBITMAP, HGDIOBJ,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::{
    DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass, ITaskbarList3, TaskbarList, THUMBBUTTON,
    THBF_DISABLED, THBF_ENABLED, THB_FLAGS, THB_ICON, THB_TOOLTIP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, DestroyIcon, RegisterWindowMessageW, HICON, ICONINFO, WM_COMMAND,
};

use crate::system::events::{dispatch, SystemCommand};

const ID_PREV: u32 = 101;
const ID_PLAY_PAUSE: u32 = 102;
const ID_NEXT: u32 = 103;
/// THBN_CLICKED：工具栏按钮被点击时 WM_COMMAND 的高位通知码
const THBN_CLICKED: u16 = 0x1800;
const SUBCLASS_ID: usize = 0x5253;

/// ITaskbarList3 + HICON 都只能在 UI 线程使用；用全局槽保存，
/// 通过 `run_on_main_thread` 串行访问（unsafe impl Send/Sync 仅为此服务）。
struct TaskbarState {
    hwnd: HWND,
    taskbar: ITaskbarList3,
    icon_prev: HICON,
    icon_play: HICON,
    icon_pause: HICON,
    icon_next: HICON,
    playing: bool,
    has_queue: bool,
    added: bool,
}

unsafe impl Send for TaskbarState {}
unsafe impl Sync for TaskbarState {}

static STATE: Mutex<Option<TaskbarState>> = Mutex::new(None);
static APP: Mutex<Option<AppHandle>> = Mutex::new(None);

/// 本次 `init` 是否真正持有了 COM 引用（决定 shutdown 要不要配对 CoUninitialize）。
///
/// CoInitializeEx 返回 S_OK / S_FALSE 时都必须配对一次 CoUninitialize；
/// 但返回 RPC_E_CHANGED_MODE（线程已按另一种模式初始化）时**绝不能**调用，
/// 否则会错误地减掉别人（WebView2 / Tauri 自身）的引用计数。
static COM_OWNED: AtomicBool = AtomicBool::new(false);
static TASKBAR_CREATED_MSG: AtomicU32 = AtomicU32::new(0);

fn taskbar_created_msg() -> u32 {
    let cached = TASKBAR_CREATED_MSG.load(Ordering::Relaxed);
    if cached != 0 {
        return cached;
    }
    let name = HSTRING::from("TaskbarButtonCreated");
    let msg = unsafe { RegisterWindowMessageW(&name) };
    TASKBAR_CREATED_MSG.store(msg, Ordering::Relaxed);
    msg
}

/// 初始化：必须在 UI（主）线程调用。
pub fn init(app: &AppHandle) {
    if let Ok(mut slot) = APP.lock() {
        *slot = Some(app.clone());
    }
    let Some(window) = app.get_webview_window("main") else { return };
    let Ok(hwnd) = window.hwnd() else {
        eprintln!("[taskbar] 无法获取主窗口 HWND，跳过任务栏按钮");
        return;
    };

    unsafe {
        // UI 线程通常是 STA；重复初始化返回 S_FALSE（仍需配对释放）或
        // RPC_E_CHANGED_MODE（不能配对释放）。必须按返回值区分，不能一律忽略。
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        COM_OWNED.store(hr.is_ok(), Ordering::Relaxed);
        if !SetWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID, 0).as_bool() {
            eprintln!("[taskbar] 子类化窗口失败，任务栏按钮可能不可用");
        }
    }

    // 任务栏按钮通常在窗口创建后才可用；先尝试一次，失败则等 TaskbarButtonCreated。
    // 少数情况下消息早于子类化到达，这里再做一次一次性补偿（不是轮询）。
    if !rebuild(hwnd) {
        eprintln!("[taskbar] 任务栏暂不可用，等待 TaskbarButtonCreated 后重试");
        // 窗口刚创建时任务栏按钮常常还没就绪：原先只隔 1.5 秒重试一次就放弃，
        // 之后只能等资源管理器重启才有的 TaskbarButtonCreated。改成间隔递增重试。
        let retry_app = app.clone();
        std::thread::spawn(move || {
            for delay_ms in [1500u64, 3000, 6000] {
                std::thread::sleep(std::time::Duration::from_millis(delay_ms));
                let app_for_ui = retry_app.clone();
                let _ = retry_app.run_on_main_thread(move || {
                    if let Some(window) = app_for_ui.get_webview_window("main") {
                        if let Ok(hwnd) = window.hwnd() {
                            if rebuild(hwnd) {
                                refresh_from_controller();
                            }
                        }
                    }
                });
            }
        });
    }
}

/// 创建（或重建）ITaskbarList3 与三个按钮；返回是否成功注册。
fn rebuild(hwnd: HWND) -> bool {
    // 先释放旧实例（资源管理器重启时 ITaskbarList3 也需要重新创建）
    detach();

    unsafe {
        let taskbar: ITaskbarList3 = match CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER) {
            Ok(t) => t,
            Err(e) => {
                eprintln!("[taskbar] 创建 ITaskbarList3 失败: {}", e);
                return false;
            }
        };
        if let Err(e) = taskbar.HrInit() {
            eprintln!("[taskbar] HrInit 失败: {}", e);
            return false;
        }

        let Some(icon_prev) = icon_from_png(include_bytes!("../../icons/taskbar/prev.png")) else {
            eprintln!("[taskbar] 生成图标失败");
            return false;
        };
        let Some(icon_play) = icon_from_png(include_bytes!("../../icons/taskbar/play.png")) else {
            return false;
        };
        let Some(icon_pause) = icon_from_png(include_bytes!("../../icons/taskbar/pause.png")) else {
            return false;
        };
        let Some(icon_next) = icon_from_png(include_bytes!("../../icons/taskbar/next.png")) else {
            return false;
        };

        let (playing, has_queue) = {
            let guard = STATE.lock().ok();
            guard
                .as_ref()
                .and_then(|g| g.as_ref().map(|s| (s.playing, s.has_queue)))
                .unwrap_or((false, false))
        };

        let mut state = TaskbarState {
            hwnd,
            taskbar,
            icon_prev,
            icon_play,
            icon_pause,
            icon_next,
            playing,
            has_queue,
            added: false,
        };
        // 失败原因必须留痕：原先用 .is_ok() 吞掉 HRESULT，只剩一句
        // 「任务栏可能尚未就绪」，无从判断是窗口未显示、句柄无效还是任务栏真没就绪。
        let added = match add_buttons(&state) {
            Ok(()) => true,
            Err(e) => {
                eprintln!("[taskbar] ThumbBarAddButtons 失败: {}", e);
                false
            }
        };
        state.added = added;
        if let Ok(mut slot) = STATE.lock() {
            *slot = Some(state);
        }
        if !added {
            return false;
        }
        true
    }
}

unsafe fn add_buttons(state: &TaskbarState) -> windows::core::Result<()> {
    let buttons = [
        make_button(ID_PREV, state.icon_prev, "上一首", state.has_queue),
        make_button(
            ID_PLAY_PAUSE,
            if state.playing { state.icon_pause } else { state.icon_play },
            if state.playing { "暂停" } else { "播放" },
            state.has_queue,
        ),
        make_button(ID_NEXT, state.icon_next, "下一首", state.has_queue),
    ];
    unsafe { state.taskbar.ThumbBarAddButtons(state.hwnd, &buttons) }
}

fn make_button(id: u32, icon: HICON, tip: &str, enabled: bool) -> THUMBBUTTON {
    let mut button = THUMBBUTTON::default();
    button.dwMask = THB_ICON | THB_TOOLTIP | THB_FLAGS;
    button.iId = id;
    button.hIcon = icon;
    button.dwFlags = if enabled { THBF_ENABLED } else { THBF_DISABLED };
    let mut tip_utf16: Vec<u16> = tip.encode_utf16().take(259).collect();
    tip_utf16.resize(260, 0);
    button.szTip.copy_from_slice(&tip_utf16);
    button
}

/// 更新播放状态（图标 + 工具提示 + 可用性）；必须在 UI 线程调用。
pub fn update(playing: bool, has_queue: bool) {
    let mut guard = match STATE.lock() {
        Ok(g) => g,
        Err(_) => return,
    };
    let Some(state) = guard.as_mut() else { return };
    state.playing = playing;
    state.has_queue = has_queue;

    unsafe {
        if !state.added {
            // 之前任务栏还没就绪：这里补一次
            if add_buttons(state).is_ok() {
                state.added = true;
            } else {
                return;
            }
        }
        let buttons = [
            make_button(ID_PREV, state.icon_prev, "上一首", has_queue),
            make_button(
                ID_PLAY_PAUSE,
                if playing { state.icon_pause } else { state.icon_play },
                if playing { "暂停" } else { "播放" },
                has_queue,
            ),
            make_button(ID_NEXT, state.icon_next, "下一首", has_queue),
        ];
        let _ = state.taskbar.ThumbBarUpdateButtons(state.hwnd, &buttons);
    }
}

unsafe extern "system" fn subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    if msg != 0 && msg == taskbar_created_msg() {
        // 窗口首次显示或资源管理器重启：重建按钮，随后按真实播放状态恢复图标
        rebuild(hwnd);
        refresh_from_controller();
        return LRESULT(0);
    }
    if msg == WM_COMMAND {
        let notify = ((wparam.0 >> 16) & 0xFFFF) as u16;
        let id = (wparam.0 & 0xFFFF) as u32;
        if notify == THBN_CLICKED {
            handle_click(id);
            return LRESULT(0);
        }
    }
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

/// 用播放控制器的实时状态刷新按钮（重建后不必等下一次播放状态事件）
fn refresh_from_controller() {
    let app = match APP.lock() {
        Ok(g) => g.clone(),
        Err(_) => None,
    };
    let Some(app) = app else { return };
    let ps = crate::services::player_controller::snapshot(&app);
    update(ps.playing, ps.queue_len > 0);
}

fn handle_click(id: u32) {
    let app = match APP.lock() {
        Ok(g) => g.clone(),
        Err(_) => None,
    };
    let Some(app) = app else { return };
    match id {
        ID_PREV => dispatch(&app, SystemCommand::Previous),
        ID_PLAY_PAUSE => dispatch(&app, SystemCommand::TogglePlayback),
        ID_NEXT => dispatch(&app, SystemCommand::Next),
        _ => {}
    }
}

/// 释放按钮、图标与 COM 实例（进程退出前调用）
pub fn shutdown() {
    let hwnd = STATE
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|s| s.hwnd));
    detach();
    if let Some(hwnd) = hwnd {
        unsafe {
            let _ = RemoveWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID);
        }
    }
    unsafe {
        // 只有本次 init 真正持有 COM 引用时才配对释放；
        // RPC_E_CHANGED_MODE 时调用会破坏别人的引用计数。
        if COM_OWNED.swap(false, Ordering::Relaxed) {
            CoUninitialize();
        }
    }
}

fn detach() {
    let old = STATE.lock().ok().and_then(|mut g| g.take());
    if let Some(state) = old {
        unsafe {
            let _ = DestroyIcon(state.icon_prev);
            let _ = DestroyIcon(state.icon_play);
            let _ = DestroyIcon(state.icon_pause);
            let _ = DestroyIcon(state.icon_next);
        }
    }
}

/// PNG -> HICON（32bpp BGRA，预乘 alpha），仅用于任务栏按钮。
fn icon_from_png(bytes: &[u8]) -> Option<HICON> {
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return None;
    }

    unsafe {
        let mut header: BITMAPV5HEADER = std::mem::zeroed();
        header.bV5Size = std::mem::size_of::<BITMAPV5HEADER>() as u32;
        header.bV5Width = w as i32;
        header.bV5Height = -(h as i32); // 负数 = 自上而下
        header.bV5Planes = 1;
        header.bV5BitCount = 32;
        header.bV5Compression = BI_BITFIELDS;
        header.bV5RedMask = 0x00FF_0000;
        header.bV5GreenMask = 0x0000_FF00;
        header.bV5BlueMask = 0x0000_00FF;
        header.bV5AlphaMask = 0xFF00_0000;

        let hdc = GetDC(None);
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let color = CreateDIBSection(
            Some(hdc),
            &header as *const BITMAPV5HEADER as *const _,
            DIB_RGB_COLORS,
            &mut bits,
            None,
            0,
        )
        .ok()?;
        ReleaseDC(None, hdc);
        if bits.is_null() {
            let _ = DeleteObject(HGDIOBJ(color.0));
            return None;
        }

        let dst = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
        for (i, px) in img.pixels().enumerate() {
            let a = px[2] as u32 * px[3] as u32 / 255; // B
            let b = px[1] as u32 * px[3] as u32 / 255; // G
            let g = px[0] as u32 * px[3] as u32 / 255; // R
            let alpha = px[3];
            let o = i * 4;
            dst[o] = a as u8;
            dst[o + 1] = b as u8;
            dst[o + 2] = g as u8;
            dst[o + 3] = alpha;
        }

        // 32bpp 图标也要给一个空掩码位图，兼容部分旧版本外壳
        let mask: HBITMAP = CreateBitmap(w as i32, h as i32, 1, 1, None);
        let info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        };
        let icon = CreateIconIndirect(&info).ok();
        let _ = DeleteObject(HGDIOBJ(mask.0));
        let _ = DeleteObject(HGDIOBJ(color.0));
        icon
    }
}
