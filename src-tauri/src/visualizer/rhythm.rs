//! 节奏响应：谱通量瞬态检测 + 节拍脉冲。
//!
//! 文档要求「不能仅仅因为低频能量增大就直接判定为节拍」。
//! 这里用 Spectral Flux（相邻帧的正向频谱变化量）配合自适应阈值：
//! 只有当前通量显著高于近期均值时才产生一次脉冲。
//!
//! 第一版只做视觉响应，不输出 BPM 数值——缺乏可靠证据时显示 BPM 属于虚报。

pub struct RhythmState {
    prev: Vec<f32>,
    /// 是否已经用第一帧填过历史。
    ///
    /// 没有这一步的话，「从无到有」的第一帧会被当成一次巨大瞬态，
    /// 播放一开始就误报一次鼓点（这是实测抓到的缺陷）。
    initialized: bool,
    /// 近期通量的指数移动平均与方差（用于自适应阈值）
    flux_mean: f32,
    flux_var: f32,
    /// 当前脉冲值（0..=1）
    pulse: f32,
    /// 距离上次脉冲的帧数（抑制连击）
    cooldown: u32,
}

impl RhythmState {
    pub fn new(bins: usize) -> Self {
        Self {
            prev: vec![0.0; bins],
            initialized: false,
            flux_mean: 0.0,
            flux_var: 0.0,
            pulse: 0.0,
            cooldown: 0,
        }
    }

    pub fn reset(&mut self) {
        self.prev.iter_mut().for_each(|v| *v = 0.0);
        self.initialized = false;
        self.flux_mean = 0.0;
        self.flux_var = 0.0;
        self.pulse = 0.0;
        self.cooldown = 0;
    }

    pub fn pulse(&self) -> f32 {
        self.pulse
    }

    /// 推进一帧，返回当前脉冲值（0..=1）。
    ///
    /// `magnitude` 是当前帧幅度谱，`dt_secs` 是距上一帧的真实时间。
    pub fn update(&mut self, magnitude: &[f32], dt_secs: f32) -> f32 {
        let dt = dt_secs.clamp(0.001, 0.5);

        // 第一帧只用来建立历史基线，不参与判定：
        // 否则「从无到有」会被当成一次巨大瞬态，播放一开始就误报鼓点。
        if !self.initialized {
            for (i, slot) in self.prev.iter_mut().enumerate() {
                *slot = magnitude.get(i).copied().unwrap_or(0.0);
            }
            self.initialized = true;
            self.pulse = 0.0;
            return 0.0;
        }

        // 谱通量：只累加正向变化（能量下降不代表起音）
        let mut flux = 0.0f32;
        for (i, slot) in self.prev.iter_mut().enumerate() {
            let cur = magnitude.get(i).copied().unwrap_or(0.0);
            let d = cur - *slot;
            if d > 0.0 {
                flux += d;
            }
            *slot = cur;
        }
        // 按 bin 数量归一化，让阈值与 FFT 尺寸无关
        flux /= self.prev.len().max(1) as f32;

        // 自适应统计：指数移动平均 + 方差
        let alpha = 0.06;
        let diff = flux - self.flux_mean;
        self.flux_mean += diff * alpha;
        self.flux_var = (1.0 - alpha) * (self.flux_var + diff * diff * alpha);
        let std = self.flux_var.max(0.0).sqrt();
        // 阈值：均值 + 1.5 倍标准差，且不低于一个绝对下限
        let threshold = self.flux_mean + 1.5 * std;

        if self.cooldown > 0 {
            self.cooldown -= 1;
        }

        if self.cooldown == 0 && flux > threshold && flux > 1e-4 {
            self.pulse = 1.0;
            // 约 100ms 冷却：避免同一记鼓点连续触发多次
            self.cooldown = 3;
        }

        // 指数回落：约 250ms 衰减到 1/e
        self.pulse *= (-dt / 0.25).exp();
        if !self.pulse.is_finite() {
            self.pulse = 0.0;
        }
        self.pulse.clamp(0.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steady_signal_does_not_trigger_beats() {
        // 恒定频谱没有正向变化，不应产生脉冲（这正是否掉「低频大就是节拍」的关键）
        let mut r = RhythmState::new(64);
        let flat = vec![0.5f32; 64];
        let mut max_pulse = 0.0f32;
        for _ in 0..40 {
            max_pulse = max_pulse.max(r.update(&flat, 0.033));
        }
        assert!(max_pulse < 0.2, "稳定信号不应产生明显脉冲，实际 {}", max_pulse);
    }

    #[test]
    fn sudden_transient_triggers_pulse() {
        let mut r = RhythmState::new(64);
        let quiet = vec![0.0f32; 64];
        for _ in 0..20 {
            r.update(&quiet, 0.033);
        }
        let loud = vec![1.0f32; 64];
        let p = r.update(&loud, 0.033);
        assert!(p > 0.8, "从静音突跳到满幅应触发脉冲，实际 {}", p);
    }

    #[test]
    fn pulse_decays_after_trigger() {
        let mut r = RhythmState::new(64);
        let quiet = vec![0.0f32; 64];
        let loud = vec![1.0f32; 64];
        for _ in 0..20 {
            r.update(&quiet, 0.033);
        }
        let p0 = r.update(&loud, 0.033);
        let mut p1 = p0;
        for _ in 0..30 {
            p1 = r.update(&loud, 0.033);
        }
        assert!(p1 < p0 * 0.5, "脉冲应指数回落，{} -> {}", p0, p1);
    }
}
