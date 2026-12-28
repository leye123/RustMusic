//! 实时频谱、立体声双通道频谱与时域波形分析：无锁采样环 + 独立分析线程。
//!
//! 关键实时约束：
//! - 音频回调里**只做无锁、零分配的原子位写入**，绝不跑 FFT、不加锁、不发 IPC；
//! - 分析线程预分配支持最高 `FFT 8192` 的全部缓冲区，运行期支持动态切换 FFT 大小（2048/4096/8192）、
//!   窗函数（Hann/Hamming/Blackman/Blackman-Harris）、频率范围、灵敏度、平滑度与刷新帧率；
//! - 关闭频谱或主窗口最小化/隐藏时自动低频休眠并清零状态，后台 CPU 占用为 0%。

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tauri::{AppHandle, Emitter};

use super::fft::SpectrumFft;
use super::frequency::BandMapper;
use super::models::{
    sanitize, SpectrumAnalyzerConfig, SpectrumFrame, BAND_COUNT, WAVEFORM_POINTS,
};
use super::rhythm::RhythmState;
use super::smoothing::BandSmoother;

/// 默认初始 FFT 大小
pub const FFT_SIZE: usize = 2048;
/// 支持的最大 FFT 大小
pub const MAX_FFT_SIZE: usize = 8192;
/// 采样环容量（必须为 2 的幂，65536 个交错样本 = 立体声下可容纳 32768 帧，充裕覆盖 8192 点立体声 FFT）
const TAP_SIZE: usize = 65_536;
/// 空闲/暂停/隐藏时的轮询间隔
const IDLE_POLL_MS: u64 = 120;

#[inline]
fn quantize3(v: f32) -> f32 {
    (sanitize(v) * 1000.0).round() * 0.001
}

/// 音频回调 → 分析线程的无锁采样环。
pub struct PcmTap {
    buf: Box<[AtomicU32]>,
    write: AtomicUsize,
    sample_rate: AtomicU32,
    channels: AtomicU32,
}

impl PcmTap {
    fn new() -> Self {
        Self {
            buf: (0..TAP_SIZE).map(|_| AtomicU32::new(0)).collect(),
            write: AtomicUsize::new(0),
            sample_rate: AtomicU32::new(0),
            channels: AtomicU32::new(0),
        }
    }

    /// 音频回调调用：无锁、零分配。
    pub fn push(&self, samples: &[f32], sample_rate: u32, channels: usize) {
        if samples.is_empty() || channels == 0 {
            return;
        }
        self.sample_rate.store(sample_rate, Ordering::Relaxed);
        self.channels.store(channels as u32, Ordering::Relaxed);
        let mut w = self.write.load(Ordering::Relaxed);
        for &s in samples {
            self.buf[w & (TAP_SIZE - 1)].store(s.to_bits(), Ordering::Relaxed);
            w = w.wrapping_add(1);
        }
        self.write.store(w, Ordering::Relaxed);
    }

    fn sample_rate(&self) -> u32 {
        self.sample_rate.load(Ordering::Relaxed)
    }

    fn channels(&self) -> usize {
        self.channels.load(Ordering::Relaxed) as usize
    }

    fn write_pos(&self) -> usize {
        self.write.load(Ordering::Relaxed)
    }

    /// 兼容单测：读取最近 `out.len()` 帧并混合为单声道
    #[allow(dead_code)]
    fn read_latest_mono(&self, out: &mut [f32], channels: usize) -> bool {
        let mut dummy_l = vec![0.0f32; out.len()];
        let mut dummy_r = vec![0.0f32; out.len()];
        self.read_latest_stereo(out, &mut dummy_l, &mut dummy_r, channels)
    }

    /// 一次性读取最近 `frames` 帧的左声道、右声道与单声道均值（零堆分配）
    fn read_latest_stereo(
        &self,
        mono: &mut [f32],
        left: &mut [f32],
        right: &mut [f32],
        channels: usize,
    ) -> bool {
        let frames = mono.len().min(left.len()).min(right.len());
        if channels == 0 || frames == 0 {
            return false;
        }
        let total = frames * channels;
        if total > TAP_SIZE {
            return false;
        }
        let w = self.write.load(Ordering::Relaxed);
        if w < total {
            return false;
        }
        let base = w - total;
        let inv_ch = 1.0 / channels as f32;
        for i in 0..frames {
            let frame_base = base + i * channels;
            let l = f32::from_bits(self.buf[frame_base & (TAP_SIZE - 1)].load(Ordering::Relaxed));
            let r = if channels > 1 {
                f32::from_bits(self.buf[(frame_base + 1) & (TAP_SIZE - 1)].load(Ordering::Relaxed))
            } else {
                l
            };
            left[i] = l;
            right[i] = r;
            if channels <= 2 {
                mono[i] = (l + r) * 0.5;
            } else {
                let mut acc = l + r;
                for c in 2..channels {
                    acc += f32::from_bits(
                        self.buf[(frame_base + c) & (TAP_SIZE - 1)].load(Ordering::Relaxed),
                    );
                }
                mono[i] = acc * inv_ch;
            }
        }
        true
    }
}

static TAP: OnceLock<PcmTap> = OnceLock::new();
static ENABLED: AtomicBool = AtomicBool::new(false);
static CONFIG_GEN: AtomicU32 = AtomicU32::new(1);
static CONFIG_STORE: OnceLock<Mutex<SpectrumAnalyzerConfig>> = OnceLock::new();

pub fn tap() -> &'static PcmTap {
    TAP.get_or_init(PcmTap::new)
}

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

pub fn is_enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

fn config_mutex() -> &'static Mutex<SpectrumAnalyzerConfig> {
    CONFIG_STORE.get_or_init(|| Mutex::new(SpectrumAnalyzerConfig::default()))
}

pub fn get_config() -> SpectrumAnalyzerConfig {
    config_mutex()
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default()
}

pub fn set_config(cfg: SpectrumAnalyzerConfig) -> SpectrumAnalyzerConfig {
    let clean = cfg.sanitized();
    if let Ok(mut guard) = config_mutex().lock() {
        *guard = clean.clone();
        CONFIG_GEN.fetch_add(1, Ordering::Release);
    }
    clean
}

fn smoothing_to_tau(smoothing: f32) -> (f32, f32) {
    let s = smoothing.clamp(0.0, 0.95);
    // Attack: 4ms (0.0) .. 35ms (0.95); Release: 60ms (0.0) .. 480ms (0.95)
    let attack = 0.004 + s * 0.032;
    let release = 0.060 + s * 0.440;
    (attack, release)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 滚动时域采样波形生成器：
/// 对每帧新到达的 PCM 片段（~20–35ms）采样计算正/负半周峰值与 RMS 复合包络，
/// 通过慢速 AGC 保持安静与响亮段落的清晰动态层次，并推入固定长度滚动时间队列。
pub(crate) struct RollingWaveformSampler {
    pos: Vec<f32>,
    neg: Vec<f32>,
    agc_peak: f32,
    prev_pos: f32,
    prev_neg: f32,
}

impl RollingWaveformSampler {
    pub(crate) fn new(points: usize) -> Self {
        let len = points.max(16);
        Self {
            pos: vec![0.0; len],
            neg: vec![0.0; len],
            agc_peak: 0.35,
            prev_pos: 0.0,
            prev_neg: 0.0,
        }
    }

    pub(crate) fn reset(&mut self) {
        self.pos.fill(0.0);
        self.neg.fill(0.0);
        self.agc_peak = 0.35;
        self.prev_pos = 0.0;
        self.prev_neg = 0.0;
    }

    /// 采样一段最新 PCM 窗口并滚动推入最右端（最新时间点）
    pub(crate) fn push_window(&mut self, samples: &[f32], sensitivity: f32) {
        if samples.is_empty() {
            return;
        }
        let mut pk_pos = 0.0f32;
        let mut pk_neg = 0.0f32;
        let mut sq_sum = 0.0f32;
        let mut count = 0usize;
        for &s in samples {
            if !s.is_finite() {
                continue;
            }
            if s > pk_pos {
                pk_pos = s;
            }
            if -s > pk_neg {
                pk_neg = -s;
            }
            sq_sum += s * s;
            count += 1;
        }
        if count == 0 {
            return;
        }
        let rms = (sq_sum / count as f32).sqrt();
        // 混合峰值与 RMS：既捕捉鼓点与拨弦瞬态，又过滤单样本尖刺，呈现饱满近似声波轮廓
        let raw_pos = pk_pos * 0.48 + rms * 0.88;
        let raw_neg = pk_neg * 0.48 + rms * 0.88;
        let raw_max = raw_pos.max(raw_neg);

        // 慢速自适应峰值包络（快起慢放），避免静默底噪被拉大，同时保留副歌/主歌真实起伏
        if raw_max > self.agc_peak {
            self.agc_peak += (raw_max - self.agc_peak) * 0.25;
        } else {
            self.agc_peak += (raw_max.max(0.22) - self.agc_peak) * 0.015;
        }
        let norm_ref = self.agc_peak.max(0.22);
        let gain = (0.82 * sensitivity.clamp(0.3, 2.5).sqrt()) / norm_ref;

        let target_pos = if raw_max < 0.002 {
            0.0
        } else {
            (raw_pos * gain).clamp(0.0, 1.0).powf(0.92)
        };
        let target_neg = if raw_max < 0.002 {
            0.0
        } else {
            (raw_neg * gain).clamp(0.0, 1.0).powf(0.92)
        };

        // 轻微相邻采样平滑，让滚动曲线自然顺滑而不丢瞬态
        let smooth_pos = self.prev_pos * 0.26 + target_pos * 0.74;
        let smooth_neg = self.prev_neg * 0.26 + target_neg * 0.74;
        self.prev_pos = smooth_pos;
        self.prev_neg = smooth_neg;

        self.pos.rotate_left(1);
        self.neg.rotate_left(1);
        if let Some(last) = self.pos.last_mut() {
            *last = quantize3(smooth_pos);
        }
        if let Some(last) = self.neg.last_mut() {
            *last = quantize3(smooth_neg);
        }
    }

    pub(crate) fn write_into(&self, pos_out: &mut [f32], neg_out: &mut [f32]) {
        let lp = pos_out.len().min(self.pos.len());
        pos_out[..lp].copy_from_slice(&self.pos[self.pos.len() - lp..]);
        let ln = neg_out.len().min(self.neg.len());
        neg_out[..ln].copy_from_slice(&self.neg[self.neg.len() - ln..]);
    }
}

/// 启动全进程唯一的实时频谱与波形分析线程。
pub fn spawn(app: AppHandle) {
    std::thread::Builder::new()
        .name("rustmusic-spectrum".into())
        .spawn(move || {
            let mut cfg = get_config();
            let mut seen_cfg_gen = CONFIG_GEN.load(Ordering::Acquire);

            let mut fft = SpectrumFft::with_window(cfg.fft_size, cfg.window);
            let mut mapper = BandMapper::with_range(
                48_000.0,
                cfg.fft_size,
                BAND_COUNT,
                cfg.min_freq_hz,
                cfg.max_freq_hz,
            );
            let (atk, rel) = smoothing_to_tau(cfg.smoothing);
            let mut smoother_m = BandSmoother::new(BAND_COUNT, atk, rel);
            let mut smoother_l = BandSmoother::new(BAND_COUNT, atk, rel);
            let mut smoother_r = BandSmoother::new(BAND_COUNT, atk, rel);
            let mut rhythm = RhythmState::new(MAX_FFT_SIZE / 2);
            let mut wave_sampler = RollingWaveformSampler::new(WAVEFORM_POINTS);

            // 按最大 8192 样本一次性分配工作切片，运行期零分配切换窗口大小
            let mut mono_buf = vec![0.0f32; MAX_FFT_SIZE];
            let mut left_buf = vec![0.0f32; MAX_FFT_SIZE];
            let mut right_buf = vec![0.0f32; MAX_FFT_SIZE];

            let mut raw_m = vec![0.0f32; BAND_COUNT];
            let mut raw_l = vec![0.0f32; BAND_COUNT];
            let mut raw_r = vec![0.0f32; BAND_COUNT];
            let mut smooth_m = vec![0.0f32; BAND_COUNT];
            let mut smooth_l = vec![0.0f32; BAND_COUNT];
            let mut smooth_r = vec![0.0f32; BAND_COUNT];

            let mut sequence = 0u64;
            let mut last_at = Instant::now();
            let mut last_sr = 48_000u32;
            let mut last_write_pos = 0usize;
            let mut idle_ticks = 0u32;
            let mut frame = SpectrumFrame::silent(0, 0, 48_000);

            loop {
                if !is_enabled() || !crate::system::lifecycle::main_window_visible() {
                    smoother_m.reset();
                    smoother_l.reset();
                    smoother_r.reset();
                    rhythm.reset();
                    wave_sampler.reset();
                    idle_ticks = 0;
                    std::thread::sleep(Duration::from_millis(IDLE_POLL_MS));
                    continue;
                }

                // 动态感知配置更新
                let cur_gen = CONFIG_GEN.load(Ordering::Acquire);
                let mut need_remapper = false;
                if cur_gen != seen_cfg_gen {
                    cfg = get_config();
                    seen_cfg_gen = cur_gen;
                    fft.reconfigure(cfg.fft_size, cfg.window);
                    let (a, r) = smoothing_to_tau(cfg.smoothing);
                    smoother_m.set_speed(a, r);
                    smoother_l.set_speed(a, r);
                    smoother_r.set_speed(a, r);
                    need_remapper = true;
                }

                let tap = tap();
                let sr = tap.sample_rate();
                let ch = tap.channels();
                let wpos = tap.write_pos();
                if sr == 0 || ch == 0 {
                    std::thread::sleep(Duration::from_millis(IDLE_POLL_MS));
                    continue;
                }

                let frame_ms = (1000 / cfg.fps.clamp(12, 60)) as u64;

                if wpos == last_write_pos {
                    idle_ticks = idle_ticks.saturating_add(1);
                    if idle_ticks >= 3 {
                        smoother_m.reset();
                        smoother_l.reset();
                        smoother_r.reset();
                        rhythm.reset();
                        wave_sampler.reset();
                        std::thread::sleep(Duration::from_millis(IDLE_POLL_MS));
                        continue;
                    }
                    std::thread::sleep(Duration::from_millis(frame_ms));
                    continue;
                }
                let prev_wpos = last_write_pos;
                last_write_pos = wpos;
                idle_ticks = 0;

                std::thread::sleep(Duration::from_millis(frame_ms));
                if sr != last_sr || need_remapper {
                    mapper = BandMapper::with_range(
                        sr as f32,
                        cfg.fft_size,
                        BAND_COUNT,
                        cfg.min_freq_hz,
                        cfg.max_freq_hz,
                    );
                    last_sr = sr;
                }

                let n = cfg.fft_size.min(MAX_FFT_SIZE);
                if !tap.read_latest_stereo(
                    &mut mono_buf[..n],
                    &mut left_buf[..n],
                    &mut right_buf[..n],
                    ch,
                ) {
                    continue;
                }

                let dt = last_at.elapsed().as_secs_f32();
                last_at = Instant::now();

                // 1. 单声道合成主频谱 + 能量 + 节拍检测
                let mag_m = fft.process(&mono_buf[..n]);
                mapper.map_dbfs(mag_m, cfg.dynamic_range_db, cfg.sensitivity, &mut raw_m);
                let (lo, mid, hi) = mapper.energies(mag_m);
                let pulse = rhythm.update(mag_m, dt);
                smoother_m.apply(&raw_m, dt, &mut smooth_m);

                // 2. 左/右声道独立频谱（立体声频谱模式直接使用）
                if ch >= 2 {
                    let mag_l = fft.process(&left_buf[..n]);
                    mapper.map_dbfs(mag_l, cfg.dynamic_range_db, cfg.sensitivity, &mut raw_l);
                    let mag_r = fft.process(&right_buf[..n]);
                    mapper.map_dbfs(mag_r, cfg.dynamic_range_db, cfg.sensitivity, &mut raw_r);
                } else {
                    raw_l.copy_from_slice(&raw_m);
                    raw_r.copy_from_slice(&raw_m);
                }
                smoother_l.apply(&raw_l, dt, &mut smooth_l);
                smoother_r.apply(&raw_r, dt, &mut smooth_r);

                // 3. 实时滚动采样波形：按两次分析间实际新增的 PCM 样本窗计算正/负近似包络并滚动推入
                let new_samples = tap.write_pos().wrapping_sub(prev_wpos).min(TAP_SIZE);
                let new_frames = (new_samples / ch.max(1)).clamp(256.min(n), n);
                wave_sampler.push_window(&mono_buf[n - new_frames..n], cfg.sensitivity);
                wave_sampler.write_into(&mut frame.waveform, &mut frame.waveform_neg);

                // 4. 实时电平与 RMS
                let mut sum_sq = 0.0f32;
                let mut pk_l = 0.0f32;
                let mut pk_r = 0.0f32;
                for i in (n.saturating_sub(1024))..n {
                    let m = mono_buf[i];
                    sum_sq += m * m;
                    let al = left_buf[i].abs();
                    let ar = right_buf[i].abs();
                    if al > pk_l {
                        pk_l = al;
                    }
                    if ar > pk_r {
                        pk_r = ar;
                    }
                }
                let rms_len = n.clamp(1, 1024) as f32;
                let rms = (sum_sq / rms_len).sqrt();

                sequence += 1;
                frame.sequence = sequence;
                frame.timestamp_ms = now_ms();
                frame.sample_rate = sr;
                frame.fft_size = n;
                for i in 0..BAND_COUNT {
                    frame.band_levels[i] = quantize3(smooth_m[i]);
                    frame.left_bands[i] = quantize3(smooth_l[i]);
                    frame.right_bands[i] = quantize3(smooth_r[i]);
                }
                frame.low_energy = quantize3((lo * 12.0 * cfg.sensitivity).clamp(0.0, 1.0));
                frame.mid_energy = quantize3((mid * 18.0 * cfg.sensitivity).clamp(0.0, 1.0));
                frame.high_energy = quantize3((hi * 24.0 * cfg.sensitivity).clamp(0.0, 1.0));
                frame.overall_rms = quantize3(rms * 2.5);
                frame.peak_left = quantize3(pk_l);
                frame.peak_right = quantize3(pk_r);
                frame.beat_pulse = quantize3(pulse);

                let _ = app.emit_to(crate::system::lifecycle::MAIN, "spectrum-frame", &frame);
            }
        })
        .ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tap_reads_recent_samples_as_mono() {
        let tap = PcmTap::new();
        tap.push(&[1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0], 48_000, 2);
        let mut out = [0.0f32; 4];
        assert!(tap.read_latest_mono(&mut out, 2));
        assert!(out.iter().all(|v| (v - 0.5).abs() < 1e-6));
    }

    #[test]
    fn tap_reads_independent_left_and_right_channels() {
        let tap = PcmTap::new();
        tap.push(&[0.8, 0.2, 0.8, 0.2, 0.8, 0.2, 0.8, 0.2], 48_000, 2);
        let mut m = [0.0f32; 4];
        let mut l = [0.0f32; 4];
        let mut r = [0.0f32; 4];
        assert!(tap.read_latest_stereo(&mut m, &mut l, &mut r, 2));
        assert!(l.iter().all(|v| (v - 0.8).abs() < 1e-6));
        assert!(r.iter().all(|v| (v - 0.2).abs() < 1e-6));
        assert!(m.iter().all(|v| (v - 0.5).abs() < 1e-6));
    }

    #[test]
    fn tap_returns_false_before_enough_samples() {
        let tap = PcmTap::new();
        tap.push(&[0.5, 0.5], 48_000, 2);
        let mut out = [0.0f32; 4];
        assert!(!tap.read_latest_mono(&mut out, 2));
    }

    #[test]
    fn tap_overwrites_instead_of_growing() {
        let tap = PcmTap::new();
        for _ in 0..((TAP_SIZE / 64) + 10) {
            tap.push(&[0.25f32; 64], 48_000, 2);
        }
        let mut out = [0.0f32; 64];
        assert!(tap.read_latest_mono(&mut out, 2));
    }

    #[test]
    fn rolling_waveform_sampler_tracks_loud_and_quiet_dynamics_smoothly() {
        let mut sampler = RollingWaveformSampler::new(WAVEFORM_POINTS);
        // 先推入 20 帧安静段落，再推入 20 帧强节奏段落
        let quiet: Vec<f32> = (0..1024)
            .map(|i| 0.14 * (2.0 * std::f32::consts::PI * 220.0 * i as f32 / 48_000.0).sin())
            .collect();
        let loud: Vec<f32> = (0..1024)
            .map(|i| 0.72 * (2.0 * std::f32::consts::PI * 110.0 * i as f32 / 48_000.0).sin())
            .collect();

        for _ in 0..20 {
            sampler.push_window(&quiet, 1.0);
        }
        for _ in 0..20 {
            sampler.push_window(&loud, 1.0);
        }

        let mut pos = vec![0.0f32; WAVEFORM_POINTS];
        let mut neg = vec![0.0f32; WAVEFORM_POINTS];
        sampler.write_into(&mut pos, &mut neg);

        // 最左侧尚未填充历史应为 0；中间为安静段；右侧为最新强段落
        assert_eq!(pos[0], 0.0);
        let quiet_avg: f32 = pos[WAVEFORM_POINTS - 35..WAVEFORM_POINTS - 22].iter().sum::<f32>() / 13.0;
        let loud_avg: f32 = pos[WAVEFORM_POINTS - 10..].iter().sum::<f32>() / 10.0;
        assert!(
            quiet_avg > 0.15 && loud_avg > quiet_avg + 0.12 && loud_avg <= 1.0,
            "滚动采样波形应平滑区分强弱动态且不过载，quiet={quiet_avg:.3}, loud={loud_avg:.3}"
        );
        // 正负包络应近似对称饱满
        let neg_avg: f32 = neg[WAVEFORM_POINTS - 10..].iter().sum::<f32>() / 10.0;
        assert!((loud_avg - neg_avg).abs() < 0.08, "对称正弦波正负采样包络应对称");
    }
}
