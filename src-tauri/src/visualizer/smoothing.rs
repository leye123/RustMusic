//! 频谱平滑：基于时间差的 Attack / Release。
//!
//! 原始 FFT 逐帧抖动明显。这里对每个频段维护一个状态值：
//! 上升（attack）快、下降（release）慢，鼓点能立刻顶起来，尾音自然回落。
//!
//! 平滑系数按**真实时间差**计算，而不是按调用次数——
//! 这样设备抖动、掉帧都不会改变平滑手感（文档明确要求）。

pub struct BandSmoother {
    values: Vec<f32>,
    /// 上升时间常数（秒）
    attack: f32,
    /// 下降时间常数（秒）
    release: f32,
}

impl BandSmoother {
    pub fn new(bands: usize, attack: f32, release: f32) -> Self {
        Self {
            values: vec![0.0; bands],
            attack: attack.max(0.001),
            release: release.max(0.001),
        }
    }

    pub fn set_speed(&mut self, attack: f32, release: f32) {
        self.attack = attack.max(0.001);
        self.release = release.max(0.001);
    }

    pub fn reset(&mut self) {
        self.values.iter_mut().for_each(|v| *v = 0.0);
    }

    pub fn values(&self) -> &[f32] {
        &self.values
    }

    /// 用一帧原始频段能量推进状态。
    ///
    /// `input` 的值域不做限制（可以是原始幅度），但输出会被收敛到 0..=1，
    /// 因此调用方需要先把输入归一化到可比范围。
    pub fn apply(&mut self, input: &[f32], dt_secs: f32, out: &mut [f32]) {
        let dt = dt_secs.clamp(0.001, 0.5);
        for (i, slot) in self.values.iter_mut().enumerate() {
            let target = input.get(i).copied().unwrap_or(0.0);
            // 时间常数 → 指数逼近系数：k = 1 - e^(-dt / tau)
            let tau = if target > *slot { self.attack } else { self.release };
            let k = 1.0 - (-dt / tau).exp();
            let next = *slot + (target - *slot) * k;
            *slot = if next.is_finite() { next.clamp(0.0, 1.0) } else { 0.0 };
        }
        for (i, slot) in out.iter_mut().enumerate() {
            *slot = self.values.get(i).copied().unwrap_or(0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attack_is_faster_than_release() {
        let mut s = BandSmoother::new(1, 0.02, 0.30);
        let mut out = vec![0.0; 1];
        // 一步上升
        s.apply(&[1.0], 0.033, &mut out);
        let after_attack = out[0];
        // 一步下降
        s.apply(&[0.0], 0.033, &mut out);
        let after_release = out[0];
        assert!(
            after_attack > 0.5,
            "上升应在一步内接近目标（快 attack），实际 {}",
            after_attack
        );
        assert!(
            after_release > 0.5,
            "下降应明显慢于上升（慢 release），实际 {}",
            after_release
        );
    }

    #[test]
    fn silence_decays_toward_zero() {
        let mut s = BandSmoother::new(1, 0.02, 0.10);
        let mut out = vec![0.0; 1];
        s.apply(&[1.0], 0.033, &mut out);
        for _ in 0..60 {
            s.apply(&[0.0], 0.033, &mut out);
        }
        assert!(out[0] < 0.05, "静音约 2 秒后应接近 0，实际 {}", out[0]);
    }

    #[test]
    fn non_finite_input_is_sanitized() {
        let mut s = BandSmoother::new(2, 0.02, 0.10);
        let mut out = vec![0.0; 2];
        s.apply(&[f32::NAN, f32::INFINITY], 0.033, &mut out);
        assert!(out.iter().all(|v| v.is_finite()), "NaN/Inf 必须被清理");
    }
}
