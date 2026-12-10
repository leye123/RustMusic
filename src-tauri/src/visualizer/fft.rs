//! FFT 计算：Hann 窗 + 幅度谱。
//!
//! 所有缓冲区在构造时一次性分配，分析循环里不再申请内存——
//! 这是文档「FFT Planner、FFT 缓冲区和 Scratch 缓冲区应在初始化时准备好」的要求。

use std::sync::Arc;

use rustfft::num_complex::Complex32;
use rustfft::{Fft, FftPlanner};

pub struct SpectrumFft {
    size: usize,
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    input: Vec<Complex32>,
    scratch: Vec<Complex32>,
    /// 幅度谱长度 = size / 2
    magnitude: Vec<f32>,
}

impl SpectrumFft {
    pub fn new(size: usize) -> Self {
        let mut planner = FftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(size);
        let scratch = vec![Complex32::new(0.0, 0.0); fft.get_inplace_scratch_len()];
        // Hann 窗：减少直接截断带来的频谱泄漏
        let window = (0..size)
            .map(|i| {
                let x = std::f32::consts::TAU * i as f32 / size as f32;
                0.5 - 0.5 * x.cos()
            })
            .collect();
        Self {
            size,
            fft,
            window,
            input: vec![Complex32::new(0.0, 0.0); size],
            scratch,
            magnitude: vec![0.0; size / 2],
        }
    }

    pub fn size(&self) -> usize {
        self.size
    }

    /// 对一窗单声道样本做 FFT，返回幅度谱（长度 size/2）。
    ///
    /// 样本不足 size 时按 0 补齐；多余部分忽略。
    pub fn process(&mut self, samples: &[f32]) -> &[f32] {
        for (i, slot) in self.input.iter_mut().enumerate() {
            let s = samples.get(i).copied().unwrap_or(0.0);
            *slot = Complex32::new(s * self.window[i], 0.0);
        }
        self.fft.process_with_scratch(&mut self.input, &mut self.scratch);
        for (i, slot) in self.magnitude.iter_mut().enumerate() {
            *slot = self.input[i].norm();
        }
        &self.magnitude
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1kHz 纯音在 48kHz 下的 FFT 峰应落在 1000Hz 对应的 bin 附近。
    #[test]
    fn pure_tone_peaks_at_the_right_bin() {
        let size = 2048;
        let sr = 48_000.0f32;
        let mut fft = SpectrumFft::new(size);
        let samples: Vec<f32> = (0..size)
            .map(|i| (std::f32::consts::TAU * 1000.0 * i as f32 / sr).sin())
            .collect();
        let mag = fft.process(&samples);

        let peak = mag
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
            .map(|(i, _)| i)
            .unwrap();
        let peak_hz = peak as f32 * sr / size as f32;
        assert!(
            (peak_hz - 1000.0).abs() < 40.0,
            "1kHz 纯音的峰值应落在 1000Hz 附近，实际 {} Hz",
            peak_hz
        );
    }

    #[test]
    fn silence_produces_zero_magnitude() {
        let mut fft = SpectrumFft::new(512);
        let mag = fft.process(&[0.0f32; 512]);
        assert!(mag.iter().all(|m| *m < 1e-3), "静音不应产生可见频谱");
    }
}
