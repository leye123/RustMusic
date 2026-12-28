//! 多段参数与图形均衡器（5 / 10 / 15 / 31 / 自定义至 32 段）。
//!
//! 核心特性：
//! - **真实 RBJ Audio EQ Cookbook 双二阶（Biquad）数字滤波器**：
//!   支持 `Peaking`（峰值/钟形）、`LowShelf`（低架）、`HighShelf`（高架）、
//!   `LowPass`（二阶巴特沃斯/可变 Q 低通）、`HighPass`（高通）、`Notch`（陷波）6 类滤波器。
//! - **独立立体声通道控制**：每个频段可作用在 `Stereo`（双声道联动）、`Left`（仅左）或 `Right`（仅右）。
//! - **真复频域传递函数响应计算**：按 $z = e^{j 2\pi f / f_s}$ 对所有级联双二阶传递函数求复数乘积，
//!   输出对数频率轴（20 Hz – 20 kHz）上的真实幅频响应曲线（dB），绝非简单控制点连线。
//! - **自动增益补偿（Auto Gain Compensation）**：基于实算幅频响应的全局峰值自动施加预衰减，防止多段叠加削波。
//! - **硬实时安全与无爆音平滑**：系数以 `f64` 精度在控制线程计算，通过无锁 Seqlock（`EqShared`）发布；
//!   音频回调采用数值更稳定的转置直接 II 型（TDF-II）结构，并在系数更新时按 128 帧平滑线性过渡，
//!   零分配、零锁竞争、零阶跃爆音。

use std::f64::consts::PI;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use serde::{Deserialize, Serialize};

use super::dsp::{AudioStreamFormat, DspProcessor};

/// 传统 10 段中心频率（Hz），保留常量供旧接口与兼容层直接使用
pub const BAND_COUNT: usize = 10;
pub const BANDS_HZ: [f32; BAND_COUNT] = [
    31.0, 62.0, 125.0, 250.0, 500.0, 1_000.0, 2_000.0, 4_000.0, 8_000.0, 16_000.0,
];
/// 实时无锁槽位支持的最高频段数（覆盖 31 段图形 EQ 及 32 段自定义参数 EQ）
pub const MAX_EQ_BANDS: usize = 32;
/// 单段最大增益范围（±18 dB；兼容旧 ±12 dB 配置）
pub const MAX_GAIN_DB: f32 = 18.0;

pub const BANDS_5_HZ: [f32; 5] = [60.0, 230.0, 910.0, 3_600.0, 14_000.0];
pub const BANDS_15_HZ: [f32; 15] = [
    25.0, 40.0, 63.0, 100.0, 160.0, 250.0, 400.0, 630.0, 1_000.0, 1_600.0, 2_500.0, 4_000.0,
    6_300.0, 10_000.0, 16_000.0,
];
pub const BANDS_31_HZ: [f32; 31] = [
    20.0, 25.0, 31.5, 40.0, 50.0, 63.0, 80.0, 100.0, 125.0, 160.0, 200.0, 250.0, 315.0, 400.0,
    500.0, 630.0, 800.0, 1_000.0, 1_250.0, 1_600.0, 2_000.0, 2_500.0, 3_150.0, 4_000.0, 5_000.0,
    6_300.0, 8_000.0, 10_000.0, 12_500.0, 16_000.0, 20_000.0,
];

/// 滤波器类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EqFilterType {
    #[default]
    Peaking,
    LowShelf,
    HighShelf,
    LowPass,
    HighPass,
    Notch,
}

/// 频段声道作用目标（支持双声道联动或 L/R 独立均衡）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EqBandChannel {
    #[default]
    Stereo,
    Left,
    Right,
}

impl EqBandChannel {
    #[inline]
    pub const fn to_mask(self) -> u32 {
        match self {
            Self::Stereo => 0b11,
            Self::Left => 0b01,
            Self::Right => 0b10,
        }
    }

    #[inline]
    pub const fn applies_to(self, ch_idx: usize) -> bool {
        match self {
            Self::Stereo => true,
            Self::Left => ch_idx == 0,
            Self::Right => ch_idx == 1,
        }
    }
}

/// 均衡器拓扑模式
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EqMode {
    Graphic5,
    #[default]
    Graphic10,
    Graphic15,
    Graphic31,
    Parametric,
}

impl EqMode {
    pub fn default_frequencies(self) -> &'static [f32] {
        match self {
            Self::Graphic5 => &BANDS_5_HZ,
            Self::Graphic10 | Self::Parametric => &BANDS_HZ,
            Self::Graphic15 => &BANDS_15_HZ,
            Self::Graphic31 => &BANDS_31_HZ,
        }
    }

    pub fn default_q(self) -> f32 {
        match self {
            Self::Graphic5 => 0.90,
            Self::Graphic10 => 1.41,
            Self::Graphic15 => 2.15,
            Self::Graphic31 => 4.31,
            Self::Parametric => 1.20,
        }
    }
}

/// 单个均衡频段完整参数
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EqBand {
    pub freq: f32,
    pub gain: f32,
    #[serde(default = "default_q_val")]
    pub q: f32,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub filter_type: EqFilterType,
    #[serde(default)]
    pub channel: EqBandChannel,
}

const fn default_q_val() -> f32 {
    1.41
}

const fn default_true() -> bool {
    true
}

impl EqBand {
    pub fn new_peaking(freq: f32, gain: f32, q: f32) -> Self {
        Self {
            freq,
            gain,
            q,
            enabled: true,
            filter_type: EqFilterType::Peaking,
            channel: EqBandChannel::Stereo,
        }
    }

    pub fn sanitized(mut self) -> Self {
        if !self.freq.is_finite() {
            self.freq = 1_000.0;
        }
        self.freq = self.freq.clamp(16.0, 22_000.0);
        if !self.gain.is_finite() {
            self.gain = 0.0;
        }
        self.gain = self.gain.clamp(-MAX_GAIN_DB, MAX_GAIN_DB);
        if !self.q.is_finite() {
            self.q = 1.0;
        }
        self.q = self.q.clamp(0.1, 18.0);
        self
    }
}

/// 用户可调均衡器完整配置（完全向后兼容旧版 `{ enabled, gains: [f32; 10] }` JSON）
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EqSettings {
    pub enabled: bool,
    #[serde(default)]
    pub mode: EqMode,
    /// 自动增益补偿（按实际合成频响曲线峰值做防削波预衰减，默认开启）
    #[serde(default = "default_true")]
    pub auto_gain: bool,
    /// 手动前置增益微调（dB，-12..=+12）
    #[serde(default)]
    pub preamp_db: f32,
    /// 传统 10 段增益镜像字段（向后兼容旧数据库配置与简易滑块读取）
    #[serde(default)]
    pub gains: Vec<f32>,
    /// 多段完整参数列表（1..=32 段）
    #[serde(default)]
    pub bands: Vec<EqBand>,
}

impl Default for EqSettings {
    fn default() -> Self {
        Self::from_mode(EqMode::Graphic10, false)
    }
}

impl EqSettings {
    pub fn from_mode(mode: EqMode, enabled: bool) -> Self {
        let q = mode.default_q();
        let freqs = mode.default_frequencies();
        let bands: Vec<EqBand> = freqs
            .iter()
            .enumerate()
            .map(|(idx, &f)| {
                let filter_type = if mode == EqMode::Parametric && idx == 0 {
                    EqFilterType::LowShelf
                } else if mode == EqMode::Parametric && idx + 1 == freqs.len() {
                    EqFilterType::HighShelf
                } else {
                    EqFilterType::Peaking
                };
                EqBand {
                    freq: f,
                    gain: 0.0,
                    q: if matches!(filter_type, EqFilterType::LowShelf | EqFilterType::HighShelf) {
                        0.707
                    } else {
                        q
                    },
                    enabled: true,
                    filter_type,
                    channel: EqBandChannel::Stereo,
                }
            })
            .collect();
        let gains = Self::derive_legacy_gains(&bands);
        Self {
            enabled,
            mode,
            auto_gain: true,
            preamp_db: 0.0,
            gains,
            bands,
        }
    }

    /// 由旧版 10 段增益快速构造
    pub fn from_ten_band_gains(enabled: bool, gains: [f32; BAND_COUNT]) -> Self {
        let bands: Vec<EqBand> = BANDS_HZ
            .iter()
            .zip(gains.iter())
            .map(|(&f, &g)| EqBand::new_peaking(f, g, 1.41))
            .collect();
        Self {
            enabled,
            mode: EqMode::Graphic10,
            auto_gain: true,
            preamp_db: 0.0,
            gains: gains.to_vec(),
            bands,
        }
    }

    fn derive_legacy_gains(bands: &[EqBand]) -> Vec<f32> {
        if bands.len() == BAND_COUNT {
            bands.iter().map(|b| if b.enabled { b.gain } else { 0.0 }).collect()
        } else {
            // 非 10 段模式下，按最近中心频率投影一份 10 段只读摘要供旧接口安全读取
            BANDS_HZ
                .iter()
                .map(|&target_f| {
                    bands
                        .iter()
                        .filter(|b| b.enabled)
                        .min_by(|a, b| {
                            let da = (a.freq / target_f).ln().abs();
                            let db = (b.freq / target_f).ln().abs();
                            da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
                        })
                        .map(|b| b.gain)
                        .unwrap_or(0.0)
                })
                .collect()
        }
    }

    /// 规整与向后兼容自愈：
    /// - 若旧库 JSON 只有 `gains` 而 `bands` 为空，自动升格为 10 段 `bands`；
    /// - 若调用方只改了 10 段 `gains`（如旧单测或快捷预设），自动同步回 `bands`。
    pub fn sanitized(mut self) -> Self {
        if !self.preamp_db.is_finite() {
            self.preamp_db = 0.0;
        }
        self.preamp_db = self.preamp_db.clamp(-12.0, 12.0);

        for g in self.gains.iter_mut() {
            if !g.is_finite() {
                *g = 0.0;
            }
            *g = g.clamp(-MAX_GAIN_DB, MAX_GAIN_DB);
        }

        if self.bands.is_empty() {
            if !self.gains.is_empty() {
                self.mode = EqMode::Graphic10;
                self.bands = BANDS_HZ
                    .iter()
                    .enumerate()
                    .map(|(i, &f)| {
                        let g = self.gains.get(i).copied().unwrap_or(0.0);
                        EqBand::new_peaking(f, g, 1.41)
                    })
                    .collect();
            } else {
                let fresh = Self::from_mode(self.mode, self.enabled);
                self.bands = fresh.bands;
            }
        } else {
            self.bands.truncate(MAX_EQ_BANDS);
            self.bands = self.bands.into_iter().map(EqBand::sanitized).collect();
            // 若处于 Graphic10 且 gains 有 10 项但 bands 全 0（旧调用方直接构造了 EqSettings { enabled, gains, ..Default }）
            if self.mode == EqMode::Graphic10
                && self.bands.len() == BAND_COUNT
                && self.gains.len() == BAND_COUNT
                && self.bands.iter().all(|b| b.gain.abs() < 1e-5)
                && self.gains.iter().any(|g| g.abs() >= 1e-5)
            {
                for (b, &g) in self.bands.iter_mut().zip(self.gains.iter()) {
                    b.gain = g;
                }
            }
        }

        self.gains = Self::derive_legacy_gains(&self.bands);
        self
    }

    pub fn is_flat(&self) -> bool {
        self.preamp_db.abs() < 0.01
            && self.bands.iter().all(|b| {
                !b.enabled
                    || (matches!(
                        b.filter_type,
                        EqFilterType::Peaking | EqFilterType::LowShelf | EqFilterType::HighShelf
                    ) && b.gain.abs() < 0.01)
            })
    }
}

/// 精确计算任意类型 RBJ Audio EQ Cookbook 双二阶系数 `[b0, b1, b2, a1, a2]`（`a0` 已归一化为 1）。
pub fn biquad_band_coeffs(band: &EqBand, sample_rate: f32) -> [f32; 5] {
    if !band.enabled || sample_rate <= 100.0 {
        return [1.0, 0.0, 0.0, 0.0, 0.0];
    }
    let sr = sample_rate as f64;
    let f = (band.freq as f64).clamp(10.0, sr * 0.475);
    let q = (band.q as f64).clamp(0.1, 18.0);
    let gain_db = (band.gain as f64).clamp(-MAX_GAIN_DB as f64, MAX_GAIN_DB as f64);

    if matches!(
        band.filter_type,
        EqFilterType::Peaking | EqFilterType::LowShelf | EqFilterType::HighShelf
    ) && gain_db.abs() < 1e-4
    {
        return [1.0, 0.0, 0.0, 0.0, 0.0];
    }

    let w0 = 2.0 * PI * f / sr;
    let cos_w0 = w0.cos();
    let sin_w0 = w0.sin();
    let alpha = sin_w0 / (2.0 * q);
    let a = 10.0_f64.powf(gain_db / 40.0);

    let (b0, b1, b2, a0, a1, a2) = match band.filter_type {
        EqFilterType::Peaking => (
            1.0 + alpha * a,
            -2.0 * cos_w0,
            1.0 - alpha * a,
            1.0 + alpha / a,
            -2.0 * cos_w0,
            1.0 - alpha / a,
        ),
        EqFilterType::LowShelf => {
            let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
            (
                a * ((a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha),
                2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0),
                a * ((a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha),
                (a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha,
                -2.0 * ((a - 1.0) + (a + 1.0) * cos_w0),
                (a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha,
            )
        }
        EqFilterType::HighShelf => {
            let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
            (
                a * ((a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0),
                a * ((a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha),
                (a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha,
                2.0 * ((a - 1.0) - (a + 1.0) * cos_w0),
                (a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha,
            )
        }
        EqFilterType::LowPass => (
            (1.0 - cos_w0) * 0.5,
            1.0 - cos_w0,
            (1.0 - cos_w0) * 0.5,
            1.0 + alpha,
            -2.0 * cos_w0,
            1.0 - alpha,
        ),
        EqFilterType::HighPass => (
            (1.0 + cos_w0) * 0.5,
            -(1.0 + cos_w0),
            (1.0 + cos_w0) * 0.5,
            1.0 + alpha,
            -2.0 * cos_w0,
            1.0 - alpha,
        ),
        EqFilterType::Notch => (
            1.0,
            -2.0 * cos_w0,
            1.0,
            1.0 + alpha,
            -2.0 * cos_w0,
            1.0 - alpha,
        ),
    };

    if a0.abs() < 1e-12 {
        return [1.0, 0.0, 0.0, 0.0, 0.0];
    }
    [
        (b0 / a0) as f32,
        (b1 / a0) as f32,
        (b2 / a0) as f32,
        (a1 / a0) as f32,
        (a2 / a0) as f32,
    ]
}

/// 兼容旧单测与 10 段峰值计算函数
pub fn peak_band(gain_db: f32, freq: f32, sample_rate: f32) -> [f32; 5] {
    biquad_band_coeffs(&EqBand::new_peaking(freq, gain_db, 1.41), sample_rate)
}

/// 计算单节双二阶在角频率 $\omega = 2\pi f / f_s$ 处的功率增益 $|H(e^{j\omega})|^2$
#[inline]
fn biquad_mag_sq(c: &[f32; 5], cos_w: f64, sin_w: f64, cos_2w: f64, sin_2w: f64) -> f64 {
    let b0 = c[0] as f64;
    let b1 = c[1] as f64;
    let b2 = c[2] as f64;
    let a1 = c[3] as f64;
    let a2 = c[4] as f64;

    let num_re = b0 + b1 * cos_w + b2 * cos_2w;
    let num_im = -b1 * sin_w - b2 * sin_2w;
    let den_re = 1.0 + a1 * cos_w + a2 * cos_2w;
    let den_im = -a1 * sin_w - a2 * sin_2w;

    let num_sq = num_re * num_re + num_im * num_im;
    let den_sq = (den_re * den_re + den_im * den_im).max(1e-18);
    num_sq / den_sq
}

/// 已按采样率编译好的完整多段系数集
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EqCoefficients {
    pub preamp: f32,
    pub auto_preamp_db: f32,
    pub band_count: usize,
    pub bands: [[f32; 5]; MAX_EQ_BANDS],
    pub channel_masks: [u32; MAX_EQ_BANDS],
}

/// 真实频率响应曲线数据（前端绘制对数坐标 EQ 响应曲线直接消费，绝非假连线）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EqFrequencyResponse {
    pub sample_rate: u32,
    pub preamp_db: f32,
    pub auto_compensation_db: f32,
    pub freqs_hz: Vec<f32>,
    pub left_db: Vec<f32>,
    pub right_db: Vec<f32>,
}

/// 将 `EqSettings` 换算为级联双二阶系数及自动防削波预衰减
pub fn coefficients(settings: &EqSettings, sample_rate: f32) -> EqCoefficients {
    let clean = settings.clone().sanitized();
    let mut bands = [[1.0f32, 0.0, 0.0, 0.0, 0.0]; MAX_EQ_BANDS];
    let mut masks = [0b11u32; MAX_EQ_BANDS];
    let count = clean.bands.len().min(MAX_EQ_BANDS);

    for i in 0..count {
        bands[i] = biquad_band_coeffs(&clean.bands[i], sample_rate);
        masks[i] = clean.bands[i].channel.to_mask();
    }

    // 计算自动增益补偿：扫描对数频率网格求真实合成响应的最高增益，确保叠加频段也不削波
    let sr = sample_rate.max(8_000.0) as f64;
    let mut auto_comp_db = 0.0f32;
    if clean.auto_gain && count > 0 {
        let f_min = 20.0_f64;
        let f_max = (sr * 0.46).clamp(100.0, 20_000.0);
        let steps = 96usize;
        let ratio = (f_max / f_min).powf(1.0 / (steps - 1) as f64);
        let mut max_mag_sq = 1.0_f64;
        for s in 0..steps {
            let f = f_min * ratio.powi(s as i32);
            let w = 2.0 * PI * f / sr;
            let (sin_w, cos_w) = w.sin_cos();
            let (sin_2w, cos_2w) = (2.0 * w).sin_cos();
            let mut mag_l = 1.0_f64;
            let mut mag_r = 1.0_f64;
            for i in 0..count {
                let m = biquad_mag_sq(&bands[i], cos_w, sin_w, cos_2w, sin_2w);
                if masks[i] & 0b01 != 0 {
                    mag_l *= m;
                }
                if masks[i] & 0b10 != 0 {
                    mag_r *= m;
                }
            }
            max_mag_sq = max_mag_sq.max(mag_l).max(mag_r);
        }
        // 也兼容单段理论峰值下界（避免网格点恰好漏过极高 Q 尖峰）
        let max_single_boost = clean
            .bands
            .iter()
            .filter(|b| {
                b.enabled
                    && matches!(
                        b.filter_type,
                        EqFilterType::Peaking | EqFilterType::LowShelf | EqFilterType::HighShelf
                    )
            })
            .map(|b| b.gain)
            .fold(0.0f32, f32::max);
        let scanned_boost_db = (10.0 * max_mag_sq.log10()) as f32;
        let peak_boost_db = scanned_boost_db.max(max_single_boost).max(0.0);
        auto_comp_db = -peak_boost_db;
    }

    let total_preamp_db = (clean.preamp_db + auto_comp_db).clamp(-30.0, 18.0);
    let preamp = 10.0_f32.powf(total_preamp_db / 20.0);

    EqCoefficients {
        preamp,
        auto_preamp_db: auto_comp_db,
        band_count: count,
        bands,
        channel_masks: masks,
    }
}

/// 计算对数频率网格上的真实双声道数字滤波器频率响应曲线（dB）
pub fn compute_frequency_response(
    settings: &EqSettings,
    sample_rate: u32,
    num_points: usize,
) -> EqFrequencyResponse {
    let sr = sample_rate.max(8_000) as f32;
    let points = num_points.clamp(32, 512);
    let coef = coefficients(settings, sr);
    let preamp_total_db = 20.0 * coef.preamp.max(1e-6).log10();

    let f_min = 20.0_f64;
    let f_max = 20_000.0_f64;
    let nyquist_guard = (sr as f64 * 0.495).max(f_min + 1.0);
    let ratio = (f_max / f_min).powf(1.0 / (points - 1) as f64);

    let mut freqs_hz = Vec::with_capacity(points);
    let mut left_db = Vec::with_capacity(points);
    let mut right_db = Vec::with_capacity(points);

    for i in 0..points {
        let f = f_min * ratio.powi(i as i32);
        freqs_hz.push(f as f32);
        let eval_f = f.min(nyquist_guard);
        let w = 2.0 * PI * eval_f / sr as f64;
        let (sin_w, cos_w) = w.sin_cos();
        let (sin_2w, cos_2w) = (2.0 * w).sin_cos();

        let mut mag_sq_l = 1.0_f64;
        let mut mag_sq_r = 1.0_f64;
        for b in 0..coef.band_count {
            let m = biquad_mag_sq(&coef.bands[b], cos_w, sin_w, cos_2w, sin_2w);
            if coef.channel_masks[b] & 0b01 != 0 {
                mag_sq_l *= m;
            }
            if coef.channel_masks[b] & 0b10 != 0 {
                mag_sq_r *= m;
            }
        }
        let db_l = (10.0 * mag_sq_l.max(1e-12).log10()) as f32 + preamp_total_db;
        let db_r = (10.0 * mag_sq_r.max(1e-12).log10()) as f32 + preamp_total_db;
        left_db.push(db_l.clamp(-48.0, 36.0));
        right_db.push(db_r.clamp(-48.0, 36.0));
    }

    EqFrequencyResponse {
        sample_rate: sr as u32,
        preamp_db: preamp_total_db,
        auto_compensation_db: coef.auto_preamp_db,
        freqs_hz,
        left_db,
        right_db,
    }
}

/// 回调侧读取的一致快照
#[derive(Clone, Copy, Debug)]
pub struct EqSnapshot {
    pub enabled: bool,
    pub preamp: f32,
    pub band_count: usize,
    pub bands: [[f32; 5]; MAX_EQ_BANDS],
    pub channel_masks: [u32; MAX_EQ_BANDS],
}

impl Default for EqSnapshot {
    fn default() -> Self {
        Self {
            enabled: false,
            preamp: 1.0,
            band_count: BAND_COUNT,
            bands: [[1.0, 0.0, 0.0, 0.0, 0.0]; MAX_EQ_BANDS],
            channel_masks: [0b11; MAX_EQ_BANDS],
        }
    }
}

/// 无锁系数发布：控制线程通过 Seqlock 发布至多 32 段系数，音频回调纯原子加载。
pub struct EqShared {
    generation: AtomicU32,
    seq: AtomicU32,
    enabled: AtomicBool,
    preamp: AtomicU32,
    band_count: AtomicU32,
    bands: [[AtomicU32; 5]; MAX_EQ_BANDS],
    channel_masks: [AtomicU32; MAX_EQ_BANDS],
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
            band_count: AtomicU32::new(BAND_COUNT as u32),
            bands: std::array::from_fn(|_| {
                [
                    AtomicU32::new(1.0f32.to_bits()),
                    AtomicU32::new(0),
                    AtomicU32::new(0),
                    AtomicU32::new(0),
                    AtomicU32::new(0),
                ]
            }),
            channel_masks: std::array::from_fn(|_| AtomicU32::new(0b11)),
        }
    }

    pub fn generation(&self) -> u32 {
        self.generation.load(Ordering::Acquire)
    }

    pub fn publish(&self, settings: &EqSettings, sample_rate: f32) {
        let coef = coefficients(settings, sample_rate);
        let seq = self.seq.load(Ordering::Relaxed);
        self.seq.store(seq.wrapping_add(1), Ordering::Release);
        self.enabled.store(settings.enabled, Ordering::Relaxed);
        self.preamp.store(coef.preamp.to_bits(), Ordering::Relaxed);
        self.band_count
            .store(coef.band_count as u32, Ordering::Relaxed);
        for b in 0..MAX_EQ_BANDS {
            self.channel_masks[b].store(coef.channel_masks[b], Ordering::Relaxed);
            for k in 0..5 {
                self.bands[b][k].store(coef.bands[b][k].to_bits(), Ordering::Relaxed);
            }
        }
        self.seq.store(seq.wrapping_add(2), Ordering::Release);
        self.generation.fetch_add(1, Ordering::Release);
    }

    pub fn load(&self) -> Option<EqSnapshot> {
        let before = self.seq.load(Ordering::Acquire);
        if before & 1 == 1 {
            return None;
        }
        let snapshot = EqSnapshot {
            enabled: self.enabled.load(Ordering::Relaxed),
            preamp: f32::from_bits(self.preamp.load(Ordering::Relaxed)),
            band_count: (self.band_count.load(Ordering::Relaxed) as usize).min(MAX_EQ_BANDS),
            bands: std::array::from_fn(|b| {
                std::array::from_fn(|k| f32::from_bits(self.bands[b][k].load(Ordering::Relaxed)))
            }),
            channel_masks: std::array::from_fn(|b| {
                self.channel_masks[b].load(Ordering::Relaxed)
            }),
        };
        if self.seq.load(Ordering::Acquire) == before {
            Some(snapshot)
        } else {
            None
        }
    }
}

const MAX_CHANNELS: usize = 8;
const RAMP_FRAMES: u32 = 128;

/// 实时多声道双二阶处理器（支持立体声及最高 8 声道，TDF-II 结构 + 128 帧系数平滑插值）。
pub struct EqProcessor {
    channels: usize,
    /// `[channel * MAX_EQ_BANDS + band] -> [s1, s2]`（TDF-II 状态，比 DF-I 少一半状态且变参无爆音）
    state: Vec<[f32; 2]>,
    current: EqSnapshot,
    previous: EqSnapshot,
    ramp_remaining: u32,
    seen_generation: u32,
    active: bool,
}

impl EqProcessor {
    pub fn new(channels: usize) -> Self {
        let channels = channels.clamp(1, MAX_CHANNELS);
        Self {
            channels,
            state: vec![[0.0; 2]; MAX_CHANNELS * MAX_EQ_BANDS],
            current: EqSnapshot::default(),
            previous: EqSnapshot::default(),
            ramp_remaining: 0,
            seen_generation: 0,
            active: false,
        }
    }

    pub fn reset_state(&mut self) {
        for s in self.state.iter_mut() {
            *s = [0.0; 2];
        }
        self.ramp_remaining = 0;
    }

    /// 就地处理一块交错 PCM 样本（零内存分配、零加锁）。
    pub fn process(&mut self, buf: &mut [f32], shared: &EqShared) {
        self.process_with_channels(buf, self.channels, shared);
    }

    pub fn process_with_channels(&mut self, buf: &mut [f32], channels: usize, shared: &EqShared) {
        let ch = channels.clamp(1, MAX_CHANNELS);
        self.channels = ch;

        let generation = shared.generation();
        if generation != self.seen_generation {
            if let Some(snapshot) = shared.load() {
                if self.active && snapshot.enabled {
                    self.previous = self.current;
                    self.ramp_remaining = RAMP_FRAMES;
                } else {
                    self.previous = snapshot;
                    self.ramp_remaining = 0;
                }
                self.current = snapshot;
                self.seen_generation = generation;
            }
        }

        if !self.current.enabled {
            if self.active {
                self.reset_state();
                self.active = false;
            }
            return;
        }
        self.active = true;

        let band_count = self
            .current
            .band_count
            .max(if self.ramp_remaining > 0 {
                self.previous.band_count
            } else {
                0
            })
            .min(MAX_EQ_BANDS);

        for frame in buf.chunks_exact_mut(ch) {
            let t = if self.ramp_remaining > 0 {
                let alpha = 1.0 - (self.ramp_remaining as f32 / RAMP_FRAMES as f32);
                self.ramp_remaining -= 1;
                Some(alpha)
            } else {
                None
            };

            let preamp = match t {
                Some(a) => self.previous.preamp + (self.current.preamp - self.previous.preamp) * a,
                None => self.current.preamp,
            };

            for (c, sample) in frame.iter_mut().enumerate() {
                let ch_bit = if c == 0 {
                    0b01
                } else if c == 1 {
                    0b10
                } else {
                    0b11
                };
                let mut x = *sample * preamp;
                let base = c * MAX_EQ_BANDS;

                for b in 0..band_count {
                    if self.current.channel_masks[b] & ch_bit == 0 {
                        continue;
                    }
                    let c_now = &self.current.bands[b];
                    let coef = match t {
                        Some(a) => {
                            let c_old = &self.previous.bands[b];
                            [
                                c_old[0] + (c_now[0] - c_old[0]) * a,
                                c_old[1] + (c_now[1] - c_old[1]) * a,
                                c_old[2] + (c_now[2] - c_old[2]) * a,
                                c_old[3] + (c_now[3] - c_old[3]) * a,
                                c_old[4] + (c_now[4] - c_old[4]) * a,
                            ]
                        }
                        None => *c_now,
                    };
                    let st = &mut self.state[base + b];
                    let y = coef[0] * x + st[0];
                    st[0] = coef[1] * x - coef[3] * y + st[1];
                    st[1] = coef[2] * x - coef[4] * y;
                    x = y;
                }
                *sample = x;
            }
        }
    }
}

/// 接入统一 `DspProcessor` 接口的包装器
pub struct EqDspStage {
    shared: std::sync::Arc<EqShared>,
    processor: EqProcessor,
}

impl EqDspStage {
    pub fn new(shared: std::sync::Arc<EqShared>, channels: usize) -> Self {
        Self {
            shared,
            processor: EqProcessor::new(channels),
        }
    }
}

impl DspProcessor for EqDspStage {
    fn id(&self) -> &'static str {
        "equalizer"
    }

    fn prepare(&mut self, format: AudioStreamFormat) {
        self.processor.channels = format.channels.clamp(1, MAX_CHANNELS);
        self.processor.reset_state();
    }

    fn process(&mut self, buffer: &mut [f32], format: AudioStreamFormat) {
        self.processor
            .process_with_channels(buffer, format.channels, &self.shared);
    }

    fn reset(&mut self) {
        self.processor.reset_state();
    }

    fn is_enabled(&self) -> bool {
        self.processor.current.enabled
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 48_000.0;

    fn filter_sine(coef: [f32; 5], freq: f32, amp: f32) -> f32 {
        let mut st = [0.0f32; 2];
        let mut sum_sq = 0.0f64;
        let mut count = 0u64;
        let total = 48_000;
        for i in 0..total {
            let x = amp * (2.0 * std::f32::consts::PI * freq * i as f32 / SR).sin();
            let y = coef[0] * x + st[0];
            st[0] = coef[1] * x - coef[3] * y + st[1];
            st[1] = coef[2] * x - coef[4] * y;
            if i >= total / 4 {
                sum_sq += (y as f64) * (y as f64);
                count += 1;
            }
        }
        // 正弦波有效值 RMS = peak / sqrt(2) -> 还原真实连续峰值幅度，不受离散相位采样栅格影响
        ((2.0 * sum_sq / count.max(1) as f64).sqrt()) as f32
    }

    #[test]
    fn peak_filter_boosts_center_frequency() {
        let coef = peak_band(6.0, 1_000.0, SR);
        let ratio = filter_sine(coef, 1_000.0, 0.1) / 0.1;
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
        let coef = peak_band(6.0, 1_000.0, SR);
        let ratio = filter_sine(coef, 50.0, 0.1) / 0.1;
        assert!(
            ratio > 0.93 && ratio < 1.07,
            "远离中心频率时增益应接近 1，实测 {ratio}"
        );
    }

    #[test]
    fn shelf_lowpass_highpass_and_notch_filters_behave_accurately() {
        // LowShelf +6dB @ 200Hz：40Hz 应提升约 2x，8kHz 应接近 1x
        let ls = biquad_band_coeffs(
            &EqBand {
                freq: 200.0,
                gain: 6.0,
                q: 0.707,
                enabled: true,
                filter_type: EqFilterType::LowShelf,
                channel: EqBandChannel::Stereo,
            },
            SR,
        );
        assert!((filter_sine(ls, 40.0, 0.1) / 0.1 - 1.98).abs() < 0.15);
        assert!((filter_sine(ls, 8_000.0, 0.1) / 0.1 - 1.0).abs() < 0.08);

        // LowPass @ 1kHz：100Hz 基本无损，8kHz 显著衰减（< -24dB）
        let lp = biquad_band_coeffs(
            &EqBand {
                freq: 1_000.0,
                gain: 0.0,
                q: 0.707,
                enabled: true,
                filter_type: EqFilterType::LowPass,
                channel: EqBandChannel::Stereo,
            },
            SR,
        );
        assert!(filter_sine(lp, 100.0, 0.1) / 0.1 > 0.95);
        assert!(filter_sine(lp, 8_000.0, 0.1) / 0.1 < 0.05);

        // Notch @ 1kHz：1kHz 被深度陷波抑制（< 0.05），200Hz 不受影响
        let notch = biquad_band_coeffs(
            &EqBand {
                freq: 1_000.0,
                gain: 0.0,
                q: 4.0,
                enabled: true,
                filter_type: EqFilterType::Notch,
                channel: EqBandChannel::Stereo,
            },
            SR,
        );
        assert!(filter_sine(notch, 1_000.0, 0.1) / 0.1 < 0.05);
        assert!(filter_sine(notch, 200.0, 0.1) / 0.1 > 0.96);
    }

    #[test]
    fn supports_5_10_15_31_and_independent_lr_channels() {
        for (mode, expected_len) in [
            (EqMode::Graphic5, 5),
            (EqMode::Graphic10, 10),
            (EqMode::Graphic15, 15),
            (EqMode::Graphic31, 31),
        ] {
            let s = EqSettings::from_mode(mode, true);
            assert_eq!(s.bands.len(), expected_len);
        }

        // 左声道 +6dB @ 1kHz，右声道不处理（关闭 auto_gain 便于直接观测单通道增益）
        let mut s = EqSettings::from_mode(EqMode::Parametric, true);
        s.auto_gain = false;
        s.bands = vec![EqBand {
            freq: 1_000.0,
            gain: 6.0,
            q: 1.0,
            enabled: true,
            filter_type: EqFilterType::Peaking,
            channel: EqBandChannel::Left,
        }];
        let resp = compute_frequency_response(&s, 48_000, 128);
        let idx_1k = resp
            .freqs_hz
            .iter()
            .enumerate()
            .min_by(|a, b| (a.1 - 1000.0).abs().partial_cmp(&(b.1 - 1000.0).abs()).unwrap())
            .unwrap()
            .0;
        assert!((resp.left_db[idx_1k] - 6.0).abs() < 0.35);
        assert!(resp.right_db[idx_1k].abs() < 0.05);
    }

    #[test]
    fn legacy_json_deserializes_cleanly() {
        let raw = r#"{"enabled":true,"gains":[3.0,2.0,0.0,-1.0,-2.0,0.0,1.0,2.0,4.0,5.0]}"#;
        let parsed: EqSettings = serde_json::from_str(raw).unwrap();
        let clean = parsed.sanitized();
        assert!(clean.enabled);
        assert_eq!(clean.bands.len(), 10);
        assert_eq!(clean.bands[0].gain, 3.0);
        assert_eq!(clean.bands[9].gain, 5.0);
    }

    #[test]
    fn flat_settings_are_identity_and_preamp_is_one() {
        let settings = EqSettings::default();
        let coef = coefficients(&settings, SR);
        assert!((coef.preamp - 1.0).abs() < 1e-6);
        for band in coef.bands.iter().take(coef.band_count) {
            assert_eq!(band, &[1.0, 0.0, 0.0, 0.0, 0.0]);
        }
    }

    #[test]
    fn preamp_follows_max_boost() {
        let mut gains = [0.0; BAND_COUNT];
        gains[2] = 12.0;
        let settings = EqSettings::from_ten_band_gains(true, gains);
        let coef = coefficients(&settings, SR);
        let expected = 10f32.powf(-12.0 / 20.0);
        assert!((coef.preamp - expected).abs() < 0.02);
    }

    #[test]
    fn sanitize_clamps_and_drops_nan() {
        let mut gains = [0.0; BAND_COUNT];
        gains[0] = 40.0;
        gains[1] = -40.0;
        gains[2] = f32::NAN;
        let s = EqSettings::from_ten_band_gains(true, gains).sanitized();
        assert_eq!(s.gains[0], MAX_GAIN_DB);
        assert_eq!(s.gains[1], -MAX_GAIN_DB);
        assert_eq!(s.gains[2], 0.0);
    }

    #[test]
    fn bypass_leaves_samples_untouched() {
        let shared = EqShared::new();
        shared.publish(&EqSettings::default(), SR);
        let mut p = EqProcessor::new(2);
        let input: Vec<f32> = (0..64).map(|i| (i as f32 / 64.0) - 0.5).collect();
        let mut buf = input.clone();
        p.process(&mut buf, &shared);
        assert_eq!(buf, input);
    }

    #[test]
    fn enabled_boost_changes_signal() {
        let shared = EqShared::new();
        let mut gains = [0.0; BAND_COUNT];
        gains[5] = 9.0;
        let mut settings = EqSettings::from_ten_band_gains(true, gains);
        settings.auto_gain = false;
        shared.publish(&settings, SR);
        let mut p = EqProcessor::new(2);
        let mut buf = vec![0.0f32; 4096];
        for i in 0..2048 {
            let v = 0.1 * (2.0 * std::f32::consts::PI * 1_000.0 * i as f32 / SR).sin();
            buf[i * 2] = v;
            buf[i * 2 + 1] = v;
        }
        let before = buf.clone();
        p.process(&mut buf, &shared);
        let changed = buf
            .iter()
            .zip(before.iter())
            .any(|(a, b)| (a - b).abs() > 1e-4);
        assert!(changed, "开启并提升 9dB 后信号应发生变化");
    }

    #[test]
    fn shared_roundtrip_and_generation() {
        let shared = EqShared::new();
        let mut gains = [0.0; BAND_COUNT];
        gains[1] = 3.0;
        let settings = EqSettings::from_ten_band_gains(true, gains);
        shared.publish(&settings, SR);

        let g1 = shared.generation();
        let snap = shared.load().expect("发布完成后应能读到一致快照");
        assert!(snap.enabled);
        assert_eq!(snap.bands[1], peak_band(3.0, BANDS_HZ[1], SR));

        shared.publish(&EqSettings::default(), SR);
        assert_ne!(shared.generation(), g1);
        assert!(!shared.load().unwrap().enabled);
    }
}
