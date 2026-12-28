//! 声道平衡、声道输出路由与 ITU-R BS.775-3 多声道（5.1 / 7.1）规范下混矩阵。
//!
//! 职责拆分为两级，保证音质与实时响应兼得：
//! 1. **解码侧多声道规范下混（`downmix_to_target_channels`）**：
//!    当源音频为 5.1（6 声道 `L, R, C, LFE, Ls, Rs`）或 7.1（8 声道 `L, R, C, LFE, Ls, Rs, Lrs, Rrs`）
//!    而输出设备为立体声（2 声道）时，按 **ITU-R BS.775-3** 标准系数（或用户自定义矩阵）做防削波归一化下混，
//!    彻底杜绝旧实现「把所有声道包括 LFE 简单求平均导致人声萎缩或峰值削波」的缺陷。
//! 2. **实时回调侧声道平衡与路由（`ChannelProcessor` 实现 `DspProcessor`）**：
//!    支持左右平衡（Balance `-1.0..+1.0`）、单声道合并（Stereo→Mono）、左声道独奏、右声道独奏、
//!    左右声道交换（Swap L/R）、分声道静音与独立增益（`-24..+12 dB`），带 `ParamSmoother` 零爆音平滑过渡。

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::dsp::{AudioStreamFormat, DspProcessor, ParamSmoother};

/// 立体声/声道输出路由模式
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChannelOutputMode {
    #[default]
    Stereo,
    /// Stereo to Mono：等能量防削波单声道混合 `(L + R) * 0.5`
    Mono,
    /// 仅左声道输出到所有扬声器
    LeftOnly,
    /// 仅右声道输出到所有扬声器
    RightOnly,
    /// 左右声道交换
    SwapLr,
}

/// 多声道（5.1 / 7.1）下混标准策略
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DownmixMode {
    /// ITU-R BS.775-3 标准：C = -3 dB (0.7071), Ls/Rs = -3 dB (0.7071), LFE 默认静默防低频过载
    #[default]
    ItuBs775,
    /// 影院柔和环绕：C = -3 dB (0.7071), Ls/Rs = -6 dB (0.50), LFE = -12 dB (0.25)
    CinemaFold,
    /// 用户完全自定义 2×8 声道混音权重矩阵
    CustomMatrix,
}

/// 声道平衡与多声道混音完整用户配置
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelSettings {
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// 左右声道平衡：-1.0（全左）.. 0.0（居中无损）.. +1.0（全右）
    #[serde(default)]
    pub balance: f32,
    #[serde(default)]
    pub mode: ChannelOutputMode,
    #[serde(default)]
    pub mute_left: bool,
    #[serde(default)]
    pub mute_right: bool,
    /// 左声道独立增益微调（dB，-24.0..=+12.0）
    #[serde(default)]
    pub gain_left_db: f32,
    /// 右声道独立增益微调（dB，-24.0..=+12.0）
    #[serde(default)]
    pub gain_right_db: f32,
    /// 5.1 / 7.1 多声道下混模式
    #[serde(default)]
    pub downmix_mode: DownmixMode,
    /// 5.1/7.1 中置声道（Center）混音衰减（dB，默认 -3.0 dB）
    #[serde(default = "default_minus_3")]
    pub center_mix_db: f32,
    /// 5.1/7.1 环绕声道（Surround）混音衰减（dB，默认 -3.0 dB）
    #[serde(default = "default_minus_3")]
    pub surround_mix_db: f32,
    /// 5.1/7.1 低频效果声道（LFE）混入量（dB，<= -48 表示不混入 LFE，遵循 ITU-R BS.775 默认 -60 dB）
    #[serde(default = "default_lfe_off")]
    pub lfe_mix_db: f32,
    /// 下混矩阵是否自动按声道权重和归一化（开启后满幅 5.1/7.1 多声道齐奏绝不削波）
    #[serde(default = "default_true")]
    pub normalize_downmix: bool,
    /// 自定义 8 输入声道 → 左输出权重（顺序：L, R, C, LFE, Ls, Rs, Lrs, Rrs）
    #[serde(default = "default_custom_left")]
    pub custom_left: [f32; 8],
    /// 自定义 8 输入声道 → 右输出权重
    #[serde(default = "default_custom_right")]
    pub custom_right: [f32; 8],
}

const fn default_true() -> bool {
    true
}
const fn default_minus_3() -> f32 {
    -3.0
}
const fn default_lfe_off() -> f32 {
    -60.0
}
const fn default_custom_left() -> [f32; 8] {
    [
        1.0,
        0.0,
        std::f32::consts::FRAC_1_SQRT_2,
        0.0,
        std::f32::consts::FRAC_1_SQRT_2,
        0.0,
        0.5,
        0.0,
    ]
}
const fn default_custom_right() -> [f32; 8] {
    [
        0.0,
        1.0,
        std::f32::consts::FRAC_1_SQRT_2,
        0.0,
        0.0,
        std::f32::consts::FRAC_1_SQRT_2,
        0.0,
        0.5,
    ]
}

impl Default for ChannelSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            balance: 0.0,
            mode: ChannelOutputMode::Stereo,
            mute_left: false,
            mute_right: false,
            gain_left_db: 0.0,
            gain_right_db: 0.0,
            downmix_mode: DownmixMode::ItuBs775,
            center_mix_db: -3.0,
            surround_mix_db: -3.0,
            lfe_mix_db: -60.0,
            normalize_downmix: true,
            custom_left: default_custom_left(),
            custom_right: default_custom_right(),
        }
    }
}

impl ChannelSettings {
    pub fn sanitized(mut self) -> Self {
        if !self.balance.is_finite() {
            self.balance = 0.0;
        }
        self.balance = self.balance.clamp(-1.0, 1.0);
        if !self.gain_left_db.is_finite() {
            self.gain_left_db = 0.0;
        }
        self.gain_left_db = self.gain_left_db.clamp(-24.0, 12.0);
        if !self.gain_right_db.is_finite() {
            self.gain_right_db = 0.0;
        }
        self.gain_right_db = self.gain_right_db.clamp(-24.0, 12.0);
        self.center_mix_db = self.center_mix_db.clamp(-24.0, 6.0);
        self.surround_mix_db = self.surround_mix_db.clamp(-36.0, 6.0);
        self.lfe_mix_db = self.lfe_mix_db.clamp(-60.0, 6.0);
        for w in self.custom_left.iter_mut().chain(self.custom_right.iter_mut()) {
            if !w.is_finite() {
                *w = 0.0;
            }
            *w = w.clamp(-2.0, 2.0);
        }
        self
    }

    /// 计算输入 `src_ch` 到立体声 `(L_weights, R_weights)` 的实际混音系数（含可选防削波归一化）
    pub fn stereo_downmix_weights(&self, src_ch: usize) -> ([f32; 8], [f32; 8]) {
        let mut wl = [0.0f32; 8];
        let mut wr = [0.0f32; 8];
        let ch = src_ch.clamp(1, 8);

        if self.downmix_mode == DownmixMode::CustomMatrix {
            wl[..ch].copy_from_slice(&self.custom_left[..ch]);
            wr[..ch].copy_from_slice(&self.custom_right[..ch]);
        } else {
            let (c_lin, s_lin, lfe_lin) = match self.downmix_mode {
                DownmixMode::ItuBs775 => {
                    let c = 10.0_f32.powf(self.center_mix_db / 20.0);
                    let s = 10.0_f32.powf(self.surround_mix_db / 20.0);
                    let lfe = if self.lfe_mix_db <= -48.0 {
                        0.0
                    } else {
                        10.0_f32.powf(self.lfe_mix_db / 20.0)
                    };
                    (c, s, lfe)
                }
                DownmixMode::CinemaFold => (0.707_106_77, 0.50, 0.25),
                DownmixMode::CustomMatrix => unreachable!(),
            };

            match ch {
                1 => {
                    // Mono to Stereo：双声道等幅还原
                    wl[0] = 1.0;
                    wr[0] = 1.0;
                }
                2 => {
                    wl[0] = 1.0;
                    wr[1] = 1.0;
                }
                3 => {
                    // 3.0 (L, R, C)
                    wl[0] = 1.0;
                    wr[1] = 1.0;
                    wl[2] = c_lin;
                    wr[2] = c_lin;
                }
                4 => {
                    // 4.0 Quad (L, R, Ls, Rs)
                    wl[0] = 1.0;
                    wr[1] = 1.0;
                    wl[2] = s_lin;
                    wr[3] = s_lin;
                }
                5 => {
                    // 5.0 (L, R, C, Ls, Rs)
                    wl[0] = 1.0;
                    wr[1] = 1.0;
                    wl[2] = c_lin;
                    wr[2] = c_lin;
                    wl[3] = s_lin;
                    wr[4] = s_lin;
                }
                6 => {
                    // 5.1 (L, R, C, LFE, Ls, Rs) — ITU-R BS.775-3 标准声道序
                    wl[0] = 1.0;
                    wr[1] = 1.0;
                    wl[2] = c_lin;
                    wr[2] = c_lin;
                    wl[3] = lfe_lin;
                    wr[3] = lfe_lin;
                    wl[4] = s_lin;
                    wr[5] = s_lin;
                }
                7 | 8 => {
                    // 7.1 (L, R, C, LFE, Ls, Rs, Lrs, Rrs)
                    let rear_lin = s_lin * 0.707_106_77;
                    wl[0] = 1.0;
                    wr[1] = 1.0;
                    wl[2] = c_lin;
                    wr[2] = c_lin;
                    wl[3] = lfe_lin;
                    wr[3] = lfe_lin;
                    wl[4] = s_lin;
                    wr[5] = s_lin;
                    wl[6] = rear_lin;
                    if ch == 8 {
                        wr[7] = rear_lin;
                    } else {
                        wr[6] = rear_lin;
                    }
                }
                _ => {}
            }
        }

        if self.normalize_downmix && ch > 2 {
            let sum_l: f32 = wl[..ch].iter().map(|v| v.abs()).sum();
            let sum_r: f32 = wr[..ch].iter().map(|v| v.abs()).sum();
            let max_sum = sum_l.max(sum_r);
            if max_sum > 1.000_1 {
                let scale = 1.0 / max_sum;
                for i in 0..ch {
                    wl[i] *= scale;
                    wr[i] *= scale;
                }
            }
        }

        (wl, wr)
    }
}

/// 将任意 `src_ch` 交错音频帧转换为 `dst_ch` 目标声道布局（解码线程重采样前调用）
pub fn convert_channels_interleaved(
    input: &[f32],
    src_ch: usize,
    dst_ch: usize,
    settings: &ChannelSettings,
    out: &mut Vec<f32>,
) {
    let s_ch = src_ch.max(1);
    let d_ch = dst_ch.max(1);
    let frames = input.len() / s_ch;
    out.clear();
    if frames == 0 {
        return;
    }
    if s_ch == d_ch && (s_ch != 2 || settings.downmix_mode != DownmixMode::CustomMatrix) {
        out.extend_from_slice(&input[..frames * s_ch]);
        return;
    }

    out.reserve(frames * d_ch);
    if d_ch == 2 && s_ch <= 8 {
        let (wl, wr) = settings.stereo_downmix_weights(s_ch);
        for frame in input.chunks_exact(s_ch) {
            let mut l = 0.0f32;
            let mut r = 0.0f32;
            for (c, &v) in frame.iter().enumerate() {
                l += v * wl[c];
                r += v * wr[c];
            }
            out.push(l);
            out.push(r);
        }
    } else if d_ch == 1 {
        let inv = 1.0 / s_ch as f32;
        for frame in input.chunks_exact(s_ch) {
            let sum: f32 = frame.iter().sum();
            out.push(sum * inv);
        }
    } else {
        // 目标设备为多声道（如 5.1/7.1 硬件输出）而源是单声道或立体声：前两声道映射 L/R，其余填静音（不错误复制到 LFE！）
        for frame in input.chunks_exact(s_ch) {
            for d in 0..d_ch {
                let sample = if s_ch == 1 && d < 2 {
                    frame[0]
                } else if d < s_ch {
                    frame[d]
                } else {
                    0.0
                };
                out.push(sample);
            }
        }
    }
}

/// 声道人类可读名称（用于 UI 展示声道拓扑）
pub fn describe_channel_count(channels: usize) -> &'static str {
    match channels {
        0 => "未知",
        1 => "1.0 单声道 (Mono)",
        2 => "2.0 立体声 (Stereo)",
        3 => "2.1 / 3.0 三声道",
        4 => "4.0 四声道环绕 (Quad)",
        5 => "5.0 五声道环绕",
        6 => "5.1 环绕声 (L/R/C/LFE/Ls/Rs)",
        7 => "6.1 环绕声",
        8 => "7.1 环绕声 (L/R/C/LFE/Ls/Rs/Lrs/Rrs)",
        _ => "多声道阵列",
    }
}

/// 音频回调侧无锁共享声道平衡/路由矩阵（4 个输出矩阵系数 $m_{LL}, m_{LR}, m_{RL}, m_{RR}$）
pub struct ChannelShared {
    generation: AtomicU32,
    seq: AtomicU32,
    enabled: AtomicBool,
    /// `[m_ll, m_lr, m_rl, m_rr]`：
    /// `out_L = in_L * m_ll + in_R * m_lr`
    /// `out_R = in_L * m_rl + in_R * m_rr`
    matrix: [AtomicU32; 4],
}

impl Default for ChannelShared {
    fn default() -> Self {
        Self::new()
    }
}

impl ChannelShared {
    pub fn new() -> Self {
        let s = Self {
            generation: AtomicU32::new(0),
            seq: AtomicU32::new(0),
            enabled: AtomicBool::new(true),
            matrix: [
                AtomicU32::new(1.0f32.to_bits()),
                AtomicU32::new(0.0f32.to_bits()),
                AtomicU32::new(0.0f32.to_bits()),
                AtomicU32::new(1.0f32.to_bits()),
            ],
        };
        s.publish(&ChannelSettings::default());
        s
    }

    pub fn publish(&self, settings: &ChannelSettings) {
        let clean = settings.clone().sanitized();
        let (mut m_ll, mut m_lr, mut m_rl, mut m_rr) = if !clean.enabled {
            (1.0f32, 0.0f32, 0.0f32, 1.0f32)
        } else {
            match clean.mode {
                ChannelOutputMode::Stereo => (1.0, 0.0, 0.0, 1.0),
                ChannelOutputMode::Mono => (0.5, 0.5, 0.5, 0.5),
                ChannelOutputMode::LeftOnly => (1.0, 0.0, 1.0, 0.0),
                ChannelOutputMode::RightOnly => (0.0, 1.0, 0.0, 1.0),
                ChannelOutputMode::SwapLr => (0.0, 1.0, 1.0, 0.0),
            }
        };

        if clean.enabled {
            // Balance law：居中 (0.0) 时左右均为 1.0 无衰减；向右偏时衰减左声道，向左偏时衰减右声道
            let bal = clean.balance;
            let bal_l = if bal > 0.0 { 1.0 - bal } else { 1.0 };
            let bal_r = if bal < 0.0 { 1.0 + bal } else { 1.0 };
            let gl = if clean.mute_left {
                0.0
            } else {
                10.0_f32.powf(clean.gain_left_db / 20.0) * bal_l
            };
            let gr = if clean.mute_right {
                0.0
            } else {
                10.0_f32.powf(clean.gain_right_db / 20.0) * bal_r
            };
            m_ll *= gl;
            m_lr *= gl;
            m_rl *= gr;
            m_rr *= gr;
        }

        let seq = self.seq.load(Ordering::Relaxed);
        self.seq.store(seq.wrapping_add(1), Ordering::Release);
        self.enabled.store(clean.enabled, Ordering::Relaxed);
        self.matrix[0].store(m_ll.to_bits(), Ordering::Relaxed);
        self.matrix[1].store(m_lr.to_bits(), Ordering::Relaxed);
        self.matrix[2].store(m_rl.to_bits(), Ordering::Relaxed);
        self.matrix[3].store(m_rr.to_bits(), Ordering::Relaxed);
        self.seq.store(seq.wrapping_add(2), Ordering::Release);
        self.generation.fetch_add(1, Ordering::Release);
    }

    pub fn generation(&self) -> u32 {
        self.generation.load(Ordering::Acquire)
    }

    pub fn load(&self) -> Option<(bool, [f32; 4])> {
        let before = self.seq.load(Ordering::Acquire);
        if before & 1 == 1 {
            return None;
        }
        let en = self.enabled.load(Ordering::Relaxed);
        let m = [
            f32::from_bits(self.matrix[0].load(Ordering::Relaxed)),
            f32::from_bits(self.matrix[1].load(Ordering::Relaxed)),
            f32::from_bits(self.matrix[2].load(Ordering::Relaxed)),
            f32::from_bits(self.matrix[3].load(Ordering::Relaxed)),
        ];
        if self.seq.load(Ordering::Acquire) == before {
            Some((en, m))
        } else {
            None
        }
    }
}

/// 实时声道矩阵处理器（平滑系数过渡，绝无点击爆音与堆分配）
pub struct ChannelProcessor {
    shared: Arc<ChannelShared>,
    seen_gen: u32,
    enabled: bool,
    m_ll: ParamSmoother,
    m_lr: ParamSmoother,
    m_rl: ParamSmoother,
    m_rr: ParamSmoother,
}

impl ChannelProcessor {
    pub fn new(shared: Arc<ChannelShared>, sample_rate: u32) -> Self {
        Self {
            shared,
            seen_gen: 0,
            enabled: true,
            m_ll: ParamSmoother::new(1.0, 12.0, sample_rate),
            m_lr: ParamSmoother::new(0.0, 12.0, sample_rate),
            m_rl: ParamSmoother::new(0.0, 12.0, sample_rate),
            m_rr: ParamSmoother::new(1.0, 12.0, sample_rate),
        }
    }
}

impl DspProcessor for ChannelProcessor {
    fn id(&self) -> &'static str {
        "channel_mixer"
    }

    fn prepare(&mut self, format: AudioStreamFormat) {
        self.m_ll.set_time_ms(12.0, format.sample_rate);
        self.m_lr.set_time_ms(12.0, format.sample_rate);
        self.m_rl.set_time_ms(12.0, format.sample_rate);
        self.m_rr.set_time_ms(12.0, format.sample_rate);
    }

    fn process(&mut self, buffer: &mut [f32], format: AudioStreamFormat) {
        let gen = self.shared.generation();
        if gen != self.seen_gen {
            if let Some((en, m)) = self.shared.load() {
                self.enabled = en;
                self.m_ll.set_target(m[0]);
                self.m_lr.set_target(m[1]);
                self.m_rl.set_target(m[2]);
                self.m_rr.set_target(m[3]);
                self.seen_gen = gen;
            }
        }

        let ch = format.channels.max(1);
        let is_identity = self.m_ll.is_settled()
            && self.m_lr.is_settled()
            && self.m_rl.is_settled()
            && self.m_rr.is_settled()
            && (self.m_ll.current() - 1.0).abs() < 1e-5
            && self.m_lr.current().abs() < 1e-5
            && self.m_rl.current().abs() < 1e-5
            && (self.m_rr.current() - 1.0).abs() < 1e-5;
        if is_identity {
            return;
        }

        if ch >= 2 {
            for frame in buffer.chunks_exact_mut(ch) {
                let ll = self.m_ll.next_value();
                let lr = self.m_lr.next_value();
                let rl = self.m_rl.next_value();
                let rr = self.m_rr.next_value();
                let l = frame[0];
                let r = frame[1];
                frame[0] = l * ll + r * lr;
                frame[1] = l * rl + r * rr;
            }
        } else {
            for s in buffer.iter_mut() {
                let g = 0.5 * (self.m_ll.next_value() + self.m_rr.next_value());
                *s *= g;
            }
        }
    }

    fn reset(&mut self) {
        self.m_ll.snap_to(self.m_ll.target());
        self.m_lr.snap_to(self.m_lr.target());
        self.m_rl.snap_to(self.m_rl.target());
        self.m_rr.snap_to(self.m_rr.target());
    }

    fn is_enabled(&self) -> bool {
        self.enabled
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downmix_5_1_and_7_1_follow_itu_bs775_without_clipping() {
        let settings = ChannelSettings::default();
        // 5.1 满幅全 1.0 输入（包括 LFE = 1.0）：LFE 应被丢弃，且归一化后绝不超过 1.0
        let in_51 = vec![1.0f32; 6 * 16];
        let mut out_20 = Vec::new();
        convert_channels_interleaved(&in_51, 6, 2, &settings, &mut out_20);
        assert_eq!(out_20.len(), 32);
        assert!(
            out_20.iter().all(|&s| (s - 1.0).abs() < 1e-4),
            "满幅 5.1 归一化下混后幅度应精确受控于 1.0，实际 {:?}",
            &out_20[..4]
        );

        // 仅中置声道发声（C = 0.8，其余 0）：左右声道应对称且有相等能量
        let mut center_only = vec![0.0f32; 8]; // 7.1 一帧
        center_only[2] = 0.8;
        convert_channels_interleaved(&center_only, 8, 2, &settings, &mut out_20);
        assert!((out_20[0] - out_20[1]).abs() < 1e-6 && out_20[0] > 0.15);

        // 仅 LFE 发声（默认 BS.775 LFE = -60dB 关闭）：立体声输出必须为 0
        let mut lfe_only = vec![0.0f32; 6];
        lfe_only[3] = 1.0;
        convert_channels_interleaved(&lfe_only, 6, 2, &settings, &mut out_20);
        assert!(out_20[0].abs() < 1e-6 && out_20[1].abs() < 1e-6);
    }

    #[test]
    fn channel_routing_modes_and_balance_transform_pcm_accurately() {
        let shared = Arc::new(ChannelShared::new());
        let mut cfg = ChannelSettings {
            mode: ChannelOutputMode::SwapLr,
            ..Default::default()
        };
        shared.publish(&cfg);

        let mut proc = ChannelProcessor::new(shared.clone(), 48_000);
        // 先跑一次同步平滑器并 snap，直接验证稳态路由矩阵
        let mut warm = [0.2f32, 0.8f32];
        proc.process(
            &mut warm,
            AudioStreamFormat {
                sample_rate: 48_000,
                channels: 2,
            },
        );
        proc.reset();

        let mut buf = [0.25f32, 0.75f32, 0.10f32, 0.90f32];
        proc.process(
            &mut buf,
            AudioStreamFormat {
                sample_rate: 48_000,
                channels: 2,
            },
        );
        assert!((buf[0] - 0.75).abs() < 1e-5 && (buf[1] - 0.25).abs() < 1e-5);

        // Mono mix
        cfg.mode = ChannelOutputMode::Mono;
        shared.publish(&cfg);
        proc.process(
            &mut warm,
            AudioStreamFormat {
                sample_rate: 48_000,
                channels: 2,
            },
        );
        proc.reset();
        let mut stereo = [1.0f32, 0.0f32];
        proc.process(
            &mut stereo,
            AudioStreamFormat {
                sample_rate: 48_000,
                channels: 2,
            },
        );
        assert!((stereo[0] - 0.5).abs() < 1e-5 && (stereo[1] - 0.5).abs() < 1e-5);
    }
}
