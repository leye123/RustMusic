//! WebView 生命周期状态机（主窗口 + 迷你播放器共用一个状态源）。
//!
//! 为什么要有这个模块：
//! - Chromium 在窗口隐藏后仍保留渲染进程与 GPU 侧资源，实测隐藏后仍有上百 MB；
//! - 隐藏/恢复可能由托盘、窗口事件、系统还原、命令等多条路径触发，
//!   分散在各处判断「现在该不该挂起」很容易出现重复挂起、重复恢复、状态互相打架。
//!
//! 因此所有窗口的休眠状态都由本模块独占管理，对外只暴露三个动作：
//! - [WebviewLifecycle::ensure_awake]：窗口可见时调用，保证处于 Active；
//! - [WebviewLifecycle::enter_low]：进入 LOW 内存目标级别（辅助窗口常态）；
//! - [WebviewLifecycle::suspend]：尽力而为地挂起，失败自动降级到 LOW。
//!
//! 状态转移（幂等，任何动作在不适用的状态下都是空操作）：
//!
//! ```text
//!           窗口可见                     隐藏 > grace
//!  Active ─────────────▶ Active    Inactive ──────────▶ (尝试挂起)
//!    ▲   ▲                                    │成功         │失败
//!    │   └──────── ensure_awake ◀── Suspended ─┘            ▼
//!    │                                  LowMemory（降级到 LOW，不再重试挂起）
//!    └────────── ensure_awake ────────────────┘
//!   Resuming 是 ensure_awake 的过渡态，防止并发重复 Resume
//!   Failed 表示最近一次挂起/恢复明确失败，下一次可见性变化会重新尝试
//! ```

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter, Manager};

/// 生命周期状态。`Resuming` 只作为过渡态出现，正常稳态不会停留。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// 可见、正常运行
    Active,
    /// 已隐藏，尚未到挂起时机
    Inactive,
    /// 已隐藏且处于 LOW 内存目标级别（挂起失败后的降级态）
    LowMemory,
    /// 已挂起（渲染线程停止）
    Suspended,
    /// 正在恢复，过渡态
    Resuming,
    /// 最近一次操作明确失败，等待下一次可见性变化重试
    Failed,
}

pub const MAIN: &str = "main";
pub const MINI: &str = "mini";
pub const DESKTOP_LYRICS: &str = "desktop-lyrics";

/// 主窗口：隐藏后 1.2s 挂起（仅在用户手动开启 `suspend_on_hide` 时生效）
const MAIN_GRACE: Duration = Duration::from_millis(1200);
/// 主窗口未启用挂起时的 LOW 内存降级宽限期（15s）：
/// 短时切出再点回任务栏时保留已光栅化瓦片，实现零闪烁瞬显；长时间后台听歌则自动切入 LOW 降内存。
const MAIN_LOW_GRACE: Duration = Duration::from_secs(15);
/// 迷你面板：隐藏后 2.5s 降级
const MINI_GRACE: Duration = Duration::from_millis(2500);
/// 桌面悬浮歌词：隐藏后 2.5s 切入 LOW 内存目标级别（60s 后由 desktop_lyrics 彻底释放独立 WebView）
const DESKTOP_LYRICS_GRACE: Duration = Duration::from_millis(2500);
/// 轮询间隔
const POLL: Duration = Duration::from_millis(400);
/// 轮询间隔超过这个值就认为系统睡过一觉或发生了长时间卡顿
const WAKE_GAP: Duration = Duration::from_secs(30);
/// 仅在 GPU 硬件加速模式下，最小化/隐藏超过 60 秒后恢复时才触发可见性翻转重建 DComp 表面；
/// 避免普通短时最小化恢复时 150ms 后闪黑/闪白一下（休眠唤醒与显示变更仍通过 force_bounce 强制重建）。
const LONG_HIDE_BOUNCE_THRESHOLD: Duration = Duration::from_secs(60);
/// 恢复后二次表面刷新延迟：避开 Win11 最小化还原动画期间的短暂遮挡态。
const POST_RESTORE_REFRESH_DELAY: Duration = Duration::from_millis(150);

/// 全局 AppHandle，供 Win32 子类回调在不传裸指针的前提下触发恢复刷新。
static APP_HANDLE: OnceLock<AppHandle> = OnceLock::new();

/// 主窗口恢复追踪状态：记录最小化/隐藏起始时间，以及系统休眠/显示器变更强制刷新标志。
#[derive(Debug, Default)]
struct MainRestoreTracker {
    hidden_since: Option<Instant>,
    force_bounce: bool,
}

static MAIN_RESTORE: Mutex<MainRestoreTracker> = Mutex::new(MainRestoreTracker {
    hidden_since: None,
    force_bounce: false,
});

/// 恢复刷新代际号：快速反复最小化/还原时，旧的延迟任务自动失效，绝不堆积。
static RESTORE_GEN: AtomicU64 = AtomicU64::new(0);

/// 当前进程是否启用了「极致低内存模式（禁用 WebView2 GPU 硬件加速）」
static LOW_MEMORY_ACTIVE: AtomicBool = AtomicBool::new(false);

const LOW_MEMORY_FLAG_FILE: &str = "low_memory.flag";

/// 查询本次启动是否实际运行在极致低内存（禁用 GPU）模式下
pub fn is_low_memory_mode_active() -> bool {
    LOW_MEMORY_ACTIVE.load(Ordering::Relaxed)
}

/// 构造传给 WebView2 的精简启动参数（纯函数，便于单测）：
/// - 始终开启：单渲染进程共享（主窗 + 桌面歌词 + 迷你窗共用 1 套 V8/Blink 省 ~25–40 MB）、
///   收紧 HTTP/媒体缓存上限、V8 `--optimize-for-size` 并关闭无用浏览器特性；
/// - 可选极致低内存模式：追加 `--disable-gpu --disable-gpu-compositing` 彻底省掉独立硬件 GPU 进程。
pub(crate) fn build_webview2_browser_args(existing: Option<&str>, low_memory_gpu_off: bool) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(raw) = existing {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            parts.push(trimmed.to_string());
        }
    }
    let has = |flag: &str| {
        existing
            .map(|s| s.contains(flag))
            .unwrap_or(false)
    };
    for flag in [
        "--renderer-process-limit=1",
        "--disk-cache-size=16777216",
        "--media-cache-size=1048576",
        "--js-flags=--optimize-for-size",
        "--disable-features=BackForwardCache,Translate,MediaRouter",
    ] {
        if !has(flag) {
            parts.push(flag.to_string());
        }
    }
    if low_memory_gpu_off {
        for flag in ["--disable-gpu", "--disable-gpu-compositing"] {
            if !has(flag) {
                parts.push(flag.to_string());
            }
        }
    }
    parts.join(" ")
}

fn low_memory_flag_paths() -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    if let Some(wv) = std::env::var_os("WEBVIEW2_USER_DATA_FOLDER").filter(|v| !v.is_empty()) {
        out.push(std::path::PathBuf::from(wv).join(LOW_MEMORY_FLAG_FILE));
    }
    if let Some(appdata) = std::env::var_os("APPDATA").filter(|v| !v.is_empty()) {
        out.push(
            std::path::PathBuf::from(appdata)
                .join("com.rustmusic.app")
                .join(LOW_MEMORY_FLAG_FILE),
        );
    }
    out
}

/// 解析低内存标记文件内容（纯函数，便于单测）：
/// - 未配置/缺失标记文件时**默认返回 `true`（默认关闭 GPU 硬件加速，低内存优先）**；
/// - 仅当用户显式开启 GPU 硬件加速写入 `"0"` / `"false"` 时返回 `false`。
pub(crate) fn parse_low_memory_flag_content(content: Option<&str>) -> bool {
    match content.map(|s| s.trim().to_ascii_lowercase()) {
        Some(ref v) if v == "0" || v == "false" => false,
        _ => true,
    }
}

/// 在创建首个 WebView2 窗口前调用：读取低内存标记并注入 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS`
pub fn configure_webview2_process_args() {
    #[cfg(windows)]
    {
        let raw_flag = low_memory_flag_paths()
            .into_iter()
            .find_map(|p| std::fs::read_to_string(&p).ok());
        let low_mem = parse_low_memory_flag_content(raw_flag.as_deref());
        LOW_MEMORY_ACTIVE.store(low_mem, Ordering::Relaxed);
        let existing = std::env::var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS").ok();
        let merged = build_webview2_browser_args(existing.as_deref(), low_mem);
        std::env::set_var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", &merged);
        eprintln!(
            "[lifecycle] WebView2 启动参数已配置（默认关闭 GPU 硬件加速 / 极致低内存模式：{}）",
            if low_mem { "开启" } else { "关闭（已启用 GPU 加速）" }
        );
    }
}

/// 将极致低内存模式标记显式写入 `"1"` / `"0"`（不可靠删除文件区分，因为默认值为开启）
pub fn persist_low_memory_flag(enabled: bool) {
    let payload: &[u8] = if enabled { b"1" } else { b"0" };
    for path in low_memory_flag_paths() {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&path, payload);
    }
}

/// 判断恢复时是否需要对 WebView2 控制器做可见性翻转（false -> true）。
/// - 软件渲染模式（`low_memory_active == true`）：无 DirectComposition GPU 表面可丢失，
///   永不翻转可见性，彻底消除最小化还原后 150ms 的闪屏；
/// - GPU 加速模式：仅在长时间最小化（>= 60s）、休眠唤醒或显示变更后才翻转重建 DComp 表面。
pub(crate) fn should_bounce_visibility(
    hidden_for: Duration,
    force_bounce: bool,
    low_memory_active: bool,
) -> bool {
    if low_memory_active {
        return false;
    }
    force_bounce || hidden_for >= LONG_HIDE_BOUNCE_THRESHOLD
}

/// 注册全局 AppHandle（幂等，启动时调用一次）。
pub fn init_app(app: &AppHandle) {
    let _ = APP_HANDLE.set(app.clone());
}

pub struct WebviewLifecycle {
    label: &'static str,
    /// 是否允许挂起（运行时可改）。主窗口由设置项 `suspend_on_hide` 控制，
    /// **默认关闭**：Resume 在该 WebView2 运行时上出现过返回错误的情况，
    /// 虽然已做良性降级，但发布前先让用户显式选择。
    /// 迷你面板恒为 false——实测它的渲染进程只有 ~11 MB，挂起没有可测收益。
    suspend_enabled: AtomicBool,
    state: Mutex<State>,
    /// 当前是否已经是 LOW 内存目标级别（避免重复设置）
    low_level: AtomicBool,
    /// 是否已有一次挂起请求在飞（防止并发 TrySuspend 造成回调结果互相打架）
    attempt_in_flight: AtomicBool,
    /// 连续恢复失败次数：超过上限就放弃重试，避免 400ms 一次的失败循环
    resume_failures: AtomicU32,
    /// 挂起尝试里是否已经把控制器标成「不可见」而还没还原。
    /// 只有它为真时才需要在恢复路径上补一次 SetIsVisible(true)——
    /// 普通的隐藏/显示不应该碰任何 WebView COM 接口。
    left_invisible: AtomicBool,
    /// WebView 是否**确实**处于挂起态（由 TrySuspend 完成回调确认）。
    /// 不能只凭状态判断：TrySuspend 发起成功不等于挂起成功，
    /// 而对没有挂起的 WebView 调用 Resume 会直接失败（上一版就是在这里死循环）。
    suspended: AtomicBool,
}

/// 主窗口当前是否可见（供频谱分析线程等后台工作判断「有没有人在看」）
static MAIN_VISIBLE: AtomicBool = AtomicBool::new(true);

/// 主窗口是否可见。隐藏时后台工作应当停工，避免长时间后台空转。
pub fn main_window_visible() -> bool {
    MAIN_VISIBLE.load(Ordering::Relaxed)
}

static MAIN_LC: OnceLock<WebviewLifecycle> = OnceLock::new();
static MINI_LC: OnceLock<WebviewLifecycle> = OnceLock::new();
static DESKTOP_LYRICS_LC: OnceLock<WebviewLifecycle> = OnceLock::new();

pub fn of(label: &str) -> &'static WebviewLifecycle {
    match label {
        MINI => MINI_LC.get_or_init(|| WebviewLifecycle::new(MINI, false)),
        DESKTOP_LYRICS => {
            DESKTOP_LYRICS_LC.get_or_init(|| WebviewLifecycle::new(DESKTOP_LYRICS, false))
        }
        _ => MAIN_LC.get_or_init(|| WebviewLifecycle::new(MAIN, true)),
    }
}

impl WebviewLifecycle {
    const fn new(label: &'static str, suspend_enabled: bool) -> Self {
        Self {
            label,
            suspend_enabled: AtomicBool::new(suspend_enabled),
            state: Mutex::new(State::Active),
            low_level: AtomicBool::new(false),
            attempt_in_flight: AtomicBool::new(false),
            resume_failures: AtomicU32::new(0),
            left_invisible: AtomicBool::new(false),
            suspended: AtomicBool::new(false),
        }
    }

    pub fn can_suspend(&self) -> bool {
        self.suspend_enabled.load(Ordering::Relaxed)
    }

    /// 运行时开关挂起能力（设置项变化时调用）。
    pub fn set_suspend_enabled(&self, on: bool) {
        self.suspend_enabled.store(on, Ordering::Relaxed);
        if !on {
            // 关掉时如果正挂着，立刻恢复到可用状态，避免窗口留在挂起态
            self.suspended.store(false, Ordering::Relaxed);
            let current = self.state();
            if matches!(current, State::Suspended | State::Failed) {
                self.set_state(State::Inactive);
            }
        }
    }

    pub fn state(&self) -> State {
        *self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set_state(&self, next: State) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if *guard != next {
            eprintln!("[lifecycle] {} {:?} -> {:?}", self.label, *guard, next);
            *guard = next;
        }
    }

    /// 原子地把状态从 `from` 改成 `to`；不满足前置状态返回 false（幂等）。
    fn try_transition(&self, from: State, to: State) -> bool {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if *guard != from {
            return false;
        }
        eprintln!("[lifecycle] {} {:?} -> {:?}", self.label, *guard, to);
        *guard = to;
        true
    }

    /// 同 `try_transition`，但允许从多个前置状态之一进入（幂等）。
    fn try_transition_from(&self, from: &[State], to: State) -> bool {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !from.contains(&*guard) {
            return false;
        }
        eprintln!("[lifecycle] {} {:?} -> {:?}", self.label, *guard, to);
        *guard = to;
        true
    }

    /// 窗口可见时调用：保证 WebView 可用。重复调用是空操作。
    pub fn ensure_awake(&'static self, app: &AppHandle) {
        let current = self.state();
        if current == State::Active || current == State::Resuming {
            // 已经是活动状态；但仍要确保 LOW 级别被撤销（例如上次降级后没恢复）
            if self.low_level.load(Ordering::Relaxed) {
                self.set_level(app, false);
            }
            return;
        }
        // 没有真正挂起过（只是降级/失败/刚隐藏）：不需要 Resume，
        // 直接回到 Active 并撤销 LOW 即可。对未挂起的 WebView 调 Resume 必定失败。
        if !self.suspended.load(Ordering::Relaxed) {
            self.set_state(State::Active);
            if self.low_level.load(Ordering::Relaxed) {
                self.set_level(app, false);
            }
            // 关键兜底：挂起尝试失败时我们已经在 do_suspend 里把控制器标成不可见，
            // 如果不还原，窗口显示出来了页面仍然是空白/假死状态。
            self.restore_visible_if_needed(app);
            if self.label == MINI {
                refresh_surface(app, self.label, false);
            }
            self.sync_player_state(app);
            return;
        }
        if !self.try_transition(current, State::Resuming) {
            return;
        }
        let restored = self.do_resume(app);
        if restored {
            self.resume_failures.store(0, Ordering::Relaxed);
            self.suspended.store(false, Ordering::Relaxed);
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            *guard = State::Active;
            drop(guard);
            if self.low_level.load(Ordering::Relaxed) {
                self.set_level(app, false);
            }
            refresh_surface(app, self.label, true);
            // 恢复后立刻推一帧播放状态：挂起期间的事件可能被丢弃，
            // 不补这一帧的话界面会停在旧进度上。
            self.sync_player_state(app);
        } else {
            // Resume 返回错误并不等于页面真的没恢复：窗口重新可见时 Chromium
            // 往往已经自行恢复，此时再调 Resume 会得到 E_ILLEGAL_METHOD_CALL。
            // 因此这里是**良性降级**：撤销挂起标记、恢复内存级别、补推一帧状态。
            // 绝不能在这里重试——旧实现每 400ms 撞一次失败，形成 Failed 抖动。
            let attempts = self.resume_failures.fetch_add(1, Ordering::Relaxed) + 1;
            self.suspended.store(false, Ordering::Relaxed);
            self.set_state(State::Active);
            self.set_level(app, false);
            self.restore_visible_if_needed(app);
            refresh_surface(app, self.label, true);
            self.sync_player_state(app);
            eprintln!(
                "[lifecycle] {} 恢复调用返回错误，按已恢复处理（累计 {} 次）",
                self.label, attempts
            );
        }
    }

    /// 进入 LOW 内存目标级别（辅助窗口常态 / 挂起失败时的降级）。
    pub fn enter_low(&'static self, app: &AppHandle) {
        self.set_level(app, true);
        let current = self.state();
        if current == State::Active || current == State::Inactive {
            self.set_state(State::LowMemory);
        }
    }

    /// 尽力而为地挂起。失败降级到 LOW，不重试、不 panic。
    pub fn suspend(&'static self, app: &AppHandle) {
        // 共享单渲染进程（--renderer-process-limit=1）时，若桌面悬浮歌词或灵动岛迷你播放器正处于显示状态，
        // 挂起主窗口会连带冻结同进程里的悬浮窗口；改为切入安全的 LOW 内存目标级别。
        if self.label == MAIN
            && (crate::system::desktop_lyrics::is_visible()
                || crate::system::mini::is_island_mode(app))
        {
            self.enter_low(app);
            return;
        }
        // 关键约束：**每次隐藏只尝试一次挂起**。
        // 观察线程每 400ms 跑一轮，如果失败后立刻重试，就会并发发起多次 TrySuspend，
        // 完成回调的成功/失败结果互相覆盖，状态在 Suspended 与 LowMemory 之间弹跳，
        // 之后 show 时的 Resume 必然失败（WebView 实际上并没有挂起）。
        // 因此这里只接受 Inactive（一次隐藏 = 一次 Inactive），失败就停在 LowMemory，
        // 直到窗口重新可见（ensure_awake 会撤销 LOW）或再次隐藏才会有下一次机会。
        if self.attempt_in_flight.swap(true, Ordering::Relaxed) {
            return;
        }
        if !self.try_transition(State::Inactive, State::Suspended) {
            self.attempt_in_flight.store(false, Ordering::Relaxed);
            return;
        }
        if self.do_suspend(app) {
            // 发起成功；真正的结果在完成回调里（见 do_suspend），回调负责清 in-flight
        } else {
            self.attempt_in_flight.store(false, Ordering::Relaxed);
            self.suspended.store(false, Ordering::Relaxed);
            self.set_state(State::LowMemory);
            self.set_level(app, true);
        }
    }

    /// 窗口刚隐藏时调用：把状态标记成 Inactive。
    /// 从 LowMemory 也允许回到 Inactive——那代表上一次隐藏的挂起没成功，
    /// 下一次隐藏可以重新尝试。
    pub fn on_hidden(&'static self) {
        let _ = self.try_transition_from(&[State::Active, State::LowMemory], State::Inactive);
    }

    /// 挂起被拒绝时把状态降级（供完成回调使用）
    fn state_after_failure(&self) {
        self.set_state(State::LowMemory);
    }

    /// 只有当挂起尝试真的把控制器标过不可见时，才补一次可见性还原。
    fn restore_visible_if_needed(&self, app: &AppHandle) {
        if self.left_invisible.swap(false, Ordering::Relaxed) {
            force_visible(app, self.label);
        }
    }

    fn set_level(&self, app: &AppHandle, low: bool) {
        if self.low_level.load(Ordering::Relaxed) == low {
            return;
        }
        set_memory_target_level(app, self.label, low);
        self.low_level.store(low, Ordering::Relaxed);
    }

    fn sync_player_state(&self, app: &AppHandle) {
        if let Some(state) = app.try_state::<crate::state::AppState>() {
            let ps = state.player_state();
            let _ = app.emit_to(self.label, "player-state", ps);
        }
    }

    fn do_suspend(&'static self, app: &AppHandle) -> bool {
        do_suspend(app, self)
    }

    fn do_resume(&'static self, app: &AppHandle) -> bool {
        do_resume(app, self)
    }
}

/// 显示主窗口：先唤醒 WebView，再让窗口可见。
///
/// **关键约束**：不能在主线程上同步调用 `with_webview`。
/// 它把闭包投递给事件循环执行并等待结果，如果调用方本身就是事件循环线程，
/// 就会自锁——实测表现为日志停在 `-> Resuming`、窗口再也不显示。
/// 所以这里把唤醒放到工作线程，唤醒完成后再回主线程 show。
pub fn show_main_window(app: &AppHandle) {
    let lc = of(MAIN);
    // 只有「确实挂起过」才需要先在后台唤醒；其它状态（Inactive/LowMemory）直接显示，
    // 内存级别与状态由观察线程在 400ms 内补齐，不值得为它多起一个线程。
    let need_wake = lc.suspended.load(Ordering::Relaxed)
        || matches!(lc.state(), State::Suspended | State::Resuming);
    if !need_wake {
        do_show_main(app);
        return;
    }
    eprintln!("[lifecycle] main 显示前唤醒（当前 {:?}）", lc.state());
    let app_bg = app.clone();
    std::thread::Builder::new()
        .name("rustmusic-wake-show".into())
        .spawn(move || {
            lc.ensure_awake(&app_bg);
            let app_ui = app_bg.clone();
            let _ = app_bg.run_on_main_thread(move || do_show_main(&app_ui));
        })
        .ok();
}

fn do_show_main(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(MAIN) {
        let _ = window.show();
        // 仅在真正处于最小化态时调用 unminimize：
        // Windows 上对已最大化窗口调 SW_RESTORE 会错误地取消最大化。
        if window.is_minimized().unwrap_or(false) {
            let _ = window.unminimize();
        }
        let _ = window.set_focus();
        on_main_restored_native();
        crate::system::mini::on_main_shown(app);
    }
}

/// 由 Win32 子类（`WM_SIZE(SIZE_MINIMIZED)` / `WM_SHOWWINDOW(FALSE)`）或观察线程调用：
/// 记录主窗口进入最小化/隐藏的起始时间，取消尚未执行的延迟恢复任务，并通知前端立即停帧。
pub fn on_main_hidden_native() {
    let was_visible = MAIN_VISIBLE.swap(false, Ordering::Relaxed);
    RESTORE_GEN.fetch_add(1, Ordering::AcqRel);
    if let Ok(mut guard) = MAIN_RESTORE.lock() {
        guard.hidden_since.get_or_insert_with(Instant::now);
    }
    of(MAIN).on_hidden();
    if was_visible {
        if let Some(app) = APP_HANDLE.get() {
            // Windows 无边框 WebView2 最小化时不会自动把 document.hidden 置为 true，
            // 显式广播 window-visibility=false 让歌词 rAF、频谱与 CSS 旋转动画立刻停工。
            let _ = app.emit_to(MAIN, "window-visibility", false);
        }
    }
}

/// 由 Win32 子类（`WM_SIZE(SIZE_RESTORED/MAXIMIZED)` / `WM_SHOWWINDOW(TRUE)`）或 `do_show_main` 调用：
/// 仅当主窗口确实刚从最小化/隐藏恢复、或曾经历休眠/显示器变更时才触发 WebView2 表面刷新，
/// 常规拖拽缩放与正常点击零开销。
pub fn on_main_restored_native() {
    let (was_hidden_since, force_bounce) = {
        let mut guard = MAIN_RESTORE.lock().unwrap_or_else(|e| e.into_inner());
        let since = guard.hidden_since.take();
        let force = std::mem::take(&mut guard.force_bounce);
        (since, force)
    };
    let was_marked_invisible = !MAIN_VISIBLE.swap(true, Ordering::Relaxed);
    if was_hidden_since.is_none() && !force_bounce && !was_marked_invisible {
        return;
    }
    let Some(app) = APP_HANDLE.get().cloned() else {
        return;
    };
    if was_marked_invisible {
        let _ = app.emit_to(MAIN, "window-visibility", true);
    }
    let hidden_for = was_hidden_since.map(|t| t.elapsed()).unwrap_or_default();
    let need_bounce = should_bounce_visibility(hidden_for, force_bounce, is_low_memory_mode_active());
    schedule_main_restore_refresh(app, need_bounce);
}

/// 窗口重新获得激活焦点时调用：仅在之前标记了隐藏/最小化或系统休眠/显示变更时补一次恢复，
/// 普通 Alt+Tab 切窗不会触发任何 COM 调用。
pub fn on_main_activated_native() {
    let needs_recovery = {
        let guard = MAIN_RESTORE.lock().unwrap_or_else(|e| e.into_inner());
        guard.hidden_since.is_some() || guard.force_bounce || !MAIN_VISIBLE.load(Ordering::Relaxed)
    };
    if needs_recovery {
        on_main_restored_native();
    }
}

/// 系统休眠唤醒、锁屏亮屏或显示器分辨率/缩放变化时调用。
/// 若主窗口此刻可见则立刻重建 WebView2 合成表面；若此刻正最小化/隐藏，
/// 则记下强制标志，等下一次打开主窗口时必定执行完整表面恢复。
pub fn on_system_wake_native(main_visible_now: bool) {
    {
        let mut guard = MAIN_RESTORE.lock().unwrap_or_else(|e| e.into_inner());
        guard.force_bounce = true;
    }
    if main_visible_now {
        on_main_restored_native();
    }
}

/// 编排一次主窗口 WebView2 表面恢复（完全异步，绝不阻塞 Win32 WndProc / UI 线程）：
/// 1. 立即同步子容器尺寸、确保 `SetIsVisible(true)` 并做 1px 内边界轻推以校正客户区；
/// 2. 在 150ms（Win11 还原动画结束、DWM 清除遮挡标记）后再补一次完整刷新
///    （长时间最小化或休眠唤醒后附加 `SetIsVisible(false -> true)` 重建 DirectComposition 表面），
///    同时推送最新播放状态与 `window-restored` 事件给前端。
fn schedule_main_restore_refresh(app: AppHandle, need_bounce: bool) {
    let gen = RESTORE_GEN.fetch_add(1, Ordering::AcqRel) + 1;
    let lc = of(MAIN);

    // 若用户手动开启了「隐藏时挂起」，先在后台线程 Resume，再做表面刷新
    if lc.suspended.load(Ordering::Relaxed) || matches!(lc.state(), State::Suspended | State::Resuming) {
        let app_bg = app.clone();
        std::thread::Builder::new()
            .name("rustmusic-restore-wake".into())
            .spawn(move || {
                lc.ensure_awake(&app_bg);
                if RESTORE_GEN.load(Ordering::Acquire) == gen {
                    refresh_surface(&app_bg, MAIN, true);
                    let _ = app_bg.emit_to(MAIN, "window-restored", ());
                }
            })
            .ok();
        return;
    }

    // 常规恢复（软件渲染模式或 GPU 模式短时最小化 < 60s）：
    // 无需 150ms 后二次可见性翻转，仅在尺寸失配时静默校正边界并立刻同步状态，彻底零闪烁。
    if !need_bounce {
        lc.ensure_awake(&app);
        refresh_surface(&app, MAIN, false);
        lc.sync_player_state(&app);
        let _ = app.emit_to(MAIN, "window-restored", ());
        return;
    }

    // GPU 模式长时间最小化（>= 60s）或休眠/显示变更恢复：
    // 先静默校正尺寸，150ms 还原动画结束后再做一次 DComp 表面重建，防止 Win11 黑框占位。
    refresh_surface(&app, MAIN, false);

    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(POST_RESTORE_REFRESH_DELAY).await;
        if RESTORE_GEN.load(Ordering::Acquire) != gen {
            return;
        }
        let Some(win) = app.get_webview_window(MAIN) else {
            return;
        };
        if !is_effectively_visible(&win) {
            return;
        }
        lc.ensure_awake(&app);
        refresh_surface(&app, MAIN, true);
        lc.sync_player_state(&app);
        let _ = app.emit_to(MAIN, "window-restored", ());
    });
}

/// 按设置项初始化挂起能力（启动时调用一次）。
/// 默认关闭：只有用户显式在设置里开启，主窗口才会在隐藏后挂起。
pub fn load_from_settings(app: &AppHandle) {
    init_app(app);
    let enabled = app
        .try_state::<crate::state::AppState>()
        .and_then(|state| {
            let conn = state.db.conn.lock().ok()?;
            crate::database::repositories::settings_repo::get_or(&conn, "suspend_on_hide", "false").ok()
        })
        .map(|v| v == "true")
        .unwrap_or(false);
    of(MAIN).set_suspend_enabled(enabled);
    eprintln!(
        "[lifecycle] 主窗口隐藏挂起：{}",
        if enabled { "开启" } else { "关闭（默认）" }
    );
}

/// 设置项变化时切换主窗口的挂起能力。
pub fn set_suspend_enabled(label: &str, on: bool) {
    of(label).set_suspend_enabled(on);
}

/// 可见性观察线程：主窗口与迷你面板共用一条线程，避免两套休眠状态。
pub fn spawn_watcher(app: AppHandle) {
    init_app(&app);
    std::thread::Builder::new()
        .name("rustmusic-webview-lifecycle".into())
        .spawn(move || {
            let mut main_hidden_at: Option<Instant> = None;
            let mut mini_hidden_at: Option<Instant> = None;
            let mut lyrics_hidden_at: Option<Instant> = None;
            // 用墙钟判断睡眠：QPC/Instant 在系统挂起期间通常不前进，
            // 只有 SystemTime 才会跨睡眠跳变。
            let mut last_wall = std::time::SystemTime::now();
            loop {
                std::thread::sleep(POLL);
                // 系统睡眠 / 极长卡顿会让轮询出现超长间隔。
                // 醒来后 WebView2 有可能停在「不可见」、表面被回收或「仍挂起」的坏状态，
                // 这里统一做一次恢复：还原可见性、标记强制表面刷新、必要时 Resume。
                let now_wall = std::time::SystemTime::now();
                if let Ok(gap) = now_wall.duration_since(last_wall) {
                    if gap > WAKE_GAP {
                        eprintln!(
                            "[lifecycle] 检测到 {:.0}s 的调度空档（系统睡眠/卡顿），执行恢复检查",
                            gap.as_secs_f64()
                        );
                        for label in [MAIN, MINI, DESKTOP_LYRICS] {
                            let lc = of(label);
                            if !lc.suspended.load(Ordering::Relaxed) {
                                lc.restore_visible_if_needed(&app);
                            }
                        }
                        let main_visible_now = app
                            .get_webview_window(MAIN)
                            .map(|w| is_effectively_visible(&w))
                            .unwrap_or(false);
                        on_system_wake_native(main_visible_now);
                    }
                }
                last_wall = now_wall;
                for (label, grace, hidden_at) in [
                    (MAIN, MAIN_GRACE, &mut main_hidden_at),
                    (MINI, MINI_GRACE, &mut mini_hidden_at),
                    (DESKTOP_LYRICS, DESKTOP_LYRICS_GRACE, &mut lyrics_hidden_at),
                ] {
                    let Some(win) = app.get_webview_window(label) else {
                        *hidden_at = None;
                        continue;
                    };
                    let lc = of(label);
                    // 有效可见性 = 框架认为可见 && Win32 窗口可见 && 未处于最小化（IsIconic）：
                    // 此前未排除最小化态，导致最小化到任务栏期间 MAIN_VISIBLE 一直为 true，
                    // 既浪费后台 IPC/频谱算力，又无法在从任务栏还原时感知隐藏->显示切换。
                    let visible_now = is_effectively_visible(&win);
                    if label == MAIN {
                        if visible_now {
                            if !MAIN_VISIBLE.load(Ordering::Relaxed) {
                                on_main_restored_native();
                            } else {
                                MAIN_VISIBLE.store(true, Ordering::Relaxed);
                            }
                        } else {
                            if MAIN_VISIBLE.load(Ordering::Relaxed) {
                                on_main_hidden_native();
                            } else {
                                MAIN_VISIBLE.store(false, Ordering::Relaxed);
                            }
                        }
                    }
                    if visible_now {
                        *hidden_at = None;
                        lc.ensure_awake(&app);
                        continue;
                    }
                    match hidden_at {
                        None => {
                            *hidden_at = Some(Instant::now());
                            lc.on_hidden();
                        }
                        Some(since) => {
                            let effective_grace = if label == MAIN && !lc.can_suspend() {
                                MAIN_LOW_GRACE
                            } else {
                                grace
                            };
                            if since.elapsed() >= effective_grace
                                && matches!(lc.state(), State::Inactive)
                            {
                                if lc.can_suspend() {
                                    lc.suspend(&app);
                                } else if lc.state() == State::Inactive {
                                    // 隐藏/最小化满宽限期且未启用挂起时，切入安全的 LOW 内存目标级别
                                    lc.enter_low(&app);
                                }
                            }
                        }
                    }
                }
            }
        })
        .ok();
}

/// 主动刷新 WebView2 合成表面与边界（解决 Win11 长时间最小化/锁屏后出现黑框占位的问题）。
///
/// 通过 `with_webview` 异步投递到 UI 线程执行，绝不阻塞调用方：
/// - 同步 wry 宿主子窗口尺寸至父窗口真实客户区；
/// - 必要时做一次 `SetIsVisible(false -> true)`，通知 Chromium `RenderWidgetHostView`
///   重建被 DWM/GPU 回收的 DirectComposition 表面（若主窗口仍在前台则恢复焦点）；
/// - 仅对 WebView2 内部 `SetBounds` 做 1px 轻推再恢复精确尺寸（不改变外层应用窗口大小，无窗口抖动），
///   绕过 WebView2「同尺寸忽略」短路逻辑，强制 Viz 提交新帧；
/// - 调用 `NotifyParentWindowPositionChanged` 与 `RedrawWindow` 促使 DWM 立刻呈现。
pub fn refresh_surface(app: &AppHandle, label: &str, bounce_visibility: bool) {
    #[cfg(windows)]
    {
        use webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC;
        use windows::Win32::Foundation::{HWND, RECT};
        use windows_sys::Win32::Graphics::Gdi::{
            RedrawWindow, RDW_ALLCHILDREN, RDW_INVALIDATE, RDW_UPDATENOW,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetClientRect, GetForegroundWindow, IsIconic, IsWindowVisible, SetWindowPos,
            SWP_NOACTIVATE, SWP_NOZORDER,
        };

        let Some(win) = app.get_webview_window(label) else {
            return;
        };
        let Ok(raw_hwnd) = win.hwnd() else {
            return;
        };
        let parent_raw = raw_hwnd.0 as usize;

        let _ = win.with_webview(move |wv| {
            let parent_sys = parent_raw as windows_sys::Win32::Foundation::HWND;
            unsafe {
                // 投递到 UI 线程后再次确认窗口当前确实可见且未最小化
                if IsWindowVisible(parent_sys) == 0 || IsIconic(parent_sys) != 0 {
                    return;
                }
                let mut client = std::mem::zeroed::<windows_sys::Win32::Foundation::RECT>();
                if GetClientRect(parent_sys, &mut client) == 0 {
                    return;
                }
                let width = client.right - client.left;
                let height = client.bottom - client.top;
                if width <= 0 || height <= 0 {
                    return;
                }

                let controller = wv.controller();
                let was_foreground = GetForegroundWindow() == parent_sys;

                // 1. 仅在 wry 容器子 HWND 尺寸确实与父客户区不一致时才调整，避免无谓重绘闪烁
                let mut child_hwnd = HWND::default();
                if controller.ParentWindow(&mut child_hwnd).is_ok() && !child_hwnd.0.is_null() {
                    let mut child_rect = std::mem::zeroed::<windows_sys::Win32::Foundation::RECT>();
                    let needs_resize = GetClientRect(
                        child_hwnd.0 as windows_sys::Win32::Foundation::HWND,
                        &mut child_rect,
                    ) == 0
                        || (child_rect.right - child_rect.left) != width
                        || (child_rect.bottom - child_rect.top) != height;
                    if needs_resize || bounce_visibility {
                        let _ = SetWindowPos(
                            child_hwnd.0 as windows_sys::Win32::Foundation::HWND,
                            std::ptr::null_mut(),
                            0,
                            0,
                            width,
                            height,
                            SWP_NOACTIVATE | SWP_NOZORDER,
                        );
                    }
                }

                // 2. 边界检查：常规恢复仅在边界确实失配时校正，不触发 1px 抖动与闪屏；
                //    仅在 bounce_visibility=true（GPU 长时最小化/休眠重建 DComp 表面）时才做翻转与轻推。
                let exact = RECT {
                    left: 0,
                    top: 0,
                    right: width,
                    bottom: height,
                };
                let mut cur_bounds = RECT::default();
                let bounds_mismatch = if controller.Bounds(&mut cur_bounds).is_ok() {
                    cur_bounds.left != exact.left
                        || cur_bounds.top != exact.top
                        || cur_bounds.right != exact.right
                        || cur_bounds.bottom != exact.bottom
                } else {
                    true
                };

                if bounce_visibility {
                    let _ = controller.SetIsVisible(false);
                    let _ = controller.SetIsVisible(true);
                    if width > 1 && height > 1 {
                        let nudged = RECT {
                            left: 0,
                            top: 0,
                            right: width - 1,
                            bottom: height,
                        };
                        let _ = controller.SetBounds(nudged);
                    }
                    let _ = controller.SetBounds(exact);
                    let _ = controller.NotifyParentWindowPositionChanged();
                    if was_foreground {
                        let _ = controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
                    }
                    let _ = RedrawWindow(
                        parent_sys,
                        std::ptr::null(),
                        std::ptr::null_mut(),
                        RDW_INVALIDATE | RDW_ALLCHILDREN | RDW_UPDATENOW,
                    );
                } else {
                    let mut vis = windows::core::BOOL(1);
                    if controller.IsVisible(&mut vis).is_ok() && !vis.as_bool() {
                        let _ = controller.SetIsVisible(true);
                    }
                    if bounds_mismatch {
                        let _ = controller.SetBounds(exact);
                        let _ = controller.NotifyParentWindowPositionChanged();
                    }
                }
            }
        });
    }
    #[cfg(not(windows))]
    {
        let _ = (app, label, bounce_visibility);
    }
}

/// 窗口当前是否真正对用户可见（未隐藏且未最小化）。
pub fn is_effectively_visible(win: &tauri::WebviewWindow) -> bool {
    win.is_visible().unwrap_or(true) && is_window_visible(win) && !is_window_minimized(win)
}

/// 直接查询 Win32 是否处于最小化（`IsIconic`），避免依赖框架缓存的状态。
#[cfg(windows)]
pub fn is_window_minimized(win: &tauri::WebviewWindow) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::IsIconic;

    match win.hwnd() {
        Ok(hwnd) => unsafe { IsIconic(hwnd.0 as _) != 0 },
        Err(_) => win.is_minimized().unwrap_or(false),
    }
}

#[cfg(not(windows))]
pub fn is_window_minimized(win: &tauri::WebviewWindow) -> bool {
    win.is_minimized().unwrap_or(false)
}

/// 把指定 WebView 的内存目标级别设为 LOW / NORMAL。
/// 需要 ICoreWebView2_19；失败只记录日志，这是优化提示而不是功能依赖。
pub fn set_memory_target_level(app: &AppHandle, label: &str, low: bool) {
    #[cfg(windows)]
    {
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
                eprintln!("[lifecycle] {label_in} 不支持 ICoreWebView2_19，跳过内存目标级别");
                return;
            };
            let level = if low {
                COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
            } else {
                COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
            };
            if let Err(e) = unsafe { core19.SetMemoryUsageTargetLevel(level) } {
                eprintln!("[lifecycle] {label_in} 设置内存目标级别失败: {e:?}");
            }
        });
        if let Err(e) = result {
            eprintln!("[lifecycle] 无法访问 {label_owned} 的 WebView2: {e}");
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (app, label, low);
    }
}

/// 强制把控制器标记为可见（幂等）。
/// 只在「刚从隐藏/挂起状态回到 Active」时调用，避免每轮轮询都打一次 COM。
fn force_visible(app: &AppHandle, label: &str) {
    #[cfg(windows)]
    {
        let Some(win) = app.get_webview_window(label) else {
            return;
        };
        let _ = win.with_webview(|wv| {
            let controller = wv.controller();
            let _ = unsafe { controller.SetIsVisible(true) };
        });
    }
    #[cfg(not(windows))]
    {
        let _ = (app, label);
    }
}

/// 直接查询 Win32 的窗口可见性，避免依赖框架缓存的状态。
#[cfg(windows)]
pub fn is_window_visible(win: &tauri::WebviewWindow) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible;

    match win.hwnd() {
        Ok(hwnd) => unsafe { IsWindowVisible(hwnd.0 as _) != 0 },
        Err(_) => true,
    }
}

#[cfg(not(windows))]
pub fn is_window_visible(_win: &tauri::WebviewWindow) -> bool {
    true
}

fn do_suspend(app: &AppHandle, lc: &'static WebviewLifecycle) -> bool {
    #[cfg(windows)]
    {
        use std::sync::mpsc;

        use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_3;
        use webview2_com::TrySuspendCompletedHandler;
        use windows::core::Interface;

        let label = lc.label;
        let Some(win) = app.get_webview_window(label) else {
            return false;
        };
        // `with_webview` 把闭包投递到 UI 线程异步执行，这里（仅在后台线程调用）
        // 通过带超时的通道等待发起结果，避免旧实现立即读取 AtomicBool 永远读到 false。
        let (tx, rx) = mpsc::sync_channel::<bool>(1);
        let label_owned = label.to_string();
        let lc_for_handler: &'static WebviewLifecycle = lc;
        let app_for_handler = app.clone();
        let result = win.with_webview(move |wv| {
            let controller = wv.controller();
            let Ok(core) = (unsafe { controller.CoreWebView2() }) else {
                let _ = tx.try_send(false);
                return;
            };
            let Ok(core3) = core.cast::<ICoreWebView2_3>() else {
                eprintln!("[lifecycle] {label_owned} 不支持挂起");
                let _ = tx.try_send(false);
                return;
            };
            // 必须先标记不可见，否则 TrySuspend 返回 E_ILLEGAL_METHOD_CALL
            let _ = unsafe { controller.SetIsVisible(false) };
            lc_for_handler.left_invisible.store(true, Ordering::Relaxed);
            let handler = TrySuspendCompletedHandler::create(Box::new(move |_hr, ok| {
                lc_for_handler.attempt_in_flight.store(false, Ordering::Relaxed);
                if ok {
                    // 只有完成回调确认后，才算真正挂起
                    lc_for_handler.suspended.store(true, Ordering::Relaxed);
                    eprintln!("[lifecycle] {} 已挂起", lc_for_handler.label);
                } else {
                    lc_for_handler.suspended.store(false, Ordering::Relaxed);
                    lc_for_handler.state_after_failure();
                    lc_for_handler.set_level(&app_for_handler, true);
                    eprintln!(
                        "[lifecycle] {} 挂起被拒绝，降级为 LOW",
                        lc_for_handler.label
                    );
                }
                Ok(())
            }));
            if let Err(e) = unsafe { core3.TrySuspend(&handler) } {
                eprintln!("[lifecycle] {label_owned} 发起挂起失败: {e:?}");
                let _ = tx.try_send(false);
            } else {
                let _ = tx.try_send(true);
            }
        });
        result.is_ok() && rx.recv_timeout(Duration::from_millis(800)).unwrap_or(false)
    }
    #[cfg(not(windows))]
    {
        let _ = (app, lc);
        false
    }
}

fn do_resume(app: &AppHandle, lc: &'static WebviewLifecycle) -> bool {
    let label = lc.label;
    #[cfg(windows)]
    {
        use std::sync::mpsc;

        use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_3;
        use windows::core::Interface;

        let Some(win) = app.get_webview_window(label) else {
            return false;
        };
        let (tx, rx) = mpsc::sync_channel::<bool>(1);
        let label_owned = label.to_string();
        let result = win.with_webview(move |wv| {
            let controller = wv.controller();
            let Ok(core) = (unsafe { controller.CoreWebView2() }) else {
                let _ = tx.try_send(false);
                return;
            };
            let Ok(core3) = core.cast::<ICoreWebView2_3>() else {
                let _ = tx.try_send(false);
                return;
            };
            match unsafe { core3.Resume() } {
                Ok(()) => {
                    let _ = unsafe { controller.SetIsVisible(true) };
                    let _ = tx.try_send(true);
                }
                Err(e) => {
                    eprintln!("[lifecycle] {label_owned} 恢复失败: {e:?}");
                    let _ = tx.try_send(false);
                }
            }
        });
        result.is_ok() && rx.recv_timeout(Duration::from_millis(800)).unwrap_or(false)
    }
    #[cfg(not(windows))]
    {
        let _ = (app, label);
        false
    }
}

#[cfg(test)]
mod tests {
    use super::{
        build_webview2_browser_args, parse_low_memory_flag_content, should_bounce_visibility,
        LONG_HIDE_BOUNCE_THRESHOLD,
    };
    use std::time::Duration;

    #[test]
    fn bounce_visibility_triggers_only_in_gpu_mode_on_long_hide_or_wake() {
        // 软件渲染模式（默认关闭 GPU）：无 DComp 表面丢失风险，永不翻转避免闪屏
        assert!(!should_bounce_visibility(Duration::from_secs(600), false, true));
        assert!(!should_bounce_visibility(Duration::ZERO, true, true));

        // GPU 加速模式：短时最小化（< 60s）不翻转避免闪动
        assert!(!should_bounce_visibility(Duration::from_secs(10), false, false));
        assert!(!should_bounce_visibility(
            LONG_HIDE_BOUNCE_THRESHOLD - Duration::from_millis(1),
            false,
            false
        ));
        // GPU 加速模式 + 长时间最小化/隐藏（>= 60s）：翻转重建 DirectComposition 表面
        assert!(should_bounce_visibility(LONG_HIDE_BOUNCE_THRESHOLD, false, false));
        assert!(should_bounce_visibility(Duration::from_secs(600), false, false));
        // GPU 加速模式 + 系统休眠唤醒 / 显示器变化：强制重建表面
        assert!(should_bounce_visibility(Duration::ZERO, true, false));
    }

    #[test]
    fn low_memory_flag_defaults_to_gpu_disabled_unless_explicitly_off() {
        assert!(parse_low_memory_flag_content(None));
        assert!(parse_low_memory_flag_content(Some("")));
        assert!(parse_low_memory_flag_content(Some("1")));
        assert!(parse_low_memory_flag_content(Some("true")));
        assert!(!parse_low_memory_flag_content(Some("0")));
        assert!(!parse_low_memory_flag_content(Some("false\n")));
    }

    #[test]
    fn build_webview2_args_includes_slim_and_optional_gpu_disable() {
        let normal = build_webview2_browser_args(None, false);
        assert!(normal.contains("--renderer-process-limit=1"));
        assert!(normal.contains("--js-flags=--optimize-for-size"));
        assert!(!normal.contains("--disable-gpu"));

        let low = build_webview2_browser_args(Some("--custom-flag"), true);
        assert!(low.starts_with("--custom-flag"));
        assert!(low.contains("--renderer-process-limit=1"));
        assert!(low.contains("--disable-gpu"));
        assert!(low.contains("--disable-gpu-compositing"));
    }
}
