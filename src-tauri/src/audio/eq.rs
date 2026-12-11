//! 10 段均衡器：RBJ 双二阶峰值滤波器级联。
//!
//! 设计约束（与整个音频链路一致）：
//! - **音频回调里不加锁、不分配、不做 I/O**。系数由控制线程算好，
//!   通过一个「序号 + 原子 f32」的无锁发布结构交给回调读取；
//! - 回调只读一次序号，变了才刷新系数（用户拖动滑块时才会变）；
//! - 关闭（bypass）时直接跳过处理，并把滤波器状态清零一次，避免再次开启时爆音。
//!
//! 自动预衰减：某个频段提升 N dB 时，整体先乘 10^(-N/20)，
//! 保证提升后不会把 i16 输出顶到削波。UI 上会说明这一点。

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use serde::{Deserialize, Serialize};

/// 10 段中心频率（Hz），与 UI 上的滑块一一对应
pub const BANDS_HZ: [f32; BAND_COUNT] = [
    31.0, 62.0, 125.0, 250.0, 500.0, 1_000.0, 2_000.0, 4_000.0, 8_000.0, 16_000.0,
];
pub const BAND_COUNT: usize = 10;
/// 单段最大增益（dB），正负对称
pub const MAX_GAIN_DB: f32 = 12.0;
/// 每段的 Q 值：约一个八度的带宽，十个频段首尾相接
const BAND_Q: f32 = 1.41;

/// 用户可调的均衡器设置
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EqSettings {
    /// false = bypass（完全不做滤波）
    pub enabled: bool,
    /// 10 段增益（dB）
    pub gains: [f32; BAND_COUNT],
}

impl Default for EqSettings {
    fn default() -> Self {
        Self { enabled: false, gains: [0.0; BAND_COUNT] }
    }
}

impl EqSettings {
    /// 读库/收前端参数时先规整：非有限值当 0，超范围按 ±12 dB 截断
    pub fn sanitized(mut self) -> Self {
        for g in self.gains.iter_mut() {
            if !g.is_finite() {
                *g = 0.0;
            }
            *g = g.clamp(-MAX_GAIN_DB, MAX_GAIN_DB);
        }
        self
    }

    pub fn is_flat(&self) -> bool {
        self.gains.iter().all(|g| g.abs() < 0.01)
    }
}

/// 已经按采样率算好的系数：每段 [b0, b1, b2, a1, a2]（已按 a0 归一化）
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EqCoefficients {
    pub preamp: f32,
    pub bands: [[f32; 5]; BAND_COUNT],
}

/// RBJ 峰值滤波器（Audio EQ Cookbook），返回归一化后的 [b0, b1, b2, a1, a2]
pub fn peak_band(gain_db: f32, freq: f32, sample_rate: f32) -> [f32; 5] {
    if gain_db.abs() < 1e-4 || sample_rate <= 0.0 {
        return [1.0, 0.0, 0.0, 0.0, 0.0];
    }
    // 奈奎斯特以内才有效：16kHz 在 32kHz 采样率下会被夹到接近奈奎斯特
    let f = freq.min(sample_rate * 0.45);
    let a = 10f32.powf(gain_db / 40.0);
    let w0 = 2.0 * std::f32::consts::PI * f / sample_rate;
    let cos_w0 = w0.cos();
    let alpha = w0.sin() / (2.0 * BAND_Q);

    let b0 = 1.0 + alpha * a;
    let b1 = -2.0 * cos_w0;
    let b2 = 1.0 - alpha * a;
    let a0 = 1.0 + alpha / a;
    let a1 = -2.0 * cos_w0;
    let a2 = 1.0 - alpha / a;

    [b0 / a0, b1 / a0, b2 / a0, a1 / a0, a2 / a0]
}

/// 把设置换算成系数
pub fn coefficients(settings: &EqSettings, sample_rate: f32) -> EqCoefficients {
    let mut bands = [[1.0, 0.0, 0.0, 0.0, 0.0]; BAND_COUNT];
    for (i, gain) in settings.gains.iter().enumerate() {
        bands[i] = peak_band(*gain, BANDS_HZ[i], sample_rate);
    }
    let max_boost = settings.gains.iter().cloned().fold(0.0f32, f32::max).max(0.0);
    let preamp = 10f32.powf(-max_boost / 20.0);
    EqCoefficients { preamp, bands }
}

/// 回调侧读到的一份一致快照
#[derive(Clone, Copy, Debug)]
pub struct EqSnapshot {
    pub enabled: bool,
    pub preamp: f32,
    pub bands: [[f32; 5]; BAND_COUNT],
}

impl Default for EqSnapshot {
    fn default() -> Self {
        Self { enabled: false, preamp: 1.0, bands: [[1.0, 0.0, 0.0, 0.0, 0.0]; BAND_COUNT] }
    }
}

/// 无锁系数发布：写侧（命令线程）用序号做 seqlock，读侧（音频回调）只读原子量。
pub struct EqShared {
    /// 每次发布 +1：回调靠它判断"有没有变"，没变就不读系数
    generation: AtomicU32,
    /// 奇数表示正在写；读侧读到奇数或前后不一致就沿用旧系数
    seq: AtomicU32,
    enabled: AtomicBool,
    preamp: AtomicU32,
    bands: [[AtomicU32; 5]; BAND_COUNT],
}

impl Default for EqShared {
    fn default() -> Self {
        Self::new()
    }
}

impl EqShared {
    pub fn new() -> Self {
        Self {
            generation: AtomicU32::new(0),
            seq: AtomicU32::new(0),
            enabled: AtomicBool::new(false),
            preamp: AtomicU32::new(1.0f32.to_bits()),
            bands: std::array::from_fn(|_| std::array::from_fn(|_| AtomicU32::new(0))),
        }
    }

    pub fn generation(&self) -> u32 {
        self.generation.load(Ordering::Acquire)
    }

    /// 发布一组新系数（控制线程调用；不做任何等待）
    pub fn publish(&self, settings: &EqSettings, sample_rate: f32) {
        let coef = coefficients(settings, sample_rate);
        let seq = self.seq.load(Ordering::Relaxed);
        self.seq.store(seq.wrapping_add(1), Ordering::Release);
        self.enabled.store(settings.enabled, Ordering::Relaxed);
        self.preamp.store(coef.preamp.to_bits(), Ordering::Relaxed);
        for b in 0..BAND_COUNT {
            for k in 0..5 {
                self.bands[b][k].store(coef.bands[b][k].to_bits(), Ordering::Relaxed);
            }
        }
        self.seq.store(seq.wrapping_add(2), Ordering::Release);
        self.generation.fetch_add(1, Ordering::Release);
    }

    /// 读一份一致快照；写侧正在写时返回 None（调用方沿用旧值）
    pub fn load(&self) -> Option<EqSnapshot> {
        let before = self.seq.load(Ordering::Acquire);
        if before & 1 == 1 {
            return None;
        }
        let snapshot = EqSnapshot {
            enabled: self.enabled.load(Ordering::Relaxed),
            preamp: f32::from_bits(self.preamp.load(Ordering::Relaxed)),
            bands: std::array::from_fn(|b| {
                std::array::from_fn(|k| f32::from_bits(self.bands[b][k].load(Ordering::Relaxed)))
            }),
        };
        if self.seq.load(Ordering::Acquire) == before {
            Some(snapshot)
        } else {
            None
        }
    }
}

/// 回调内的滤波器状态：每声道每段一组 [x1, x2, y1, y2]
pub struct EqProcessor {
    channels: usize,
    state: Vec<[f32; 4]>,
    snapshot: EqSnapshot,
    seen_generation: u32,
    /// 上一帧是否在处理（关闭时清一次状态，避免重新开启爆音）
    active: bool,
}

impl EqProcessor {
    pub fn new(channels: usize) -> Self {
        let channels = channels.max(1);
        Self {
            channels,
            state: vec![[0.0; 4]; channels * BAND_COUNT],
            snapshot: EqSnapshot::default(),
            seen_generation: 0,
            active: false,
        }
    }

    /// 就地处理一块交织样本。零分配、零加锁。
    pub fn process(&mut self, buf: &mut [f32], shared: &EqShared) {
        let generation = shared.generation();
        if generation != self.seen_generation {
            if let Some(snapshot) = shared.load() {
                self.snapshot = snapshot;
                self.seen_generation = generation;
            }
        }
        if !self.snapshot.enabled {
            if self.active {
                for s in self.state.iter_mut() {
                    *s = [0.0; 4];
                }
                self.active = false;
            }
            return;
        }
        self.active = true;

        let preamp = self.snapshot.preamp;
        let bands = &self.snapshot.bands;
        let channels = self.channels;
        for frame in buf.chunks_mut(channels) {
            for (c, sample) in frame.iter_mut().enumerate() {
                let mut x = *sample * preamp;
                for b in 0..BAND_COUNT {
                    let coef = &bands[b];
                    let st = &mut self.state[c * BAND_COUNT + b];
                    let y = coef[0] * x + coef[1] * st[0] + coef[2] * st[1] - coef[3] * st[2]
                        - coef[4] * st[3];
                    st[1] = st[0];
                    st[0] = x;
                    st[3] = st[2];
                    st[2] = y;
                    x = y;
                }
                // 输出保护：预衰减后正常不会越界，这里兜住极端叠加
                *sample = x.clamp(-1.0, 1.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 48_000.0;

    /// 把一段正弦喂进单个双二阶，返回稳态后的峰值幅度
    fn filter_sine(coef: [f32; 5], freq: f32, amp: f32) -> f32 {
        let mut st = [0.0f32; 4];
        let mut peak = 0.0f32;
        let total = 48_000;
        for i in 0..total {
            let x = amp * (2.0 * std::f32::consts::PI * freq * i as f32 / SR).sin();
            let y = coef[0] * x + coef[1] * st[0] + coef[2] * st[1] - coef[3] * st[2] - coef[4] * st[3];
            st[1] = st[0];
            st[0] = x;
            st[3] = st[2];
            st[2] = y;
            // 丢掉前 1/4 的瞬态
            if i > total / 4 && y.abs() > peak {
                peak = y.abs();
            }
        }
        peak
    }

    #[test]
    fn peak_filter_boosts_center_frequency() {
        let coef = peak_band(6.0, 1_000.0, SR);
        let ratio = filter_sine(coef, 1_000.0, 0.1) / 0.1;
        // +6 dB ≈ 1.995 倍
        assert!((ratio - 1.995).abs() < 0.1, "1kHz 处应约 +6dB，实测 {ratio}");
    }

    #[test]
    fn peak_filter_cuts_center_frequency() {
        let coef = peak_band(-6.0, 1_000.0, SR);
        let ratio = filter_sine(coef, 1_000.0, 0.1) / 0.1;
        assert!((ratio - 0.501).abs() < 0.05, "1kHz 处应约 -6dB，实测 {ratio}");
    }

    #[test]
    fn far_frequency_is_mostly_untouched() {
        // 1kHz +6dB 不应该明显影响 50Hz
        let coef = peak_band(6.0, 1_000.0, SR);
        let ratio = filter_sine(coef, 50.0, 0.1) / 0.1;
        assert!(ratio > 0.93 && ratio < 1.07, "远离中心频率时增益应接近 1，实测 {ratio}");
    }

    #[test]
    fn flat_settings_are_identity_and_preamp_is_one() {
        let settings = EqSettings { enabled: true, gains: [0.0; BAND_COUNT] };
        let coef = coefficients(&settings, SR);
        assert!((coef.preamp - 1.0).abs() < 1e-6, "无提升时不应预衰减");
        for band in coef.bands.iter() {
            assert_eq!(band, &[1.0, 0.0, 0.0, 0.0, 0.0]);
        }
    }

    #[test]
    fn preamp_follows_max_boost() {
        let mut gains = [0.0; BAND_COUNT];
        gains[2] = 12.0;
        let settings = EqSettings { enabled: true, gains };
        let coef = coefficients(&settings, SR);
        let expected = 10f32.powf(-12.0 / 20.0);
        assert!((coef.preamp - expected).abs() < 1e-5, "12dB 提升应预衰减 12dB");
    }

    #[test]
    fn sanitize_clamps_and_drops_nan() {
        let mut gains = [0.0; BAND_COUNT];
        gains[0] = 40.0;
        gains[1] = -40.0;
        gains[2] = f32::NAN;
        let s = EqSettings { enabled: true, gains }.sanitized();
        assert_eq!(s.gains[0], MAX_GAIN_DB);
        assert_eq!(s.gains[1], -MAX_GAIN_DB);
        assert_eq!(s.gains[2], 0.0);
    }

    #[test]
    fn bypass_leaves_samples_untouched() {
        let shared = EqShared::new();
        shared.publish(&EqSettings::default(), SR); // enabled = false
        let mut p = EqProcessor::new(2);
        let input: Vec<f32> = (0..64).map(|i| (i as f32 / 64.0) - 0.5).collect();
        let mut buf = input.clone();
        p.process(&mut buf, &shared);
        assert_eq!(buf, input, "bypass 时不应改动任何样本");
    }

    #[test]
    fn enabled_boost_changes_signal() {
        let shared = EqShared::new();
        let mut gains = [0.0; BAND_COUNT];
        gains[5] = 9.0; // 1kHz
        shared.publish(&EqSettings { enabled: true, gains }, SR);
        let mut p = EqProcessor::new(2);
        // 立体声交织的 1kHz 正弦
        let mut buf = vec![0.0f32; 4096];
        for i in 0..2048 {
            let v = 0.1 * (2.0 * std::f32::consts::PI * 1_000.0 * i as f32 / SR).sin();
            buf[i * 2] = v;
            buf[i * 2 + 1] = v;
        }
        let before = buf.clone();
        p.process(&mut buf, &shared);
        let changed = buf.iter().zip(before.iter()).any(|(a, b)| (a - b).abs() > 1e-4);
        assert!(changed, "开启并提升 9dB 后信号应发生变化");
        assert!(buf.iter().all(|s| s.abs() <= 1.0), "输出不应越界");
    }

    #[test]
    fn shared_roundtrip_and_generation() {
        let shared = EqShared::new();
        let mut gains = [0.0; BAND_COUNT];
        gains[1] = 3.0;
        let settings = EqSettings { enabled: true, gains };
        shared.publish(&settings, SR);

        let g1 = shared.generation();
        let snap = shared.load().expect("发布完成后应能读到一致快照");
        assert!(snap.enabled);
        assert!((snap.preamp - 10f32.powf(-3.0 / 20.0)).abs() < 1e-5);
        assert_eq!(snap.bands[1], peak_band(3.0, BANDS_HZ[1], SR));

        shared.publish(&EqSettings::default(), SR);
        assert_ne!(shared.generation(), g1, "再次发布应推进代号");
        assert!(!shared.load().unwrap().enabled);
    }
}
