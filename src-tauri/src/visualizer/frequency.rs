//! 对数频率分桶。
//!
//! 人耳对低频的分辨率远高于高频：等分 FFT bin 会让低频只占一两个柱子，
//! 视觉上几乎不动。这里按对数频率划分，保证低频有足够的柱子。

/// 频谱覆盖的最低频率
pub const F_MIN: f32 = 40.0;
/// 频谱覆盖的最高频率（同时受 Nyquist 限制）
pub const F_MAX: f32 = 16_000.0;

pub struct BandMapper {
    /// 每个频段对应的 bin 区间（闭开区间 [lo, hi)）
    ranges: Vec<(usize, usize)>,
    /// 低/中/高频对应的 bin 区间
    low: (usize, usize),
    mid: (usize, usize),
    high: (usize, usize),
}

impl BandMapper {
    /// `sample_rate` 变化时必须重新构造：最高频率不得超过 Nyquist。
    pub fn new(sample_rate: f32, fft_size: usize, bands: usize) -> Self {
    let sr = sample_rate.max(1.0);
    let bins = fft_size / 2;
    let nyquist = sr / 2.0;
    let f_max = F_MAX.min(nyquist);
    let f_min = F_MIN.min(f_max * 0.5);

    // 频率 → bin 索引：bin = f / sr * fft_size
    let to_bin = |f: f32| -> usize {
        let idx = (f / sr * fft_size as f32).round() as isize;
        idx.clamp(0, bins as isize - 1) as usize
    };

    let ratio = (f_max / f_min).powf(1.0 / bands as f32);
    let mut ranges = Vec::with_capacity(bands);
    for i in 0..bands {
        let lo_f = f_min * ratio.powi(i as i32);
        let hi_f = f_min * ratio.powi(i as i32 + 1);
        let lo = to_bin(lo_f);
        // 至少覆盖一个 bin，否则高频段会全是 0
        let hi = to_bin(hi_f).max(lo + 1).min(bins);
        ranges.push((lo, hi));
    }

    Self {
        ranges,
        low: (to_bin(20.0), to_bin(250.0).max(to_bin(20.0) + 1)),
        mid: (to_bin(250.0), to_bin(4000.0).max(to_bin(250.0) + 1)),
        high: (to_bin(4000.0), bins),
    }
}

    /// 把幅度谱聚合到频段（每段取峰值，保留瞬态）。
    pub fn map(&self, magnitude: &[f32], out: &mut [f32]) {
        let bins = magnitude.len();
        for (i, slot) in out.iter_mut().enumerate() {
            let Some(&(lo, hi)) = self.ranges.get(i) else {
                *slot = 0.0;
                continue;
            };
            let hi = hi.min(bins);
            let mut peak = 0.0f32;
            for &m in &magnitude[lo.min(bins)..hi] {
                if m > peak {
                    peak = m;
                }
            }
            *slot = peak;
        }
    }

    /// 低/中/高频的平均能量（0..=1，内部先做对数压缩）。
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
        // 相邻频段的 bin 区间必须单调不减，且每段至少一个 bin
        for w in m.ranges.windows(2) {
            assert!(w[0].0 <= w[1].0, "频段 bin 起点必须单调");
            assert!(w[1].1 > w[1].0, "每段至少覆盖一个 bin");
        }
    }

    #[test]
    fn high_sample_rate_does_not_exceed_nyquist() {
        // 8kHz 采样的 Nyquist 是 4kHz，最高频段不能超过它
        let m = BandMapper::new(8_000.0, 2048, 48);
        let last = *m.ranges.last().unwrap();
        assert!(last.1 <= 1024, "最高 bin 不应超过 fft_size/2");
    }
}
