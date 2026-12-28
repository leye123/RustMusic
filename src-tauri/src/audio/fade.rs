//! PCM 级淡入淡出包络（Fade In/Out）、交叉淡化（Crossfade）与无缝播放（Gapless）配置与数学曲线。
//!
//! 关键设计边界：
//! - **Gapless（无缝播放）与 Crossfade（交叉淡化）严格独立**：
//!   - Gapless 仅消除编码器首尾填充静音与换曲缓冲空隙，两首歌首尾紧接、**零时间重叠**；
//!   - Crossfade 则在上一首尾段与下一首头段之间按指定重叠时长做双音频流同步混音。
//! - **所有音量包络均直接作用于实时 PCM 音频帧**，绝不篡改用户界面音量滑块数值。

use std::f32::consts::FRAC_PI_2;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use serde::{Deserialize, Serialize};

/// 淡化数学包络曲线类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FadeCurve {
    /// 线性斜坡：$g(t) = t$（适用于相关同相信号）
    Linear,
    /// 等功率曲线：$g_{\text{in}}(t) = \sin(\frac{\pi}{2} t),\ g_{\text{out}}(t) = \cos(\frac{\pi}{2} t)$（交叉淡化首选，中点能量恒为 1 无塌陷）
    #[default]
    EqualPower,
    /// 指数曲线：$g(t) = t^2$（慢起快升，适合平滑淡出尾音）
    Exponential,
    /// 对数感知曲线：$g(t) = \sqrt{t}$ 与余弦平滑过渡（快速建立听感响度）
    Logarithmic,
}

impl FadeCurve {
    /// 计算归一化进度 $t \in [0.0, 1.0]$ 处的淡入增益（0 → 1）
    #[inline]
    pub fn fade_in_gain(self, t: f32) -> f32 {
        let x = t.clamp(0.0, 1.0);
        match self {
            Self::Linear => x,
            Self::EqualPower => (x * FRAC_PI_2).sin(),
            Self::Exponential => x * x,
            Self::Logarithmic => (1.0 - (1.0 - x) * (1.0 - x)).sqrt() * 0.5 + x.sqrt() * 0.5,
        }
    }

    /// 计算归一化进度 $t \in [0.0, 1.0]$ 处的淡出增益（1 → 0）
    #[inline]
    pub fn fade_out_gain(self, t: f32) -> f32 {
        let x = t.clamp(0.0, 1.0);
        match self {
            Self::Linear => 1.0 - x,
            Self::EqualPower => (x * FRAC_PI_2).cos(),
            Self::Exponential => (1.0 - x) * (1.0 - x),
            Self::Logarithmic => self.fade_in_gain(1.0 - x),
        }
    }
}

/// 淡入淡出、交叉淡化与无缝播放完整用户配置
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackTransitionSettings {
    /// 无缝播放（Gapless Playback）：裁切 MP3/AAC/FLAC 编码延迟与 Padding 并在流末尾零静音衔接下一首
    #[serde(default = "default_true")]
    pub gapless_enabled: bool,

    /// 歌曲间交叉淡化（Crossfade，与 Gapless 独立：开启时两曲重叠混音）
    #[serde(default)]
    pub crossfade_enabled: bool,
    /// 交叉淡化重叠时长（毫秒，500..=12000，默认 3000 ms）
    #[serde(default = "default_crossfade_ms")]
    pub crossfade_ms: u32,
    /// 交叉淡化包络曲线（默认 EqualPower 等功率）
    #[serde(default)]
    pub crossfade_curve: FadeCurve,
    /// 用户手动点击「下一首 / 上一首 / 选歌」时是否也执行短交叉淡化（默认 false 即刻利落切歌，开启后做平滑过渡）
    #[serde(default)]
    pub crossfade_on_manual_skip: bool,
    /// 手动切歌交叉淡化时长（毫秒，150..=4000，默认 600 ms）
    #[serde(default = "default_manual_cf_ms")]
    pub manual_crossfade_ms: u32,

    /// 操作淡入淡出总开关（暂停/恢复/停止/首尾淡化）
    #[serde(default = "default_true")]
    pub fade_enabled: bool,
    /// 操作淡化曲线
    #[serde(default = "default_action_curve")]
    pub fade_curve: FadeCurve,
    /// 歌曲开始淡入时长（毫秒，0..=5000，默认 0 以免吞掉鼓点起音）
    #[serde(default)]
    pub track_start_fade_in_ms: u32,
    /// 歌曲自然结束前淡出时长（毫秒，0..=5000，默认 0）
    #[serde(default)]
    pub track_end_fade_out_ms: u32,
    /// 暂停时淡出时长（毫秒，0..=2000，默认 120 ms 消除急停咔哒声）
    #[serde(default = "default_pause_ms")]
    pub pause_fade_out_ms: u32,
    /// 恢复播放时淡入时长（毫秒，0..=2000，默认 120 ms）
    #[serde(default = "default_pause_ms")]
    pub resume_fade_in_ms: u32,
    /// 停止播放时淡出时长（毫秒，0..=2000，默认 150 ms）
    #[serde(default = "default_stop_ms")]
    pub stop_fade_out_ms: u32,
}

const fn default_true() -> bool {
    true
}
const fn default_crossfade_ms() -> u32 {
    3_000
}
const fn default_manual_cf_ms() -> u32 {
    600
}
const fn default_action_curve() -> FadeCurve {
    FadeCurve::EqualPower
}
const fn default_pause_ms() -> u32 {
    120
}
const fn default_stop_ms() -> u32 {
    150
}

impl Default for PlaybackTransitionSettings {
    fn default() -> Self {
        Self {
            gapless_enabled: true,
            crossfade_enabled: false,
            crossfade_ms: 3_000,
            crossfade_curve: FadeCurve::EqualPower,
            crossfade_on_manual_skip: false,
            manual_crossfade_ms: 600,
            fade_enabled: true,
            fade_curve: FadeCurve::EqualPower,
            track_start_fade_in_ms: 0,
            track_end_fade_out_ms: 0,
            pause_fade_out_ms: 120,
            resume_fade_in_ms: 120,
            stop_fade_out_ms: 150,
        }
    }
}

impl PlaybackTransitionSettings {
    pub fn sanitized(mut self) -> Self {
        self.crossfade_ms = self.crossfade_ms.clamp(300, 12_000);
        self.manual_crossfade_ms = self.manual_crossfade_ms.clamp(100, 4_000);
        self.track_start_fade_in_ms = self.track_start_fade_in_ms.clamp(0, 5_000);
        self.track_end_fade_out_ms = self.track_end_fade_out_ms.clamp(0, 5_000);
        self.pause_fade_out_ms = self.pause_fade_out_ms.clamp(0, 2_000);
        self.resume_fade_in_ms = self.resume_fade_in_ms.clamp(0, 2_000);
        self.stop_fade_out_ms = self.stop_fade_out_ms.clamp(0, 2_000);
        self
    }
}

/// 控制线程发往音频回调的无锁动作淡化指令：
/// - `0` = 无待执行动作
/// - `1` = 触发恢复/开曲淡入（0 → 1，时长 `fade_ms`）
/// - `2` = 触发暂停/停止淡出（当前增益 → 0，时长 `fade_ms`，淡出到底后置位 `fade_out_completed`）
pub struct RealtimeFadeControl {
    command_gen: AtomicU32,
    action_kind: AtomicU32,
    duration_ms: AtomicU32,
    curve_id: AtomicU32,
    fade_out_completed: AtomicBool,
}

impl Default for RealtimeFadeControl {
    fn default() -> Self {
        Self::new()
    }
}

impl RealtimeFadeControl {
    pub fn new() -> Self {
        Self {
            command_gen: AtomicU32::new(0),
            action_kind: AtomicU32::new(0),
            duration_ms: AtomicU32::new(0),
            curve_id: AtomicU32::new(1),
            fade_out_completed: AtomicBool::new(false),
        }
    }

    fn curve_to_u32(c: FadeCurve) -> u32 {
        match c {
            FadeCurve::Linear => 0,
            FadeCurve::EqualPower => 1,
            FadeCurve::Exponential => 2,
            FadeCurve::Logarithmic => 3,
        }
    }

    fn u32_to_curve(v: u32) -> FadeCurve {
        match v {
            0 => FadeCurve::Linear,
            2 => FadeCurve::Exponential,
            3 => FadeCurve::Logarithmic,
            _ => FadeCurve::EqualPower,
        }
    }

    pub fn trigger_fade_in(&self, duration_ms: u32, curve: FadeCurve) {
        self.fade_out_completed.store(false, Ordering::Relaxed);
        self.duration_ms.store(duration_ms, Ordering::Relaxed);
        self.curve_id
            .store(Self::curve_to_u32(curve), Ordering::Relaxed);
        self.action_kind.store(1, Ordering::Relaxed);
        self.command_gen.fetch_add(1, Ordering::Release);
    }

    pub fn trigger_fade_out(&self, duration_ms: u32, curve: FadeCurve) {
        self.fade_out_completed.store(false, Ordering::Release);
        self.duration_ms.store(duration_ms, Ordering::Relaxed);
        self.curve_id
            .store(Self::curve_to_u32(curve), Ordering::Relaxed);
        self.action_kind.store(2, Ordering::Relaxed);
        self.command_gen.fetch_add(1, Ordering::Release);
    }

    pub fn is_fade_out_completed(&self) -> bool {
        self.fade_out_completed.load(Ordering::Acquire)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EnvPhase {
    Unity,
    FadingIn,
    FadingOut,
    HoldZero,
}

/// 音频回调内的逐帧包络执行器（零分配、零锁）
pub struct RealtimeFadeEnvelope {
    seen_gen: u32,
    phase: EnvPhase,
    curve: FadeCurve,
    pos_frames: u32,
    total_frames: u32,
    start_gain: f32,
    current_gain: f32,
}

impl Default for RealtimeFadeEnvelope {
    fn default() -> Self {
        Self::new()
    }
}

impl RealtimeFadeEnvelope {
    pub fn new() -> Self {
        Self {
            seen_gen: 0,
            phase: EnvPhase::Unity,
            curve: FadeCurve::EqualPower,
            pos_frames: 0,
            total_frames: 0,
            start_gain: 1.0,
            current_gain: 1.0,
        }
    }

    pub fn reset_unity(&mut self) {
        self.phase = EnvPhase::Unity;
        self.current_gain = 1.0;
        self.pos_frames = 0;
    }

    pub fn process(&mut self, buf: &mut [f32], channels: usize, sample_rate: u32, ctrl: &RealtimeFadeControl) {
        let gen = ctrl.command_gen.load(Ordering::Acquire);
        if gen != self.seen_gen {
            self.seen_gen = gen;
            let kind = ctrl.action_kind.load(Ordering::Relaxed);
            let dur_ms = ctrl.duration_ms.load(Ordering::Relaxed);
            self.curve = RealtimeFadeControl::u32_to_curve(ctrl.curve_id.load(Ordering::Relaxed));
            let frames = ((dur_ms as u64 * sample_rate.max(8_000) as u64) / 1_000) as u32;
            if kind == 1 {
                if frames == 0 {
                    self.phase = EnvPhase::Unity;
                    self.current_gain = 1.0;
                } else {
                    self.phase = EnvPhase::FadingIn;
                    self.start_gain = if self.phase == EnvPhase::HoldZero {
                        0.0
                    } else {
                        self.current_gain.min(0.15)
                    };
                    self.pos_frames = 0;
                    self.total_frames = frames;
                }
            } else if kind == 2 {
                if frames == 0 {
                    self.phase = EnvPhase::HoldZero;
                    self.current_gain = 0.0;
                    ctrl.fade_out_completed.store(true, Ordering::Release);
                } else {
                    self.phase = EnvPhase::FadingOut;
                    self.start_gain = self.current_gain.max(0.0);
                    self.pos_frames = 0;
                    self.total_frames = frames;
                }
            }
        }

        let ch = channels.max(1);
        match self.phase {
            EnvPhase::Unity => {}
            EnvPhase::HoldZero => {
                buf.fill(0.0);
                self.current_gain = 0.0;
            }
            EnvPhase::FadingIn => {
                let total = self.total_frames.max(1) as f32;
                for frame in buf.chunks_exact_mut(ch) {
                    let t = (self.pos_frames as f32 / total).clamp(0.0, 1.0);
                    let g = self.start_gain + (1.0 - self.start_gain) * self.curve.fade_in_gain(t);
                    self.current_gain = g;
                    for s in frame.iter_mut() {
                        *s *= g;
                    }
                    self.pos_frames = self.pos_frames.saturating_add(1);
                    if self.pos_frames >= self.total_frames {
                        self.phase = EnvPhase::Unity;
                        self.current_gain = 1.0;
                    }
                }
            }
            EnvPhase::FadingOut => {
                let total = self.total_frames.max(1) as f32;
                for frame in buf.chunks_exact_mut(ch) {
                    if self.phase == EnvPhase::HoldZero {
                        for s in frame.iter_mut() {
                            *s = 0.0;
                        }
                        continue;
                    }
                    let t = (self.pos_frames as f32 / total).clamp(0.0, 1.0);
                    let g = self.start_gain * self.curve.fade_out_gain(t);
                    self.current_gain = g;
                    for s in frame.iter_mut() {
                        *s *= g;
                    }
                    self.pos_frames = self.pos_frames.saturating_add(1);
                    if self.pos_frames >= self.total_frames {
                        self.phase = EnvPhase::HoldZero;
                        self.current_gain = 0.0;
                        ctrl.fade_out_completed.store(true, Ordering::Release);
                    }
                }
            }
        }
    }
}

/// 将两路同规格交错 PCM 流按交叉淡化曲线在 `[offset_frames .. offset_frames + block_frames)` 区间叠加混音。
/// `out` 写入混合后的帧；返回混合后的总淡化进度帧数。
pub fn mix_crossfade_interleaved(
    outgoing: &[f32],
    incoming: &[f32],
    channels: usize,
    curve: FadeCurve,
    start_frame: u64,
    total_crossfade_frames: u64,
    out: &mut Vec<f32>,
) -> u64 {
    let ch = channels.max(1);
    let frames_a = outgoing.len() / ch;
    let frames_b = incoming.len() / ch;
    let frames = frames_a.max(frames_b);
    let total = total_crossfade_frames.max(1) as f32;

    out.clear();
    out.reserve(frames * ch);

    let mut pos = start_frame;
    for f in 0..frames {
        let t = (pos as f32 / total).clamp(0.0, 1.0);
        let g_out = curve.fade_out_gain(t);
        let g_in = curve.fade_in_gain(t);
        for c in 0..ch {
            let a = if f < frames_a { outgoing[f * ch + c] } else { 0.0 };
            let b = if f < frames_b { incoming[f * ch + c] } else { 0.0 };
            out.push(a * g_out + b * g_in);
        }
        pos = pos.saturating_add(1);
    }
    pos
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equal_power_curve_maintains_constant_unit_power_across_crossfade() {
        for step in 0..=100 {
            let t = step as f32 / 100.0;
            let gin = FadeCurve::EqualPower.fade_in_gain(t);
            let gout = FadeCurve::EqualPower.fade_out_gain(t);
            let power = gin * gin + gout * gout;
            assert!(
                (power - 1.0).abs() < 1e-5,
                "EqualPower 在 t={t} 处总功率应恒为 1.0，实际 {power}"
            );
        }
    }

    #[test]
    fn all_four_fade_curves_hit_exact_endpoints_and_are_monotonic() {
        for curve in [
            FadeCurve::Linear,
            FadeCurve::EqualPower,
            FadeCurve::Exponential,
            FadeCurve::Logarithmic,
        ] {
            assert!(curve.fade_in_gain(0.0).abs() < 1e-6);
            assert!((curve.fade_in_gain(1.0) - 1.0).abs() < 1e-6);
            assert!((curve.fade_out_gain(0.0) - 1.0).abs() < 1e-6);
            assert!(curve.fade_out_gain(1.0).abs() < 1e-6);

            let mut prev = 0.0f32;
            for i in 0..=50 {
                let v = curve.fade_in_gain(i as f32 / 50.0);
                assert!(v >= prev - 1e-6);
                prev = v;
            }
        }
    }

    #[test]
    fn crossfade_mixer_blends_two_streams_synchronously() {
        let outgoing = vec![1.0f32; 200]; // 100 stereo frames of 1.0
        let incoming = vec![0.5f32; 200]; // 100 stereo frames of 0.5
        let mut mixed = Vec::new();
        let end_pos = mix_crossfade_interleaved(
            &outgoing,
            &incoming,
            2,
            FadeCurve::Linear,
            0,
            100,
            &mut mixed,
        );
        assert_eq!(end_pos, 100);
        assert_eq!(mixed.len(), 200);
        // Frame 0: t=0 -> 1.0*1 + 0.5*0 = 1.0
        assert!((mixed[0] - 1.0).abs() < 1e-5);
        // Frame 50: t=0.5 -> 1.0*0.5 + 0.5*0.5 = 0.75
        assert!((mixed[100] - 0.75).abs() < 1e-5);
        // Last frame (99): t=0.99 -> ~0.505
        assert!((mixed[198] - 0.505).abs() < 0.01);
    }
}
