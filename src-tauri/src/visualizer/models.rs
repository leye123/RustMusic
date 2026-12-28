//! 频谱与波形分析数据模型（前后端唯一契约，向后兼容旧字段）。

use serde::{Deserialize, Serialize};

/// 固定对数频段桶数量（所有柱状/曲线/填充/环形/立体声模式统一消费）
pub const BAND_COUNT: usize = 48;
/// 实时滚动采样波形时间槽点数（96 帧 ≈ 最近 ~3.2 秒实时音频时域包络）
pub const WAVEFORM_POINTS: usize = 96;

/// FFT 窗函数类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FftWindowType {
    #[default]
    Hann,
    Hamming,
    Blackman,
    BlackmanHarris,
}

/// 频谱分析器运行时可调配置（持久化于 SQLite）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpectrumAnalyzerConfig {
    /// FFT 窗口大小：2048 / 4096 / 8192
    #[serde(default = "default_fft_size")]
    pub fft_size: usize,
    #[serde(default)]
    pub window: FftWindowType,
    /// 对数频谱起始频率（Hz，20..=500）
    #[serde(default = "default_min_freq")]
    pub min_freq_hz: f32,
    /// 对数频谱截止频率（Hz，2000..=22000）
    #[serde(default = "default_max_freq")]
    pub max_freq_hz: f32,
    /// 频谱灵敏度增益系数（0.3..=2.5，默认 1.0）
    #[serde(default = "default_one")]
    pub sensitivity: f32,
    /// 频谱时间平滑度（0.0..=0.95，默认 0.55）
    #[serde(default = "default_smoothing")]
    pub smoothing: f32,
    /// dBFS 动态范围（40..=100 dB，默认 72 dB，即 -72 dBFS..0 dBFS 映射到 0..1）
    #[serde(default = "default_dyn_range")]
    pub dynamic_range_db: f32,
    /// 分析推送刷新率（15..=60 FPS，默认 30）
    #[serde(default = "default_fps")]
    pub fps: u32,
    /// 前端显示模式偏好（bars / line / filled / circular / waveform / stereo）
    #[serde(default = "default_display_mode")]
    pub display_mode: String,
    /// 自定义主色（空串表示跟随当前主题色）
    #[serde(default)]
    pub primary_color: String,
    /// 自定义渐变辅色（空串表示跟随当前主题辅色）
    #[serde(default)]
    pub secondary_color: String,
    /// 画布背景不透明度（0.0..=0.85）
    #[serde(default)]
    pub bg_opacity: f32,
}

const fn default_fft_size() -> usize {
    2048
}
const fn default_min_freq() -> f32 {
    32.0
}
const fn default_max_freq() -> f32 {
    18_000.0
}
const fn default_one() -> f32 {
    1.0
}
const fn default_smoothing() -> f32 {
    0.55
}
const fn default_dyn_range() -> f32 {
    72.0
}
const fn default_fps() -> u32 {
    30
}
fn default_display_mode() -> String {
    "bars".to_string()
}

impl Default for SpectrumAnalyzerConfig {
    fn default() -> Self {
        Self {
            fft_size: 2048,
            window: FftWindowType::Hann,
            min_freq_hz: 32.0,
            max_freq_hz: 18_000.0,
            sensitivity: 1.0,
            smoothing: 0.55,
            dynamic_range_db: 72.0,
            fps: 30,
            display_mode: "bars".to_string(),
            primary_color: String::new(),
            secondary_color: String::new(),
            bg_opacity: 0.0,
        }
    }
}

impl SpectrumAnalyzerConfig {
    pub fn sanitized(mut self) -> Self {
        self.fft_size = match self.fft_size {
            0..=3071 => 2048,
            3072..=6143 => 4096,
            _ => 8192,
        };
        if !self.min_freq_hz.is_finite() {
            self.min_freq_hz = 32.0;
        }
        self.min_freq_hz = self.min_freq_hz.clamp(20.0, 500.0);
        if !self.max_freq_hz.is_finite() {
            self.max_freq_hz = 18_000.0;
        }
        self.max_freq_hz = self
            .max_freq_hz
            .clamp((self.min_freq_hz * 4.0).max(2_000.0), 22_000.0);
        if !self.sensitivity.is_finite() {
            self.sensitivity = 1.0;
        }
        self.sensitivity = self.sensitivity.clamp(0.3, 2.5);
        if !self.smoothing.is_finite() {
            self.smoothing = 0.55;
        }
        self.smoothing = self.smoothing.clamp(0.0, 0.95);
        if !self.dynamic_range_db.is_finite() {
            self.dynamic_range_db = 72.0;
        }
        self.dynamic_range_db = self.dynamic_range_db.clamp(40.0, 100.0);
        self.fps = self.fps.clamp(12, 60);
        if !self.bg_opacity.is_finite() {
            self.bg_opacity = 0.0;
        }
        self.bg_opacity = self.bg_opacity.clamp(0.0, 0.85);
        self
    }
}

/// 一帧实时频谱 + 立体声独立频谱 + 时域波形分析结果。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpectrumFrame {
    pub sequence: u64,
    pub timestamp_ms: u64,
    pub sample_rate: u32,
    pub fft_size: usize,
    /// 48 个对数频段能量（0..=1，单声道合成分量）
    pub band_levels: Vec<f32>,
    /// 左声道 48 个对数频段能量（0..=1，Stereo Spectrum 模式使用）
    pub left_bands: Vec<f32>,
    /// 右声道 48 个对数频段能量（0..=1，Stereo Spectrum 模式使用）
    pub right_bands: Vec<f32>,
    /// 时域滚动采样波形正半周包络（96 点，从左最旧到右最新，值域 0.0..=1.0）
    pub waveform: Vec<f32>,
    /// 时域滚动采样波形负半周包络（96 点，从左最旧到右最新，值域 0.0..=1.0）
    pub waveform_neg: Vec<f32>,
    pub low_energy: f32,
    pub mid_energy: f32,
    pub high_energy: f32,
    pub overall_rms: f32,
    pub peak_left: f32,
    pub peak_right: f32,
    pub beat_pulse: f32,
}

impl SpectrumFrame {
    pub fn silent(sequence: u64, timestamp_ms: u64, sample_rate: u32) -> Self {
        Self {
            sequence,
            timestamp_ms,
            sample_rate,
            fft_size: 2048,
            band_levels: vec![0.0; BAND_COUNT],
            left_bands: vec![0.0; BAND_COUNT],
            right_bands: vec![0.0; BAND_COUNT],
            waveform: vec![0.0; WAVEFORM_POINTS],
            waveform_neg: vec![0.0; WAVEFORM_POINTS],
            low_energy: 0.0,
            mid_energy: 0.0,
            high_energy: 0.0,
            overall_rms: 0.0,
            peak_left: 0.0,
            peak_right: 0.0,
            beat_pulse: 0.0,
        }
    }
}

/// 把任意浮点收敛到 0..=1，清掉 NaN / Infinity。
#[inline]
pub fn sanitize(v: f32) -> f32 {
    if !v.is_finite() {
        return 0.0;
    }
    v.clamp(0.0, 1.0)
}
