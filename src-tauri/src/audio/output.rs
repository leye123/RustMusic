//! 输出模式、采样率策略、重采样质量与全链路信号状态快照模型。

use serde::{Deserialize, Serialize};

use super::dsp::TelemetrySnapshot;
use super::resampler::ResampleQuality;

/// 音频输出后端工作模式
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AudioOutputMode {
    /// 系统共享混音模式（Windows WASAPI Shared / macOS CoreAudio / Linux ALSA-PipeWire）
    #[default]
    Shared,
    /// Windows 原生 WASAPI 硬件独占直通模式（绕过系统混音器，直控硬件采样率与位深）
    WasapiExclusive,
}

impl AudioOutputMode {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Shared => {
                if cfg!(windows) {
                    "WASAPI 共享模式 (Shared)"
                } else if cfg!(target_os = "macos") {
                    "CoreAudio 标准输出"
                } else {
                    "ALSA / PipeWire 共享输出"
                }
            }
            Self::WasapiExclusive => "WASAPI 独占硬件直通 (Exclusive)",
        }
    }
}

/// 输出采样率策略与重采样配置
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputSettings {
    /// 首选输出设备 ID（空串表示跟随系统默认设备）
    #[serde(default)]
    pub device_id: String,
    /// 输出工作模式（Shared / WasapiExclusive）
    #[serde(default)]
    pub output_mode: AudioOutputMode,
    /// 目标采样率（Hz）：
    /// - `0` = 自动跟随当前输出设备默认采样率（共享模式推荐）
    /// - `1` = 智能跟随源音频采样率（独占模式 Bit-Perfect 首选，设备不支持时选最近整数倍）
    /// - `44100 / 48000 / 88200 / 96000 / 176400 / 192000` = 强制锁定指定输出采样率
    #[serde(default)]
    pub target_sample_rate: u32,
    /// 重采样插值滤波器质量档位
    #[serde(default)]
    pub resample_quality: ResampleQuality,
}

impl Default for OutputSettings {
    fn default() -> Self {
        Self {
            device_id: String::new(),
            output_mode: AudioOutputMode::Shared,
            target_sample_rate: 0,
            resample_quality: ResampleQuality::High64,
        }
    }
}

impl OutputSettings {
    pub fn sanitized(mut self) -> Self {
        if !cfg!(windows) && self.output_mode == AudioOutputMode::WasapiExclusive {
            self.output_mode = AudioOutputMode::Shared;
        }
        let valid_rates = [0u32, 1, 44_100, 48_000, 88_200, 96_000, 176_400, 192_000];
        if !valid_rates.contains(&self.target_sample_rate) {
            self.target_sample_rate = 0;
        }
        self
    }
}

/// 当前平台高级输出后端支持矩阵（真实反映系统能力，绝不伪造未实现模式）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformBackendCapability {
    pub id: &'static str,
    pub name: &'static str,
    pub supported: bool,
    pub reason: &'static str,
}

pub fn platform_output_capabilities() -> Vec<PlatformBackendCapability> {
    if cfg!(windows) {
        vec![
            PlatformBackendCapability {
                id: "shared",
                name: "WASAPI Shared Mode（共享模式）",
                supported: true,
                reason: "系统低延迟混音，允许与其他应用同时发声并支持蓝牙/默认设备无缝热插拔路由。",
            },
            PlatformBackendCapability {
                id: "wasapiExclusive",
                name: "WASAPI Exclusive Mode（独占模式）",
                supported: true,
                reason: "绕过 Windows 混音器直接锁定声卡硬件时钟与 16/24/32-bit 原生格式，开启期间其他程序无法使用该声卡。",
            },
            PlatformBackendCapability {
                id: "asio",
                name: "ASIO（专业声卡驱动接口）",
                supported: false,
                reason: "Steinberg ASIO SDK 受专有许可协议限制，与本项目 Apache-2.0 开源许可不兼容，因此未内置；外置 USB DAC 推荐使用 WASAPI 独占模式获得同等 Bit-Perfect 硬件直通。",
            },
        ]
    } else if cfg!(target_os = "macos") {
        vec![PlatformBackendCapability {
            id: "shared",
            name: "CoreAudio HAL",
            supported: true,
            reason: "macOS 原生低延迟浮点音频通路。",
        }]
    } else {
        vec![PlatformBackendCapability {
            id: "shared",
            name: "ALSA / PipeWire / PulseAudio",
            supported: true,
            reason: "Linux 原生音频输出后端。",
        }]
    }
}

/// 实时完整音频处理链路状态快照（严格区分「源文件原始规格」与「最终硬件输出规格」！）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioPipelineStatus {
    // ---- 1. 源文件原始规格 ----
    pub source_codec: String,
    pub source_sample_rate: u32,
    pub source_bits_per_sample: u32,
    pub source_channels: usize,
    pub source_channel_layout: String,
    pub gapless_encoder_delay: u32,
    pub gapless_encoder_padding: u32,

    // ---- 2. 中间 DSP 与重采样链路 ----
    pub replaygain_mode: String,
    pub replaygain_applied_db: f32,
    pub replaygain_source: String,
    pub eq_enabled: bool,
    pub eq_mode: String,
    pub eq_band_count: usize,
    pub active_effects: Vec<String>,
    pub channel_mode: String,
    pub channel_downmixed: bool,
    pub resampling_active: bool,
    pub resample_quality: String,
    pub gapless_enabled: bool,
    pub crossfade_enabled: bool,
    pub crossfade_active_now: bool,

    // ---- 3. 最终硬件输出规格 ----
    pub output_device_id: String,
    pub output_device_name: String,
    pub output_device_type: String,
    pub output_mode: String,
    pub output_sample_rate: u32,
    pub output_channels: usize,
    pub output_sample_format: String,
    pub buffer_fill_pct: f32,
    pub total_latency_ms: f32,

    // ---- 4. 实时电平、削波与性能监控 ----
    pub telemetry: TelemetrySnapshot,
}
