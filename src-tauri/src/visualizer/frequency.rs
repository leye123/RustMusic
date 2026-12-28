//! 对数频率分桶（支持自定义最低/最高显示频率范围，自动受 Nyquist 约束）。

/// 默认最低频率
pub const F_MIN: f32 = 32.0;
/// 默认最高频率
pub const F_MAX: f32 = 18_000.0;

pub struct BandMapper {
    ranges: Vec<(usize, usize)>,
    low: (usize, usize),
    mid: (usize, usize),
    high: (usize, usize),
}

impl BandMapper {
    pub fn new(sample_rate: f32, fft_size: usize, bands: usize) -> Self {
        Self::with_range(sample_rate, fft_size, bands, F_MIN, F_MAX)
    }

    pub fn with_range(
        sample_rate: f32,
        fft_size: usize,
        bands: usize,
        min_freq_hz: f32,
        max_freq_hz: f32,
    ) -> Self {
        let sr = sample_rate.max(1.0);
        let bins = (fft_size / 2).max(2);
        let nyquist = sr / 2.0;
        let f_max = max_freq_hz.clamp(200.0, 22_000.0).min(nyquist);
        let f_min = min_freq_hz.clamp(16.0, f_max * 0.5);

        let to_bin = |f: f32| -> usize {
            let idx = (f / sr * fft_size as f32).round() as isize;
            idx.clamp(1, bins as isize - 1) as usize
        };

        let bands = bands.max(1);
        let ratio = (f_max / f_min).powf(1.0 / bands as f32);
        let mut ranges = Vec::with_capacity(bands);
        for i in 0..bands {
            let lo_f = f_min * ratio.powi(i as i32);
            let hi_f = f_min * ratio.powi(i as i32 + 1);
            let lo = to_bin(lo_f);
            let hi = to_bin(hi_f).max(lo + 1).min(bins);
            ranges.push((lo, hi));
        }

        Self {
            ranges,
            low: (to_bin(20.0), to_bin(250.0).max(to_bin(20.0) + 1).min(bins)),
            mid: (
                to_bin(250.0),
                to_bin(4000.0).max(to_bin(250.0) + 1).min(bins),
            ),
            high: (to_bin(4000.0).min(bins - 1), bins),
        }
    }

    /// 把线性幅度谱聚合到各对数频段（取区间能量与峰值融合以兼顾瞬态与密度）
    pub fn map(&self, magnitude: &[f32], out: &mut [f32]) {
        let bins = magnitude.len();
        for (i, slot) in out.iter_mut().enumerate() {
            let Some(&(lo, hi)) = self.ranges.get(i) else {
                *slot = 0.0;
                continue;
            };
            let lo_c = lo.min(bins);
            let hi_c = hi.min(bins);
            if lo_c >= hi_c {
                *slot = 0.0;
                continue;
            }
            let mut peak = 0.0f32;
            let mut sq_sum = 0.0f32;
            for &m in &magnitude[lo_c..hi_c] {
                if m > peak {
                    peak = m;
                }
                sq_sum += m * m;
            }
            let rms = (sq_sum / (hi_c - lo_c) as f32).sqrt();
            *slot = peak * 0.72 + rms * 0.28;
        }
    }

    /// 将相干归一化后的线性频段幅度转换为 dBFS 动态范围映射（0..=1）
    pub fn map_dbfs(
        &self,
        magnitude: &[f32],
        dynamic_range_db: f32,
        sensitivity: f32,
        out: &mut [f32],
    ) {
        self.map(magnitude, out);
        let dyn_db = dynamic_range_db.clamp(30.0, 105.0);
        let sens = sensitivity.clamp(0.2, 3.0);
        // 轻微参考余量：一般音乐单频段分能量约 -12 ~ -6 dBFS，补 +9 dB 使满编曲具有饱满视觉动态
        let gain_offset_db = 9.0 + (sens - 1.0) * 16.0;
        for v in out.iter_mut() {
            let lin = (*v).max(1e-6);
            let db = 20.0 * lin.log10() + gain_offset_db;
            let norm = ((db + dyn_db) / dyn_db).clamp(0.0, 1.0);
            // 轻微幂次整形让弱细节清晰而强鼓点有爆发力
            *v = norm.powf(1.35);
        }
    }

    pub fn energies(&self, magnitude: &[f32]) -> (f32, f32, f32) {
        (
            band_energy(magnitude, self.low),
            band_energy(magnitude, self.mid),
            band_energy(magnitude, self.high),
        )
    }
}

fn band_energy(magnitude: &[f32], (lo, hi): (usize, usize)) -> f32 {
    let hi = hi.min(magnitude.len());
    if lo >= hi {
        return 0.0;
    }
    let sum: f32 = magnitude[lo..hi].iter().sum();
    sum / (hi - lo) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bands_cover_increasing_frequency_ranges() {
        let m = BandMapper::new(48_000.0, 2048, 48);
        for w in m.ranges.windows(2) {
            assert!(w[0].0 <= w[1].0, "频段 bin 起点必须单调");
            assert!(w[1].1 > w[1].0, "每段至少覆盖一个 bin");
        }
    }

    #[test]
    fn high_sample_rate_does_not_exceed_nyquist() {
        let m = BandMapper::new(8_000.0, 2048, 48);
        let last = *m.ranges.last().unwrap();
        assert!(last.1 <= 1024, "最高 bin 不应超过 fft_size/2");
    }
}
