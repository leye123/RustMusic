//! 统一实时音频 DSP 处理接口、无锁参数平滑器与处理链路性能/电平遥测。
//!
//! 架构准则：
//! 1. **硬实时安全**：`DspProcessor::process` 在实时音频路径中执行，严禁堆内存分配、
//!    严禁阻塞锁（`Mutex::lock`）、严禁磁盘或网络 I/O。所有延迟线与滤波状态均在
//!    `prepare()` 阶段预分配完毕。
//! 2. **无爆音参数过渡**：提供单极点指数平滑器 `ParamSmoother`，增益、声道平衡与混音权重
//!    在变化时按样本平滑逼近目标值，彻底消除阶跃引起的拉链噪声（Zipper Noise）与爆音。
//! 3. **链路可观测性**：`PipelineTelemetry` 以全原子变量记录实时左右声道 RMS/Peak、削波计数、
//!    回调处理耗时（微秒）与实时预算负载百分比，UI 侧随时无锁读取。

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

/// 处理链路内的音频流规格描述。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioStreamFormat {
    pub sample_rate: u32,
    pub channels: usize,
}

impl Default for AudioStreamFormat {
    fn default() -> Self {
        Self {
            sample_rate: 48_000,
            channels: 2,
        }
    }
}

/// 统一实时 DSP 音频处理器接口。
///
/// 任何新增音效（EQ、压缩器、限制器、混响、交叉馈送、立体声扩展、声道混音等）
/// 只需实现此接口即可接入 `AudioDspChain`，无需改动播放引擎与输出后端。
pub trait DspProcessor: Send {
    /// 处理器唯一标识（如 `"eq"`、`"compressor"`、`"reverb"`）
    fn id(&self) -> &'static str;

    /// 采样率或声道数变化时预先分配缓冲并重算滤波系数（非实时或流切换点调用）
    fn prepare(&mut self, format: AudioStreamFormat);

    /// 就地处理一段交错 `f32` PCM 数据（`frames = buffer.len() / channels`）。
    /// 必须保证零内存分配、零阻塞锁、零系统调用。
    fn process(&mut self, buffer: &mut [f32], format: AudioStreamFormat);

    /// 清空内部历史状态（如 Seek、切歌、从旁路恢复时清除延迟线残响）
    fn reset(&mut self);

    /// 该模块引入的固有算法延迟（单位：采样帧，例如前瞻限制器或线性相位卷积）
    fn latency_frames(&self) -> u32 {
        0
    }

    /// 当前模块是否处于激活状态
    fn is_enabled(&self) -> bool;
}

/// 单极点指数参数平滑器：避免实时调整增益/声像时产生阶跃爆音。
#[derive(Debug, Clone, Copy)]
pub struct ParamSmoother {
    current: f32,
    target: f32,
    /// 每样本平滑系数 `alpha = 1 - exp(-1 / (tau_sec * sr))`
    alpha: f32,
}

impl ParamSmoother {
    pub fn new(initial: f32, smooth_time_ms: f32, sample_rate: u32) -> Self {
        let mut s = Self {
            current: initial,
            target: initial,
            alpha: 1.0,
        };
        s.set_time_ms(smooth_time_ms, sample_rate);
        s
    }

    pub fn set_time_ms(&mut self, smooth_time_ms: f32, sample_rate: u32) {
        let sr = sample_rate.max(1) as f32;
        let samples = (smooth_time_ms.max(0.0) * 0.001 * sr).max(1.0);
        if smooth_time_ms <= 0.05 {
            self.alpha = 1.0;
        } else {
            self.alpha = (1.0 - (-1.0 / samples).exp()).clamp(0.000_01, 1.0);
        }
    }

    #[inline]
    pub fn set_target(&mut self, target: f32) {
        if target.is_finite() {
            self.target = target;
        }
    }

    #[inline]
    pub fn snap_to(&mut self, value: f32) {
        if value.is_finite() {
            self.current = value;
            self.target = value;
        }
    }

    #[inline]
    pub fn current(&self) -> f32 {
        self.current
    }

    #[inline]
    pub fn target(&self) -> f32 {
        self.target
    }

    #[inline]
    pub fn is_settled(&self) -> bool {
        (self.current - self.target).abs() < 1e-5
    }

    /// 推进一个样本帧并返回平滑后的当前值。
    #[inline]
    pub fn next_value(&mut self) -> f32 {
        let diff = self.target - self.current;
        if diff.abs() < 1e-6 {
            self.current = self.target;
        } else {
            self.current += diff * self.alpha;
        }
        self.current
    }
}

/// 实时处理链无锁遥测指标（音频回调写，状态/UI 线程读）。
pub struct PipelineTelemetry {
    /// 左/右声道短时 RMS 电平（0.0..=1.5）
    pub rms_left: AtomicU32,
    pub rms_right: AtomicU32,
    /// 左/右声道短时峰值电平（含峰值保持衰减）
    pub peak_left: AtomicU32,
    pub peak_right: AtomicU32,
    /// 累计发生数字削波（`|sample| > 1.0`）的样本数
    pub clipped_samples: AtomicU64,
    /// 最近一帧是否发生削波
    pub clipping_active: AtomicBool,
    /// 最近一次回调 DSP 处理耗时（微秒，指数平滑）
    pub callback_process_us: AtomicU32,
    /// 相对回调缓冲区时间预算的实时 CPU 负载百分比（0.0..=100.0）
    pub realtime_cpu_pct: AtomicU32,
    /// 当前整条 DSP 处理链总延迟（采样帧）
    pub chain_latency_frames: AtomicU32,
    /// 最近一次回调处理的采样帧数
    pub last_buffer_frames: AtomicU32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TelemetrySnapshot {
    pub rms_left: f32,
    pub rms_right: f32,
    pub peak_left: f32,
    pub peak_right: f32,
    pub clipped_samples: u64,
    pub clipping_active: bool,
    pub callback_process_us: f32,
    pub realtime_cpu_pct: f32,
    pub chain_latency_frames: u32,
    pub last_buffer_frames: u32,
}

impl Default for PipelineTelemetry {
    fn default() -> Self {
        Self::new()
    }
}

impl PipelineTelemetry {
    pub fn new() -> Self {
        Self {
            rms_left: AtomicU32::new(0.0f32.to_bits()),
            rms_right: AtomicU32::new(0.0f32.to_bits()),
            peak_left: AtomicU32::new(0.0f32.to_bits()),
            peak_right: AtomicU32::new(0.0f32.to_bits()),
            clipped_samples: AtomicU64::new(0),
            clipping_active: AtomicBool::new(false),
            callback_process_us: AtomicU32::new(0.0f32.to_bits()),
            realtime_cpu_pct: AtomicU32::new(0.0f32.to_bits()),
            chain_latency_frames: AtomicU32::new(0),
            last_buffer_frames: AtomicU32::new(0),
        }
    }

    /// 暂停或停止时清零瞬时电平（保留历史累计削波计数直到用户重置或换曲）。
    #[inline]
    pub fn clear_levels(&self) {
        let z = 0.0f32.to_bits();
        self.rms_left.store(z, Ordering::Relaxed);
        self.rms_right.store(z, Ordering::Relaxed);
        self.peak_left.store(z, Ordering::Relaxed);
        self.peak_right.store(z, Ordering::Relaxed);
        self.clipping_active.store(false, Ordering::Relaxed);
        self.callback_process_us.store(z, Ordering::Relaxed);
        self.realtime_cpu_pct.store(z, Ordering::Relaxed);
    }

    pub fn reset_clip_counter(&self) {
        self.clipped_samples.store(0, Ordering::Relaxed);
        self.clipping_active.store(false, Ordering::Relaxed);
    }

    /// 在最终输出钳位前统计左右声道电平、检测并钳制削波，记录回调耗时与实时 CPU 占比。
    pub fn record_output_block(
        &self,
        data: &mut [f32],
        channels: usize,
        sample_rate: u32,
        elapsed_us: f32,
        latency_frames: u32,
    ) {
        let ch = channels.max(1);
        let frames = data.len() / ch;
        self.last_buffer_frames.store(frames as u32, Ordering::Relaxed);
        self.chain_latency_frames.store(latency_frames, Ordering::Relaxed);

        if frames == 0 {
            self.clear_levels();
            return;
        }

        let mut sum_l = 0.0f32;
        let mut sum_r = 0.0f32;
        let mut peak_l = 0.0f32;
        let mut peak_r = 0.0f32;
        let mut clips = 0u64;

        for frame in data.chunks_exact_mut(ch) {
            for (c, s) in frame.iter_mut().enumerate() {
                let v = if s.is_finite() { *s } else { 0.0 };
                let abs_v = v.abs();
                if abs_v > 1.000_1 {
                    clips += 1;
                }
                let clamped = v.clamp(-1.0, 1.0);
                *s = clamped;
                if c == 0 {
                    sum_l += clamped * clamped;
                    if abs_v > peak_l {
                        peak_l = abs_v;
                    }
                }
                if c == 1 || (ch == 1 && c == 0) {
                    sum_r += clamped * clamped;
                    if abs_v > peak_r {
                        peak_r = abs_v;
                    }
                }
            }
        }

        let rms_l = (sum_l / frames as f32).sqrt();
        let rms_r = (sum_r / frames as f32).sqrt();

        // 峰值带轻微保持回落，便于 UI 捕捉瞬态峰值
        let prev_pl = f32::from_bits(self.peak_left.load(Ordering::Relaxed));
        let prev_pr = f32::from_bits(self.peak_right.load(Ordering::Relaxed));
        let out_pl = peak_l.max(prev_pl * 0.88).min(2.0);
        let out_pr = peak_r.max(prev_pr * 0.88).min(2.0);

        self.rms_left.store(rms_l.to_bits(), Ordering::Relaxed);
        self.rms_right.store(rms_r.to_bits(), Ordering::Relaxed);
        self.peak_left.store(out_pl.to_bits(), Ordering::Relaxed);
        self.peak_right.store(out_pr.to_bits(), Ordering::Relaxed);

        if clips > 0 {
            self.clipped_samples.fetch_add(clips, Ordering::Relaxed);
            self.clipping_active.store(true, Ordering::Relaxed);
        } else {
            self.clipping_active.store(false, Ordering::Relaxed);
        }

        let prev_us = f32::from_bits(self.callback_process_us.load(Ordering::Relaxed));
        let smooth_us = if prev_us <= 0.01 {
            elapsed_us
        } else {
            prev_us * 0.85 + elapsed_us * 0.15
        };
        let budget_us = (frames as f32 / sample_rate.max(1) as f32) * 1_000_000.0;
        let cpu_pct = if budget_us > 1.0 {
            ((smooth_us / budget_us) * 100.0).clamp(0.0, 100.0)
        } else {
            0.0
        };
        self.callback_process_us
            .store(smooth_us.to_bits(), Ordering::Relaxed);
        self.realtime_cpu_pct
            .store(cpu_pct.to_bits(), Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> TelemetrySnapshot {
        TelemetrySnapshot {
            rms_left: f32::from_bits(self.rms_left.load(Ordering::Relaxed)),
            rms_right: f32::from_bits(self.rms_right.load(Ordering::Relaxed)),
            peak_left: f32::from_bits(self.peak_left.load(Ordering::Relaxed)),
            peak_right: f32::from_bits(self.peak_right.load(Ordering::Relaxed)),
            clipped_samples: self.clipped_samples.load(Ordering::Relaxed),
            clipping_active: self.clipping_active.load(Ordering::Relaxed),
            callback_process_us: f32::from_bits(self.callback_process_us.load(Ordering::Relaxed)),
            realtime_cpu_pct: f32::from_bits(self.realtime_cpu_pct.load(Ordering::Relaxed)),
            chain_latency_frames: self.chain_latency_frames.load(Ordering::Relaxed),
            last_buffer_frames: self.last_buffer_frames.load(Ordering::Relaxed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn param_smoother_converges_monotonically_without_overshoot() {
        let mut s = ParamSmoother::new(0.0, 10.0, 48_000);
        s.set_target(1.0);
        let mut prev = 0.0f32;
        for _ in 0..4_800 {
            let v = s.next_value();
            assert!(v >= prev && v <= 1.0, "平滑器应单调无过冲逼近目标，实际 {v}");
            prev = v;
        }
        assert!(prev > 0.999, "100ms（10 倍时间常数）后应收敛到 1.0，实际 {prev}");
    }

    #[test]
    fn telemetry_detects_and_clamps_clipping_and_computes_stereo_levels() {
        let t = PipelineTelemetry::new();
        let mut buf = [0.5f32, -1.25f32, 0.5f32, 1.40f32];
        t.record_output_block(&mut buf, 2, 48_000, 12.0, 64);
        assert_eq!(buf, [0.5, -1.0, 0.5, 1.0], "超出 ±1.0 的样本应被安全钳位");
        let snap = t.snapshot();
        assert_eq!(snap.clipped_samples, 2);
        assert!(snap.clipping_active);
        assert!((snap.rms_left - 0.5).abs() < 1e-4);
        assert!((snap.rms_right - 1.0).abs() < 1e-4);
        assert!(snap.peak_right > 1.35);
    }

    #[test]
    fn high_sample_rate_192khz_and_rapid_eq_switching_remain_stable_and_finite() {
        use crate::audio::channel::{convert_channels_interleaved, ChannelSettings};
        use crate::audio::effects::{EffectsChainSettings, EffectsProcessor, EffectsShared};
        use crate::audio::eq::{EqMode, EqProcessor, EqSettings, EqShared};
        use std::sync::Arc;

        // 稳定性验证 1：192kHz 高采样率下高频切换 31 段 EQ 参数 100 次，不能产生 NaN/Inf 或发散
        let eq_shared = EqShared::new();
        let mut eq_proc = EqProcessor::new(2);
        let mut cfg = EqSettings::from_mode(EqMode::Graphic31, true);
        let mut buf = vec![0.0f32; 512 * 2];
        for step in 0..100 {
            for (i, b) in cfg.bands.iter_mut().enumerate() {
                b.gain = (((step + i) % 13) as f32 - 6.0) * 1.2;
            }
            eq_shared.publish(&cfg, 192_000.0);
            for n in 0..512 {
                let v = 0.4 * (2.0 * std::f32::consts::PI * 1_000.0 * n as f32 / 192_000.0).sin();
                buf[n * 2] = v;
                buf[n * 2 + 1] = -v;
            }
            eq_proc.process(&mut buf, &eq_shared);
            assert!(buf.iter().all(|s| s.is_finite() && s.abs() < 4.0));
        }

        // 稳定性验证 2：7.1 (8 声道) 下混 + 192kHz 全音效链运行无越界、无发散
        let ch_cfg = ChannelSettings::default();
        let src_71 = vec![0.25f32; 512 * 8];
        let mut stereo = Vec::new();
        convert_channels_interleaved(&src_71, 8, 2, &ch_cfg, &mut stereo);
        assert_eq!(stereo.len(), 512 * 2);

        let fx_shared = Arc::new(EffectsShared::new());
        let mut fx_cfg = EffectsChainSettings::default();
        fx_cfg.bass_boost.enabled = true;
        fx_cfg.crossfeed.enabled = true;
        fx_cfg.reverb.enabled = true;
        fx_cfg.limiter.enabled = true;
        fx_shared.publish(&fx_cfg, 192_000, 80);
        let mut fx_proc = EffectsProcessor::new(fx_shared);
        let fmt = AudioStreamFormat {
            sample_rate: 192_000,
            channels: 2,
        };
        fx_proc.prepare(fmt);
        fx_proc.process(&mut stereo, fmt);
        assert!(stereo.iter().all(|s| s.is_finite() && s.abs() <= 1.05));
    }

    #[test]
    fn benchmark_all_dsp_modules_per_stage() {
        use crate::audio::channel::{
            convert_channels_interleaved, ChannelOutputMode, ChannelProcessor, ChannelSettings,
            ChannelShared,
        };
        use crate::audio::effects::{EffectsChainSettings, EffectsProcessor, EffectsShared};
        use crate::audio::eq::{EqMode, EqProcessor, EqSettings, EqShared};
        use crate::audio::fade::{FadeCurve, RealtimeFadeControl, RealtimeFadeEnvelope};
        use crate::audio::loudness::EbuR128Meter;
        use crate::audio::resampler::{ResampleQuality, Resampler};
        use crate::visualizer::fft::SpectrumFft;
        use crate::visualizer::models::FftWindowType;
        use std::sync::Arc;
        use std::time::Instant;

        const SR: u32 = 48_000;
        const FRAMES: usize = 512; // 10.667 ms audio callback block
        const BUDGET_US: f64 = (FRAMES as f64 / SR as f64) * 1_000_000.0;
        const ITERS: usize = 200;
        let fmt = AudioStreamFormat {
            sample_rate: SR,
            channels: 2,
        };

        let mut base = vec![0.0f32; FRAMES * 2];
        for n in 0..FRAMES {
            let t = n as f32 / SR as f32;
            base[n * 2] = 0.4 * (2.0 * std::f32::consts::PI * 220.0 * t).sin()
                + 0.3 * (2.0 * std::f32::consts::PI * 2_400.0 * t).sin();
            base[n * 2 + 1] = 0.4 * (2.0 * std::f32::consts::PI * 440.0 * t).sin()
                + 0.25 * (2.0 * std::f32::consts::PI * 5_200.0 * t).sin();
        }
        let mut buf = base.clone();

        let report = |name: &str, total_ns: u128, iters: usize| {
            let us = (total_ns as f64) / (iters as f64) / 1_000.0;
            let cpu = (us / BUDGET_US) * 100.0;
            println!("  [BENCH] {:<34} {:>8.2} us / 512f  ({:>5.2}% RT budget)", name, us, cpu);
        };

        println!("\n=== RustMusic Audio DSP Per-Module Benchmark (48kHz Stereo, 512 frames = 10.67ms) ===");

        // 1. EQ (5 / 10 / 15 / 31 bands)
        for (mode, label) in [
            (EqMode::Graphic5, "EQ 5-Band Biquad"),
            (EqMode::Graphic10, "EQ 10-Band Biquad"),
            (EqMode::Graphic15, "EQ 15-Band Biquad"),
            (EqMode::Graphic31, "EQ 31-Band ISO 1/3-Octave"),
        ] {
            let shared = EqShared::new();
            let mut s = EqSettings::from_mode(mode, true);
            for (i, b) in s.bands.iter_mut().enumerate() {
                b.gain = if i % 2 == 0 { 3.0 } else { -2.0 };
            }
            shared.publish(&s, SR as f32);
            let mut proc = EqProcessor::new(2);
            buf.copy_from_slice(&base);
            proc.process(&mut buf, &shared); // warmup
            let t0 = Instant::now();
            for _ in 0..ITERS {
                buf.copy_from_slice(&base);
                proc.process(&mut buf, &shared);
            }
            report(label, t0.elapsed().as_nanos(), ITERS);
        }

        // 2. Each of the 9 DSP Effects independently
        type EffectEnabler = fn(&mut EffectsChainSettings);
        let effect_cases: &[(&str, EffectEnabler)] = &[
            ("Effect: BassBoost", |c| c.bass_boost.enabled = true),
            ("Effect: Loudness Compensation", |c| c.loudness.enabled = true),
            ("Effect: Stereo Widener", |c| c.stereo_widener.enabled = true),
            ("Effect: bs2b Crossfeed", |c| c.crossfeed.enabled = true),
            ("Effect: Virtual Surround", |c| c.virtual_surround.enabled = true),
            ("Effect: Compressor", |c| c.compressor.enabled = true),
            ("Effect: Convolution (256-tap)", |c| c.convolution.enabled = true),
            ("Effect: Freeverb Reverb", |c| c.reverb.enabled = true),
            ("Effect: Lookahead Limiter", |c| c.limiter.enabled = true),
        ];
        for &(label, enable_fn) in effect_cases {
            let shared = Arc::new(EffectsShared::new());
            let mut cfg = EffectsChainSettings::default();
            enable_fn(&mut cfg);
            shared.publish(&cfg, SR, 70);
            let mut proc = EffectsProcessor::new(shared);
            proc.prepare(fmt);
            proc.process(&mut buf, fmt);
            let t0 = Instant::now();
            for _ in 0..ITERS {
                buf.copy_from_slice(&base);
                proc.process(&mut buf, fmt);
            }
            report(label, t0.elapsed().as_nanos(), ITERS);
        }

        // 3. Channel Balance + Routing & 5.1 ITU-R BS.775 Downmix
        {
            let ch_shared = Arc::new(ChannelShared::new());
            let cfg = ChannelSettings {
                balance: 0.25,
                mode: ChannelOutputMode::Stereo,
                gain_left_db: 1.5,
                ..Default::default()
            };
            ch_shared.publish(&cfg);
            let mut proc = ChannelProcessor::new(ch_shared, SR);
            proc.prepare(fmt);
            let t0 = Instant::now();
            for _ in 0..ITERS {
                buf.copy_from_slice(&base);
                proc.process(&mut buf, fmt);
            }
            report("Channel Balance & Smoothed Matrix", t0.elapsed().as_nanos(), ITERS);

            let src_51 = vec![0.3f32; FRAMES * 6];
            let mut down = Vec::with_capacity(FRAMES * 2);
            let t1 = Instant::now();
            for _ in 0..ITERS {
                convert_channels_interleaved(&src_51, 6, 2, &cfg, &mut down);
            }
            report("Downmix 5.1 -> 2.0 (ITU BS.775)", t1.elapsed().as_nanos(), ITERS);
        }

        // 4. Realtime PCM Fade Envelope
        {
            let ctrl = RealtimeFadeControl::new();
            ctrl.trigger_fade_in(500, FadeCurve::EqualPower);
            let mut env = RealtimeFadeEnvelope::new();
            let t0 = Instant::now();
            for _ in 0..ITERS {
                buf.copy_from_slice(&base);
                env.process(&mut buf, 2, SR, &ctrl);
            }
            report("PCM Fade Envelope (EqualPower)", t0.elapsed().as_nanos(), ITERS);
        }

        // 5. Resampler (44.1kHz -> 48kHz across all 4 quality tiers)
        for (q, label) in [
            (ResampleQuality::FastLinear, "Resampler 44.1->48k FastLinear"),
            (ResampleQuality::Balanced32, "Resampler 44.1->48k Balanced32"),
            (ResampleQuality::High64, "Resampler 44.1->48k High64"),
            (ResampleQuality::Ultra128, "Resampler 44.1->48k Ultra128"),
        ] {
            let mut r = Resampler::with_quality(44_100, 48_000, 2, 2, q);
            let mut out = Vec::with_capacity(FRAMES * 4);
            let t0 = Instant::now();
            for _ in 0..ITERS {
                out.clear();
                r.process(&base, 44_100, 2, &mut out);
            }
            report(label, t0.elapsed().as_nanos(), ITERS);
        }

        // 6. FFT Spectrum Analysis (2048 / 4096 / 8192)
        for sz in [2048usize, 4096, 8192] {
            let mut fft = SpectrumFft::with_window(sz, FftWindowType::Hann);
            let inp = vec![0.25f32; sz];
            let _ = fft.process(&inp);
            let t0 = Instant::now();
            for _ in 0..50 {
                let _ = std::hint::black_box(fft.process(&inp));
            }
            let us = (t0.elapsed().as_nanos() as f64) / 50.0 / 1_000.0;
            println!("  [BENCH] FFT {:<30} {:>8.2} us / frame (off-audio thread)", sz, us);
        }

        // 7. EBU R128 + 4x True Peak offline scanner throughput
        {
            let mut meter = EbuR128Meter::new(SR, 2);
            let one_sec = vec![0.3f32; SR as usize * 2];
            let t0 = Instant::now();
            meter.process_interleaved(&one_sec);
            let _ = meter.finalize();
            let ms = t0.elapsed().as_secs_f64() * 1_000.0;
            println!("  [BENCH] EBU R128 + 4x TruePeak (1s audio) {:>7.2} ms ({:.1}x realtime)", ms, 1000.0 / ms.max(0.01));
        }
    }
}
