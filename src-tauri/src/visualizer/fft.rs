//! 多点数（2048 / 4096 / 8192）与多窗函数（Hann / Hamming / Blackman / Blackman-Harris）FFT 引擎。
//!
//! 关键工程特性：
//! - 所有复数输入缓冲、Scratch 缓冲与窗系数表均在构造或切换 FFT 规格时一次性分配，
//!   实时分析循环内**零堆内存分配**；
//! - **相干增益（Coherent Gain）精确归一化**：按 `scale = 2.0 / sum(window)` 归一化单边谱幅度，
//!   使得幅度为 `1.0`（0 dBFS）的满幅正弦波在任意 FFT 大小（2048/4096/8192）与任意窗函数下
//!   均精确输出 `1.0`（0 dBFS），便于后续做准确的 dBFS 分贝转换。

use std::sync::Arc;

use rustfft::num_complex::Complex32;
use rustfft::{Fft, FftPlanner};

use super::models::FftWindowType;

pub struct SpectrumFft {
    size: usize,
    window_type: FftWindowType,
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    coherent_scale: f32,
    input: Vec<Complex32>,
    scratch: Vec<Complex32>,
    /// 归一化单边幅度谱（长度 = size / 2）
    magnitude: Vec<f32>,
}

pub fn build_window(size: usize, window_type: FftWindowType) -> (Vec<f32>, f32) {
    let n = size.max(2);
    let mut sum = 0.0_f64;
    let mut win = Vec::with_capacity(n);
    for i in 0..n {
        let x = std::f64::consts::TAU * (i as f64) / (n as f64);
        let w = match window_type {
            FftWindowType::Hann => 0.5 - 0.5 * x.cos(),
            FftWindowType::Hamming => 0.54 - 0.46 * x.cos(),
            FftWindowType::Blackman => 0.42 - 0.50 * x.cos() + 0.08 * (2.0 * x).cos(),
            FftWindowType::BlackmanHarris => {
                0.35875 - 0.48829 * x.cos() + 0.14128 * (2.0 * x).cos() - 0.01168 * (3.0 * x).cos()
            }
        };
        let wf = w.max(0.0) as f32;
        sum += wf as f64;
        win.push(wf);
    }
    // 单边正弦峰值 = (A / 2) * sum(w) -> 乘 2 / sum(w) 还原真实正弦幅度 A
    let scale = if sum > 1e-6 {
        (2.0 / sum) as f32
    } else {
        2.0 / n as f32
    };
    (win, scale)
}

impl SpectrumFft {
    pub fn new(size: usize) -> Self {
        Self::with_window(size, FftWindowType::Hann)
    }

    pub fn with_window(size: usize, window_type: FftWindowType) -> Self {
        let size = size.max(64).next_power_of_two();
        let mut planner = FftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(size);
        let scratch = vec![Complex32::new(0.0, 0.0); fft.get_inplace_scratch_len()];
        let (window, coherent_scale) = build_window(size, window_type);
        Self {
            size,
            window_type,
            fft,
            window,
            coherent_scale,
            input: vec![Complex32::new(0.0, 0.0); size],
            scratch,
            magnitude: vec![0.0; size / 2],
        }
    }

    pub fn reconfigure(&mut self, size: usize, window_type: FftWindowType) {
        let size = size.max(64).next_power_of_two();
        if size == self.size && window_type == self.window_type {
            return;
        }
        if size != self.size {
            let mut planner = FftPlanner::<f32>::new();
            self.fft = planner.plan_fft_forward(size);
            self.scratch
                .resize(self.fft.get_inplace_scratch_len(), Complex32::new(0.0, 0.0));
            self.input.resize(size, Complex32::new(0.0, 0.0));
            self.magnitude.resize(size / 2, 0.0);
            self.size = size;
        }
        let (win, scale) = build_window(size, window_type);
        self.window = win;
        self.coherent_scale = scale;
        self.window_type = window_type;
    }

    pub fn size(&self) -> usize {
        self.size
    }

    pub fn window_type(&self) -> FftWindowType {
        self.window_type
    }

    /// 对一窗单声道样本做加窗 FFT，返回经相干增益归一化的单边线性幅度谱（长度 `size / 2`）。
    pub fn process(&mut self, samples: &[f32]) -> &[f32] {
        for (i, slot) in self.input.iter_mut().enumerate() {
            let s = samples.get(i).copied().unwrap_or(0.0);
            *slot = Complex32::new(s * self.window[i], 0.0);
        }
        self.fft
            .process_with_scratch(&mut self.input, &mut self.scratch);
        let scale = self.coherent_scale;
        for (i, slot) in self.magnitude.iter_mut().enumerate() {
            *slot = self.input[i].norm() * scale;
        }
        &self.magnitude
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pure_tone_peaks_at_the_right_bin() {
        let size = 2048;
        let sr = 48_000.0f32;
        let mut fft = SpectrumFft::new(size);
        let samples: Vec<f32> = (0..size)
            .map(|i| (std::f32::consts::TAU * 1000.0 * i as f32 / sr).sin())
            .collect();
        let mag = fft.process(&samples);

        let (peak_idx, &peak_val) = mag
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
            .unwrap();
        let peak_hz = peak_idx as f32 * sr / size as f32;
        assert!(
            (peak_hz - 1000.0).abs() < 40.0,
            "1kHz 纯音的峰值应落在 1000Hz 附近，实际 {} Hz",
            peak_hz
        );
        assert!(
            (peak_val - 1.0).abs() < 0.18,
            "相干增益归一化后满幅正弦峰值应接近 1.0，实际 {}",
            peak_val
        );
    }

    #[test]
    fn all_fft_sizes_and_windows_normalize_full_scale_sine_consistently() {
        let sr = 48_000.0f32;
        for size in [2048usize, 4096, 8192] {
            // 取恰好落在整数 bin 上的频率（bin 64），验证零扇贝损失下的相干增益精度
            let freq = 64.0 * sr / size as f32;
            let samples: Vec<f32> = (0..size)
                .map(|i| (std::f32::consts::TAU * freq * i as f32 / sr).sin())
                .collect();
            for win in [
                FftWindowType::Hann,
                FftWindowType::Hamming,
                FftWindowType::Blackman,
                FftWindowType::BlackmanHarris,
            ] {
                let mut fft = SpectrumFft::with_window(size, win);
                let mag = fft.process(&samples);
                assert!(
                    (mag[64] - 1.0).abs() < 0.03,
                    "size={size} window={win:?} 整数 bin 满幅正弦归一化幅度应为 1.0，实测 {}",
                    mag[64]
                );
            }
        }
    }

    #[test]
    fn silence_produces_zero_magnitude() {
        let mut fft = SpectrumFft::new(512);
        let mag = fft.process(&[0.0f32; 512]);
        assert!(mag.iter().all(|m| *m < 1e-3), "静音不应产生可见频谱");
    }
}
