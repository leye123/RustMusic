//! 流式音频解码器：基于 Symphonia，逐 packet 解码，输出 f32 交错 PCM。
//! 不一次性加载整首歌；样本数与采样率从解码后的 AudioBuffer 读取。

use std::path::Path;

use symphonia::core::audio::Channels;
use symphonia::core::codecs::audio::{
    AudioCodecId, AudioDecoder, AudioDecoderOptions,
    well_known::{
        CODEC_ID_AAC, CODEC_ID_ADPCM_IMA_WAV, CODEC_ID_ADPCM_MS, CODEC_ID_ALAC, CODEC_ID_FLAC,
        CODEC_ID_MP1, CODEC_ID_MP2, CODEC_ID_MP3, CODEC_ID_OPUS, CODEC_ID_VORBIS,
        CODEC_ID_WAVPACK,
    },
};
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
    /// 源音频位深（来自容器/编码参数）；0 表示未知（如部分流式容器）
    pub bits_per_sample: u32,
    /// 源音频编解码器名称（如 `"FLAC"`, `"MP3"`, `"AAC"`, `"WAV/PCM"`）
    pub codec_name: String,
    /// 源音频真实声道布局描述（如 `"2.0 Stereo"`, `"5.1 Surround"`）
    pub channel_layout: String,
    /// 编码器起始延迟帧（LAME/Xing/iTunSMPB gapless delay）
    pub encoder_delay: u32,
    /// 编码器尾部填充帧（LAME/Xing/iTunSMPB gapless padding）
    pub encoder_padding: u32,
    /// 容器声明的不含首尾填充的有效总帧数
    pub total_frames: Option<u64>,
    /// 本实例是否开启了编码层无缝裁切
    pub gapless_enabled: bool,
    /// 累积解码出的总帧数（用于 seek/进度）
    pub frames_decoded: u64,
}

fn friendly_codec_name(codec: AudioCodecId, ext_hint: Option<&str>) -> String {
    if codec == CODEC_ID_FLAC {
        "FLAC".to_string()
    } else if codec == CODEC_ID_MP3 || codec == CODEC_ID_MP2 || codec == CODEC_ID_MP1 {
        "MP3".to_string()
    } else if codec == CODEC_ID_AAC {
        "AAC".to_string()
    } else if codec == CODEC_ID_ALAC {
        "ALAC".to_string()
    } else if codec == CODEC_ID_VORBIS {
        "Vorbis".to_string()
    } else if codec == CODEC_ID_OPUS {
        "Opus".to_string()
    } else if codec == CODEC_ID_WAVPACK {
        "WavPack".to_string()
    } else if codec == CODEC_ID_ADPCM_MS || codec == CODEC_ID_ADPCM_IMA_WAV {
        "ADPCM".to_string()
    } else {
        let dbg = format!("{:?}", codec);
        if dbg.contains("Pcm") || dbg.contains("PCM") {
            "PCM / WAV".to_string()
        } else if let Some(ext) = ext_hint {
            ext.to_ascii_uppercase()
        } else {
            "PCM".to_string()
        }
    }
}

fn friendly_channel_layout(ch_opt: Option<&Channels>, count: usize) -> String {
    if let Some(ch) = ch_opt {
        let dbg = format!("{:?}", ch);
        let has_lfe = dbg.contains("LFE");
        match (count, has_lfe) {
            (1, _) => return "1.0 Mono".to_string(),
            (2, _) => return "2.0 Stereo".to_string(),
            (3, true) => return "2.1 Stereo + LFE".to_string(),
            (3, false) => return "3.0 L/R/C".to_string(),
            (4, false) => return "4.0 Quadraphonic".to_string(),
            (5, false) => return "5.0 Surround".to_string(),
            (6, true) => return "5.1 Surround (L/R/C/LFE/Ls/Rs)".to_string(),
            (6, false) => return "6.0 Hexagonal".to_string(),
            (7, true) => return "6.1 Surround".to_string(),
            (8, true) => return "7.1 Surround (L/R/C/LFE/Ls/Rs/Lrs/Rrs)".to_string(),
            _ => {}
        }
    }
    super::channel::describe_channel_count(count).to_string()
}

impl StreamDecoder {
    /// 打开音频文件并建立解码器（默认启用 Gapless 首尾编码延迟/Padding 自动裁切）
    pub fn open(path: &Path) -> Result<Self, String> {
        Self::open_with_options(path, true)
    }

    /// 按指定的 `gapless` 开关打开音频文件并解析完整源规格元数据
    pub fn open_with_options(path: &Path, gapless: bool) -> Result<Self, String> {
        let file = std::fs::File::open(path).map_err(|e| format!("打开文件失败: {}", e))?;
        let mss = MediaSourceStream::new(Box::new(file), Default::default());

        let mut hint = Hint::new();
        let ext_str = path.extension().and_then(|e| e.to_str());
        if let Some(ext) = ext_str {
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
        let encoder_delay = track.delay.unwrap_or(0);
        let encoder_padding = track.padding.unwrap_or(0);
        let total_frames = track.num_frames;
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
        let bits_per_sample = audio_params
            .bits_per_sample
            .or(audio_params.bits_per_coded_sample)
            .unwrap_or(0);
        let codec_name = friendly_codec_name(audio_params.codec, ext_str);
        let channel_layout = friendly_channel_layout(audio_params.channels.as_ref(), channels);

        let dec_opts = AudioDecoderOptions::default().gapless(gapless);
        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(&audio_params, &dec_opts)
            .map_err(|e| format!("创建解码器失败: {}", e))?;

        Ok(Self {
            format,
            decoder,
            track_id,
            sample_rate,
            channels,
            bits_per_sample,
            codec_name,
            channel_layout,
            encoder_delay,
            encoder_padding,
            total_frames,
            gapless_enabled: gapless,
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

    /// 跳转到指定时间（秒）。
    ///
    /// 用 Symphonia 的容器级 seek，而不是从文件头线性解码丢弃：后者在长歌曲上要
    /// 解码几分钟音频（debug 实测约 25x 实时），是进度条松手后界面冻结的主要来源。
    ///
    /// seek 之后解码器内部状态失效，必须 `reset()`；`frames_decoded` 同步到目标位置，
    /// 让进度计算继续以它为基准。
    pub fn seek_to(&mut self, seconds: f64) -> Result<u64, String> {
        use symphonia::core::formats::{SeekMode, SeekTo};
        use symphonia::core::units::Time;

        let target = seconds.max(0.0);
        let time = Time::try_from_secs_f64(target)
            .ok_or_else(|| format!("seek 目标时间无效: {}", target))?;
        self.format
            .seek(
                SeekMode::Accurate,
                SeekTo::Time {
                    time,
                    track_id: Some(self.track_id),
                },
            )
            .map_err(|e| format!("seek 失败: {}", e))?;
        self.decoder.reset();
        let frames = (target * self.sample_rate.max(1) as f64) as u64;
        self.frames_decoded = frames;
        Ok(frames)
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

    /// 写一个「位置可辨识」的 WAV：第 i 帧的幅度是 i / 总帧数。
    fn write_ramp_wav(path: &Path, seconds: u32, sample_rate: u32) {
        let total = sample_rate * seconds;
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
            let v = (i as f64 / total as f64 * 32_000.0) as i16;
            b.extend_from_slice(&v.to_le_bytes());
        }
        std::fs::write(path, b).unwrap();
    }

    #[test]
    fn seek_to_jumps_instead_of_decoding_from_the_start() {
        // 回归：旧实现 seek 是「重新打开解码器 + 从文件头线性解码丢弃」，
        // 长歌曲上要解码几分钟音频，进度条松手后界面直接冻结。
        // 现在必须走容器级 seek：frames_decoded 直接落到目标位置，
        // 并且后续解码拿到的样本确实来自目标位置（斜坡幅度约 0.5）。
        let path = std::env::temp_dir().join("rustmusic_decoder_seek.wav");
        write_ramp_wav(&path, 4, 8000);
        let mut dec = StreamDecoder::open(&path).unwrap();

        let frames = dec.seek_to(2.0).unwrap();
        assert_eq!(frames, 16_000, "seek 到 2 秒应直接把帧计数落到 16000");

        match dec.decode_next() {
            DecodeOutcome::Samples(s) => {
                assert!(!s.is_empty(), "seek 后应能继续解码");
                let mean = s.iter().sum::<f32>() / s.len() as f32;
                assert!(
                    (0.45..0.56).contains(&mean),
                    "seek 到 2 秒后应解码到中段样本（幅度约 0.5），实际均值 {}",
                    mean
                );
            }
            DecodeOutcome::EndOfStream => panic!("seek 到中段不应直接到达流末尾"),
            DecodeOutcome::Skip => panic!("seek 后第一个 packet 不应解码失败"),
        }
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn container_seek_is_far_faster_than_decoding_from_the_start() {
        // 性能实测：容器级 seek vs 旧实现的「从头线性解码丢弃」。
        // 这是进度条松手后界面冻结的量化依据。
        let path = std::env::temp_dir().join("rustmusic_seek_perf.wav");
        write_ramp_wav(&path, 60, 8000);

        let mut fast = StreamDecoder::open(&path).unwrap();
        let t0 = std::time::Instant::now();
        fast.seek_to(50.0).unwrap();
        let seek_elapsed = t0.elapsed();

        let mut slow = StreamDecoder::open(&path).unwrap();
        let t1 = std::time::Instant::now();
        let target_frames = 50u64 * 8000;
        let mut skip = 0u64;
        while skip < target_frames {
            match slow.decode_next() {
                DecodeOutcome::Samples(s) => skip += (s.len() / slow.channels.max(1)) as u64,
                DecodeOutcome::EndOfStream => break,
                DecodeOutcome::Skip => {}
            }
        }
        let linear_elapsed = t1.elapsed();

        println!(
            "[PERF] seek 到 50s：容器级 {:?}，线性解码 {:?}（加速 {:.1}x）",
            seek_elapsed,
            linear_elapsed,
            linear_elapsed.as_secs_f64() / seek_elapsed.as_secs_f64().max(1e-9)
        );
        assert!(
            seek_elapsed < linear_elapsed,
            "容器级 seek 应快于线性解码丢弃"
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
