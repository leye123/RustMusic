//! 可扩展模块化实时 DSP 音效链（9 大真实数字音频效果器 + 顺序编排 + 零分配执行）。
//!
//! 包含效果模块（默认全部关闭以保持原音直通，支持任意拖拽调整串联顺序）：
//! 1. `BassBoost`：低频谐振与温暖低架增强（Biquad LowShelf + Punch）
//! 2. `LoudnessCompensation`：ISO 226 等响度曲线动态高低频补偿
//! 3. `StereoWidener`：Mid/Side 立体声声场扩展（带 120 Hz 低频单声道锚定防低音反相抵消）
//! 4. `Crossfeed`：Bauer Stereophonic-to-Binaural (`bs2b`) 耳机交叉馈送（含双耳微延迟）
//! 5. `VirtualSurround`：Haas 早期反射 + 全通移相扩散虚拟环绕声
//! 6. `Compressor`：软拐点（Soft-Knee）前馈动态范围压缩器
//! 7. `Reverb`：Schroeder-Moorer / Freeverb 立体声算法混响（每声道 8 并联阻尼梳状 + 4 串联全通）
//! 8. `Convolution`：时域脉冲响应（IR）卷积器（内置 4 种真实物理声学模型 + 支持外部 WAV IR）
//! 9. `Limiter`：前瞻砖墙峰值限制器（Lookahead Brickwall Limiter，精确报告采样帧延迟）

use std::f64::consts::PI;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use super::dsp::{AudioStreamFormat, DspProcessor};
use super::eq::{biquad_band_coeffs, EqBand, EqBandChannel, EqFilterType};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EffectId {
    BassBoost,
    LoudnessCompensation,
    StereoWidener,
    Crossfeed,
    VirtualSurround,
    Compressor,
    Convolution,
    Reverb,
    Limiter,
}

impl EffectId {
    pub const DEFAULT_ORDER: [Self; 9] = [
        Self::BassBoost,
        Self::LoudnessCompensation,
        Self::Compressor,
        Self::Convolution,
        Self::Crossfeed,
        Self::StereoWidener,
        Self::VirtualSurround,
        Self::Reverb,
        Self::Limiter,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::BassBoost => "低音增强 (Bass Boost)",
            Self::LoudnessCompensation => "等响度补偿 (Loudness)",
            Self::StereoWidener => "立体声扩展 (Stereo Widening)",
            Self::Crossfeed => "耳机交叉馈送 (bs2b Crossfeed)",
            Self::VirtualSurround => "虚拟环绕声 (Virtual Surround)",
            Self::Compressor => "动态压缩器 (Compressor)",
            Self::Convolution => "空间/胆机脉冲卷积 (Convolution)",
            Self::Reverb => "算法混响 (Freeverb)",
            Self::Limiter => "前瞻砖墙限制器 (Limiter)",
        }
    }

    pub const fn phase_and_imaging_note(self) -> &'static str {
        match self {
            Self::BassBoost => "最小相位低架滤波；大增益提升时建议配合自动增益或限制器防削波。",
            Self::LoudnessCompensation => "按等响度曲线补偿低音量下的低频与超高频听感损失。",
            Self::StereoWidener => "改变 Mid/Side 声像比例；已锁定 120Hz 以下低频居中以防止低音反相抵消。",
            Self::Crossfeed => "模拟音箱绕头衍射与约 0.28ms 双耳时间差，略微收窄极左右声像以减轻耳机久听疲劳。",
            Self::VirtualSurround => "引入 11–17ms 早期侧向反射与全通相移，会改变原始立体声相位与声场纵深。",
            Self::Compressor => "缩小强弱音动态反差；Makeup 补偿增益过高时建议将限制器置于链末。",
            Self::Convolution => "与真实/物理建模脉冲响应做线性卷积，引入约半核长度或最小相位延迟。",
            Self::Reverb => "叠加多径梳状与全通扩散尾音，显著改变空间纵深与干湿声像比。",
            Self::Limiter => "前瞻延迟线零过冲削峰保护（默认 1.5ms 算法延迟），建议置于处理链最末端。",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BassBoostParams {
    pub enabled: bool,
    pub freq_hz: f32,
    pub gain_db: f32,
    pub q: f32,
}

impl Default for BassBoostParams {
    fn default() -> Self {
        Self {
            enabled: false,
            freq_hz: 75.0,
            gain_db: 5.0,
            q: 0.78,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoudnessParams {
    pub enabled: bool,
    /// 补偿强度 0.0..=1.0
    pub amount: f32,
}

impl Default for LoudnessParams {
    fn default() -> Self {
        Self {
            enabled: false,
            amount: 0.55,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StereoWidenerParams {
    pub enabled: bool,
    /// 1.0 = 原宽，0.0 = 单声道，1.0..=2.2 = 拓宽
    pub width: f32,
    /// 低频单声道分频点（Hz，40..=250）
    pub bass_mono_hz: f32,
}

impl Default for StereoWidenerParams {
    fn default() -> Self {
        Self {
            enabled: false,
            width: 1.35,
            bass_mono_hz: 120.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrossfeedParams {
    pub enabled: bool,
    /// 头影低通截止频率（Hz，300..=1500；bs2b 默认 700 Hz）
    pub cutoff_hz: f32,
    /// 交叉馈送衰减（dB，1.0..=15.0；值越小交叉越强，bs2b 默认 4.5 dB，Chu Moy 6.0 dB，Jan Meier 9.5 dB）
    pub feed_db: f32,
}

impl Default for CrossfeedParams {
    fn default() -> Self {
        Self {
            enabled: false,
            cutoff_hz: 700.0,
            feed_db: 6.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VirtualSurroundParams {
    pub enabled: bool,
    /// 空间环绕深度 0.0..=1.0
    pub depth: f32,
    /// 侧向宽度 0.0..=1.0
    pub room_width: f32,
}

impl Default for VirtualSurroundParams {
    fn default() -> Self {
        Self {
            enabled: false,
            depth: 0.35,
            room_width: 0.65,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompressorParams {
    pub enabled: bool,
    pub threshold_db: f32,
    pub ratio: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub knee_db: f32,
    pub makeup_db: f32,
}

impl Default for CompressorParams {
    fn default() -> Self {
        Self {
            enabled: false,
            threshold_db: -18.0,
            ratio: 3.0,
            attack_ms: 8.0,
            release_ms: 140.0,
            knee_db: 6.0,
            makeup_db: 2.5,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConvolutionModel {
    #[default]
    StudioRoom,
    #[serde(alias = "smallClub")]
    ConcertHall,
    WarmTube,
    AcousticBody,
    CustomWav,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConvolutionParams {
    pub enabled: bool,
    pub model: ConvolutionModel,
    /// 干湿混合比 0.0..=1.0
    pub mix: f32,
    /// 可选自定义脉冲响应 WAV 文件路径
    #[serde(default)]
    pub custom_ir_path: Option<String>,
}

impl Default for ConvolutionParams {
    fn default() -> Self {
        Self {
            enabled: false,
            model: ConvolutionModel::StudioRoom,
            mix: 0.25,
            custom_ir_path: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReverbParams {
    pub enabled: bool,
    pub room_size: f32,
    pub damping: f32,
    pub wet: f32,
    pub dry: f32,
    pub width: f32,
}

impl Default for ReverbParams {
    fn default() -> Self {
        Self {
            enabled: false,
            room_size: 0.52,
            damping: 0.48,
            wet: 0.18,
            dry: 0.92,
            width: 0.85,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LimiterParams {
    pub enabled: bool,
    /// 输出上限天花板（dBFS，-12.0..=0.0，默认 -0.2 dB）
    pub ceiling_db: f32,
    /// 前瞻时间（毫秒，0.0..=5.0，默认 1.5 ms）
    pub lookahead_ms: f32,
    /// 释放恢复时间（毫秒，10.0..=500.0，默认 80 ms）
    pub release_ms: f32,
}

impl Default for LimiterParams {
    fn default() -> Self {
        Self {
            enabled: false,
            ceiling_db: -0.2,
            lookahead_ms: 1.5,
            release_ms: 80.0,
        }
    }
}

/// 音效链完整可持久化配置
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectsChainSettings {
    /// 音效链总开关（关闭时整条音效链零开销直通）
    #[serde(default = "default_true")]
    pub master_enabled: bool,
    #[serde(default = "default_order_vec")]
    pub order: Vec<EffectId>,
    #[serde(default)]
    pub bass_boost: BassBoostParams,
    #[serde(default)]
    pub loudness: LoudnessParams,
    #[serde(default)]
    pub stereo_widener: StereoWidenerParams,
    #[serde(default)]
    pub crossfeed: CrossfeedParams,
    #[serde(default)]
    pub virtual_surround: VirtualSurroundParams,
    #[serde(default)]
    pub compressor: CompressorParams,
    #[serde(default)]
    pub convolution: ConvolutionParams,
    #[serde(default)]
    pub reverb: ReverbParams,
    #[serde(default)]
    pub limiter: LimiterParams,
}

const fn default_true() -> bool {
    true
}

fn default_order_vec() -> Vec<EffectId> {
    EffectId::DEFAULT_ORDER.to_vec()
}

impl Default for EffectsChainSettings {
    fn default() -> Self {
        Self {
            master_enabled: true,
            order: default_order_vec(),
            bass_boost: BassBoostParams::default(),
            loudness: LoudnessParams::default(),
            stereo_widener: StereoWidenerParams::default(),
            crossfeed: CrossfeedParams::default(),
            virtual_surround: VirtualSurroundParams::default(),
            compressor: CompressorParams::default(),
            convolution: ConvolutionParams::default(),
            reverb: ReverbParams::default(),
            limiter: LimiterParams::default(),
        }
    }
}

impl EffectsChainSettings {
    pub fn sanitized(mut self) -> Self {
        // 确保 9 个效果 ID 不重复且不遗漏
        let mut clean_order = Vec::with_capacity(EffectId::DEFAULT_ORDER.len());
        for id in &self.order {
            if !clean_order.contains(id) {
                clean_order.push(*id);
            }
        }
        for id in EffectId::DEFAULT_ORDER {
            if !clean_order.contains(&id) {
                clean_order.push(id);
            }
        }
        self.order = clean_order;

        self.bass_boost.freq_hz = self.bass_boost.freq_hz.clamp(35.0, 180.0);
        self.bass_boost.gain_db = self.bass_boost.gain_db.clamp(0.0, 12.0);
        self.bass_boost.q = self.bass_boost.q.clamp(0.4, 2.0);

        self.loudness.amount = self.loudness.amount.clamp(0.0, 1.0);

        self.stereo_widener.width = self.stereo_widener.width.clamp(0.0, 2.2);
        self.stereo_widener.bass_mono_hz = self.stereo_widener.bass_mono_hz.clamp(40.0, 250.0);

        self.crossfeed.cutoff_hz = self.crossfeed.cutoff_hz.clamp(300.0, 1_600.0);
        self.crossfeed.feed_db = self.crossfeed.feed_db.clamp(1.0, 15.0);

        self.virtual_surround.depth = self.virtual_surround.depth.clamp(0.0, 1.0);
        self.virtual_surround.room_width = self.virtual_surround.room_width.clamp(0.0, 1.0);

        self.compressor.threshold_db = self.compressor.threshold_db.clamp(-48.0, 0.0);
        self.compressor.ratio = self.compressor.ratio.clamp(1.0, 20.0);
        self.compressor.attack_ms = self.compressor.attack_ms.clamp(0.5, 100.0);
        self.compressor.release_ms = self.compressor.release_ms.clamp(10.0, 1_000.0);
        self.compressor.knee_db = self.compressor.knee_db.clamp(0.0, 12.0);
        self.compressor.makeup_db = self.compressor.makeup_db.clamp(-6.0, 18.0);

        self.convolution.mix = self.convolution.mix.clamp(0.0, 1.0);

        self.reverb.room_size = self.reverb.room_size.clamp(0.0, 0.98);
        self.reverb.damping = self.reverb.damping.clamp(0.0, 1.0);
        self.reverb.wet = self.reverb.wet.clamp(0.0, 1.0);
        self.reverb.dry = self.reverb.dry.clamp(0.0, 1.2);
        self.reverb.width = self.reverb.width.clamp(0.0, 1.0);

        self.limiter.ceiling_db = self.limiter.ceiling_db.clamp(-12.0, 0.0);
        self.limiter.lookahead_ms = self.limiter.lookahead_ms.clamp(0.0, 5.0);
        self.limiter.release_ms = self.limiter.release_ms.clamp(10.0, 500.0);
        self
    }

    pub fn any_active(&self) -> bool {
        self.master_enabled
            && (self.bass_boost.enabled
                || self.loudness.enabled
                || self.stereo_widener.enabled
                || self.crossfeed.enabled
                || self.virtual_surround.enabled
                || self.compressor.enabled
                || self.convolution.enabled
                || self.reverb.enabled
                || self.limiter.enabled)
    }

    pub fn active_effect_names(&self) -> Vec<&'static str> {
        if !self.master_enabled {
            return Vec::new();
        }
        self.order
            .iter()
            .copied()
            .filter(|id| self.is_effect_enabled(*id))
            .map(EffectId::label)
            .collect()
    }

    pub fn is_effect_enabled(&self, id: EffectId) -> bool {
        match id {
            EffectId::BassBoost => self.bass_boost.enabled,
            EffectId::LoudnessCompensation => self.loudness.enabled,
            EffectId::StereoWidener => self.stereo_widener.enabled,
            EffectId::Crossfeed => self.crossfeed.enabled,
            EffectId::VirtualSurround => self.virtual_surround.enabled,
            EffectId::Compressor => self.compressor.enabled,
            EffectId::Convolution => self.convolution.enabled,
            EffectId::Reverb => self.reverb.enabled,
            EffectId::Limiter => self.limiter.enabled,
        }
    }
}

/// 音效模块静态元信息（供前端渲染延迟说明与声相提示）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectDescriptor {
    pub id: EffectId,
    pub label: &'static str,
    pub note: &'static str,
    pub latency_frames: u32,
    pub latency_ms: f32,
}

pub fn describe_effects(settings: &EffectsChainSettings, sample_rate: u32) -> Vec<EffectDescriptor> {
    let sr = sample_rate.max(8_000) as f32;
    settings
        .order
        .iter()
        .copied()
        .map(|id| {
            let lat_frames = match id {
                EffectId::Limiter if settings.limiter.enabled => {
                    ((settings.limiter.lookahead_ms * 0.001 * sr).round() as u32).min(MAX_LOOKAHEAD)
                }
                _ => 0,
            };
            EffectDescriptor {
                id,
                label: id.label(),
                note: id.phase_and_imaging_note(),
                latency_frames: lat_frames,
                latency_ms: (lat_frames as f32 / sr) * 1_000.0,
            }
        })
        .collect()
}

/// 固定长度（256 抽头 × 双声道）的预编译卷积脉冲核（定长数组保证回调侧拷贝零分配）
pub const CONV_TAPS: usize = 256;
pub const MAX_LOOKAHEAD: u32 = 1024;

#[derive(Clone, Copy)]
pub struct CompiledEffectsSnapshot {
    pub master_enabled: bool,
    pub order: [EffectId; 9],
    // BassBoost: low-shelf biquad + auto headroom attenuation
    pub bass_enabled: bool,
    pub bass_biquad: [f32; 5],
    pub bass_preamp: f32,
    // Loudness: low-shelf + high-shelf
    pub loud_enabled: bool,
    pub loud_low_biquad: [f32; 5],
    pub loud_high_biquad: [f32; 5],
    pub loud_preamp: f32,
    // StereoWidener
    pub widener_enabled: bool,
    pub widener_width: f32,
    pub widener_lp_alpha: f32,
    // Crossfeed (bs2b)
    pub crossfeed_enabled: bool,
    pub crossfeed_lp_alpha: f32,
    pub crossfeed_feed_gain: f32,
    pub crossfeed_direct_gain: f32,
    pub crossfeed_delay_samples: usize,
    // Virtual Surround
    pub surround_enabled: bool,
    pub surround_depth: f32,
    pub surround_width: f32,
    pub surround_delay_l: usize,
    pub surround_delay_r: usize,
    // Compressor
    pub comp_enabled: bool,
    pub comp_threshold_db: f32,
    pub comp_ratio: f32,
    pub comp_attack_coef: f32,
    pub comp_release_coef: f32,
    pub comp_knee_db: f32,
    pub comp_makeup_lin: f32,
    // Convolution
    pub conv_enabled: bool,
    pub conv_mix: f32,
    pub conv_len: usize,
    pub conv_ir_l: [f32; CONV_TAPS],
    pub conv_ir_r: [f32; CONV_TAPS],
    // Reverb (Freeverb)
    pub reverb_enabled: bool,
    pub reverb_feedback: f32,
    pub reverb_damp1: f32,
    pub reverb_damp2: f32,
    pub reverb_wet1: f32,
    pub reverb_wet2: f32,
    pub reverb_dry: f32,
    // Limiter
    pub limiter_enabled: bool,
    pub limiter_ceiling: f32,
    pub limiter_lookahead_frames: usize,
    pub limiter_release_coef: f32,
}

impl Default for CompiledEffectsSnapshot {
    fn default() -> Self {
        let mut ir = [0.0f32; CONV_TAPS];
        ir[0] = 1.0;
        Self {
            master_enabled: true,
            order: EffectId::DEFAULT_ORDER,
            bass_enabled: false,
            bass_biquad: [1.0, 0.0, 0.0, 0.0, 0.0],
            bass_preamp: 1.0,
            loud_enabled: false,
            loud_low_biquad: [1.0, 0.0, 0.0, 0.0, 0.0],
            loud_high_biquad: [1.0, 0.0, 0.0, 0.0, 0.0],
            loud_preamp: 1.0,
            widener_enabled: false,
            widener_width: 1.0,
            widener_lp_alpha: 0.01,
            crossfeed_enabled: false,
            crossfeed_lp_alpha: 0.08,
            crossfeed_feed_gain: 0.35,
            crossfeed_direct_gain: 0.85,
            crossfeed_delay_samples: 13,
            surround_enabled: false,
            surround_depth: 0.35,
            surround_width: 0.65,
            surround_delay_l: 528,
            surround_delay_r: 816,
            comp_enabled: false,
            comp_threshold_db: -18.0,
            comp_ratio: 3.0,
            comp_attack_coef: 0.99,
            comp_release_coef: 0.999,
            comp_knee_db: 6.0,
            comp_makeup_lin: 1.0,
            conv_enabled: false,
            conv_mix: 0.25,
            conv_len: 1,
            conv_ir_l: ir,
            conv_ir_r: ir,
            reverb_enabled: false,
            reverb_feedback: 0.84,
            reverb_damp1: 0.2,
            reverb_damp2: 0.8,
            reverb_wet1: 0.15,
            reverb_wet2: 0.02,
            reverb_dry: 0.9,
            limiter_enabled: false,
            limiter_ceiling: 0.977,
            limiter_lookahead_frames: 72,
            limiter_release_coef: 0.9995,
        }
    }
}

/// 生成内置物理建模脉冲响应（256 抽头，能量归一化，无直流漂移）
fn synthesize_builtin_ir(model: ConvolutionModel, sr: f32) -> ([f32; CONV_TAPS], [f32; CONV_TAPS], usize) {
    let mut l = [0.0f32; CONV_TAPS];
    let mut r = [0.0f32; CONV_TAPS];
    let scale = (sr / 48_000.0).clamp(0.5, 4.0);

    match model {
        ConvolutionModel::StudioRoom | ConvolutionModel::CustomWav => {
            // 监听控制室早期反射离散簇 + 高频自然空气吸收滚降
            l[0] = 0.78;
            r[0] = 0.78;
            let taps_l = [(19, 0.24), (43, -0.15), (79, 0.12), (131, -0.08), (197, 0.05)];
            let taps_r = [(23, 0.23), (47, -0.14), (83, 0.12), (139, -0.08), (211, 0.05)];
            for &(idx, amp) in &taps_l {
                let p = ((idx as f32 * scale) as usize).min(CONV_TAPS - 1);
                l[p] += amp;
            }
            for &(idx, amp) in &taps_r {
                let p = ((idx as f32 * scale) as usize).min(CONV_TAPS - 1);
                r[p] += amp;
            }
            (l, r, CONV_TAPS)
        }
        ConvolutionModel::WarmTube => {
            // 电子管输出变压器特性：温润低通冲激响应（自然衰减 6kHz 以上数字毛刺，增强中低频厚度）
            let len = 48.min(CONV_TAPS);
            let mut sum = 0.0f32;
            for i in 0..len {
                let t = i as f32;
                let v = (-t * 0.28).exp() * (1.0 + 0.18 * (t * 0.35).sin());
                l[i] = v;
                r[i] = v;
                sum += v.abs();
            }
            let norm = 1.0 / sum.max(1e-4);
            for i in 0..len {
                l[i] *= norm;
                r[i] *= norm;
            }
            (l, r, len)
        }
        ConvolutionModel::ConcertHall => {
            // 音乐厅早期反射簇：更宽阔的左右不对称早期声像反射
            l[0] = 0.55;
            r[0] = 0.55;
            for i in 16..CONV_TAPS {
                let decay = (-(i as f32) / 96.0).exp();
                let hl = (((i * 1103515245 + 12345) >> 16) & 0x7fff) as f32 / 16384.0 - 1.0;
                let hr = (((i * 214013 + 2531011) >> 16) & 0x7fff) as f32 / 16384.0 - 1.0;
                if i % 4 == 0 {
                    l[i] = hl * decay * 0.24;
                }
                if (i + 2) % 4 == 0 {
                    r[i] = hr * decay * 0.24;
                }
            }
            (l, r, CONV_TAPS)
        }
        ConvolutionModel::AcousticBody => {
            // 木吉他/原声箱体共鸣模式（120Hz、245Hz、460Hz 阻尼衰减谐振叠加，按 L2 能量归一化防体积膨胀）
            let freqs = [(120.0, 0.042, 0.030), (245.0, 0.032, 0.042), (460.0, 0.022, 0.055)];
            l[0] = 0.78;
            r[0] = 0.78;
            for i in 1..CONV_TAPS {
                let mut acc_l = 0.0f32;
                let mut acc_r = 0.0f32;
                for &(f, amp, damp) in &freqs {
                    let e = (-(i as f32) * damp).exp();
                    let w = 2.0 * std::f32::consts::PI * f * (i as f32) / sr;
                    acc_l += amp * e * w.sin();
                    acc_r += amp * e * (w + 0.25).sin();
                }
                l[i] = acc_l;
                r[i] = acc_r;
            }
            let norm_l = l.iter().map(|v| v * v).sum::<f32>().sqrt().max(1.0);
            let norm_r = r.iter().map(|v| v * v).sum::<f32>().sqrt().max(1.0);
            let scale = 1.0 / norm_l.max(norm_r);
            for i in 0..CONV_TAPS {
                l[i] *= scale;
                r[i] *= scale;
            }
            (l, r, CONV_TAPS)
        }
    }
}

fn load_custom_wav_ir(path_str: &str) -> Option<([f32; CONV_TAPS], [f32; CONV_TAPS], usize)> {
    let mut dec = super::decoder::StreamDecoder::open(std::path::Path::new(path_str)).ok()?;
    let ch = dec.channels.max(1);
    let mut l = [0.0f32; CONV_TAPS];
    let mut r = [0.0f32; CONV_TAPS];
    let mut filled = 0usize;
    while filled < CONV_TAPS {
        match dec.decode_next() {
            super::decoder::DecodeOutcome::Samples(s) => {
                for frame in s.chunks_exact(ch) {
                    if filled >= CONV_TAPS {
                        break;
                    }
                    l[filled] = frame[0];
                    r[filled] = if ch > 1 { frame[1] } else { frame[0] };
                    filled += 1;
                }
            }
            super::decoder::DecodeOutcome::EndOfStream => break,
            super::decoder::DecodeOutcome::Skip => break,
        }
    }
    if filled == 0 {
        return None;
    }
    let energy_l: f32 = l[..filled].iter().map(|v| v * v).sum::<f32>().sqrt();
    let energy_r: f32 = r[..filled].iter().map(|v| v * v).sum::<f32>().sqrt();
    let norm = 1.0 / energy_l.max(energy_r).max(1e-4);
    for i in 0..filled {
        l[i] *= norm;
        r[i] *= norm;
    }
    Some((l, r, filled))
}

pub fn compile_effects(
    settings: &EffectsChainSettings,
    sample_rate: u32,
    listening_volume: u32,
) -> CompiledEffectsSnapshot {
    let clean = settings.clone().sanitized();
    let sr = sample_rate.max(8_000) as f32;
    let mut order = EffectId::DEFAULT_ORDER;
    for (i, id) in clean.order.iter().take(9).enumerate() {
        order[i] = *id;
    }

    // 1. BassBoost
    let bass_biquad = biquad_band_coeffs(
        &EqBand {
            freq: clean.bass_boost.freq_hz,
            gain: clean.bass_boost.gain_db,
            q: clean.bass_boost.q,
            enabled: clean.bass_boost.enabled,
            filter_type: EqFilterType::LowShelf,
            channel: EqBandChannel::Stereo,
        },
        sr,
    );
    let bass_preamp = if clean.bass_boost.enabled {
        // 仅做轻微 22% 动态余量回退，避免开启低音增强时把人声与整体响度压低
        10.0_f32.powf(-clean.bass_boost.gain_db * 0.22 / 20.0)
    } else {
        1.0
    };

    // 2. Loudness Compensation (ISO 226: stronger low & air shelf at lower volume)
    let atten_factor = (1.0 - (listening_volume.min(100) as f32 / 100.0)).clamp(0.15, 1.0);
    let low_boost_db = clean.loudness.amount * atten_factor * 7.5;
    let high_boost_db = clean.loudness.amount * atten_factor * 4.0;
    let loud_low_biquad = biquad_band_coeffs(
        &EqBand {
            freq: 85.0,
            gain: low_boost_db,
            q: 0.707,
            enabled: clean.loudness.enabled,
            filter_type: EqFilterType::LowShelf,
            channel: EqBandChannel::Stereo,
        },
        sr,
    );
    let loud_high_biquad = biquad_band_coeffs(
        &EqBand {
            freq: 9_500.0,
            gain: high_boost_db,
            q: 0.707,
            enabled: clean.loudness.enabled,
            filter_type: EqFilterType::HighShelf,
            channel: EqBandChannel::Stereo,
        },
        sr,
    );
    let loud_preamp = if clean.loudness.enabled {
        10.0_f32.powf(-low_boost_db * 0.25 / 20.0)
    } else {
        1.0
    };

    // 3. Stereo Widener bass crossover single-pole coefficient
    let widener_lp_alpha = (1.0
        - (-2.0 * PI * clean.stereo_widener.bass_mono_hz as f64 / sr as f64).exp())
    .clamp(0.000_5, 0.5) as f32;

    // 4. Bauer bs2b Crossfeed
    let crossfeed_lp_alpha = (1.0
        - (-2.0 * PI * clean.crossfeed.cutoff_hz as f64 / sr as f64).exp())
    .clamp(0.005, 0.6) as f32;
    let feed_lin = 10.0_f32.powf(-clean.crossfeed.feed_db / 20.0);
    // 归一化直达声 + 交叉低频增益和为 1.0，保证单声道中心声像零增益膨胀
    let norm = 1.0 / (1.0 + feed_lin);
    let crossfeed_direct_gain = norm;
    let crossfeed_feed_gain = feed_lin * norm;
    let crossfeed_delay_samples = ((0.000_28 * sr).round() as usize).clamp(1, 96);

    // 5. Virtual Surround Haas delays (~11ms L, ~17ms R)
    let surround_delay_l = ((0.011 * sr).round() as usize).clamp(16, MAX_SURROUND_DELAY - 1);
    let surround_delay_r = ((0.017 * sr).round() as usize).clamp(24, MAX_SURROUND_DELAY - 1);

    // 6. Compressor
    let comp_attack_coef = (-1.0 / (clean.compressor.attack_ms * 0.001 * sr).max(1.0)).exp();
    let comp_release_coef = (-1.0 / (clean.compressor.release_ms * 0.001 * sr).max(1.0)).exp();
    let comp_makeup_lin = 10.0_f32.powf(clean.compressor.makeup_db / 20.0);

    // 7. Convolution
    let (conv_ir_l, conv_ir_r, conv_len) = if clean.convolution.enabled {
        if clean.convolution.model == ConvolutionModel::CustomWav {
            clean
                .convolution
                .custom_ir_path
                .as_deref()
                .and_then(load_custom_wav_ir)
                .unwrap_or_else(|| synthesize_builtin_ir(ConvolutionModel::StudioRoom, sr))
        } else {
            synthesize_builtin_ir(clean.convolution.model, sr)
        }
    } else {
        let mut ir = [0.0f32; CONV_TAPS];
        ir[0] = 1.0;
        (ir, ir, 1)
    };

    // 8. Reverb (Jezar Freeverb 标准标定：fixedgain=0.015 时 scalewet ≈ 2.6，保证湿声清晰饱满)
    let reverb_feedback = 0.70 + clean.reverb.room_size * 0.28;
    let reverb_damp1 = clean.reverb.damping * 0.4;
    let reverb_damp2 = 1.0 - reverb_damp1;
    let wet_scaled = clean.reverb.wet * 2.6;
    let reverb_wet1 = wet_scaled * (clean.reverb.width * 0.5 + 0.5);
    let reverb_wet2 = wet_scaled * ((1.0 - clean.reverb.width) * 0.5);

    // 9. Limiter
    let limiter_ceiling = 10.0_f32.powf(clean.limiter.ceiling_db / 20.0);
    let limiter_lookahead_frames =
        ((clean.limiter.lookahead_ms * 0.001 * sr).round() as usize).min(MAX_LOOKAHEAD as usize);
    let limiter_release_coef = (-1.0 / (clean.limiter.release_ms * 0.001 * sr).max(1.0)).exp();

    CompiledEffectsSnapshot {
        master_enabled: clean.master_enabled,
        order,
        bass_enabled: clean.bass_boost.enabled,
        bass_biquad,
        bass_preamp,
        loud_enabled: clean.loudness.enabled,
        loud_low_biquad,
        loud_high_biquad,
        loud_preamp,
        widener_enabled: clean.stereo_widener.enabled,
        widener_width: clean.stereo_widener.width,
        widener_lp_alpha,
        crossfeed_enabled: clean.crossfeed.enabled,
        crossfeed_lp_alpha,
        crossfeed_feed_gain,
        crossfeed_direct_gain,
        crossfeed_delay_samples,
        surround_enabled: clean.virtual_surround.enabled,
        surround_depth: clean.virtual_surround.depth,
        surround_width: clean.virtual_surround.room_width,
        surround_delay_l,
        surround_delay_r,
        comp_enabled: clean.compressor.enabled,
        comp_threshold_db: clean.compressor.threshold_db,
        comp_ratio: clean.compressor.ratio,
        comp_attack_coef,
        comp_release_coef,
        comp_knee_db: clean.compressor.knee_db,
        comp_makeup_lin,
        conv_enabled: clean.convolution.enabled,
        conv_mix: clean.convolution.mix,
        conv_len,
        conv_ir_l,
        conv_ir_r,
        reverb_enabled: clean.reverb.enabled,
        reverb_feedback,
        reverb_damp1,
        reverb_damp2,
        reverb_wet1,
        reverb_wet2,
        reverb_dry: clean.reverb.dry,
        limiter_enabled: clean.limiter.enabled,
        limiter_ceiling,
        limiter_lookahead_frames,
        limiter_release_coef,
    }
}

/// 跨线程无锁代号通知 + 双槽位快照交换（音频回调仅用 `try_lock` 非阻塞读取最新编译好的参数，永不等待）
pub struct EffectsShared {
    generation: AtomicU32,
    compiled: Mutex<Arc<CompiledEffectsSnapshot>>,
}

impl Default for EffectsShared {
    fn default() -> Self {
        Self::new()
    }
}

impl EffectsShared {
    pub fn new() -> Self {
        Self {
            generation: AtomicU32::new(1),
            compiled: Mutex::new(Arc::new(CompiledEffectsSnapshot::default())),
        }
    }

    pub fn publish(&self, settings: &EffectsChainSettings, sample_rate: u32, volume: u32) {
        let snap = Arc::new(compile_effects(settings, sample_rate, volume));
        if let Ok(mut slot) = self.compiled.lock() {
            *slot = snap;
            self.generation.fetch_add(1, Ordering::Release);
        }
    }

    pub fn generation(&self) -> u32 {
        self.generation.load(Ordering::Acquire)
    }

    /// 非阻塞加载：若控制线程恰在极短瞬间替换指针，音频回调直接沿用上一帧快照，零阻塞！
    pub fn try_load(&self) -> Option<Arc<CompiledEffectsSnapshot>> {
        self.compiled.try_lock().ok().map(|g| g.clone())
    }
}

// ---- Freeverb 标准延迟线常数（基准 44.1kHz，支持最高 192kHz = 4.36x 缩放预分配） ----
const FREEVERB_COMBS: [usize; 8] = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
const FREEVERB_ALLPASSES: [usize; 4] = [556, 441, 341, 225];
const STEREO_SPREAD: usize = 23;
const MAX_SR_SCALE: usize = 5;
const MAX_SURROUND_DELAY: usize = 4096;
const MAX_CROSSFEED_DELAY: usize = 128;

struct CombLine {
    buf: Vec<f32>,
    len: usize,
    idx: usize,
    filter_store: f32,
}

impl CombLine {
    fn new(max_len: usize) -> Self {
        Self {
            buf: vec![0.0; max_len.max(16)],
            len: max_len.max(16),
            idx: 0,
            filter_store: 0.0,
        }
    }

    fn resize_active(&mut self, active_len: usize) {
        self.len = active_len.clamp(8, self.buf.len());
        self.idx %= self.len;
    }

    fn clear(&mut self) {
        self.buf.fill(0.0);
        self.idx = 0;
        self.filter_store = 0.0;
    }

    #[inline]
    fn process(&mut self, input: f32, feedback: f32, damp1: f32, damp2: f32) -> f32 {
        let out = self.buf[self.idx];
        self.filter_store = out * damp2 + self.filter_store * damp1;
        self.buf[self.idx] = input + self.filter_store * feedback;
        self.idx += 1;
        if self.idx >= self.len {
            self.idx = 0;
        }
        out
    }
}

struct AllpassLine {
    buf: Vec<f32>,
    len: usize,
    idx: usize,
}

impl AllpassLine {
    fn new(max_len: usize) -> Self {
        Self {
            buf: vec![0.0; max_len.max(16)],
            len: max_len.max(16),
            idx: 0,
        }
    }

    fn resize_active(&mut self, active_len: usize) {
        self.len = active_len.clamp(8, self.buf.len());
        self.idx %= self.len;
    }

    fn clear(&mut self) {
        self.buf.fill(0.0);
        self.idx = 0;
    }

    #[inline]
    fn process(&mut self, input: f32) -> f32 {
        let buf_out = self.buf[self.idx];
        let out = -input + buf_out;
        self.buf[self.idx] = input + buf_out * 0.5;
        self.idx += 1;
        if self.idx >= self.len {
            self.idx = 0;
        }
        out
    }
}

/// 实时音效链处理器（所有缓冲在构造时一次性按 192 kHz 上限分配，`process` 内零堆分配！）
pub struct EffectsProcessor {
    shared: Arc<EffectsShared>,
    snap: Arc<CompiledEffectsSnapshot>,
    seen_gen: u32,
    sample_rate: u32,
    // BassBoost & Loudness biquad TDF-II states [ch][s1, s2]
    bass_state: [[f32; 2]; 8],
    loud_low_state: [[f32; 2]; 8],
    loud_high_state: [[f32; 2]; 8],
    // Stereo Widener low-pass bass anchor
    widener_lp_l: f32,
    widener_lp_r: f32,
    // Crossfeed low-pass + delay line
    cf_lp_l: f32,
    cf_lp_r: f32,
    cf_delay_l: [f32; MAX_CROSSFEED_DELAY],
    cf_delay_r: [f32; MAX_CROSSFEED_DELAY],
    cf_pos: usize,
    // Virtual Surround delay lines & allpass
    sur_buf_l: Vec<f32>,
    sur_buf_r: Vec<f32>,
    sur_pos: usize,
    sur_ap_l: AllpassLine,
    sur_ap_r: AllpassLine,
    // Compressor envelope (dB)
    comp_env_db: f32,
    // Convolution history ring
    conv_hist_l: [f32; CONV_TAPS],
    conv_hist_r: [f32; CONV_TAPS],
    conv_pos: usize,
    // Freeverb stereo combs & allpasses
    combs_l: Vec<CombLine>,
    combs_r: Vec<CombLine>,
    allpass_l: Vec<AllpassLine>,
    allpass_r: Vec<AllpassLine>,
    // Lookahead Brickwall Limiter circular buffer (max 1024 frames * 8 channels)
    lim_delay: Vec<f32>,
    lim_pos: usize,
    lim_gain: f32,
}

impl EffectsProcessor {
    pub fn new(shared: Arc<EffectsShared>) -> Self {
        let combs_l = FREEVERB_COMBS
            .iter()
            .map(|&n| CombLine::new((n + STEREO_SPREAD) * MAX_SR_SCALE))
            .collect();
        let combs_r = FREEVERB_COMBS
            .iter()
            .map(|&n| CombLine::new((n + STEREO_SPREAD) * MAX_SR_SCALE))
            .collect();
        let allpass_l = FREEVERB_ALLPASSES
            .iter()
            .map(|&n| AllpassLine::new((n + STEREO_SPREAD) * MAX_SR_SCALE))
            .collect();
        let allpass_r = FREEVERB_ALLPASSES
            .iter()
            .map(|&n| AllpassLine::new((n + STEREO_SPREAD) * MAX_SR_SCALE))
            .collect();

        let mut proc = Self {
            shared,
            snap: Arc::new(CompiledEffectsSnapshot::default()),
            seen_gen: 0,
            sample_rate: 48_000,
            bass_state: [[0.0; 2]; 8],
            loud_low_state: [[0.0; 2]; 8],
            loud_high_state: [[0.0; 2]; 8],
            widener_lp_l: 0.0,
            widener_lp_r: 0.0,
            cf_lp_l: 0.0,
            cf_lp_r: 0.0,
            cf_delay_l: [0.0; MAX_CROSSFEED_DELAY],
            cf_delay_r: [0.0; MAX_CROSSFEED_DELAY],
            cf_pos: 0,
            sur_buf_l: vec![0.0; MAX_SURROUND_DELAY],
            sur_buf_r: vec![0.0; MAX_SURROUND_DELAY],
            sur_pos: 0,
            sur_ap_l: AllpassLine::new(1024),
            sur_ap_r: AllpassLine::new(1024),
            comp_env_db: -90.0,
            conv_hist_l: [0.0; CONV_TAPS],
            conv_hist_r: [0.0; CONV_TAPS],
            conv_pos: 0,
            combs_l,
            combs_r,
            allpass_l,
            allpass_r,
            lim_delay: vec![0.0; (MAX_LOOKAHEAD as usize + 4) * 8],
            lim_pos: 0,
            lim_gain: 1.0,
        };
        proc.retune_reverb_lines(48_000);
        proc
    }

    fn retune_reverb_lines(&mut self, sr: u32) {
        let scale = (sr.max(8_000) as f32 / 44_100.0).clamp(0.25, MAX_SR_SCALE as f32 - 0.1);
        for (i, &base) in FREEVERB_COMBS.iter().enumerate() {
            self.combs_l[i].resize_active((base as f32 * scale).round() as usize);
            self.combs_r[i]
                .resize_active(((base + STEREO_SPREAD) as f32 * scale).round() as usize);
        }
        for (i, &base) in FREEVERB_ALLPASSES.iter().enumerate() {
            self.allpass_l[i].resize_active((base as f32 * scale).round() as usize);
            self.allpass_r[i]
                .resize_active(((base + STEREO_SPREAD) as f32 * scale).round() as usize);
        }
        self.sur_ap_l.resize_active((173.0 * scale).round() as usize);
        self.sur_ap_r.resize_active((211.0 * scale).round() as usize);
    }

    #[inline]
    fn tick_biquad(coef: &[f32; 5], x: f32, st: &mut [f32; 2]) -> f32 {
        let y = coef[0] * x + st[0];
        st[0] = coef[1] * x - coef[3] * y + st[1];
        st[1] = coef[2] * x - coef[4] * y;
        y
    }

    fn apply_single_effect(&mut self, id: EffectId, buf: &mut [f32], ch: usize) {
        let snap = self.snap.clone();
        match id {
            EffectId::BassBoost if snap.bass_enabled => {
                for frame in buf.chunks_exact_mut(ch) {
                    for (c, s) in frame.iter_mut().enumerate().take(8) {
                        let x = *s * snap.bass_preamp;
                        *s = Self::tick_biquad(&snap.bass_biquad, x, &mut self.bass_state[c]);
                    }
                }
            }
            EffectId::LoudnessCompensation if snap.loud_enabled => {
                for frame in buf.chunks_exact_mut(ch) {
                    for (c, s) in frame.iter_mut().enumerate().take(8) {
                        let x = *s * snap.loud_preamp;
                        let y1 =
                            Self::tick_biquad(&snap.loud_low_biquad, x, &mut self.loud_low_state[c]);
                        *s = Self::tick_biquad(
                            &snap.loud_high_biquad,
                            y1,
                            &mut self.loud_high_state[c],
                        );
                    }
                }
            }
            EffectId::StereoWidener if snap.widener_enabled && ch >= 2 => {
                let a = snap.widener_lp_alpha;
                let w = snap.widener_width;
                for frame in buf.chunks_exact_mut(ch) {
                    let l = frame[0];
                    let r = frame[1];
                    self.widener_lp_l += a * (l - self.widener_lp_l);
                    self.widener_lp_r += a * (r - self.widener_lp_r);
                    let bass_mono = 0.5 * (self.widener_lp_l + self.widener_lp_r);
                    let hi_l = l - self.widener_lp_l;
                    let hi_r = r - self.widener_lp_r;
                    let mid = 0.5 * (hi_l + hi_r);
                    let side = 0.5 * (hi_l - hi_r) * w;
                    frame[0] = bass_mono + mid + side;
                    frame[1] = bass_mono + mid - side;
                }
            }
            EffectId::Crossfeed if snap.crossfeed_enabled && ch >= 2 => {
                let a = snap.crossfeed_lp_alpha;
                let d_len = snap.crossfeed_delay_samples.clamp(1, MAX_CROSSFEED_DELAY - 1);
                for frame in buf.chunks_exact_mut(ch) {
                    let l = frame[0];
                    let r = frame[1];
                    self.cf_lp_l += a * (l - self.cf_lp_l);
                    self.cf_lp_r += a * (r - self.cf_lp_r);
                    self.cf_delay_l[self.cf_pos] = self.cf_lp_l;
                    self.cf_delay_r[self.cf_pos] = self.cf_lp_r;
                    let read_idx = (self.cf_pos + MAX_CROSSFEED_DELAY - d_len) % MAX_CROSSFEED_DELAY;
                    let cross_from_l = self.cf_delay_l[read_idx];
                    let cross_from_r = self.cf_delay_r[read_idx];
                    self.cf_pos = (self.cf_pos + 1) % MAX_CROSSFEED_DELAY;

                    frame[0] = l * snap.crossfeed_direct_gain + cross_from_r * snap.crossfeed_feed_gain;
                    frame[1] = r * snap.crossfeed_direct_gain + cross_from_l * snap.crossfeed_feed_gain;
                }
            }
            EffectId::VirtualSurround if snap.surround_enabled && ch >= 2 => {
                let dl = snap.surround_delay_l;
                let dr = snap.surround_delay_r;
                let depth = snap.surround_depth * 0.65;
                let width = 0.5 + snap.surround_width * 0.5;
                for frame in buf.chunks_exact_mut(ch) {
                    let l = frame[0];
                    let r = frame[1];
                    let side = (l - r) * 0.5;
                    self.sur_buf_l[self.sur_pos] = l + side * 0.35;
                    self.sur_buf_r[self.sur_pos] = r - side * 0.35;
                    let rl = self.sur_buf_l
                        [(self.sur_pos + MAX_SURROUND_DELAY - dl) % MAX_SURROUND_DELAY];
                    let rr = self.sur_buf_r
                        [(self.sur_pos + MAX_SURROUND_DELAY - dr) % MAX_SURROUND_DELAY];
                    self.sur_pos = (self.sur_pos + 1) % MAX_SURROUND_DELAY;

                    let diff_l = self.sur_ap_l.process(rl);
                    let diff_r = self.sur_ap_r.process(rr);
                    frame[0] = l * (1.0 - depth * 0.25) + (diff_l - diff_r * width * 0.35) * depth;
                    frame[1] = r * (1.0 - depth * 0.25) + (diff_r - diff_l * width * 0.35) * depth;
                }
            }
            EffectId::Compressor if snap.comp_enabled => {
                let thr = snap.comp_threshold_db;
                let ratio = snap.comp_ratio.max(1.0);
                let knee = snap.comp_knee_db;
                let slope = 1.0 - 1.0 / ratio;
                for frame in buf.chunks_exact_mut(ch) {
                    let mut peak = 1e-6f32;
                    for s in frame.iter() {
                        let a = s.abs();
                        if a > peak {
                            peak = a;
                        }
                    }
                    let in_db = 20.0 * peak.log10();
                    if in_db > self.comp_env_db {
                        self.comp_env_db =
                            snap.comp_attack_coef * self.comp_env_db + (1.0 - snap.comp_attack_coef) * in_db;
                    } else {
                        self.comp_env_db =
                            snap.comp_release_coef * self.comp_env_db + (1.0 - snap.comp_release_coef) * in_db;
                    }

                    let over = self.comp_env_db - thr;
                    let gain_reduction_db = if knee > 0.01 && over.abs() < knee * 0.5 {
                        let x = over + knee * 0.5;
                        slope * (x * x) / (2.0 * knee)
                    } else if over > 0.0 {
                        slope * over
                    } else {
                        0.0
                    };

                    let gain = 10.0_f32.powf(-gain_reduction_db / 20.0) * snap.comp_makeup_lin;
                    for s in frame.iter_mut() {
                        *s *= gain;
                    }
                }
            }
            EffectId::Convolution if snap.conv_enabled && snap.conv_len > 0 => {
                let ir_len = snap.conv_len.min(CONV_TAPS);
                let mix = snap.conv_mix;
                let dry = 1.0 - mix * 0.65;
                for frame in buf.chunks_exact_mut(ch) {
                    let in_l = frame[0];
                    let in_r = if ch > 1 { frame[1] } else { in_l };
                    let pos = self.conv_pos;
                    self.conv_hist_l[pos] = in_l;
                    self.conv_hist_r[pos] = in_r;

                    let mut acc_l = 0.0f32;
                    let mut acc_r = 0.0f32;
                    for k in 0..ir_len {
                        let h_idx = (pos + CONV_TAPS - k) & (CONV_TAPS - 1);
                        acc_l += self.conv_hist_l[h_idx] * snap.conv_ir_l[k];
                        acc_r += self.conv_hist_r[h_idx] * snap.conv_ir_r[k];
                    }
                    self.conv_pos = (pos + 1) & (CONV_TAPS - 1);
                    frame[0] = in_l * dry + acc_l * mix;
                    if ch > 1 {
                        frame[1] = in_r * dry + acc_r * mix;
                    }
                }
            }
            EffectId::Reverb if snap.reverb_enabled => {
                let fb = snap.reverb_feedback;
                let d1 = snap.reverb_damp1;
                let d2 = snap.reverb_damp2;
                for frame in buf.chunks_exact_mut(ch) {
                    let in_l = frame[0];
                    let in_r = if ch > 1 { frame[1] } else { in_l };
                    let mono_in = (in_l + in_r) * 0.015;
                    let mut out_l = 0.0f32;
                    let mut out_r = 0.0f32;
                    for i in 0..8 {
                        out_l += self.combs_l[i].process(mono_in, fb, d1, d2);
                        out_r += self.combs_r[i].process(mono_in, fb, d1, d2);
                    }
                    for i in 0..4 {
                        out_l = self.allpass_l[i].process(out_l);
                        out_r = self.allpass_r[i].process(out_r);
                    }
                    frame[0] = in_l * snap.reverb_dry + out_l * snap.reverb_wet1 + out_r * snap.reverb_wet2;
                    if ch > 1 {
                        frame[1] = in_r * snap.reverb_dry + out_r * snap.reverb_wet1 + out_l * snap.reverb_wet2;
                    }
                }
            }
            EffectId::Limiter if snap.limiter_enabled => {
                let ch_c = ch.min(8);
                let la = snap.limiter_lookahead_frames;
                let cap_frames = MAX_LOOKAHEAD as usize + 4;
                let ceiling = snap.limiter_ceiling;
                let rel = snap.limiter_release_coef;
                let attack_step = if la > 0 {
                    1.0 / (la as f32)
                } else {
                    1.0
                };

                for frame in buf.chunks_exact_mut(ch) {
                    let mut peak = 0.0f32;
                    for s in frame.iter().take(ch_c) {
                        let a = s.abs();
                        if a > peak {
                            peak = a;
                        }
                    }
                    let needed_gain = if peak > ceiling && peak > 1e-6 {
                        ceiling / peak
                    } else {
                        1.0
                    };

                    if needed_gain < self.lim_gain {
                        // 在前瞻时间窗内极速无过冲压低增益
                        let diff = self.lim_gain - needed_gain;
                        self.lim_gain = (self.lim_gain - diff * attack_step.max(0.25)).max(needed_gain);
                    } else {
                        self.lim_gain = rel * self.lim_gain + (1.0 - rel) * 1.0;
                    }

                    if la == 0 {
                        let g = self.lim_gain.min(needed_gain);
                        for s in frame.iter_mut() {
                            *s = (*s * g).clamp(-ceiling, ceiling);
                        }
                    } else {
                        let write_base = self.lim_pos * 8;
                        let read_frame = (self.lim_pos + cap_frames - la) % cap_frames;
                        let read_base = read_frame * 8;
                        for (c, s) in frame.iter_mut().enumerate().take(ch_c) {
                            let delayed = self.lim_delay[read_base + c];
                            self.lim_delay[write_base + c] = *s;
                            *s = (delayed * self.lim_gain).clamp(-ceiling, ceiling);
                        }
                        self.lim_pos = (self.lim_pos + 1) % cap_frames;
                    }
                }
            }
            _ => {}
        }
    }
}

impl DspProcessor for EffectsProcessor {
    fn id(&self) -> &'static str {
        "effects_chain"
    }

    fn prepare(&mut self, format: AudioStreamFormat) {
        if format.sample_rate != self.sample_rate {
            self.sample_rate = format.sample_rate.max(8_000);
            self.retune_reverb_lines(self.sample_rate);
        }
        self.reset();
    }

    fn process(&mut self, buffer: &mut [f32], format: AudioStreamFormat) {
        let ch = format.channels.max(1);
        if format.sample_rate != self.sample_rate && format.sample_rate > 0 {
            self.sample_rate = format.sample_rate;
            self.retune_reverb_lines(self.sample_rate);
        }
        let gen = self.shared.generation();
        if gen != self.seen_gen {
            if let Some(next) = self.shared.try_load() {
                self.snap = next;
                self.seen_gen = gen;
            }
        }
        if !self.snap.master_enabled {
            return;
        }
        let order = self.snap.order;
        for effect_id in order {
            self.apply_single_effect(effect_id, buffer, ch);
        }
    }

    fn reset(&mut self) {
        self.bass_state = [[0.0; 2]; 8];
        self.loud_low_state = [[0.0; 2]; 8];
        self.loud_high_state = [[0.0; 2]; 8];
        self.widener_lp_l = 0.0;
        self.widener_lp_r = 0.0;
        self.cf_lp_l = 0.0;
        self.cf_lp_r = 0.0;
        self.cf_delay_l.fill(0.0);
        self.cf_delay_r.fill(0.0);
        self.sur_buf_l.fill(0.0);
        self.sur_buf_r.fill(0.0);
        self.sur_ap_l.clear();
        self.sur_ap_r.clear();
        self.comp_env_db = -90.0;
        self.conv_hist_l.fill(0.0);
        self.conv_hist_r.fill(0.0);
        for c in &mut self.combs_l {
            c.clear();
        }
        for c in &mut self.combs_r {
            c.clear();
        }
        for a in &mut self.allpass_l {
            a.clear();
        }
        for a in &mut self.allpass_r {
            a.clear();
        }
        self.lim_delay.fill(0.0);
        self.lim_gain = 1.0;
    }

    fn latency_frames(&self) -> u32 {
        if self.snap.master_enabled && self.snap.limiter_enabled {
            self.snap.limiter_lookahead_frames as u32
        } else {
            0
        }
    }

    fn is_enabled(&self) -> bool {
        self.snap.master_enabled
            && (self.snap.bass_enabled
                || self.snap.loud_enabled
                || self.snap.widener_enabled
                || self.snap.crossfeed_enabled
                || self.snap.surround_enabled
                || self.snap.comp_enabled
                || self.snap.conv_enabled
                || self.snap.reverb_enabled
                || self.snap.limiter_enabled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_effects_are_all_disabled_and_bit_transparent() {
        let shared = Arc::new(EffectsShared::new());
        let settings = EffectsChainSettings::default();
        assert!(!settings.any_active(), "默认不得同时开启任何效果器");
        shared.publish(&settings, 48_000, 80);

        let mut proc = EffectsProcessor::new(shared);
        let orig: Vec<f32> = (0..256).map(|i| ((i as f32) * 0.1).sin() * 0.5).collect();
        let mut buf = orig.clone();
        proc.process(
            &mut buf,
            AudioStreamFormat {
                sample_rate: 48_000,
                channels: 2,
            },
        );
        assert_eq!(buf, orig, "全部关闭时必须 100% 原样直通");
    }

    #[test]
    fn crossfeed_blends_hard_panned_left_signal_into_right_channel() {
        let shared = Arc::new(EffectsShared::new());
        let mut settings = EffectsChainSettings::default();
        settings.crossfeed.enabled = true;
        settings.crossfeed.cutoff_hz = 700.0;
        settings.crossfeed.feed_db = 4.5;
        shared.publish(&settings, 48_000, 80);

        let mut proc = EffectsProcessor::new(shared);
        // 仅左声道输入 250Hz 低频纯音，右声道全 0：开启 bs2b 交叉馈送后右声道必须出现绕头低频分量
        let mut buf = vec![0.0f32; 4096 * 2];
        for i in 0..4096 {
            buf[i * 2] = 0.5 * (2.0 * std::f32::consts::PI * 250.0 * i as f32 / 48_000.0).sin();
            buf[i * 2 + 1] = 0.0;
        }
        proc.process(
            &mut buf,
            AudioStreamFormat {
                sample_rate: 48_000,
                channels: 2,
            },
        );
        let right_rms: f32 = (buf[2000..]
            .chunks_exact(2)
            .map(|f| f[1] * f[1])
            .sum::<f32>()
            / 1048.0)
            .sqrt();
        assert!(
            right_rms > 0.05,
            "bs2b 交叉馈送应将左声道 250Hz 低频自然馈入右耳，实测右声道 RMS={right_rms}"
        );
    }

    #[test]
    fn brickwall_limiter_prevents_peaks_above_ceiling_and_reports_latency() {
        let shared = Arc::new(EffectsShared::new());
        let mut settings = EffectsChainSettings::default();
        settings.limiter.enabled = true;
        settings.limiter.ceiling_db = -3.0; // ~0.7079
        settings.limiter.lookahead_ms = 1.0; // 48 frames @ 48kHz
        shared.publish(&settings, 48_000, 80);

        let mut proc = EffectsProcessor::new(shared);
        let mut buf: Vec<f32> = (0..2048)
            .flat_map(|i| {
                let s = 1.6 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 48_000.0).sin();
                [s, -s]
            })
            .collect();
        proc.process(
            &mut buf,
            AudioStreamFormat {
                sample_rate: 48_000,
                channels: 2,
            },
        );
        assert_eq!(proc.latency_frames(), 48);
        let ceiling_lin = 10.0_f32.powf(-3.0 / 20.0) + 1e-4;
        assert!(
            buf.iter().all(|s| s.abs() <= ceiling_lin),
            "砖墙限制器输出绝不得超过 -3 dBFS 天花板"
        );
    }
}
