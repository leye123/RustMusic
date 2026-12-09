//! 音频波形峰值分析（沉浸页波形进度条）。
//!
//! 设计约束：
//! - **独立解码器、独立线程**：绝不复用正在播放的 `StreamDecoder`，
//!   否则会打乱播放位置；分析失败时前端退回普通细线进度条。
//! - 结果按文件路径缓存，同一首歌只分析一次。
//! - 分析时给连续 Skip 设上限：损坏文件上 `decode_next` 会一直返回 Skip，
//!   没有预算就会把分析线程永久占住。

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use crate::audio::decoder::{DecodeOutcome, StreamDecoder};

/// 每多少帧合并成一个粗桶（取峰值）
const FRAMES_PER_BUCKET: u32 = 2048;
/// 连续 Skip 上限：损坏/截断文件不会让分析线程卡死
const MAX_CONSECUTIVE_SKIPS: u32 = 100_000;

static CACHE: OnceLock<Mutex<HashMap<String, Vec<f32>>>> = OnceLock::new();

fn cache() -> &'static Mutex<HashMap<String, Vec<f32>>> {
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn cached(path: &str) -> Option<Vec<f32>> {
    cache().lock().ok().and_then(|g| g.get(path).cloned())
}

pub fn store(path: String, data: Vec<f32>) {
    if let Ok(mut g) = cache().lock() {
        g.insert(path, data);
    }
}

/// 分析整个音频文件的峰值轮廓，输出 `buckets` 个 0..=1 的值。
///
/// 先按固定帧数聚合成粗桶，再线性归并到目标桶数——这样不需要预先知道总帧数，
/// 也不必把整首歌的样本读进内存。
pub fn analyze(path: &Path, buckets: usize) -> Result<Vec<f32>, String> {
    let buckets = buckets.clamp(16, 512);
    let mut dec = StreamDecoder::open(path)?;

    let mut coarse: Vec<f32> = Vec::new();
    let mut peak = 0.0f32;
    let mut frames = 0u32;
    let mut skips = 0u32;

    loop {
        match dec.decode_next() {
            DecodeOutcome::Samples(s) => {
                skips = 0;
                let ch = dec.channels.max(1);
                for frame in s.chunks(ch) {
                    let mut m = 0.0f32;
                    for &v in frame {
                        let a = v.abs();
                        if a > m {
                            m = a;
                        }
                    }
                    if m > peak {
                        peak = m;
                    }
                    frames += 1;
                    if frames >= FRAMES_PER_BUCKET {
                        coarse.push(peak);
                        peak = 0.0;
                        frames = 0;
                    }
                }
            }
            DecodeOutcome::EndOfStream => break,
            DecodeOutcome::Skip => {
                skips += 1;
                if skips >= MAX_CONSECUTIVE_SKIPS {
                    break;
                }
            }
        }
    }
    if frames > 0 {
        coarse.push(peak);
    }
    if coarse.is_empty() {
        return Ok(Vec::new());
    }

    // 线性归并到目标桶数，每段取最大值（保留瞬态，不被平均掉）
    let n = coarse.len();
    let mut out = vec![0.0f32; buckets];
    for (i, slot) in out.iter_mut().enumerate() {
        let lo = i * n / buckets;
        let hi = ((i + 1) * n).div_ceil(buckets).max(lo + 1).min(n);
        let mut m = 0.0f32;
        for &v in &coarse[lo..hi] {
            if v > m {
                m = v;
            }
        }
        *slot = m;
    }

    // 归一化：不同歌曲的绝对音量差别很大，波形只表达相对轮廓
    let max = out.iter().copied().fold(0.0f32, f32::max).max(1e-6);
    for v in out.iter_mut() {
        *v /= max;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 写一个前半段静音、后半段满幅的 WAV，用来验证波形轮廓。
    fn write_half_loud_wav(path: &Path) {
        let sample_rate = 8000u32;
        let total = sample_rate * 2;
        let data_len = total * 2;
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + data_len).to_le_bytes());
        b.extend_from_slice(b"WAVE");
        b.extend_from_slice(b"fmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&sample_rate.to_le_bytes());
        b.extend_from_slice(&(sample_rate * 2).to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&data_len.to_le_bytes());
        for i in 0..total {
            let v: i16 = if i < total / 2 { 0 } else { 30_000 };
            b.extend_from_slice(&v.to_le_bytes());
        }
        std::fs::write(path, b).unwrap();
    }

    #[test]
    fn waveform_reflects_loudness_contour() {
        let path = std::env::temp_dir().join("rustmusic_wave_half.wav");
        write_half_loud_wav(&path);
        let w = analyze(&path, 100).unwrap();
        assert_eq!(w.len(), 100);
        // 前半段静音、后半段满幅：后半段应明显高于前半段
        let first_half = w[..20].iter().copied().fold(0.0f32, f32::max);
        let second_half = w[80..].iter().copied().fold(0.0f32, f32::max);
        assert!(second_half > 0.9, "后半段应接近满幅，实际 {}", second_half);
        assert!(first_half < 0.1, "前半段应接近静音，实际 {}", first_half);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn missing_file_returns_error_not_panic() {
        let path = std::env::temp_dir().join("rustmusic_wave_missing.wav");
        assert!(analyze(&path, 100).is_err());
    }

    #[test]
    fn bucket_count_is_clamped() {
        let path = std::env::temp_dir().join("rustmusic_wave_clamp.wav");
        write_half_loud_wav(&path);
        // 传入极端值不应 panic，输出长度被夹在 16..=512
        assert_eq!(analyze(&path, 1).unwrap().len(), 16);
        assert_eq!(analyze(&path, 9999).unwrap().len(), 512);
        std::fs::remove_file(&path).ok();
    }
}
