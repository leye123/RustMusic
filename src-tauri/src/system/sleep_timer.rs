//! 睡眠定时器：到点后自动暂停播放。
//!
//! 实现上只维护一个截止时间（epoch 毫秒）和一个"设置代号"：
//! - 每次重新设置都把代号 +1，旧的后台线程在下一轮检查时自己退出；
//! - 不需要保存线程句柄，也不需要 join，取消后不会出现"旧定时器把播放停掉"。
//!
//! 检查间隔 500ms，最多比设定时间晚半秒暂停；对"听着睡着"这个场景足够。

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tauri::{AppHandle, Emitter};

/// 截止时间（epoch 毫秒）；0 表示未启用
static DEADLINE_MS: AtomicU64 = AtomicU64::new(0);
/// 设置代号：每次 set 递增，旧线程据此退出
static GENERATION: AtomicU64 = AtomicU64::new(0);

pub const EVENT: &str = "sleep-timer";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SleepTimerState {
    pub active: bool,
    pub remaining_secs: u64,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 剩余秒数（向上取整）；未启用返回 0
pub fn remaining_secs() -> u64 {
    let deadline = DEADLINE_MS.load(Ordering::Relaxed);
    if deadline == 0 {
        return 0;
    }
    deadline.saturating_sub(now_ms()).div_ceil(1000)
}

pub fn state() -> SleepTimerState {
    let remaining = remaining_secs();
    SleepTimerState { active: remaining > 0, remaining_secs: remaining }
}

/// 设置（minutes = None 或 0 表示取消）
pub fn set(app: &AppHandle, minutes: Option<u32>) {
    let generation = GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
    match minutes {
        Some(m) if m > 0 => {
            DEADLINE_MS.store(now_ms() + (m as u64) * 60_000, Ordering::Relaxed);
            spawn(app.clone(), generation);
        }
        _ => DEADLINE_MS.store(0, Ordering::Relaxed),
    }
    let _ = app.emit(EVENT, state());
}

fn spawn(app: AppHandle, generation: u64) {
    let _ = std::thread::Builder::new()
        .name("rustmusic-sleep-timer".into())
        .spawn(move || loop {
            std::thread::sleep(Duration::from_millis(500));
            // 被新的设置取代：直接退出，什么都不做
            if GENERATION.load(Ordering::Relaxed) != generation {
                return;
            }
            let deadline = DEADLINE_MS.load(Ordering::Relaxed);
            if deadline == 0 {
                return;
            }
            if now_ms() < deadline {
                continue;
            }
            // 到点：先清掉截止时间，再暂停，避免重复触发
            DEADLINE_MS.store(0, Ordering::Relaxed);
            crate::services::player_controller::pause(&app);
            let _ = app.emit(EVENT, state());
            eprintln!("[sleep] 定时到点，已暂停播放");
            return;
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 两条断言放在同一个测试里：它们共用同一组静态量，并行跑会互相干扰
    #[test]
    fn remaining_secs_tracks_deadline() {
        DEADLINE_MS.store(0, Ordering::Relaxed);
        assert_eq!(remaining_secs(), 0, "未启用时应为 0");

        DEADLINE_MS.store(now_ms() + 1_500, Ordering::Relaxed);
        let remaining = remaining_secs();
        assert!(remaining == 1 || remaining == 2, "1.5s 应向上取整到 1 或 2，实际 {remaining}");

        let s = state();
        assert!(s.active);
        assert_eq!(s.remaining_secs, remaining);

        DEADLINE_MS.store(0, Ordering::Relaxed);
        assert!(!state().active);
    }
}
