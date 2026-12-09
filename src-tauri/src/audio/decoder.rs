//! 流式音频解码器：基于 Symphonia，逐 packet 解码，输出 f32 交错 PCM。
//! 不一次性加载整首歌；样本数与采样率从解码后的 AudioBuffer 读取。

use std::path::Path;

use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

/// 解码一帧的结果
pub enum DecodeOutcome {
    /// 解码出一段交错 PCM（左/右交替）
    Samples(Vec<f32>),
    /// 自然到达文件末尾
    EndOfStream,
    /// 该 packet 解码失败但可继续
    Skip,
}

pub struct StreamDecoder {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    pub sample_rate: u32,
    pub channels: usize,
    /// 累积解码出的总帧数（用于 seek/进度）
    pub frames_decoded: u64,
}

impl StreamDecoder {
    /// 打开音频文件并建立解码器
    pub fn open(path: &Path) -> Result<Self, String> {
        let file = std::fs::File::open(path).map_err(|e| format!("打开文件失败: {}", e))?;
        let mss = MediaSourceStream::new(Box::new(file), Default::default());

        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(ext);
        }

        let format = symphonia::default::get_probe()
            .probe(
                &hint,
                mss,
                FormatOptions::default(),
                MetadataOptions::default(),
            )
            .map_err(|e| format!("探测音频格式失败: {}", e))?;
        let track = format
            .default_track(TrackType::Audio)
            .ok_or_else(|| "未找到音频轨道".to_string())?;
        let track_id = track.id;
        let codec_params = track
            .codec_params
            .as_ref()
            .ok_or_else(|| "缺少编解码参数".to_string())?;
        let audio_params = codec_params
            .audio()
            .ok_or_else(|| "不是音频编解码器".to_string())?
            .clone();

        let sample_rate = audio_params.sample_rate.unwrap_or(44100);
        let channels = audio_params.channels.as_ref().map(|c| c.count()).unwrap_or(2);

        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(&audio_params, &AudioDecoderOptions::default())
            .map_err(|e| format!("创建解码器失败: {}", e))?;

        Ok(Self {
            format,
            decoder,
            track_id,
            sample_rate,
            channels,
            frames_decoded: 0,
        })
    }

    /// 解码下一个 packet
    pub fn decode_next(&mut self) -> DecodeOutcome {
        // 这里原本套了个 loop，但每个分支要么 break 要么 return，永远进不了第二轮
        // （clippy::never_loop，默认 deny，会让 cargo clippy 直接编译失败）。
        // 行为与单次调用完全一致，所以直接去掉；ResetRequired 与其它读取错误
        // 本来就都返回 Skip，合并成一个分支。
        let packet = match self.format.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => return DecodeOutcome::EndOfStream,
            Err(_) => return DecodeOutcome::Skip,
        };

        if packet.track_id != self.track_id {
            return DecodeOutcome::Skip;
        }

        match self.decoder.decode(&packet) {
            Ok(audio_buf) => {
                let n = audio_buf.samples_interleaved();
                let mut samples = vec![0.0f32; n];
                audio_buf.copy_to_slice_interleaved(&mut samples);
                // 更新实际的采样率/声道（以解码输出为准）
                self.sample_rate = audio_buf.spec().rate();
                self.channels = audio_buf.spec().channels().count();
                self.frames_decoded += (n / self.channels.max(1)) as u64;
                DecodeOutcome::Samples(samples)
            }
            Err(SymError::IoError(_)) | Err(SymError::DecodeError(_)) => DecodeOutcome::Skip,
            Err(_) => DecodeOutcome::Skip,
        }
    }

    /// 当前已解码时长（秒）
    pub fn decoded_seconds(&self) -> f64 {
        self.frames_decoded as f64 / self.sample_rate.max(1) as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_test_wav(path: &Path) {
        let sample_rate = 8000u32;
        let bits = 16u16;
        let channels = 1u16;
        let num_samples = 8000u32;
        let data_len = num_samples * (bits / 8) as u32 * channels as u32;
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + data_len).to_le_bytes());
        b.extend_from_slice(b"WAVE");
        b.extend_from_slice(b"fmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&channels.to_le_bytes());
        b.extend_from_slice(&sample_rate.to_le_bytes());
        b.extend_from_slice(&(sample_rate * channels as u32 * (bits / 8) as u32).to_le_bytes());
        b.extend_from_slice(&(channels * (bits / 8)).to_le_bytes());
        b.extend_from_slice(&bits.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&data_len.to_le_bytes());
        b.extend(std::iter::repeat(0u8).take(data_len as usize));
        std::fs::write(path, b).unwrap();
    }

    #[test]
    fn truncated_wav_produces_a_long_run_of_skips() {
        // 实测：头部声明的数据长度大于实际文件时，next_packet() 反复报错且不前进，
        // decode_next() 会持续返回 Skip（5000 次调用里到不了流末尾）。
        // 这正是引擎必须给连续 Skip 设预算的原因：没有预算时控制线程 100% 占满一个核，
        // Seek 的丢弃循环里更会永久占住控制线程。引擎侧的端到端回归见
        // audio::engine::tests::truncated_file_is_skipped_instead_of_spinning_forever。
        let path = std::env::temp_dir().join("rustmusic_decoder_truncated.wav");
        write_test_wav(&path);
        let bytes = std::fs::read(&path).unwrap();
        std::fs::write(&path, &bytes[..bytes.len() / 2]).unwrap();

        let mut dec = StreamDecoder::open(&path).unwrap();
        let mut skips = 0usize;
        for _ in 0..5_000 {
            if let DecodeOutcome::Skip = dec.decode_next() {
                skips += 1;
            }
        }
        assert!(
            skips >= 1_000,
            "截断文件应产生大量连续 Skip（引擎预算就是为这种情况准备的），实际 {} 次",
            skips
        );
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn decode_real_wav() {
        let path = std::env::temp_dir().join("rustmusic_decoder_test.wav");
        write_test_wav(&path);
        let mut dec = StreamDecoder::open(&path).unwrap();
        assert_eq!(dec.sample_rate, 8000);
        assert_eq!(dec.channels, 1);
        let mut total = 0usize;
        let mut eof = false;
        for _ in 0..100 {
            match dec.decode_next() {
                DecodeOutcome::Samples(s) => total += s.len(),
                DecodeOutcome::EndOfStream => { eof = true; break; }
                DecodeOutcome::Skip => {}
            }
        }
        assert!(eof, "应到达流末尾");
        assert_eq!(total, 8000, "应解码出 8000 个样本");
        std::fs::remove_file(&path).ok();
    }
}
