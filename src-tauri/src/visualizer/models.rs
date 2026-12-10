//! 频谱数据模型（前后端唯一契约）。

use serde::Serialize;

/// 固定频段数量。前端所有可视化模式共用同一份数据。
pub const BAND_COUNT: usize = 48;

/// 一帧频谱分析结果。
///
/// 所有字段都在后端做过 NaN / Infinity / 范围检查，前端可以直接用。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpectrumFrame {
    /// 单调递增帧号：前端用它判断是否收到新帧（相同则不重绘）
    pub sequence: u64,
    pub timestamp_ms: u64,
    /// 产生这一帧时的输出采样率（Hz）
    pub sample_rate: u32,
    /// 48 个频段的能量（0..=1，已做 Attack/Release 平滑）
    pub band_levels: Vec<f32>,
    /// 低频能量（20–250 Hz）
    pub low_energy: f32,
    /// 中频能量（250–4000 Hz）
    pub mid_energy: f32,
    /// 高频能量（4000 Hz 以上）
    pub high_energy: f32,
    /// 整帧 RMS
    pub overall_rms: f32,
    /// 节拍脉冲（0..=1，检测到瞬态时抬起并指数回落）
    pub beat_pulse: f32,
}

impl SpectrumFrame {
    /// 静音帧：暂停/停止时推这个，让前端平滑归零而不是突然消失。
    pub fn silent(sequence: u64, timestamp_ms: u64, sample_rate: u32) -> Self {
        Self {
            sequence,
            timestamp_ms,
            sample_rate,
            band_levels: vec![0.0; BAND_COUNT],
            low_energy: 0.0,
            mid_energy: 0.0,
            high_energy: 0.0,
            overall_rms: 0.0,
            beat_pulse: 0.0,
        }
    }
}

/// 把任意浮点收敛到 0..=1，顺便清掉 NaN / Infinity。
///
/// 频谱链路上任何一个除法都可能产生非有限值，统一在这里兜住，
/// 避免 NaN 传到前端后 Canvas 画出乱码或整帧丢失。
pub fn sanitize(v: f32) -> f32 {
    if !v.is_finite() {
        return 0.0;
    }
    v.clamp(0.0, 1.0)
}
