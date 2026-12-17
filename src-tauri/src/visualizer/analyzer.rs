//! 实时频谱分析：PCM 采样环 + 独立分析线程。
//!
//! 关键约束（来自需求文档）：
//! - 音频回调里**只做无锁、零分配的位写入**，绝不 FFT、不 I/O、不 IPC、不等待锁；
//! - FFT 在独立线程里跑，所有缓冲区初始化时一次分配，循环里不再申请内存；
//! - 消费慢时直接覆盖旧数据，队列不会无限增长；
//! - 关闭频谱时线程只做一次原子读 + 休眠，不计算、不发事件；
//! - 全进程只有一个分析线程，切歌不重建。

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tauri::{AppHandle, Emitter};

use super::fft::SpectrumFft;
use super::frequency::BandMapper;
use super::models::{sanitize, SpectrumFrame, BAND_COUNT};
use super::rhythm::RhythmState;
use super::smoothing::BandSmoother;

/// FFT 窗口长度（2 的幂）
pub const FFT_SIZE: usize = 2048;
/// 采样环容量：覆盖式写入，只保证「最近若干帧」可用
const TAP_SIZE: usize = 8192;
/// 分析帧间隔：约 30 FPS。前端绘制帧率可以更高，但数据源保持这个频率。
const FRAME_MS: u64 = 33;
/// 空闲/暂停/隐藏时的轮询间隔：减少后台唤醒次数
const IDLE_POLL_MS: u64 = 120;
/// 上升 / 下降时间常数（秒）
const ATTACK_SECS: f32 = 0.015;
const RELEASE_SECS: f32 = 0.22;

/// 量化到 3 位小数：序列化 JSON 体积缩小约 3 倍，显著减轻 WebView2 V8 字符串 GC 压力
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

    /// 当前累计写入样本位置：用于检测播放是否已暂停/停止（位置不变时停发频谱帧）
    fn write_pos(&self) -> usize {
        self.write.load(Ordering::Relaxed)
    }

    /// 读取最近 `out.len()` 帧并混成单声道。
    ///
    /// 立体声取左右平均：这是中置分量的标准做法，对绝大多数音乐正确。
    /// 完全不使用「简单相加」以外的合并方式，避免引入额外延迟。
    fn read_latest_mono(&self, out: &mut [f32], channels: usize) -> bool {
        if channels == 0 || out.is_empty() {
            return false;
        }
        let frames = out.len();
        let total = frames * channels;
        if total > TAP_SIZE {
            return false;
        }
        let w = self.write.load(Ordering::Relaxed);
        if w < total {
            return false;
        }
        let base = w - total;
        for (i, slot) in out.iter_mut().enumerate() {
            let mut acc = 0.0f32;
            for c in 0..channels {
                let idx = base + i * channels + c;
                acc += f32::from_bits(self.buf[idx & (TAP_SIZE - 1)].load(Ordering::Relaxed));
            }
            *slot = acc / channels as f32;
        }
        true
    }
}

static TAP: OnceLock<PcmTap> = OnceLock::new();
static ENABLED: AtomicBool = AtomicBool::new(false);

/// 全局采样环（音频回调用）。
pub fn tap() -> &'static PcmTap {
    TAP.get_or_init(PcmTap::new)
}

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

pub fn is_enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 启动唯一一条分析线程。
///
/// 进程内只调用一次；关闭频谱时线程休眠，不做计算也不发事件。
pub fn spawn(app: AppHandle) {
    std::thread::spawn(move || {
        let mut fft = SpectrumFft::new(FFT_SIZE);
        let mut mapper = BandMapper::new(48_000.0, FFT_SIZE, BAND_COUNT);
        let mut smoother = BandSmoother::new(BAND_COUNT, ATTACK_SECS, RELEASE_SECS);
        let mut rhythm = RhythmState::new(FFT_SIZE / 2);
        let mut samples = vec![0.0f32; FFT_SIZE];
        let mut raw_bands = vec![0.0f32; BAND_COUNT];
        let mut smoothed = vec![0.0f32; BAND_COUNT];
        let mut sequence = 0u64;
        let mut last_at = Instant::now();
        let mut last_sr = 0u32;
        let mut last_write_pos = 0usize;
        let mut idle_ticks = 0u32;
        // 自适应参考峰值：缓慢衰减，保证安静段落也能看到细节
        let mut ref_peak = 1e-6f32;
        // 复用帧结构体与 Vec，避免 30 FPS 循环里每帧反复分配堆内存
        let mut frame = SpectrumFrame {
            sequence: 0,
            timestamp_ms: 0,
            sample_rate: 48_000,
            band_levels: vec![0.0f32; BAND_COUNT],
            low_energy: 0.0,
            mid_energy: 0.0,
            high_energy: 0.0,
            overall_rms: 0.0,
            beat_pulse: 0.0,
        };

        loop {
            if !is_enabled() || !crate::system::lifecycle::main_window_visible() {
                // 关闭或主窗口隐藏时彻底停工、低频休眠，并把平滑状态复位
                smoother.reset();
                rhythm.reset();
                ref_peak = 1e-6;
                idle_ticks = 0;
                std::thread::sleep(Duration::from_millis(IDLE_POLL_MS));
                continue;
            }
            let tap = tap();
            let sr = tap.sample_rate();
            let ch = tap.channels();
            let wpos = tap.write_pos();
            if sr == 0 || ch == 0 {
                std::thread::sleep(Duration::from_millis(IDLE_POLL_MS));
                continue;
            }
            // 音频暂停或停止时采样环不再推进：短暂休眠并停止发帧（前端自然衰减至零后停掉 rAF）
            if wpos == last_write_pos {
                idle_ticks = idle_ticks.saturating_add(1);
                if idle_ticks >= 3 {
                    smoother.reset();
                    rhythm.reset();
                    std::thread::sleep(Duration::from_millis(IDLE_POLL_MS));
                    continue;
                }
                std::thread::sleep(Duration::from_millis(FRAME_MS));
                continue;
            }
            last_write_pos = wpos;
            idle_ticks = 0;

            std::thread::sleep(Duration::from_millis(FRAME_MS));
            // 采样率变化（切歌 / 换设备）：频段映射必须重建，否则越界
            if sr != last_sr {
                mapper = BandMapper::new(sr as f32, FFT_SIZE, BAND_COUNT);
                last_sr = sr;
            }
            if !tap.read_latest_mono(&mut samples, ch) {
                continue;
            }

            let dt = last_at.elapsed().as_secs_f32();
            last_at = Instant::now();

            let mag = fft.process(&samples);
            let peak = mag.iter().copied().fold(0.0f32, f32::max);
            // 参考峰值：立即跟随上升，缓慢衰减（约 1/0.995 每帧）
            if peak > ref_peak {
                ref_peak = peak;
            } else {
                ref_peak *= 0.995;
            }
            let scale = 1.0 / ref_peak.max(1e-9);

            mapper.map(mag, &mut raw_bands);
            // 归一化 + 开方压缩：让中小能量也有可见高度，同时保留动态差异
            for b in raw_bands.iter_mut() {
                *b = sanitize((*b * scale).clamp(0.0, 1.0)).sqrt();
            }
            smoother.apply(&raw_bands, dt, &mut smoothed);

            let (lo, mid, hi) = mapper.energies(mag);
            let rms = {
                let sum: f32 = samples.iter().map(|s| s * s).sum();
                (sum / samples.len() as f32).sqrt()
            };
            let pulse = rhythm.update(mag, dt);

            sequence += 1;
            frame.sequence = sequence;
            frame.timestamp_ms = now_ms();
            frame.sample_rate = sr;
            for (dst, src) in frame.band_levels.iter_mut().zip(smoothed.iter()) {
                *dst = quantize3(*src);
            }
            frame.low_energy = quantize3(lo * scale);
            frame.mid_energy = quantize3(mid * scale);
            frame.high_energy = quantize3(hi * scale);
            frame.overall_rms = quantize3(rms * 3.0);
            frame.beat_pulse = quantize3(pulse);
            // 只定向发给主窗口，绝不广播给隐藏的迷你播放器窗口
            let _ = app.emit_to(crate::system::lifecycle::MAIN, "spectrum-frame", &frame);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tap_reads_recent_samples_as_mono() {
        let tap = PcmTap::new();
        // 写入 4 帧立体声：L=1.0/R=0.0 → 单声道应为 0.5
        tap.push(&[1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0], 48_000, 2);
        let mut out = [0.0f32; 4];
        assert!(tap.read_latest_mono(&mut out, 2));
        assert!(out.iter().all(|v| (v - 0.5).abs() < 1e-6), "立体声应取左右平均");
    }

    #[test]
    fn tap_returns_false_before_enough_samples() {
        let tap = PcmTap::new();
        tap.push(&[0.5, 0.5], 48_000, 2);
        let mut out = [0.0f32; 4];
        assert!(!tap.read_latest_mono(&mut out, 2), "样本不足时不应返回数据");
    }

    #[test]
    fn tap_overwrites_instead_of_growing() {
        // 写满整个环再多写几轮：不应 panic，也不应无限增长（固定容量）
        let tap = PcmTap::new();
        for _ in 0..((TAP_SIZE / 64) + 10) {
            tap.push(&[0.25f32; 64], 48_000, 2);
        }
        let mut out = [0.0f32; 64];
        assert!(tap.read_latest_mono(&mut out, 2));
    }
}
