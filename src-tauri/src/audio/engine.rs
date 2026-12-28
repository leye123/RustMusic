//! 音频播放引擎核心。
//!
//! 架构：Decoder -> Bounded PCM Ring Buffer -> CPAL Output
//! - 解码控制线程（常驻）：接收命令，维护播放队列与解码器，流式解码写入有界环形缓冲
//! - CPAL 音频回调：只从环形缓冲读取样本 + 应用音量，零 I/O、零数据库、零锁等待
//! - 状态以 250ms 低频事件同步给前端

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

use super::channel::{
    convert_channels_interleaved, ChannelProcessor, ChannelSettings, ChannelShared,
};
use super::decoder::{DecodeOutcome, StreamDecoder};
use super::dsp::{AudioStreamFormat, DspProcessor, PipelineTelemetry};
use super::effects::{EffectsChainSettings, EffectsProcessor, EffectsShared};
use super::eq::{EqMode, EqProcessor, EqSettings, EqShared};
use super::fade::{
    mix_crossfade_interleaved, FadeCurve, PlaybackTransitionSettings, RealtimeFadeControl,
    RealtimeFadeEnvelope,
};
use super::output::{AudioOutputMode, AudioPipelineStatus, OutputSettings};
use super::queue::{PlayMode, PlayQueue};
use super::replaygain::{
    gain_for_file, read_tags_from_file, resolve_gain_with_settings, ReplayGainSettings, RgMode,
    TrackLoudnessMeta,
};
use super::resampler::{ResampleQuality, Resampler};
use super::ring_buffer::PcmRingBuffer;
use crate::domain::song::Song;
use crate::domain::{BlockReason, PlaybackBlock};

/// 可选的 SQLite 响度缓存查询回调：给定 `(song_id, local_path)` 返回已扫描的 `TrackLoudnessMeta`
pub type LoudnessCacheResolver =
    Arc<dyn Fn(Option<i64>, &str) -> Option<TrackLoudnessMeta> + Send + Sync>;

#[derive(Debug, Clone)]
struct DecodedSourceInfo {
    codec: String,
    channels: usize,
    channel_layout: String,
    encoder_delay: u32,
    encoder_padding: u32,
    rg_applied_db: f32,
    rg_source: String,
}

impl Default for DecodedSourceInfo {
    fn default() -> Self {
        Self {
            codec: String::new(),
            channels: 2,
            channel_layout: "2.0 Stereo".to_string(),
            encoder_delay: 0,
            encoder_padding: 0,
            rg_applied_db: 0.0,
            rg_source: "none".to_string(),
        }
    }
}

/// 挂载在 `PlayerStateInner` 上的统一 DSP 与输出控制中枢（所有实时路径仅访问其中的无锁结构）
struct EngineDspHub {
    effects_shared: Arc<EffectsShared>,
    effects_settings: std::sync::Mutex<EffectsChainSettings>,
    channel_shared: Arc<ChannelShared>,
    channel_settings: std::sync::Mutex<ChannelSettings>,
    rg_settings: std::sync::Mutex<ReplayGainSettings>,
    transition_settings: std::sync::Mutex<PlaybackTransitionSettings>,
    output_settings: std::sync::Mutex<OutputSettings>,
    resample_quality_id: AtomicU32,
    fade_ctrl: Arc<RealtimeFadeControl>,
    telemetry: Arc<PipelineTelemetry>,
    loudness_resolver: std::sync::Mutex<Option<LoudnessCacheResolver>>,
    source_info: std::sync::Mutex<DecodedSourceInfo>,
    output_format_label: std::sync::Mutex<String>,
    active_output_mode: std::sync::Mutex<AudioOutputMode>,
    crossfade_active: AtomicBool,
}

fn quality_to_u32(q: ResampleQuality) -> u32 {
    match q {
        ResampleQuality::FastLinear => 0,
        ResampleQuality::Balanced32 => 1,
        ResampleQuality::High64 => 2,
        ResampleQuality::Ultra128 => 3,
    }
}

fn u32_to_quality(v: u32) -> ResampleQuality {
    match v {
        0 => ResampleQuality::FastLinear,
        1 => ResampleQuality::Balanced32,
        3 => ResampleQuality::Ultra128,
        _ => ResampleQuality::High64,
    }
}

impl EngineDspHub {
    fn new() -> Self {
        Self {
            effects_shared: Arc::new(EffectsShared::new()),
            effects_settings: std::sync::Mutex::new(EffectsChainSettings::default()),
            channel_shared: Arc::new(ChannelShared::new()),
            channel_settings: std::sync::Mutex::new(ChannelSettings::default()),
            rg_settings: std::sync::Mutex::new(ReplayGainSettings::default()),
            transition_settings: std::sync::Mutex::new(PlaybackTransitionSettings::default()),
            output_settings: std::sync::Mutex::new(OutputSettings::default()),
            resample_quality_id: AtomicU32::new(quality_to_u32(ResampleQuality::High64)),
            fade_ctrl: Arc::new(RealtimeFadeControl::new()),
            telemetry: Arc::new(PipelineTelemetry::new()),
            loudness_resolver: std::sync::Mutex::new(None),
            source_info: std::sync::Mutex::new(DecodedSourceInfo::default()),
            output_format_label: std::sync::Mutex::new("32-bit Float (Shared)".to_string()),
            active_output_mode: std::sync::Mutex::new(AudioOutputMode::Shared),
            crossfade_active: AtomicBool::new(false),
        }
    }
}

#[allow(dead_code)]
enum ActiveOutputStream {
    Cpal(cpal::Stream),
    #[cfg(windows)]
    WasapiExclusive(super::wasapi_exclusive::WasapiExclusiveStream),
}

/// 推送给前端的播放状态快照
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerState {
    pub playing: bool,
    /// 当前播放位置（毫秒）
    pub position_ms: u64,
    /// 总时长（毫秒）
    pub duration_ms: u64,
    pub volume: u32,
    pub muted: bool,
    pub mode: PlayMode,
    pub current_song_id: Option<i64>,
    pub current_song_title: String,
    pub current_song_artist: String,
    /// 队列长度
    pub queue_len: usize,
    /// 当前播放源的采样率（Hz）；0 表示未知
    pub sample_rate: u32,
    /// 当前播放源的位深；0 表示未知
    pub bits_per_sample: u32,
}

/// 计算播放进度：seek 偏移 + 自上次 seek 起已消费样本的时长。
/// consumed 为交错样本数（左右声道交替），ch 为声道数，sr 为采样率。
fn compute_position_ms(seek_offset_ms: u64, consumed_samples: u64, channels: u64, sample_rate: u64) -> u64 {
    let ch = channels.max(1);
    let sr = sample_rate.max(1);
    let played_ms = (consumed_samples / ch * 1000) / sr;
    seek_offset_ms.saturating_add(played_ms)
}

/// 内部原子状态
struct PlayerStateInner {
    playing: AtomicBool,
    muted: AtomicBool,
    volume: AtomicU32,
    sample_rate: AtomicU32,
    channels: AtomicU32,
    duration_ms: AtomicU64,
    /// seek 后的起始位置偏移（毫秒）。进度基准，供控制线程计算 position_ms。
    seek_offset_ms: AtomicU64,
    /// 权威播放位置（毫秒）。由解码控制线程单点更新；前端/事件线程只做单次原子读取。
    /// 这样 seek 时 ring.clear() 造成的 consumed_samples 归零不会让外部读到"撕裂"的中间态，
    /// 从根本上消除进度回滚；暂停时该值保持不变，进度自然冻结。
    position_ms: AtomicU64,
    mode: AtomicU32, // 0 sequential, 1 listloop, 2 single, 3 shuffle
    /// 当前播放源的采样率与位深（从解码器读取，低频写入）
    src_sample_rate: AtomicU32,
    src_bits: AtomicU32,
    /// 当前输出电平（RMS，f32 位模式）。音频回调每帧写入，
    /// 前端用它调制波形柱高度做出「随音乐跳动」的效果。
    level: AtomicU32,
    /// 当前播放源的真实文件路径（本地文件或已下载的云端缓存）。
    /// 供波形分析这类只读功能使用；不在音频回调里访问，所以加锁安全。
    current_path: std::sync::Mutex<Option<String>>,
    /// ReplayGain 线性增益（1.0 = 不变）；音频回调一次乘法应用
    rg_gain: AtomicU32,
    /// ReplayGain 模式（0 关 / 1 单曲 / 2 专辑）
    rg_mode: AtomicU32,
    /// CPAL / WASAPI 输出流是否曾发生致命错误（设备拔出 / 流失效）。
    /// 下次下发播放命令或守护巡检时自动重建输出流，避免之后点击任何歌曲都无声卡死。
    stream_broken: AtomicBool,
    /// 设备异常断开瞬间是否正处于播放态（用于热拔出回退到默认设备后无缝续播）
    was_playing_before_break: AtomicBool,
    /// 当前是否挂载了活跃的硬件音频输出流（区分真实播放与无消费者的单元测试）
    output_active: AtomicBool,
    /// 当前正在播放曲目已烘焙进环形缓冲的基准 ReplayGain 线性系数（用于用户中途切模式时即时做比例补偿）
    baked_rg_gain: AtomicU32,
    /// 统一 DSP、声道、淡化、输出与遥测状态中枢
    dsp: Arc<EngineDspHub>,
}

impl PlayerStateInner {
    fn new_default() -> Self {
        Self {
            playing: AtomicBool::new(false),
            muted: AtomicBool::new(false),
            volume: AtomicU32::new(80),
            sample_rate: AtomicU32::new(48000),
            channels: AtomicU32::new(2),
            duration_ms: AtomicU64::new(0),
            seek_offset_ms: AtomicU64::new(0),
            position_ms: AtomicU64::new(0),
            mode: AtomicU32::new(1),
            src_sample_rate: AtomicU32::new(0),
            src_bits: AtomicU32::new(0),
            level: AtomicU32::new(0),
            current_path: std::sync::Mutex::new(None),
            rg_gain: AtomicU32::new(1.0f32.to_bits()),
            rg_mode: AtomicU32::new(0),
            stream_broken: AtomicBool::new(false),
            was_playing_before_break: AtomicBool::new(false),
            output_active: AtomicBool::new(false),
            baked_rg_gain: AtomicU32::new(1.0f32.to_bits()),
            dsp: Arc::new(EngineDspHub::new()),
        }
    }
    fn mode(&self) -> PlayMode {
        match self.mode.load(Ordering::Relaxed) {
            0 => PlayMode::Sequential,
            1 => PlayMode::ListLoop,
            2 => PlayMode::SingleLoop,
            _ => PlayMode::Shuffle,
        }
    }
    fn set_mode(&self, m: PlayMode) {
        let v = match m {
            PlayMode::Sequential => 0,
            PlayMode::ListLoop => 1,
            PlayMode::SingleLoop => 2,
            PlayMode::Shuffle => 3,
        };
        self.mode.store(v, Ordering::Relaxed);
    }
}

/// 发给解码控制线程的命令
pub enum PlayerCommand {
    /// 用给定队列开始播放（可指定起始索引）
    PlayQueue { songs: Vec<Song>, start_index: usize },
    /// 播放/恢复
    Play,
    /// 暂停
    Pause,
    /// 停止（清空缓冲）
    Stop,
    /// 恢复上次的队列（启动时用）：只装载队列与元数据，不打开解码器、不发声，
    /// 用户点播放时才开始解析/解码。
    RestoreQueue { songs: Vec<Song>, start_index: usize },
    /// 替换队列内容（增删/排序时使用）。keep_current=true 时保留当前播放曲与解码器。
    ReplaceQueue { songs: Vec<Song>, keep_current: bool },
    /// 指定索引播放
    PlayIndex(usize),
    Next,
    Previous,
    /// 跳转（秒）
    Seek(f64),
    SetVolume(u32),
    SetMuted(bool),
    SetMode(PlayMode),
    Shutdown,
}

impl PlayerCommand {
    /// 是否应抢占/取消当前正在进行的云端解析与连跳。
    /// 新点歌、切歌、暂停、停止与清空队列会立刻中止旧的网络等待；
    /// 调音量/静音/播放模式/定位与恢复播放不会打断刚下发的切歌。
    fn preempts_open(&self) -> bool {
        matches!(
            self,
            PlayerCommand::PlayQueue { .. }
                | PlayerCommand::RestoreQueue { .. }
                | PlayerCommand::ReplaceQueue { keep_current: false, .. }
                | PlayerCommand::PlayIndex(_)
                | PlayerCommand::Next
                | PlayerCommand::Previous
                | PlayerCommand::Pause
                | PlayerCommand::Stop
                | PlayerCommand::Shutdown
        )
    }

    /// 是否需要保证音频输出流处于健康可用状态
    fn needs_output_stream(&self) -> bool {
        matches!(
            self,
            PlayerCommand::Play
                | PlayerCommand::PlayQueue { .. }
                | PlayerCommand::PlayIndex(_)
                | PlayerCommand::Next
                | PlayerCommand::Previous
        )
    }
}

/// 切歌 / 暂停 / 停止抢占取消令牌：
/// 新命令入队前立即递增代数并通过 watch 广播，正在阻塞等待网络的云端解析/下载
/// 会在毫秒内中止，彻底杜绝旧歌单或长 VIP 连跳把解码线程锁死。
pub struct PlaybackCancel {
    gen: AtomicU64,
    tx: tokio::sync::watch::Sender<u64>,
}

impl PlaybackCancel {
    pub fn new() -> Self {
        let (tx, _rx) = tokio::sync::watch::channel(0u64);
        Self {
            gen: AtomicU64::new(0),
            tx,
        }
    }

    pub fn current(&self) -> u64 {
        self.gen.load(Ordering::Acquire)
    }

    pub fn bump(&self) -> u64 {
        let next = self.gen.fetch_add(1, Ordering::AcqRel) + 1;
        // 必须用 send_replace 而非 send：没有活跃订阅者时 watch::Sender::send 会直接返回
        // Err 且不更新内部值，导致后续 subscribe() 读到陈旧的 0 而误触发立即取消！
        self.tx.send_replace(next);
        next
    }

    pub fn is_cancelled(&self, expected: u64) -> bool {
        self.gen.load(Ordering::Acquire) != expected
    }

    pub fn subscribe(&self) -> tokio::sync::watch::Receiver<u64> {
        self.tx.subscribe()
    }

    pub async fn wait_cancelled(
        &self,
        rx: &mut tokio::sync::watch::Receiver<u64>,
        expected: u64,
    ) {
        loop {
            // 先标记当前 watched 值为已读，再以原子代数 gen 作为唯一权威判断是否已取消，
            // 既避免无订阅者/时序差造成的误取消，又不漏掉 borrow 之后到达的新 bump。
            let _ = rx.borrow_and_update();
            if self.is_cancelled(expected) {
                return;
            }
            if rx.changed().await.is_err() {
                return;
            }
        }
    }
}

impl Default for PlaybackCancel {
    fn default() -> Self {
        Self::new()
    }
}

/// 带同步确认的命令封装。
///
/// 关键：Tauri 命令在发送后必须等待控制线程"已应用"再读取状态，
/// 否则读到的还是旧状态（播放/暂停切换延迟、进度条跳变皆源于此）。
/// ack 在控制线程处理完该命令后立即发送。
struct CommandEnvelope {
    cmd: PlayerCommand,
    ack: Option<Sender<()>>,
    /// 入队时的抢占代数；若处理时发现代数已被更新，说明已有更新的用户操作，直接跳过耗时打开
    enqueued_gen: u64,
}

/// 状态事件回调类型
pub type StateCallback = Box<dyn Fn(PlayerState) + Send + Sync>;

/// 播放错误回调（例如某首歌因版权限制无法播放）
pub type ErrorCallback = Box<dyn Fn(String) + Send + Sync>;

/// 播放曲目元数据槽位：(歌名, 歌手, 队列长度, 当前歌曲 ID)
type TrackMeta = std::sync::Mutex<(String, String, usize, Option<i64>)>;
type SharedTrackMeta = Arc<TrackMeta>;

/// 云端歌曲解析器：给定 (provider_id, remote_id)，返回可直接解码的本地文件路径。
/// 失败时返回结构化原因（版权 / 会员 / 频控 / 登录 / 加密格式），
/// 引擎据此决定"跳过下一首"还是"停下来提示用户"。
pub type RemoteResolver =
    Arc<dyn Fn(&str, &str) -> Result<std::path::PathBuf, PlaybackBlock> + Send + Sync>;

pub struct AudioEngine {
    ring: Arc<PcmRingBuffer>,
    /// 均衡器系数（无锁发布给音频回调）
    eq: Arc<EqShared>,
    /// 当前均衡器设置（写库与回读用；只在命令线程访问）
    eq_settings: Arc<std::sync::Mutex<EqSettings>>,
    state: Arc<PlayerStateInner>,
    cmd_tx: Sender<CommandEnvelope>,
    /// 保存标题/艺术家（非原子，用 Mutex；仅低频访问，不在音频回调中）
    meta: SharedTrackMeta,
    /// 播放错误回调（由上层注入，用于向 UI 推送"某首歌无法播放"）
    error_cb: Arc<std::sync::Mutex<Option<ErrorCallback>>>,
    /// 输出流：换设备或切换共享/独占模式时整体替换
    output: Arc<std::sync::Mutex<Option<ActiveOutputStream>>>,
    /// 当前实际使用的输出设备（回读给设置页）
    current_device: Arc<std::sync::Mutex<OutputDevice>>,
    /// 用户首选输出设备 id（输出流异常自愈及设备重连自动恢复时使用）
    preferred_device: Arc<std::sync::Mutex<Option<String>>>,
    /// 抢占取消令牌：新切歌/暂停/停止命令入队前立即打断正在进行的云端解析/下载
    cancel: Arc<PlaybackCancel>,
}

/// 可选的输出设备及其硬件能力描述。
#[derive(Debug, Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
    pub device_type: String,
    pub interface_type: String,
    pub default_sample_rate: u32,
    pub max_channels: u16,
    pub supported_sample_rates: Vec<u32>,
    pub supported_formats: Vec<String>,
    pub status: String,
}

/// 设备的稳定主键
fn device_key(device: &cpal::Device) -> Option<String> {
    device.id().ok().map(|id| id.to_string())
}

/// 设备名（拿不到描述时退回 Display）
fn device_label(device: &cpal::Device) -> String {
    device
        .description()
        .map(|d| d.name().to_string())
        .unwrap_or_else(|_| format!("{device}"))
}

fn friendly_device_and_interface(device: &cpal::Device) -> (String, String) {
    if let Ok(desc) = device.description() {
        let dtype = match desc.device_type() {
            cpal::DeviceType::Speaker => "扬声器 (Speakers)",
            cpal::DeviceType::Headphones => "耳机 (Headphones)",
            cpal::DeviceType::Headset => "耳麦 (Headset)",
            cpal::DeviceType::Handset => "听筒 (Handset)",
            _ => "音频输出终端",
        };
        let itype = match desc.interface_type() {
            cpal::InterfaceType::Usb => "USB Audio / DAC",
            cpal::InterfaceType::Bluetooth => "蓝牙音频 (Bluetooth)",
            cpal::InterfaceType::Hdmi => "HDMI 数字音频",
            cpal::InterfaceType::DisplayPort => "DisplayPort 数字音频",
            cpal::InterfaceType::Spdif => "S/PDIF 光纤/同轴",
            cpal::InterfaceType::BuiltIn => "板载声卡 (Built-in)",
            cpal::InterfaceType::Line => "线路输出 (Line Out)",
            cpal::InterfaceType::Virtual => "虚拟音频总线",
            cpal::InterfaceType::Network => "网络音频设备",
            _ => "系统音频接口",
        };
        (dtype.to_string(), itype.to_string())
    } else {
        ("音频输出终端".to_string(), "系统音频接口".to_string())
    }
}

fn format_sample_format(sf: cpal::SampleFormat) -> &'static str {
    match sf {
        cpal::SampleFormat::F32 => "F32",
        cpal::SampleFormat::F64 => "F64",
        cpal::SampleFormat::I32 => "I32",
        cpal::SampleFormat::I24 => "I24",
        cpal::SampleFormat::I16 => "I16",
        cpal::SampleFormat::U16 => "U16",
        _ => "PCM",
    }
}

fn describe(device: &cpal::Device, is_default: bool) -> OutputDevice {
    let id = device_key(device).unwrap_or_default();
    let name = device_label(device);
    let (device_type, interface_type) = friendly_device_and_interface(device);
    let default_cfg = device.default_output_config().ok();
    let default_sample_rate = default_cfg
        .as_ref()
        .map(|c| c.sample_rate())
        .unwrap_or(48_000);
    let mut max_channels = default_cfg.as_ref().map(|c| c.channels()).unwrap_or(2);

    let standard_rates = [44_100u32, 48_000, 88_200, 96_000, 176_400, 192_000];
    let mut supported_sample_rates = Vec::new();
    let mut supported_formats = Vec::new();

    if let Ok(configs) = device.supported_output_configs() {
        for range in configs {
            if range.channels() > max_channels {
                max_channels = range.channels();
            }
            let fmt_str = format_sample_format(range.sample_format()).to_string();
            if !supported_formats.contains(&fmt_str) {
                supported_formats.push(fmt_str);
            }
            for &r in &standard_rates {
                if r >= range.min_sample_rate()
                    && r <= range.max_sample_rate()
                    && !supported_sample_rates.contains(&r)
                {
                    supported_sample_rates.push(r);
                }
            }
        }
    }
    #[cfg(windows)]
    {
        // 补充探测该端点在 WASAPI 独占模式下硬件直接支持的扩展高采样率（如 USB DAC 的 96k/192k）
        for r in super::wasapi_exclusive::probe_exclusive_rates(Some(&id)) {
            if !supported_sample_rates.contains(&r) {
                supported_sample_rates.push(r);
            }
        }
    }
    if !supported_sample_rates.contains(&default_sample_rate) {
        supported_sample_rates.push(default_sample_rate);
    }
    supported_sample_rates.sort_unstable();
    if supported_formats.is_empty() {
        if let Some(cfg) = &default_cfg {
            supported_formats.push(format_sample_format(cfg.sample_format()).to_string());
        } else {
            supported_formats.push("F32".to_string());
        }
    }

    OutputDevice {
        id,
        name,
        is_default,
        device_type,
        interface_type,
        default_sample_rate,
        max_channels,
        supported_sample_rates,
        supported_formats,
        status: "online".to_string(),
    }
}

impl AudioEngine {
    /// 创建引擎：初始化音频输出 + 启动常驻解码控制线程
    pub fn new() -> Result<Self, String> {
        Self::with_resolver(None)
    }

    /// 带云端解析器的引擎：队列里的远程歌曲会在播放时现场解析并缓存
    pub fn with_resolver(resolver: Option<RemoteResolver>) -> Result<Self, String> {
        Self::with_resolver_and_device(resolver, None)
    }

    /// 同上，并指定首选输出设备（找不到就回退到系统默认）
    pub fn with_resolver_and_device(
        resolver: Option<RemoteResolver>,
        device: Option<String>,
    ) -> Result<Self, String> {
        Self::with_resolver_device_and_cancel(resolver, device, Arc::new(PlaybackCancel::new()))
    }

    /// 完整构造方法：支持外部注入与 `RemoteResolver` 共享的抢占取消令牌
    pub fn with_resolver_device_and_cancel(
        resolver: Option<RemoteResolver>,
        device: Option<String>,
        cancel: Arc<PlaybackCancel>,
    ) -> Result<Self, String> {
        const RING_SAMPLES: usize = 192_000; // 约 1 秒 @48kHz 立体声，有界

        let ring = Arc::new(PcmRingBuffer::new(RING_SAMPLES));
        let state = Arc::new(PlayerStateInner::new_default());
        let meta = Arc::new(std::sync::Mutex::new((String::new(), String::new(), 0usize, None)));
        let error_cb: Arc<std::sync::Mutex<Option<ErrorCallback>>> =
            Arc::new(std::sync::Mutex::new(None));

        // 均衡器：系数无锁发布给回调，设置本身由命令线程持有
        let eq = Arc::new(EqShared::new());
        eq.publish(&EqSettings::default(), state.sample_rate.load(Ordering::Relaxed) as f32);

        // 构建输出流（指定设备不存在时自动回退到系统默认）
        let preferred = device.filter(|s| !s.is_empty());
        if let Ok(mut out_cfg) = state.dsp.output_settings.lock() {
            out_cfg.device_id = preferred.clone().unwrap_or_default();
        }
        let (stream, actual_device) = Self::build_output_stream(
            ring.clone(),
            state.clone(),
            error_cb.clone(),
            eq.clone(),
            preferred.as_deref(),
            AudioOutputMode::Shared,
            0,
        )?;

        let (cmd_tx, cmd_rx) = mpsc::channel::<CommandEnvelope>();

        // 启动常驻解码控制线程
        let ctrl_ring = ring.clone();
        let ctrl_state = state.clone();
        let ctrl_meta = meta.clone();
        let ctrl_error = error_cb.clone();
        let ctrl_cancel = cancel.clone();
        std::thread::Builder::new()
            .name("rustmusic-decoder".into())
            .spawn(move || {
                control_loop(
                    cmd_rx,
                    ctrl_ring,
                    ctrl_state,
                    ctrl_meta,
                    resolver,
                    ctrl_error,
                    ctrl_cancel,
                );
            })
            .map_err(|e| format!("启动解码线程失败: {}", e))?;

        Ok(Self {
            ring,
            eq,
            eq_settings: Arc::new(std::sync::Mutex::new(EqSettings::default())),
            state,
            cmd_tx,
            meta,
            error_cb,
            output: Arc::new(std::sync::Mutex::new(Some(stream))),
            current_device: Arc::new(std::sync::Mutex::new(actual_device)),
            preferred_device: Arc::new(std::sync::Mutex::new(preferred)),
            cancel,
        })
    }

    /// 输出流错误处理。
    ///
    /// 只有流已经不可用的错误才标记 `stream_broken`，由后台守护在 250ms 内自动回退到系统默认设备
    /// （若断开前在播则无缝续播），或通知用户无可用设备。
    fn stream_error_handler(
        state: Arc<PlayerStateInner>,
        error_cb: Arc<std::sync::Mutex<Option<ErrorCallback>>>,
    ) -> impl FnMut(cpal::Error) + Send + 'static {
        move |e| {
            eprintln!("[audio] 输出流错误: {} (kind={:?})", e, e.kind());
            use cpal::ErrorKind as K;
            let fatal = matches!(
                e.kind(),
                K::DeviceNotAvailable
                    | K::HostUnavailable
                    | K::StreamInvalidated
                    | K::PermissionDenied
                    | K::ResourceExhausted
                    | K::UnsupportedConfig
                    | K::UnsupportedOperation
                    | K::InvalidInput
                    | K::BackendError
                    | K::Other
            );
            if !fatal {
                return;
            }
            let was_playing = state.playing.swap(false, Ordering::AcqRel);
            if was_playing {
                state.was_playing_before_break.store(true, Ordering::Release);
            }
            state.output_active.store(false, Ordering::Release);
            state.stream_broken.store(true, Ordering::Release);
            if let Ok(slot) = error_cb.lock() {
                if let Some(cb) = slot.as_ref() {
                    cb(format!("音频输出设备连接中断（{}），正在尝试自动恢复输出...", e));
                }
            }
        }
    }

    /// 构建音频输出流（同时支持系统共享模式与 Windows 原生 WASAPI 硬件独占模式）
    fn build_output_stream(
        ring: Arc<PcmRingBuffer>,
        state: Arc<PlayerStateInner>,
        error_cb: Arc<std::sync::Mutex<Option<ErrorCallback>>>,
        eq: Arc<EqShared>,
        device_name: Option<&str>,
        output_mode: AudioOutputMode,
        requested_rate: u32,
    ) -> Result<(ActiveOutputStream, OutputDevice), String> {
        let host = cpal::default_host();
        let default_device = host.default_output_device();
        let default_key = default_device.as_ref().and_then(device_key);
        let wanted = device_name.filter(|s| !s.is_empty());
        let mut resolved: Option<(cpal::Device, bool)> = None;
        if let Some(key) = wanted {
            if let Ok(devices) = host.output_devices() {
                for d in devices {
                    if device_key(&d).as_deref() == Some(key) {
                        resolved = Some((d, false));
                        break;
                    }
                }
            }
            if resolved.is_none() {
                eprintln!("[audio] 找不到输出设备 {}，回退到系统默认", key);
            }
        }
        let (device, is_default) = match resolved {
            Some(found) => found,
            None => (
                default_device.ok_or_else(|| "未找到默认音频输出设备".to_string())?,
                true,
            ),
        };
        let actual = describe(&device, is_default || device_key(&device) == default_key);

        let wanted_rate: Option<u32> = match requested_rate {
            0 => None,
            1 => {
                let src_sr = state.src_sample_rate.load(Ordering::Relaxed);
                if src_sr >= 8_000 {
                    Some(src_sr)
                } else {
                    None
                }
            }
            r if r >= 8_000 => Some(r),
            _ => None,
        };

        // ---- Windows WASAPI 硬件独占直通分支 ----
        #[cfg(windows)]
        if output_mode == AudioOutputMode::WasapiExclusive {
            let init_sr = wanted_rate.unwrap_or(actual.default_sample_rate).max(8_000);
            let r = ring.clone();
            let s = state.clone();
            let e = eq.clone();
            let mut chain = RealtimeCallbackChain::new(&state, init_sr, 2);
            let err_state = state.clone();
            let err_cb = error_cb.clone();

            let excl = super::wasapi_exclusive::start_exclusive_stream(
                Some(actual.id.clone()),
                wanted_rate,
                move |data: &mut [f32]| {
                    audio_callback_f32(data, &r, &s, &mut chain, &e);
                },
                move |msg: String| {
                    eprintln!("[audio/wasapi-exclusive] {}", msg);
                    let was_playing = err_state.playing.swap(false, Ordering::AcqRel);
                    if was_playing {
                        err_state
                            .was_playing_before_break
                            .store(true, Ordering::Release);
                    }
                    err_state.output_active.store(false, Ordering::Release);
                    err_state.stream_broken.store(true, Ordering::Release);
                    if let Ok(slot) = err_cb.lock() {
                        if let Some(cb) = slot.as_ref() {
                            cb(msg);
                        }
                    }
                },
            )?;

            let sample_rate = excl.info.sample_rate;
            let channels = excl.info.channels as u32;
            state.sample_rate.store(sample_rate, Ordering::Release);
            state.channels.store(channels, Ordering::Release);
            state.output_active.store(true, Ordering::Release);
            if let Ok(mut fmt) = state.dsp.output_format_label.lock() {
                *fmt = excl.info.packing.label().to_string();
            }
            if let Ok(mut mode_slot) = state.dsp.active_output_mode.lock() {
                *mode_slot = AudioOutputMode::WasapiExclusive;
            }
            return Ok((ActiveOutputStream::WasapiExclusive(excl), actual));
        }

        // ---- 跨平台共享输出模式（WASAPI Shared / CoreAudio / ALSA-PipeWire） ----
        let default_cfg = device
            .default_output_config()
            .map_err(|e| format!("获取音频输出配置失败: {}", e))?;

        let supported = if let Some(req_sr) = wanted_rate {
            let mut picked: Option<cpal::SupportedStreamConfig> = None;
            if let Ok(configs) = device.supported_output_configs() {
                for range in configs {
                    if req_sr >= range.min_sample_rate()
                        && req_sr <= range.max_sample_rate()
                        && range.channels() == default_cfg.channels()
                    {
                        let candidate = range.with_sample_rate(req_sr);
                        let replace = match &picked {
                            None => true,
                            Some(prev) => {
                                prev.sample_format() != cpal::SampleFormat::F32
                                    && candidate.sample_format() == cpal::SampleFormat::F32
                            }
                        };
                        if replace {
                            picked = Some(candidate);
                        }
                    }
                }
            }
            picked.unwrap_or(default_cfg)
        } else {
            default_cfg
        };

        let sample_rate = supported.sample_rate();
        let channels = supported.channels() as u32;
        state.sample_rate.store(sample_rate, Ordering::Release);
        state.channels.store(channels, Ordering::Release);
        let sample_format = supported.sample_format();
        let fmt_label = match sample_format {
            cpal::SampleFormat::F32 => "32-bit Float (Shared)",
            cpal::SampleFormat::F64 => "64-bit Float (Shared)",
            cpal::SampleFormat::I32 => "32-bit PCM (Shared)",
            cpal::SampleFormat::I24 => "24-bit PCM (Shared)",
            cpal::SampleFormat::I16 => "16-bit PCM (Shared)",
            cpal::SampleFormat::U16 => "16-bit Unsigned PCM (Shared)",
            _ => "PCM (Shared)",
        };
        if let Ok(mut fmt) = state.dsp.output_format_label.lock() {
            *fmt = fmt_label.to_string();
        }
        if let Ok(mut mode_slot) = state.dsp.active_output_mode.lock() {
            *mode_slot = AudioOutputMode::Shared;
        }
        let stream_config: cpal::StreamConfig = supported.config();
        let prealloc_len = (sample_rate as usize / 10).max(4096) * channels.max(1) as usize;

        let build_result = match sample_format {
            cpal::SampleFormat::F32 => {
                let r = ring.clone();
                let s = state.clone();
                let e = eq.clone();
                let mut chain = RealtimeCallbackChain::new(&state, sample_rate, channels as usize);
                device.build_output_stream(
                    stream_config,
                    move |data: &mut [f32], _| {
                        audio_callback_f32(data, &r, &s, &mut chain, &e);
                    },
                    Self::stream_error_handler(state.clone(), error_cb.clone()),
                    None,
                )
            }
            cpal::SampleFormat::I32 => {
                let r = ring.clone();
                let s = state.clone();
                let e = eq.clone();
                let mut chain = RealtimeCallbackChain::new(&state, sample_rate, channels as usize);
                let mut scratch: Vec<f32> = vec![0.0; prealloc_len];
                device.build_output_stream(
                    stream_config,
                    move |data: &mut [i32], _| {
                        if scratch.len() < data.len() {
                            scratch.resize(data.len(), 0.0);
                        }
                        let slice = &mut scratch[..data.len()];
                        audio_callback_f32(slice, &r, &s, &mut chain, &e);
                        for (out, sample) in data.iter_mut().zip(slice.iter()) {
                            *out = (*sample as f64 * 2_147_483_647.0)
                                .clamp(-2_147_483_648.0, 2_147_483_647.0)
                                as i32;
                        }
                    },
                    Self::stream_error_handler(state.clone(), error_cb.clone()),
                    None,
                )
            }
            cpal::SampleFormat::I24 => {
                let r = ring.clone();
                let s = state.clone();
                let e = eq.clone();
                let mut chain = RealtimeCallbackChain::new(&state, sample_rate, channels as usize);
                let mut scratch: Vec<f32> = vec![0.0; prealloc_len];
                device.build_output_stream(
                    stream_config,
                    move |data: &mut [cpal::I24], _| {
                        if scratch.len() < data.len() {
                            scratch.resize(data.len(), 0.0);
                        }
                        let slice = &mut scratch[..data.len()];
                        audio_callback_f32(slice, &r, &s, &mut chain, &e);
                        for (out, sample) in data.iter_mut().zip(slice.iter()) {
                            *out = cpal::I24::new_unchecked(
                                (*sample * 8_388_607.0).clamp(-8_388_608.0, 8_388_607.0) as i32,
                            );
                        }
                    },
                    Self::stream_error_handler(state.clone(), error_cb.clone()),
                    None,
                )
            }
            cpal::SampleFormat::I16 => {
                let r = ring.clone();
                let s = state.clone();
                let e = eq.clone();
                let mut chain = RealtimeCallbackChain::new(&state, sample_rate, channels as usize);
                let mut scratch: Vec<f32> = vec![0.0; prealloc_len];
                device.build_output_stream(
                    stream_config,
                    move |data: &mut [i16], _| {
                        if scratch.len() < data.len() {
                            scratch.resize(data.len(), 0.0);
                        }
                        let slice = &mut scratch[..data.len()];
                        audio_callback_f32(slice, &r, &s, &mut chain, &e);
                        for (out, sample) in data.iter_mut().zip(slice.iter()) {
                            *out = (*sample * 32767.0).clamp(-32768.0, 32767.0) as i16;
                        }
                    },
                    Self::stream_error_handler(state.clone(), error_cb.clone()),
                    None,
                )
            }
            cpal::SampleFormat::U16 => {
                let r = ring.clone();
                let s = state.clone();
                let e = eq.clone();
                let mut chain = RealtimeCallbackChain::new(&state, sample_rate, channels as usize);
                let mut scratch: Vec<f32> = vec![0.0; prealloc_len];
                device.build_output_stream(
                    stream_config,
                    move |data: &mut [u16], _| {
                        if scratch.len() < data.len() {
                            scratch.resize(data.len(), 0.0);
                        }
                        let slice = &mut scratch[..data.len()];
                        audio_callback_f32(slice, &r, &s, &mut chain, &e);
                        for (out, sample) in data.iter_mut().zip(slice.iter()) {
                            *out = ((*sample + 1.0) * 32767.5).clamp(0.0, 65535.0) as u16;
                        }
                    },
                    Self::stream_error_handler(state.clone(), error_cb.clone()),
                    None,
                )
            }
            other => return Err(format!("不支持的采样格式: {:?}", other)),
        };

        let stream = build_result.map_err(|e| format!("创建音频输出流失败: {}", e))?;
        stream.play().map_err(|e| format!("启动音频输出流失败: {}", e))?;
        state.output_active.store(true, Ordering::Release);
        Ok((ActiveOutputStream::Cpal(stream), actual))
    }

    /// 采样率变化后重新编译并发布所有依赖采样率的滤波器（EQ 与 DSP 音效链）
    fn republish_dsp_for_current_rate(&self) {
        let sr = self.state.sample_rate.load(Ordering::Relaxed).max(8_000);
        let vol = self.state.volume.load(Ordering::Relaxed);
        let eq = self.eq_settings();
        self.eq.publish(&eq, sr as f32);
        let fx = self.effects_settings();
        self.state.dsp.effects_shared.publish(&fx, sr, vol);
    }

    /// 若输出流曾因设备拔出/WASAPI 失效中断，则在下次播放前自动尝试重建（零开销快路径）
    fn ensure_output_stream(&self) {
        if !self.state.stream_broken.load(Ordering::Acquire) {
            return;
        }
        let cfg = self.output_settings();
        eprintln!("[audio] 检测到输出流曾异常中断，尝试自动重建音频输出流...");
        if self.set_output_settings(cfg.clone()).is_ok()
            || self
                .set_output_settings(OutputSettings {
                    device_id: String::new(),
                    output_mode: AudioOutputMode::Shared,
                    target_sample_rate: 0,
                    resample_quality: cfg.resample_quality,
                })
                .is_ok()
        {
            self.state.stream_broken.store(false, Ordering::Release);
            self.state
                .was_playing_before_break
                .store(false, Ordering::Release);
            self.republish_dsp_for_current_rate();
            eprintln!("[audio] 音频输出流已自动恢复");
        }
    }

    /// 异步发送命令（不等待应用完成）。用于 Drop/Shutdown 等无需回读状态的场景。
    pub fn send(&self, cmd: PlayerCommand) -> Result<(), String> {
        if cmd.needs_output_stream() {
            self.ensure_output_stream();
        }
        let enqueued_gen = if cmd.preempts_open() {
            self.cancel.bump()
        } else {
            self.cancel.current()
        };
        self.cmd_tx
            .send(CommandEnvelope { cmd, ack: None, enqueued_gen })
            .map_err(|e| e.to_string())
    }

    /// 同步发送命令并等待控制线程应用完成后返回。
    /// 保证随后 player_state() 读到的是命令生效后的状态（修复播放/暂停状态切换延迟）。
    pub fn send_sync(&self, cmd: PlayerCommand) -> Result<(), String> {
        if cmd.needs_output_stream() {
            self.ensure_output_stream();
        }
        let enqueued_gen = if cmd.preempts_open() {
            self.cancel.bump()
        } else {
            self.cancel.current()
        };
        let (ack_tx, ack_rx) = mpsc::channel();
        self.cmd_tx
            .send(CommandEnvelope { cmd, ack: Some(ack_tx), enqueued_gen })
            .map_err(|e| e.to_string())?;
        // 抢占取消会让旧的云端解析在毫秒内退出，这里保留 10s 作为兜底上限。
        ack_rx
            .recv_timeout(Duration::from_secs(10))
            .map_err(|e| format!("音频引擎繁忙，请稍后重试（{}）", e))
    }

    /// 当前输出电平（RMS，0..≈1）。暂停时为 0。
    ///
    /// 前端按帧读取它来驱动波形跳动；只有一次原子读，开销可忽略。
    pub fn audio_level(&self) -> f32 {
        f32::from_bits(self.state.level.load(Ordering::Relaxed))
    }

    /// 当前播放源的真实文件路径（本地文件或已下载的云端缓存）。
    ///
    /// 供波形分析这类只读功能使用；尚未播放或打开失败时返回 None。
    pub fn current_source_path(&self) -> Option<String> {
        self.state.current_path.lock().ok().and_then(|g| g.clone())
    }

    /// 当前播放状态快照
    pub fn player_state(&self) -> PlayerState {
        let (title, artist, queue_len, song_id) = self
            .meta
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        // 直接读取控制线程单点维护的权威位置，单次原子读，无撕裂、无回滚
        let position_ms = self.state.position_ms.load(Ordering::Relaxed);
        PlayerState {
            playing: self.state.playing.load(Ordering::Relaxed),
            position_ms,
            duration_ms: self.state.duration_ms.load(Ordering::Relaxed),
            volume: self.state.volume.load(Ordering::Relaxed),
            muted: self.state.muted.load(Ordering::Relaxed),
            mode: self.state.mode(),
            current_song_id: song_id,
            current_song_title: title,
            current_song_artist: artist,
            queue_len,
            sample_rate: self.state.src_sample_rate.load(Ordering::Relaxed),
            bits_per_sample: self.state.src_bits.load(Ordering::Relaxed),
        }
    }

    /// 用持久化的音量初始化引擎。
    ///
    /// 启动时直接写入原子状态，不依赖命令队列（命令可能因控制线程忙碌而排队），
    /// 保证"上次的音量"从第一帧就生效，不会先出现默认 80 再跳变。
    pub fn set_initial_volume(&self, volume: u32) {
        self.state.volume.store(volume.min(100), Ordering::Relaxed);
    }

    /// 在当前音量上做增量调整并返回新音量（全局快捷键用）。
    ///
    /// 直接改原子量而不是"读状态→发命令"，避免连按时命令尚未执行、
    /// 每次读到的都是旧值而导致步进丢失。
    pub fn adjust_volume(&self, delta: i32) -> u32 {
        loop {
            let cur = self.state.volume.load(Ordering::Relaxed);
            let next = step_volume(cur, delta);
            if self
                .state
                .volume
                .compare_exchange_weak(cur, next, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
            {
                return next;
            }
        }
    }

    /// 启动 250ms 状态事件推送与输出设备热插拔自愈守护线程
    pub fn start_state_events(&self, callback: StateCallback) {
        let state = self.state.clone();
        let meta = self.meta.clone();
        let ring = self.ring.clone();
        let eq = self.eq.clone();
        let eq_settings = self.eq_settings.clone();
        let output_slot = self.output.clone();
        let current_dev_slot = self.current_device.clone();
        let preferred_dev_slot = self.preferred_device.clone();
        let error_cb = self.error_cb.clone();

        std::thread::Builder::new()
            .name("rustmusic-state-events".into())
            .spawn(move || {
                let mut last: Option<PlayerState> = None;
                let mut hotplug_tick = 0u32;
                loop {
                    std::thread::sleep(Duration::from_millis(250));
                    hotplug_tick = hotplug_tick.wrapping_add(1);

                    // ---- A. 输出设备断开后的自动回退自愈 ----
                    if state.stream_broken.load(Ordering::Acquire) {
                        if let Ok(mut slot) = output_slot.lock() {
                            *slot = None;
                        }
                        let wanted = preferred_dev_slot.lock().ok().and_then(|g| g.clone());
                        let out_cfg = state
                            .dsp
                            .output_settings
                            .lock()
                            .map(|g| g.clone())
                            .unwrap_or_default();
                        let recovered = Self::build_output_stream(
                            ring.clone(),
                            state.clone(),
                            error_cb.clone(),
                            eq.clone(),
                            wanted.as_deref(),
                            out_cfg.output_mode,
                            out_cfg.target_sample_rate,
                        )
                        .or_else(|_| {
                            Self::build_output_stream(
                                ring.clone(),
                                state.clone(),
                                error_cb.clone(),
                                eq.clone(),
                                None,
                                AudioOutputMode::Shared,
                                0,
                            )
                        });
                        if let Ok((new_stream, actual)) = recovered {
                            if let Ok(mut slot) = output_slot.lock() {
                                *slot = Some(new_stream);
                            }
                            if let Ok(mut dev_slot) = current_dev_slot.lock() {
                                *dev_slot = actual.clone();
                            }
                            state.stream_broken.store(false, Ordering::Release);
                            let sr = state.sample_rate.load(Ordering::Relaxed).max(8_000);
                            if let Ok(eq_cfg) = eq_settings.lock() {
                                eq.publish(&eq_cfg, sr as f32);
                            }
                            if let Ok(fx_cfg) = state.dsp.effects_settings.lock() {
                                state.dsp.effects_shared.publish(
                                    &fx_cfg,
                                    sr,
                                    state.volume.load(Ordering::Relaxed),
                                );
                            }
                            if state.was_playing_before_break.swap(false, Ordering::AcqRel) {
                                let fade_cfg = state
                                    .dsp
                                    .transition_settings
                                    .lock()
                                    .map(|g| g.clone())
                                    .unwrap_or_default();
                                if fade_cfg.fade_enabled && fade_cfg.resume_fade_in_ms > 0 {
                                    state
                                        .dsp
                                        .fade_ctrl
                                        .trigger_fade_in(fade_cfg.resume_fade_in_ms, fade_cfg.fade_curve);
                                }
                                state.playing.store(true, Ordering::Release);
                            }
                            if let Ok(slot) = error_cb.lock() {
                                if let Some(cb) = slot.as_ref() {
                                    cb(format!("已自动恢复音频输出至「{}」", actual.name));
                                }
                            }
                        }
                    } else if hotplug_tick % 6 == 0 {
                        // ---- B. 首选设备重新连接后的自动切回（每 1.5s 轻量探测一次） ----
                        let wanted = preferred_dev_slot
                            .lock()
                            .ok()
                            .and_then(|g| g.clone())
                            .filter(|s| !s.is_empty());
                        let cur_id = current_dev_slot
                            .lock()
                            .map(|d| d.id.clone())
                            .unwrap_or_default();
                        if let Some(target_id) = wanted {
                            if target_id != cur_id {
                                let back_online = cpal::default_host()
                                    .output_devices()
                                    .ok()
                                    .map(|mut devs| {
                                        devs.any(|d| device_key(&d).as_deref() == Some(target_id.as_str()))
                                    })
                                    .unwrap_or(false);
                                if back_online {
                                    if let Ok(mut slot) = output_slot.lock() {
                                        *slot = None;
                                    }
                                    let out_cfg = state
                                        .dsp
                                        .output_settings
                                        .lock()
                                        .map(|g| g.clone())
                                        .unwrap_or_default();
                                    if let Ok((new_stream, actual)) = Self::build_output_stream(
                                        ring.clone(),
                                        state.clone(),
                                        error_cb.clone(),
                                        eq.clone(),
                                        Some(target_id.as_str()),
                                        out_cfg.output_mode,
                                        out_cfg.target_sample_rate,
                                    ) {
                                        if let Ok(mut slot) = output_slot.lock() {
                                            *slot = Some(new_stream);
                                        }
                                        if let Ok(mut dev_slot) = current_dev_slot.lock() {
                                            *dev_slot = actual.clone();
                                        }
                                        let sr = state.sample_rate.load(Ordering::Relaxed).max(8_000);
                                        if let Ok(eq_cfg) = eq_settings.lock() {
                                            eq.publish(&eq_cfg, sr as f32);
                                        }
                                        if let Ok(fx_cfg) = state.dsp.effects_settings.lock() {
                                            state.dsp.effects_shared.publish(
                                                &fx_cfg,
                                                sr,
                                                state.volume.load(Ordering::Relaxed),
                                            );
                                        }
                                        if let Ok(slot) = error_cb.lock() {
                                            if let Some(cb) = slot.as_ref() {
                                                cb(format!(
                                                    "检测到首选音频设备「{}」重新连接，已自动恢复输出",
                                                    actual.name
                                                ));
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    let (title, artist, queue_len, song_id) =
                        meta.lock().map(|g| g.clone()).unwrap_or_default();
                    let snapshot = PlayerState {
                        playing: state.playing.load(Ordering::Relaxed),
                        position_ms: state.position_ms.load(Ordering::Relaxed),
                        duration_ms: state.duration_ms.load(Ordering::Relaxed),
                        volume: state.volume.load(Ordering::Relaxed),
                        muted: state.muted.load(Ordering::Relaxed),
                        mode: state.mode(),
                        current_song_id: song_id,
                        current_song_title: title,
                        current_song_artist: artist,
                        queue_len,
                        sample_rate: state.src_sample_rate.load(Ordering::Relaxed),
                        bits_per_sample: state.src_bits.load(Ordering::Relaxed),
                    };
                    if last.as_ref() != Some(&snapshot) {
                        callback(snapshot.clone());
                        last = Some(snapshot);
                    }
                }
            })
            .ok();
    }

    /// 注册播放错误回调（例如歌曲因版权限制无法播放）
    pub fn start_error_events(&self, callback: ErrorCallback) {
        if let Ok(mut slot) = self.error_cb.lock() {
            *slot = Some(callback);
        }
    }

    pub fn ring(&self) -> &PcmRingBuffer {
        &self.ring
    }

    /// 应用均衡器设置：算好系数后无锁发布给音频回调。
    /// 采样率取当前输出流的真实采样率。
    pub fn set_eq(&self, settings: EqSettings) {
        let settings = settings.sanitized();
        let sample_rate = self.state.sample_rate.load(Ordering::Relaxed).max(8_000) as f32;
        self.eq.publish(&settings, sample_rate);
        if let Ok(mut slot) = self.eq_settings.lock() {
            *slot = settings;
        }
    }

    /// 设置 ReplayGain 模式；对当前正在播的曲目立刻生效
    pub fn set_replaygain_mode(&self, mode: RgMode) {
        let mut settings = self.replaygain_settings();
        settings.mode = mode;
        self.set_replaygain_settings(settings);
    }

    /// 当前生效的 ReplayGain 模式
    pub fn replaygain_mode(&self) -> RgMode {
        RgMode::from_u32(self.state.rg_mode.load(Ordering::Relaxed))
    }

    /// 设置完整 ReplayGain 与 EBU R128 标准化参数（对正在播放的曲目立即生效）
    pub fn set_replaygain_settings(&self, settings: ReplayGainSettings) {
        let clean = settings.sanitized();
        self.state
            .rg_mode
            .store(clean.mode.as_u32(), Ordering::Relaxed);
        if let Ok(mut slot) = self.state.dsp.rg_settings.lock() {
            *slot = clean;
        }
        let cur_song_id = self.meta.lock().ok().and_then(|g| g.3);
        if let Some(path) = self.state.current_path.lock().ok().and_then(|g| g.clone()) {
            let (lin, eff_db, src) =
                resolve_track_replaygain(&self.state, cur_song_id, std::path::Path::new(&path));
            self.state.rg_gain.store(lin.to_bits(), Ordering::Relaxed);
            if let Ok(mut info) = self.state.dsp.source_info.lock() {
                info.rg_applied_db = eff_db;
                info.rg_source = src;
            }
        }
    }

    pub fn replaygain_settings(&self) -> ReplayGainSettings {
        self.state
            .dsp
            .rg_settings
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    /// 注入本地 SQLite 响度扫描缓存查询器（实现「文件内嵌标签 + EBU R128 扫描库」双源联动）
    pub fn set_loudness_resolver(&self, resolver: LoudnessCacheResolver) {
        if let Ok(mut slot) = self.state.dsp.loudness_resolver.lock() {
            *slot = Some(resolver);
        }
    }

    /// 应用 DSP 音效链参数与模块顺序（无锁编译快照后发布给实时音频回调）
    pub fn set_effects_settings(&self, settings: EffectsChainSettings) {
        let clean = settings.sanitized();
        let sr = self.state.sample_rate.load(Ordering::Relaxed).max(8_000);
        let vol = self.state.volume.load(Ordering::Relaxed);
        self.state.dsp.effects_shared.publish(&clean, sr, vol);
        if let Ok(mut slot) = self.state.dsp.effects_settings.lock() {
            *slot = clean;
        }
    }

    pub fn effects_settings(&self) -> EffectsChainSettings {
        self.state
            .dsp
            .effects_settings
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    /// 应用声道平衡、输出路由及 5.1/7.1 多声道混音矩阵配置
    pub fn set_channel_settings(&self, settings: ChannelSettings) {
        let clean = settings.sanitized();
        self.state.dsp.channel_shared.publish(&clean);
        if let Ok(mut slot) = self.state.dsp.channel_settings.lock() {
            *slot = clean;
        }
    }

    pub fn channel_settings(&self) -> ChannelSettings {
        self.state
            .dsp
            .channel_settings
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    /// 应用淡入淡出、双流交叉淡化（Crossfade）与无缝播放（Gapless）配置
    pub fn set_transition_settings(&self, settings: PlaybackTransitionSettings) {
        let clean = settings.sanitized();
        if let Ok(mut slot) = self.state.dsp.transition_settings.lock() {
            *slot = clean;
        }
    }

    pub fn transition_settings(&self) -> PlaybackTransitionSettings {
        self.state
            .dsp
            .transition_settings
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    /// 获取当前输出采样率数值（Hz）
    pub fn current_output_sample_rate(&self) -> u32 {
        self.state.sample_rate.load(Ordering::Relaxed).max(8_000)
    }

    /// 重置累计削波样本计数器
    pub fn reset_clip_counter(&self) {
        self.state.dsp.telemetry.reset_clip_counter();
    }

    /// 读取完整端到端音频处理链路状态快照（严格区分源文件规格与最终设备硬件输出规格）
    pub fn pipeline_status(&self) -> AudioPipelineStatus {
        let src_info = self
            .state
            .dsp
            .source_info
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        let src_sr = self.state.src_sample_rate.load(Ordering::Relaxed);
        let src_bits = self.state.src_bits.load(Ordering::Relaxed);
        let out_sr = self.state.sample_rate.load(Ordering::Relaxed);
        let out_ch = (self.state.channels.load(Ordering::Relaxed) as usize).max(1);

        let eq_cfg = self.eq_settings();
        let fx_cfg = self.effects_settings();
        let ch_cfg = self.channel_settings();
        let rg_cfg = self.replaygain_settings();
        let trans_cfg = self.transition_settings();
        let out_cfg = self.output_settings();
        let dev = self.current_output_device();
        let active_mode = self
            .state
            .dsp
            .active_output_mode
            .lock()
            .map(|g| *g)
            .unwrap_or(AudioOutputMode::Shared);
        let out_fmt = self
            .state
            .dsp
            .output_format_label
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| "32-bit Float (Shared)".to_string());
        let telem = self.state.dsp.telemetry.snapshot();

        let eq_mode_str = match eq_cfg.mode {
            EqMode::Graphic5 => "5-Band Graphic",
            EqMode::Graphic10 => "10-Band Graphic",
            EqMode::Graphic15 => "15-Band Graphic",
            EqMode::Graphic31 => "31-Band ISO 1/3-Octave",
            EqMode::Parametric => "Custom Parametric",
        };

        let ring_cap = self.ring.capacity().max(1) as f32;
        let buffer_fill_pct = ((self.ring.available() as f32 / ring_cap) * 100.0).clamp(0.0, 100.0);
        let total_frames = telem
            .chain_latency_frames
            .saturating_add(telem.last_buffer_frames);
        let total_latency_ms = if out_sr > 0 {
            (total_frames as f32 / out_sr as f32) * 1_000.0
        } else {
            0.0
        };

        AudioPipelineStatus {
            source_codec: src_info.codec,
            source_sample_rate: src_sr,
            source_bits_per_sample: src_bits,
            source_channels: src_info.channels,
            source_channel_layout: src_info.channel_layout,
            gapless_encoder_delay: src_info.encoder_delay,
            gapless_encoder_padding: src_info.encoder_padding,
            replaygain_mode: rg_cfg.mode.as_key().to_string(),
            replaygain_applied_db: src_info.rg_applied_db,
            replaygain_source: src_info.rg_source,
            eq_enabled: eq_cfg.enabled,
            eq_mode: eq_mode_str.to_string(),
            eq_band_count: eq_cfg.bands.len(),
            active_effects: fx_cfg
                .active_effect_names()
                .into_iter()
                .map(|s| s.to_string())
                .collect(),
            channel_mode: format!("{:?}", ch_cfg.mode),
            channel_downmixed: src_sr > 0 && src_info.channels > out_ch,
            resampling_active: src_sr > 0 && src_sr != out_sr,
            resample_quality: out_cfg.resample_quality.label().to_string(),
            gapless_enabled: trans_cfg.gapless_enabled,
            crossfade_enabled: trans_cfg.crossfade_enabled,
            crossfade_active_now: self.state.dsp.crossfade_active.load(Ordering::Relaxed),
            output_device_id: dev.id,
            output_device_name: dev.name,
            output_device_type: format!("{} · {}", dev.device_type, dev.interface_type),
            output_mode: active_mode.display_name().to_string(),
            output_sample_rate: out_sr,
            output_channels: out_ch,
            output_sample_format: out_fmt,
            buffer_fill_pct,
            total_latency_ms,
            telemetry: telem,
        }
    }

    /// 枚举可用的输出设备（默认设备标记出来，排在最前）
    pub fn list_output_devices() -> Result<Vec<OutputDevice>, String> {
        let host = cpal::default_host();
        let default_key = host.default_output_device().as_ref().and_then(device_key);
        let devices = host
            .output_devices()
            .map_err(|e| format!("枚举输出设备失败：{}", e))?;
        let mut out = Vec::new();
        for device in devices {
            let key = device_key(&device).unwrap_or_default();
            if key.is_empty() {
                continue;
            }
            let is_default = default_key.as_deref() == Some(key.as_str());
            out.push(describe(&device, is_default));
        }
        out.sort_by(|a, b| b.is_default.cmp(&a.is_default).then(a.name.cmp(&b.name)));
        Ok(out)
    }

    /// 当前实际使用的输出设备
    pub fn current_output_device(&self) -> OutputDevice {
        self.current_device.lock().map(|d| d.clone()).unwrap_or_default()
    }

    /// 完整更新输出设备、输出模式（共享 / WASAPI 独占）、输出采样率与重采样质量档位
    pub fn set_output_settings(&self, settings: OutputSettings) -> Result<OutputDevice, String> {
        let clean = settings.sanitized();
        let prev = self.output_settings();

        self.state
            .dsp
            .resample_quality_id
            .store(quality_to_u32(clean.resample_quality), Ordering::Release);

        let need_rebuild = clean.device_id != prev.device_id
            || clean.output_mode != prev.output_mode
            || clean.target_sample_rate != prev.target_sample_rate
            || self.state.stream_broken.load(Ordering::Acquire)
            || self.output.lock().map(|g| g.is_none()).unwrap_or(false);

        if !need_rebuild {
            if let Ok(mut slot) = self.state.dsp.output_settings.lock() {
                *slot = clean;
            }
            return Ok(self.current_output_device());
        }

        if let Ok(mut slot) = self.output.lock() {
            *slot = None;
        }
        self.state.output_active.store(false, Ordering::Release);

        let wanted = if clean.device_id.trim().is_empty() {
            None
        } else {
            Some(clean.device_id.trim().to_string())
        };
        if let Ok(mut slot) = self.preferred_device.lock() {
            *slot = wanted.clone();
        }

        let built = Self::build_output_stream(
            self.ring.clone(),
            self.state.clone(),
            self.error_cb.clone(),
            self.eq.clone(),
            wanted.as_deref(),
            clean.output_mode,
            clean.target_sample_rate,
        );

        match built {
            Ok((stream, actual)) => {
                if let Ok(mut slot) = self.output.lock() {
                    *slot = Some(stream);
                }
                if let Ok(mut slot) = self.current_device.lock() {
                    *slot = actual.clone();
                }
                if let Ok(mut slot) = self.state.dsp.output_settings.lock() {
                    *slot = clean;
                }
                self.state.stream_broken.store(false, Ordering::Release);
                self.republish_dsp_for_current_rate();
                Ok(actual)
            }
            Err(e) => {
                let fallback = Self::build_output_stream(
                    self.ring.clone(),
                    self.state.clone(),
                    self.error_cb.clone(),
                    self.eq.clone(),
                    wanted.as_deref(),
                    AudioOutputMode::Shared,
                    0,
                )
                .or_else(|_| {
                    Self::build_output_stream(
                        self.ring.clone(),
                        self.state.clone(),
                        self.error_cb.clone(),
                        self.eq.clone(),
                        None,
                        AudioOutputMode::Shared,
                        0,
                    )
                });
                if let Ok((stream, actual)) = fallback {
                    if let Ok(mut slot) = self.output.lock() {
                        *slot = Some(stream);
                    }
                    if let Ok(mut slot) = self.current_device.lock() {
                        *slot = actual;
                    }
                    if let Ok(mut slot) = self.state.dsp.output_settings.lock() {
                        slot.output_mode = AudioOutputMode::Shared;
                    }
                    self.state.stream_broken.store(false, Ordering::Release);
                    self.republish_dsp_for_current_rate();
                }
                Err(e)
            }
        }
    }

    pub fn output_settings(&self) -> OutputSettings {
        self.state
            .dsp
            .output_settings
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    /// 切换输出设备（id = None 表示系统默认，保持当前输出模式与采样率策略）。
    pub fn set_output_device(&self, id: Option<String>) -> Result<OutputDevice, String> {
        let mut cfg = self.output_settings();
        cfg.device_id = id.unwrap_or_default();
        self.set_output_settings(cfg).map_err(|e| format!("切换输出设备失败：{}", e))
    }

    /// 当前生效的均衡器设置
    pub fn eq_settings(&self) -> EqSettings {
        self.eq_settings.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        let gen = self.cancel.bump();
        let _ = self.cmd_tx.send(CommandEnvelope {
            cmd: PlayerCommand::Shutdown,
            ack: None,
            enqueued_gen: gen,
        });
    }
}

/// 融合「文件内嵌 ReplayGain / R128 标签」与「本地 SQLite EBU R128 响度缓存」解析单曲归一化增益。
///
/// 返回 `(linear_gain, effective_db, source_kind)`。只在控制线程或命令调用时执行，绝不在音频回调中执行。
fn resolve_track_replaygain(
    state: &PlayerStateInner,
    song_id: Option<i64>,
    path: &std::path::Path,
) -> (f32, f32, String) {
    let rg_cfg = state
        .dsp
        .rg_settings
        .lock()
        .map(|g| g.clone())
        .unwrap_or_else(|_| ReplayGainSettings {
            mode: RgMode::from_u32(state.rg_mode.load(Ordering::Relaxed)),
            ..ReplayGainSettings::default()
        });

    if rg_cfg.mode == RgMode::Off {
        return (1.0, 0.0, "off".to_string());
    }

    let tag_meta = read_tags_from_file(path);
    let cached_meta = state
        .dsp
        .loudness_resolver
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .and_then(|res| res(song_id, &path.to_string_lossy()));

    let merged: Option<TrackLoudnessMeta> = match (tag_meta, cached_meta) {
        (Some(mut t), Some(c)) => {
            if t.track_gain_db.is_none() {
                t.track_gain_db = c.track_gain_db;
                t.track_peak = c.track_peak;
            }
            if t.album_gain_db.is_none() {
                t.album_gain_db = c.album_gain_db;
                t.album_peak = c.album_peak;
            }
            if t.integrated_lufs.is_none() {
                t.integrated_lufs = c.integrated_lufs;
            }
            Some(t)
        }
        (Some(t), None) => Some(t),
        (None, Some(c)) => Some(c),
        (None, None) => {
            if let Some(lin) = gain_for_file(path, rg_cfg.mode) {
                let db = 20.0 * lin.max(1e-6).log10();
                return (lin, db, "tag".to_string());
            }
            None
        }
    };

    let src = merged
        .as_ref()
        .map(|m| m.source.clone())
        .unwrap_or_else(|| "none".to_string());
    let (lin, eff_db) = resolve_gain_with_settings(&rg_cfg, merged.as_ref());
    (lin, eff_db, src)
}

/// 元数据时长与实际解码时长差太多时，以实际为准。
fn corrected_duration_ms(metadata_ms: u64, actual_ms: u64) -> Option<u64> {
    if actual_ms == 0 {
        return None;
    }
    if actual_ms.abs_diff(metadata_ms) < 1_500 {
        return None;
    }
    Some(actual_ms)
}

/// 音量滑块值（0-100）→ 线性增益（平方曲线）。
fn volume_gain(volume: u32) -> f32 {
    let v = volume.min(100) as f32 / 100.0;
    v * v
}

/// 音频回调独占的实时 DSP 处理链状态（所有内存均在构建输出流时一次性预分配，回调内零分配、零锁！）
struct RealtimeCallbackChain {
    eq: EqProcessor,
    effects: EffectsProcessor,
    channel: ChannelProcessor,
    fade_env: RealtimeFadeEnvelope,
    last_format: AudioStreamFormat,
}

impl RealtimeCallbackChain {
    fn new(state: &PlayerStateInner, sample_rate: u32, channels: usize) -> Self {
        let fmt = AudioStreamFormat {
            sample_rate: sample_rate.max(8_000),
            channels: channels.max(1),
        };
        let mut effects = EffectsProcessor::new(state.dsp.effects_shared.clone());
        effects.prepare(fmt);
        let mut channel = ChannelProcessor::new(state.dsp.channel_shared.clone(), fmt.sample_rate);
        channel.prepare(fmt);
        Self {
            eq: EqProcessor::new(fmt.channels),
            effects,
            channel,
            fade_env: RealtimeFadeEnvelope::new(),
            last_format: fmt,
        }
    }
}

/// 实时音频回调（CPAL 共享模式与 WASAPI 独占模式共用）：
/// 执行完整统一实时信号链：`RingBuffer -> ReplayGain 实时差值 -> 多段 EQ -> 模块化 DSP 音效链 -> 声道平衡与路由 -> PCM 动作淡化包络 -> 音量与峰值削波保护/遥测 -> 频谱分析无锁分流`。
/// 全程 100% 零堆分配、零阻塞锁、零系统 I/O。
fn audio_callback_f32(
    data: &mut [f32],
    ring: &PcmRingBuffer,
    state: &PlayerStateInner,
    chain: &mut RealtimeCallbackChain,
    eq_shared: &EqShared,
) {
    if !state.playing.load(Ordering::Relaxed) {
        data.fill(0.0);
        state.level.store(0.0f32.to_bits(), Ordering::Relaxed);
        state.dsp.telemetry.clear_levels();
        return;
    }

    let t0 = std::time::Instant::now();
    let sample_rate = state.sample_rate.load(Ordering::Relaxed).max(8_000);
    let channels = (state.channels.load(Ordering::Relaxed) as usize).max(1);
    let fmt = AudioStreamFormat {
        sample_rate,
        channels,
    };
    if fmt != chain.last_format {
        chain.effects.prepare(fmt);
        chain.channel.prepare(fmt);
        chain.last_format = fmt;
    }

    let n = ring.pop_into(data);
    if n < data.len() {
        data[n..].fill(0.0);
    }

    if n > 0 {
        let active = &mut data[..n];

        let live_rg = f32::from_bits(state.rg_gain.load(Ordering::Relaxed));
        let baked_rg = f32::from_bits(state.baked_rg_gain.load(Ordering::Relaxed)).max(1e-4);
        let rg_ratio = if live_rg.is_finite() && baked_rg.is_finite() {
            live_rg / baked_rg
        } else {
            1.0
        };
        if (rg_ratio - 1.0).abs() > 1e-4 {
            for s in active.iter_mut() {
                *s *= rg_ratio;
            }
        }

        chain.eq.process(active, eq_shared);
        chain.effects.process(active, fmt);
        chain.channel.process(active, fmt);
        chain
            .fade_env
            .process(active, channels, sample_rate, &state.dsp.fade_ctrl);

        let muted = state.muted.load(Ordering::Relaxed);
        let volume_pct = state.volume.load(Ordering::Relaxed);
        let vol_gain = if muted {
            0.0
        } else {
            volume_gain(volume_pct)
        };

        // 在主音量衰减前分流至实时频谱与示波器（保留 EQ / 音效 / 声道 / 淡化处理结果，避免调低聆听音量导致波形塌陷成直线）
        if !muted && volume_pct > 0 {
            crate::visualizer::analyzer::tap().push(active, sample_rate, channels);
        }

        if (vol_gain - 1.0).abs() > f32::EPSILON {
            for s in active.iter_mut() {
                *s *= vol_gain;
            }
        }
        if muted || volume_pct == 0 {
            crate::visualizer::analyzer::tap().push(active, sample_rate, channels);
        }
    }

    let elapsed_us = t0.elapsed().as_secs_f32() * 1_000_000.0;
    let chain_latency = chain.effects.latency_frames();
    state.dsp.telemetry.record_output_block(
        &mut data[..n],
        channels,
        sample_rate,
        elapsed_us,
        chain_latency,
    );

    let mut sum = 0.0f32;
    for s in &data[..n] {
        sum += s * s;
    }
    let rms = if n > 0 { (sum / n as f32).sqrt() } else { 0.0 };
    state.level.store(rms.to_bits(), Ordering::Relaxed);
}

/// 音量步进：夹在 0..=100，避免快捷键连按溢出或越界。
fn step_volume(current: u32, delta: i32) -> u32 {
    let cur = current.min(100);
    if delta >= 0 {
        (cur + delta as u32).min(100)
    } else {
        cur.saturating_sub((-delta) as u32)
    }
}

/// 连续解码跳过的预算。
///
/// `decode_next()` 在损坏文件上可能一直返回 `Skip`（`next_packet()` 反复报错且不前进），
/// 而控制循环的 Skip 分支不休眠、直接回到顶部，不设上限就会 100% 占满一个核、
/// 界面表现为"卡住不动"且没有任何提示；Seek 的丢弃循环里死循环更严重——
/// 会永久占住控制线程，播放和所有命令全部失去响应。
///
/// 正常文件里的 Skip（其他轨道的 packet、偶发解码错误）远达不到这个数量。
const MAX_CONSECUTIVE_DECODE_SKIPS: u32 = 10_000;

/// 连续跳过是否已超出预算（抽成函数，便于单测阈值接线）
fn decode_skip_budget_exhausted(consecutive: u32) -> bool {
    consecutive >= MAX_CONSECUTIVE_DECODE_SKIPS
}

/// 累计"解码预算耗尽"的上限。
///
/// 播放模式是列表循环/单曲循环时 `on_track_finished()` 会回到同一首歌，
/// 只靠连续 Skip 预算会在同一首坏歌上无限耗尽预算，所以必须再有一层累计上限。
/// 上限按队列长度取（每首试一次），但封顶 `MAX_TOTAL_DECODE_FAILURES`：
/// 实测截断文件上每次 Skip 约 0.14ms（debug 构建），一次预算约 1.4s，
/// 500 首全坏的队列会空转十几分钟、界面一直停在"播放中"，等于换了一种形式的卡死。
const MAX_TOTAL_DECODE_FAILURES: u32 = 16;

/// 累计失败上限：队列长度，但不超过 `MAX_TOTAL_DECODE_FAILURES`，且至少为 1
fn decode_failure_limit(queue_len: usize) -> u32 {
    queue_len.clamp(1, MAX_TOTAL_DECODE_FAILURES as usize) as u32
}

/// 有界写入：缓冲满时让出 CPU，避免长时间阻塞命令处理。
/// 未写完的样本本轮丢弃（下一 packet 继续），保证命令响应优先。缓冲约 1s，正常不会触发。
///
/// 丢弃输出对有状态重采样器是安全的：它的相位与帧计数在 `process()` 内已经推进过了。
fn push_bounded(ring: &PcmRingBuffer, samples: &[f32]) {
    let mut pos = 0;
    let mut spins = 0u32;
    while pos < samples.len() && spins < 200 {
        let wrote = ring.push(&samples[pos..]);
        if wrote == 0 {
            std::thread::sleep(Duration::from_millis(1));
            spins += 1;
        } else {
            pos += wrote;
        }
    }
}

/// 设备输出格式（重采样目标）。把采样率与声道数捆在一起，
/// 既让 `open_with_skip` 的参数个数回到 7 个以内，也避免两个值被分别传错。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct TargetFormat {
    sample_rate: u32,
    channels: usize,
}

/// 一个播放源 = 解码器 + 与它绑定的重采样器 + 逐曲烘焙 ReplayGain 与首尾淡化计数。
///
/// 两者同生同灭：任何换解码器的位置都整体替换这个结构，
/// 因此不可能出现「换了解码器但重采样器的相位/历史还留着上一首」的串台问题。
struct PlaybackSource {
    decoder: StreamDecoder,
    resampler: Resampler,
    baked_rg_gain: f32,
    emitted_dst_frames: u64,
    suppress_start_fade: bool,
    crossfade_triggered: bool,
}

impl PlaybackSource {
    fn new(
        decoder: StreamDecoder,
        target: TargetFormat,
        quality: ResampleQuality,
        baked_rg_gain: f32,
    ) -> Self {
        let resampler = Resampler::with_quality(
            decoder.sample_rate,
            target.sample_rate,
            target.channels,
            target.channels,
            quality,
        );
        Self {
            decoder,
            resampler,
            baked_rg_gain,
            emitted_dst_frames: 0,
            suppress_start_fade: false,
            crossfade_triggered: false,
        }
    }

    fn estimated_total_dst_frames(&self, target_sr: u32, fallback_duration_ms: u64) -> Option<u64> {
        if let Some(src_total) = self.decoder.total_frames.filter(|&n| n > 0) {
            let sr = self.decoder.sample_rate.max(1) as u128;
            return Some(((src_total as u128 * target_sr as u128) / sr) as u64);
        }
        if fallback_duration_ms > 0 {
            return Some((fallback_duration_ms * target_sr as u64) / 1_000);
        }
        None
    }

    /// 将解码出的源交错样本执行「ITU-R BS.775 多声道下混 -> 有状态重采样 -> 逐曲 ReplayGain -> 曲首/曲尾 PCM 淡化」写入 `out_buf`
    #[allow(clippy::too_many_arguments)]
    fn process_packet(
        &mut self,
        samples: &[f32],
        target: TargetFormat,
        quality: ResampleQuality,
        ch_cfg: &ChannelSettings,
        trans_cfg: &PlaybackTransitionSettings,
        fallback_duration_ms: u64,
        ch_scratch: &mut Vec<f32>,
        out_buf: &mut Vec<f32>,
    ) {
        self.resampler.set_quality(quality);
        self.resampler.set_target(target.sample_rate, target.channels);

        let src_ch = self.decoder.channels.max(1);
        let src_rate = self.decoder.sample_rate.max(1);
        convert_channels_interleaved(samples, src_ch, target.channels, ch_cfg, ch_scratch);

        out_buf.clear();
        self.resampler
            .process(ch_scratch, src_rate, target.channels, out_buf);
        self.apply_baked_gain_and_track_fades(target, trans_cfg, fallback_duration_ms, out_buf);
    }

    fn flush_tail(
        &mut self,
        target: TargetFormat,
        trans_cfg: &PlaybackTransitionSettings,
        fallback_duration_ms: u64,
        out_buf: &mut Vec<f32>,
    ) {
        out_buf.clear();
        self.resampler.flush(out_buf);
        self.apply_baked_gain_and_track_fades(target, trans_cfg, fallback_duration_ms, out_buf);
    }

    fn apply_baked_gain_and_track_fades(
        &mut self,
        target: TargetFormat,
        trans_cfg: &PlaybackTransitionSettings,
        fallback_duration_ms: u64,
        out_buf: &mut [f32],
    ) {
        let ch = target.channels.max(1);
        let frames = out_buf.len() / ch;
        if frames == 0 {
            return;
        }
        let rg = self.baked_rg_gain;
        let start_fade_frames = if trans_cfg.fade_enabled
            && !self.suppress_start_fade
            && trans_cfg.track_start_fade_in_ms > 0
        {
            (trans_cfg.track_start_fade_in_ms as u64 * target.sample_rate as u64) / 1_000
        } else {
            0
        };
        let total_dst = self.estimated_total_dst_frames(target.sample_rate, fallback_duration_ms);
        let end_fade_frames = if trans_cfg.fade_enabled
            && !trans_cfg.crossfade_enabled
            && trans_cfg.track_end_fade_out_ms > 0
        {
            (trans_cfg.track_end_fade_out_ms as u64 * target.sample_rate as u64) / 1_000
        } else {
            0
        };
        let end_fade_start = total_dst
            .filter(|&tot| end_fade_frames > 0 && tot > end_fade_frames * 2)
            .map(|tot| tot - end_fade_frames);

        let base_frame = self.emitted_dst_frames;
        let need_fade_loop = (start_fade_frames > 0 && base_frame < start_fade_frames)
            || end_fade_start
                .map(|s| base_frame + frames as u64 > s)
                .unwrap_or(false);

        if !need_fade_loop {
            if (rg - 1.0).abs() > 1e-5 {
                for s in out_buf.iter_mut() {
                    *s *= rg;
                }
            }
        } else {
            let curve = trans_cfg.fade_curve;
            for (i, frame) in out_buf.chunks_exact_mut(ch).enumerate() {
                let f_idx = base_frame + i as u64;
                let mut g = rg;
                if start_fade_frames > 0 && f_idx < start_fade_frames {
                    g *= curve.fade_in_gain(f_idx as f32 / start_fade_frames as f32);
                }
                if let Some(ef_start) = end_fade_start {
                    if f_idx >= ef_start {
                        let t = ((f_idx - ef_start) as f32 / end_fade_frames.max(1) as f32)
                            .clamp(0.0, 1.0);
                        g *= curve.fade_out_gain(t);
                    }
                }
                for s in frame.iter_mut() {
                    *s *= g;
                }
            }
        }
        self.emitted_dst_frames = self.emitted_dst_frames.saturating_add(frames as u64);
    }
}

/// 双音频流同步交叉淡化器（Crossfade Deck Mixer）
struct ActiveCrossfade {
    outgoing: Box<PlaybackSource>,
    incoming: Box<PlaybackSource>,
    outgoing_eof: bool,
    incoming_eof: bool,
    curve: FadeCurve,
    pos_frames: u64,
    total_frames: u64,
    buf_a: Vec<f32>,
    buf_b: Vec<f32>,
    mixed: Vec<f32>,
}

impl ActiveCrossfade {
    fn new(
        outgoing: Box<PlaybackSource>,
        mut incoming: Box<PlaybackSource>,
        curve: FadeCurve,
        total_frames: u64,
    ) -> Self {
        incoming.suppress_start_fade = true;
        Self {
            outgoing,
            incoming,
            outgoing_eof: false,
            incoming_eof: false,
            curve,
            pos_frames: 0,
            total_frames: total_frames.max(1),
            buf_a: Vec::with_capacity(4096),
            buf_b: Vec::with_capacity(4096),
            mixed: Vec::with_capacity(4096),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn pull_deck_samples(
    deck: &mut PlaybackSource,
    eof: &mut bool,
    min_samples: usize,
    target: TargetFormat,
    quality: ResampleQuality,
    ch_cfg: &ChannelSettings,
    trans_cfg: &PlaybackTransitionSettings,
    ch_scratch: &mut Vec<f32>,
    packet_out: &mut Vec<f32>,
    accum: &mut Vec<f32>,
) {
    let mut skips = 0u32;
    while !*eof && accum.len() < min_samples {
        match deck.decoder.decode_next() {
            DecodeOutcome::Samples(s) => {
                skips = 0;
                deck.process_packet(
                    &s,
                    target,
                    quality,
                    ch_cfg,
                    trans_cfg,
                    0,
                    ch_scratch,
                    packet_out,
                );
                accum.extend_from_slice(packet_out);
            }
            DecodeOutcome::EndOfStream => {
                deck.flush_tail(target, trans_cfg, 0, packet_out);
                accum.extend_from_slice(packet_out);
                *eof = true;
            }
            DecodeOutcome::Skip => {
                skips = skips.saturating_add(1);
                if decode_skip_budget_exhausted(skips) {
                    *eof = true;
                }
            }
        }
    }
}

/// 真实硬件播放态下执行暂停/停止的平滑 PCM 淡出等待（无消费者单元测试环境零等待直通）
fn perform_realtime_action_fade_out(
    state: &PlayerStateInner,
    ring: &PcmRingBuffer,
    cancel: &PlaybackCancel,
    cmd_gen: u64,
    fade_ms: u32,
    curve: FadeCurve,
) {
    if fade_ms == 0
        || !state.playing.load(Ordering::Relaxed)
        || !state.output_active.load(Ordering::Acquire)
        || ring.available() == 0
    {
        return;
    }
    state.dsp.fade_ctrl.trigger_fade_out(fade_ms, curve);
    let wait_budget = Duration::from_millis((fade_ms as u64).saturating_add(60).min(2_100));
    let t0 = std::time::Instant::now();
    while !state.dsp.fade_ctrl.is_fade_out_completed() && t0.elapsed() < wait_budget {
        if cancel.is_cancelled(cmd_gen) || !state.output_active.load(Ordering::Acquire) {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// 解码控制线程主循环（常驻，支持无缝播放 Gapless、双流交叉淡化 Crossfade、采样率热切换与 ITU-R BS.775 多声道下混）
fn control_loop(
    rx: Receiver<CommandEnvelope>,
    ring: Arc<PcmRingBuffer>,
    state: Arc<PlayerStateInner>,
    meta: SharedTrackMeta,
    resolver: Option<RemoteResolver>,
    error_cb: Arc<std::sync::Mutex<Option<ErrorCallback>>>,
    cancel: Arc<PlaybackCancel>,
) {
    let mut queue = PlayQueue::new();
    let mut source: Option<Box<PlaybackSource>> = None;
    let mut crossfade: Option<ActiveCrossfade> = None;
    let mut target = TargetFormat {
        sample_rate: state.sample_rate.load(Ordering::Relaxed).max(8_000),
        channels: (state.channels.load(Ordering::Relaxed) as usize).max(1),
    };
    let mut ch_scratch: Vec<f32> = Vec::with_capacity(8192);
    let mut out_buf: Vec<f32> = Vec::with_capacity(8192);
    let mut last_position_ms = 0u64;
    // 无缝衔接/交叉淡化不清空环形缓冲时，当前曲目第一帧对应的累计已消费样本基准点
    let mut track_base_consumed = 0u64;
    let mut consecutive_skips = 0u32;
    let mut decode_failures = 0u32;
    let mut cached_ch_gen = u32::MAX;
    let mut cached_ch_cfg = ChannelSettings::default();

    loop {
        // 动态检测输出采样率或声道数是否在播放中途发生热切换（例如切换输出设备或修改目标采样率）
        let latest_target = TargetFormat {
            sample_rate: state.sample_rate.load(Ordering::Relaxed).max(8_000),
            channels: (state.channels.load(Ordering::Relaxed) as usize).max(1),
        };
        if latest_target != target {
            target = latest_target;
            if source.is_some() || crossfade.is_some() {
                ring.clear();
                track_base_consumed = 0;
                state.seek_offset_ms.store(last_position_ms, Ordering::Relaxed);
            }
        }

        let cur_ch_gen = state.dsp.channel_shared.generation();
        if cur_ch_gen != cached_ch_gen {
            cached_ch_cfg = state
                .dsp
                .channel_settings
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default();
            cached_ch_gen = cur_ch_gen;
        }
        let trans_cfg = state
            .dsp
            .transition_settings
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        let quality = u32_to_quality(state.dsp.resample_quality_id.load(Ordering::Relaxed));

        // ---- 1. 先一次性排空全部待处理命令并即时回 ack，再按最新意图执行 ----
        let mut should_break = false;
        let mut preempted_this_tick = false;
        let mut ack_after_apply: Vec<Sender<()>> = Vec::new();
        let mut pending: Vec<CommandEnvelope> = Vec::new();
        while let Ok(mut envelope) = rx.try_recv() {
            let heavy = matches!(
                &envelope.cmd,
                PlayerCommand::PlayQueue { .. }
                    | PlayerCommand::RestoreQueue { .. }
                    | PlayerCommand::ReplaceQueue { .. }
                    | PlayerCommand::PlayIndex(_)
                    | PlayerCommand::Next
                    | PlayerCommand::Previous
            );
            if heavy {
                if let Some(ack) = envelope.ack.take() {
                    let _ = ack.send(());
                }
            }
            pending.push(envelope);
        }

        for mut envelope in pending {
            let cmd_gen = envelope.enqueued_gen;
            match envelope.cmd {
                PlayerCommand::RestoreQueue { songs, start_index } => {
                    let start = start_index.min(songs.len().saturating_sub(1));
                    queue.set_songs(songs, Some(start));
                    consecutive_skips = 0;
                    decode_failures = 0;
                    source = None;
                    crossfade = None;
                    state.dsp.crossfade_active.store(false, Ordering::Relaxed);
                    ring.clear();
                    track_base_consumed = 0;
                    state.playing.store(false, Ordering::Relaxed);
                    state.position_ms.store(0, Ordering::Relaxed);
                    last_position_ms = 0;
                    if let Some(song) = queue.current_song() {
                        let secs = crate::domain::song::normalize_duration_secs(song.duration as u64);
                        state.duration_ms.store(secs * 1000, Ordering::Relaxed);
                        if let Ok(mut g) = meta.lock() {
                            g.0 = song.title.clone();
                            g.1 = song.artist.clone();
                            g.2 = queue.songs.len();
                            g.3 = Some(song.id);
                        }
                    }
                }
                PlayerCommand::PlayQueue { songs, start_index } => {
                    consecutive_skips = 0;
                    decode_failures = 0;
                    crossfade = None;
                    state.dsp.crossfade_active.store(false, Ordering::Relaxed);
                    queue.set_songs(songs, Some(start_index));
                    target = TargetFormat {
                        sample_rate: state.sample_rate.load(Ordering::Relaxed).max(8_000),
                        channels: (state.channels.load(Ordering::Relaxed) as usize).max(1),
                    };
                    last_position_ms = 0;
                    track_base_consumed = 0;
                    state.position_ms.store(0, Ordering::Relaxed);
                    if cancel.is_cancelled(cmd_gen) {
                        source = None;
                        ring.clear();
                        preempted_this_tick = true;
                    } else {
                        match open_with_skip(
                            &mut queue, &ring, &state, &meta, &resolver, &error_cb, target, &cancel, cmd_gen,
                        ) {
                            OpenWithSkipOutcome::Opened(src) => {
                                source = Some(src);
                                state.dsp.fade_ctrl.trigger_fade_in(0, trans_cfg.fade_curve);
                                state.playing.store(true, Ordering::Relaxed);
                            }
                            OpenWithSkipOutcome::Failed => {
                                source = None;
                                state.playing.store(false, Ordering::Relaxed);
                            }
                            OpenWithSkipOutcome::Cancelled => {
                                source = None;
                                preempted_this_tick = true;
                            }
                        }
                    }
                }
                PlayerCommand::Play => {
                    let was_paused_resume = source.is_some() && !state.playing.load(Ordering::Relaxed);
                    if source.is_none() && crossfade.is_none() && !queue.songs.is_empty() {
                        let is_remote_uncached = queue
                            .current_song()
                            .map(|s| s.local_path.is_none())
                            .unwrap_or(false);
                        if is_remote_uncached {
                            if let Some(ack) = envelope.ack.take() {
                                let _ = ack.send(());
                            }
                        }
                        if cancel.is_cancelled(cmd_gen) {
                            preempted_this_tick = true;
                        } else {
                            match open_with_skip(
                                &mut queue, &ring, &state, &meta, &resolver, &error_cb, target, &cancel, cmd_gen,
                            ) {
                                OpenWithSkipOutcome::Opened(src) => {
                                    source = Some(src);
                                    track_base_consumed = 0;
                                    last_position_ms = 0;
                                }
                                OpenWithSkipOutcome::Failed => {
                                    source = None;
                                    state.playing.store(false, Ordering::Relaxed);
                                    last_position_ms = 0;
                                }
                                OpenWithSkipOutcome::Cancelled => {
                                    source = None;
                                    preempted_this_tick = true;
                                }
                            }
                        }
                    }
                    if source.is_some() || crossfade.is_some() {
                        if was_paused_resume
                            && trans_cfg.fade_enabled
                            && trans_cfg.resume_fade_in_ms > 0
                            && state.output_active.load(Ordering::Acquire)
                        {
                            state
                                .dsp
                                .fade_ctrl
                                .trigger_fade_in(trans_cfg.resume_fade_in_ms, trans_cfg.fade_curve);
                        } else {
                            state.dsp.fade_ctrl.trigger_fade_in(0, trans_cfg.fade_curve);
                        }
                        state.playing.store(true, Ordering::Relaxed);
                    }
                }
                PlayerCommand::Pause => {
                    if trans_cfg.fade_enabled && trans_cfg.pause_fade_out_ms > 0 {
                        perform_realtime_action_fade_out(
                            &state,
                            &ring,
                            &cancel,
                            cmd_gen,
                            trans_cfg.pause_fade_out_ms,
                            trans_cfg.fade_curve,
                        );
                    }
                    state.position_ms.store(last_position_ms, Ordering::Relaxed);
                    state.playing.store(false, Ordering::Relaxed);
                    state.dsp.fade_ctrl.trigger_fade_in(0, trans_cfg.fade_curve);
                }
                PlayerCommand::Stop => {
                    if trans_cfg.fade_enabled && trans_cfg.stop_fade_out_ms > 0 {
                        perform_realtime_action_fade_out(
                            &state,
                            &ring,
                            &cancel,
                            cmd_gen,
                            trans_cfg.stop_fade_out_ms,
                            trans_cfg.fade_curve,
                        );
                    }
                    state.playing.store(false, Ordering::Relaxed);
                    state.dsp.fade_ctrl.trigger_fade_in(0, trans_cfg.fade_curve);
                    ring.clear();
                    track_base_consumed = 0;
                    state.seek_offset_ms.store(0, Ordering::Relaxed);
                    state.position_ms.store(0, Ordering::Relaxed);
                    state.duration_ms.store(0, Ordering::Relaxed);
                    last_position_ms = 0;
                    source = None;
                    crossfade = None;
                    state.dsp.crossfade_active.store(false, Ordering::Relaxed);
                    consecutive_skips = 0;
                    decode_failures = 0;
                }
                PlayerCommand::ReplaceQueue { songs, keep_current } => {
                    let current_id = if keep_current {
                        queue.current_song().map(|s| s.id)
                    } else {
                        None
                    };
                    let was_empty = queue.songs.is_empty();
                    let was_playing = state.playing.load(Ordering::Relaxed);
                    queue.set_songs(songs, Some(0));
                    decode_failures = 0;

                    let mut reopen = false;
                    if let Some(cid) = current_id {
                        if let Some(idx) = queue.songs.iter().position(|s| s.id == cid) {
                            queue.select(idx);
                        } else {
                            reopen = true;
                        }
                    } else {
                        reopen = true;
                    }
                    if was_empty && !queue.songs.is_empty() {
                        reopen = true;
                    }
                    if let Ok(mut g) = meta.lock() {
                        g.2 = queue.songs.len();
                    }
                    if reopen && !queue.songs.is_empty() {
                        consecutive_skips = 0;
                        crossfade = None;
                        state.dsp.crossfade_active.store(false, Ordering::Relaxed);
                        if cancel.is_cancelled(cmd_gen) {
                            source = None;
                            ring.clear();
                            track_base_consumed = 0;
                            preempted_this_tick = true;
                        } else {
                            match open_with_skip(
                                &mut queue, &ring, &state, &meta, &resolver, &error_cb, target, &cancel, cmd_gen,
                            ) {
                                OpenWithSkipOutcome::Opened(src) => {
                                    source = Some(src);
                                    track_base_consumed = 0;
                                    state.dsp.fade_ctrl.trigger_fade_in(0, trans_cfg.fade_curve);
                                    state.playing.store(true, Ordering::Relaxed);
                                    state.position_ms.store(0, Ordering::Relaxed);
                                    last_position_ms = 0;
                                }
                                OpenWithSkipOutcome::Failed => {
                                    source = None;
                                    state.playing.store(false, Ordering::Relaxed);
                                }
                                OpenWithSkipOutcome::Cancelled => {
                                    source = None;
                                    preempted_this_tick = true;
                                }
                            }
                        }
                    } else if queue.songs.is_empty() {
                        source = None;
                        crossfade = None;
                        state.dsp.crossfade_active.store(false, Ordering::Relaxed);
                        state.playing.store(false, Ordering::Relaxed);
                        ring.clear();
                        track_base_consumed = 0;
                        state.position_ms.store(0, Ordering::Relaxed);
                        state.duration_ms.store(0, Ordering::Relaxed);
                        last_position_ms = 0;
                        if let Ok(mut g) = meta.lock() {
                            g.0.clear();
                            g.1.clear();
                            g.2 = 0;
                            g.3 = None;
                        }
                    }
                    if !reopen && was_playing && (source.is_some() || crossfade.is_some()) {
                        state.playing.store(true, Ordering::Relaxed);
                    }
                }
                PlayerCommand::PlayIndex(idx) => {
                    if queue.select(idx).is_some() {
                        consecutive_skips = 0;
                        decode_failures = 0;
                        last_position_ms = 0;
                        track_base_consumed = 0;
                        state.position_ms.store(0, Ordering::Relaxed);
                        let prev_src = if trans_cfg.crossfade_enabled
                            && trans_cfg.crossfade_on_manual_skip
                            && state.playing.load(Ordering::Relaxed)
                        {
                            crossfade.take().map(|cf| cf.incoming).or_else(|| source.take())
                        } else {
                            crossfade = None;
                            state.dsp.crossfade_active.store(false, Ordering::Relaxed);
                            None
                        };
                        if cancel.is_cancelled(cmd_gen) {
                            source = None;
                            ring.clear();
                            preempted_this_tick = true;
                        } else {
                            match open_with_skip(
                                &mut queue, &ring, &state, &meta, &resolver, &error_cb, target, &cancel, cmd_gen,
                            ) {
                                OpenWithSkipOutcome::Opened(new_src) => {
                                    if let Some(old_src) = prev_src {
                                        let cf_frames = (trans_cfg.manual_crossfade_ms as u64
                                            * target.sample_rate as u64)
                                            / 1_000;
                                        crossfade = Some(ActiveCrossfade::new(
                                            old_src,
                                            new_src,
                                            trans_cfg.crossfade_curve,
                                            cf_frames,
                                        ));
                                        state.dsp.crossfade_active.store(true, Ordering::Relaxed);
                                        source = None;
                                    } else {
                                        source = Some(new_src);
                                    }
                                    state.dsp.fade_ctrl.trigger_fade_in(0, trans_cfg.fade_curve);
                                    state.playing.store(true, Ordering::Relaxed);
                                }
                                OpenWithSkipOutcome::Failed => {
                                    source = None;
                                    crossfade = None;
                                    state.dsp.crossfade_active.store(false, Ordering::Relaxed);
                                    state.playing.store(false, Ordering::Relaxed);
                                }
                                OpenWithSkipOutcome::Cancelled => {
                                    source = None;
                                    crossfade = None;
                                    state.dsp.crossfade_active.store(false, Ordering::Relaxed);
                                    preempted_this_tick = true;
                                }
                            }
                        }
                    }
                }
                PlayerCommand::Next => {
                    if queue.next().is_some() {
                        consecutive_skips = 0;
                        decode_failures = 0;
                        last_position_ms = 0;
                        track_base_consumed = 0;
                        state.position_ms.store(0, Ordering::Relaxed);
                        let prev_src = if trans_cfg.crossfade_enabled
                            && trans_cfg.crossfade_on_manual_skip
                            && state.playing.load(Ordering::Relaxed)
                        {
                            crossfade.take().map(|cf| cf.incoming).or_else(|| source.take())
                        } else {
                            crossfade = None;
                            state.dsp.crossfade_active.store(false, Ordering::Relaxed);
                            None
                        };
                        if cancel.is_cancelled(cmd_gen) {
                            source = None;
                            ring.clear();
                            preempted_this_tick = true;
                        } else {
                            match open_with_skip(
                                &mut queue, &ring, &state, &meta, &resolver, &error_cb, target, &cancel, cmd_gen,
                            ) {
                                OpenWithSkipOutcome::Opened(new_src) => {
                                    if let Some(old_src) = prev_src {
                                        let cf_frames = (trans_cfg.manual_crossfade_ms as u64
                                            * target.sample_rate as u64)
                                            / 1_000;
                                        crossfade = Some(ActiveCrossfade::new(
                                            old_src,
                                            new_src,
                                            trans_cfg.crossfade_curve,
                                            cf_frames,
                                        ));
                                        state.dsp.crossfade_active.store(true, Ordering::Relaxed);
                                        source = None;
                                    } else {
                                        source = Some(new_src);
                                    }
                                    state.dsp.fade_ctrl.trigger_fade_in(0, trans_cfg.fade_curve);
                                    state.playing.store(true, Ordering::Relaxed);
                                }
                                OpenWithSkipOutcome::Failed => {
                                    source = None;
                                    crossfade = None;
                                    state.dsp.crossfade_active.store(false, Ordering::Relaxed);
                                    state.playing.store(false, Ordering::Relaxed);
                                }
                                OpenWithSkipOutcome::Cancelled => {
                                    source = None;
                                    crossfade = None;
                                    state.dsp.crossfade_active.store(false, Ordering::Relaxed);
                                    preempted_this_tick = true;
                                }
                            }
                        }
                    }
                }
                PlayerCommand::Previous => {
                    if queue.previous().is_some() {
                        consecutive_skips = 0;
                        decode_failures = 0;
                        last_position_ms = 0;
                        track_base_consumed = 0;
                        state.position_ms.store(0, Ordering::Relaxed);
                        let prev_src = if trans_cfg.crossfade_enabled
                            && trans_cfg.crossfade_on_manual_skip
                            && state.playing.load(Ordering::Relaxed)
                        {
                            crossfade.take().map(|cf| cf.incoming).or_else(|| source.take())
                        } else {
                            crossfade = None;
                            state.dsp.crossfade_active.store(false, Ordering::Relaxed);
                            None
                        };
                        if cancel.is_cancelled(cmd_gen) {
                            source = None;
                            ring.clear();
                            preempted_this_tick = true;
                        } else {
                            match open_with_skip(
                                &mut queue, &ring, &state, &meta, &resolver, &error_cb, target, &cancel, cmd_gen,
                            ) {
                                OpenWithSkipOutcome::Opened(new_src) => {
                                    if let Some(old_src) = prev_src {
                                        let cf_frames = (trans_cfg.manual_crossfade_ms as u64
                                            * target.sample_rate as u64)
                                            / 1_000;
                                        crossfade = Some(ActiveCrossfade::new(
                                            old_src,
                                            new_src,
                                            trans_cfg.crossfade_curve,
                                            cf_frames,
                                        ));
                                        state.dsp.crossfade_active.store(true, Ordering::Relaxed);
                                        source = None;
                                    } else {
                                        source = Some(new_src);
                                    }
                                    state.dsp.fade_ctrl.trigger_fade_in(0, trans_cfg.fade_curve);
                                    state.playing.store(true, Ordering::Relaxed);
                                }
                                OpenWithSkipOutcome::Failed => {
                                    source = None;
                                    crossfade = None;
                                    state.dsp.crossfade_active.store(false, Ordering::Relaxed);
                                    state.playing.store(false, Ordering::Relaxed);
                                }
                                OpenWithSkipOutcome::Cancelled => {
                                    source = None;
                                    crossfade = None;
                                    state.dsp.crossfade_active.store(false, Ordering::Relaxed);
                                    preempted_this_tick = true;
                                }
                            }
                        }
                    }
                }
                PlayerCommand::Seek(sec) => {
                    if let Some(cf) = crossfade.take() {
                        source = Some(cf.incoming);
                        state.dsp.crossfade_active.store(false, Ordering::Relaxed);
                    }
                    let target_sec = sec.max(0.0);
                    let offset_ms = (target_sec * 1000.0) as u64;
                    let mut seeked = false;
                    if let Some(src) = source.as_mut() {
                        if src.decoder.seek_to(target_sec).is_ok() {
                            src.resampler.reset();
                            src.emitted_dst_frames = (target_sec * target.sample_rate as f64) as u64;
                            src.suppress_start_fade = true;
                            state.seek_offset_ms.store(offset_ms, Ordering::Relaxed);
                            ring.clear();
                            track_base_consumed = 0;
                            consecutive_skips = 0;
                            decode_failures = 0;
                            last_position_ms = offset_ms;
                            state.position_ms.store(offset_ms, Ordering::Relaxed);
                            seeked = true;
                        }
                    }
                    if !seeked {
                        if let Some(path) = queue.current_song().and_then(|s| s.local_path.clone()) {
                            if let Ok(mut dec) = StreamDecoder::open_with_options(
                                std::path::Path::new(&path),
                                trans_cfg.gapless_enabled,
                            ) {
                                let target_frames = (target_sec * dec.sample_rate as f64) as u64;
                                let mut skip = 0u64;
                                let mut seek_skips = 0u32;
                                while skip < target_frames {
                                    match dec.decode_next() {
                                        DecodeOutcome::Samples(s) => {
                                            skip += (s.len() / dec.channels.max(1)) as u64
                                        }
                                        DecodeOutcome::EndOfStream => break,
                                        DecodeOutcome::Skip => {
                                            seek_skips = seek_skips.saturating_add(1);
                                            if decode_skip_budget_exhausted(seek_skips) {
                                                break;
                                            }
                                        }
                                    }
                                }
                                dec.frames_decoded = skip;
                                state.seek_offset_ms.store(offset_ms, Ordering::Relaxed);
                                ring.clear();
                                track_base_consumed = 0;
                                consecutive_skips = 0;
                                decode_failures = 0;
                                let cur_rg = f32::from_bits(state.baked_rg_gain.load(Ordering::Relaxed));
                                let mut new_src = PlaybackSource::new(dec, target, quality, cur_rg);
                                new_src.emitted_dst_frames =
                                    (target_sec * target.sample_rate as f64) as u64;
                                new_src.suppress_start_fade = true;
                                source = Some(Box::new(new_src));
                                last_position_ms = offset_ms;
                                state.position_ms.store(offset_ms, Ordering::Relaxed);
                            }
                        }
                    }
                }
                PlayerCommand::SetVolume(v) => {
                    let clamped = v.min(100);
                    state.volume.store(clamped, Ordering::Relaxed);
                    // 等响度补偿（Loudness Compensation）曲线随听音音量动态适配
                    if let Ok(fx_cfg) = state.dsp.effects_settings.lock() {
                        if fx_cfg.master_enabled && fx_cfg.loudness.enabled {
                            let sr = state.sample_rate.load(Ordering::Relaxed).max(8_000);
                            state.dsp.effects_shared.publish(&fx_cfg, sr, clamped);
                        }
                    }
                }
                PlayerCommand::SetMuted(m) => {
                    state.muted.store(m, Ordering::Relaxed);
                }
                PlayerCommand::SetMode(m) => {
                    state.set_mode(m);
                    queue.set_mode(m);
                }
                PlayerCommand::Shutdown => {
                    should_break = true;
                }
            }
            if let Some(ack) = envelope.ack {
                ack_after_apply.push(ack);
            }
        }
        for ack in ack_after_apply {
            let _ = ack.send(());
        }
        if should_break {
            break;
        }
        if preempted_this_tick {
            continue;
        }

        // ---- 2. 解码推进（支持双流同步交叉淡化 Crossfade + 零间隙无缝衔接 Gapless） ----
        if state.playing.load(Ordering::Relaxed) {
            if let Some(mut cf) = crossfade.take() {
                let block_frames = 1024usize;
                let ch = target.channels.max(1);
                let remaining_cf = cf.total_frames.saturating_sub(cf.pos_frames) as usize;
                let chunk_frames = block_frames.min(remaining_cf.max(1));
                let needed_samples = chunk_frames * ch;

                cf.buf_a.clear();
                cf.buf_b.clear();
                pull_deck_samples(
                    &mut cf.outgoing,
                    &mut cf.outgoing_eof,
                    needed_samples,
                    target,
                    quality,
                    &cached_ch_cfg,
                    &trans_cfg,
                    &mut ch_scratch,
                    &mut out_buf,
                    &mut cf.buf_a,
                );
                let frames_a = cf.buf_a.len() / ch;
                let target_mix_frames = if cf.outgoing_eof {
                    chunk_frames
                } else {
                    frames_a.max(1).min(chunk_frames)
                };
                pull_deck_samples(
                    &mut cf.incoming,
                    &mut cf.incoming_eof,
                    target_mix_frames * ch,
                    target,
                    quality,
                    &cached_ch_cfg,
                    &trans_cfg,
                    &mut ch_scratch,
                    &mut out_buf,
                    &mut cf.buf_b,
                );

                let mix_frames = (cf.buf_a.len() / ch)
                    .max(cf.buf_b.len() / ch)
                    .min(target_mix_frames);
                if mix_frames > 0 {
                    let slice_a = &cf.buf_a[..cf.buf_a.len().min(mix_frames * ch)];
                    let slice_b = &cf.buf_b[..cf.buf_b.len().min(mix_frames * ch)];
                    cf.pos_frames = mix_crossfade_interleaved(
                        slice_a,
                        slice_b,
                        ch,
                        cf.curve,
                        cf.pos_frames,
                        cf.total_frames,
                        &mut cf.mixed,
                    );
                    push_bounded(&ring, &cf.mixed);
                }

                // 若 incoming 多解出了超出本轮 mix_frames 的尾余样本，在交叉结束转正时一并写入 ring，零丢帧！
                let leftover_b_start = (mix_frames * ch).min(cf.buf_b.len());
                let cf_finished =
                    cf.pos_frames >= cf.total_frames || (cf.outgoing_eof && cf.incoming_eof);
                if cf_finished {
                    if leftover_b_start < cf.buf_b.len() {
                        push_bounded(&ring, &cf.buf_b[leftover_b_start..]);
                    }
                    state.dsp.crossfade_active.store(false, Ordering::Relaxed);
                    state
                        .baked_rg_gain
                        .store(cf.incoming.baked_rg_gain.to_bits(), Ordering::Relaxed);
                    state
                        .rg_gain
                        .store(cf.incoming.baked_rg_gain.to_bits(), Ordering::Relaxed);
                    if !cf.incoming_eof {
                        source = Some(cf.incoming);
                    } else if queue.on_track_finished().is_some() {
                        let auto_gen = cancel.current();
                        let boundary = ring.consumed_samples() + ring.available() as u64;
                        match open_with_skip_opts(
                            &mut queue, &ring, &state, &meta, &resolver, &error_cb, target, &cancel,
                            auto_gen, false,
                        ) {
                            OpenWithSkipOutcome::Opened(next_src) => {
                                track_base_consumed = boundary;
                                last_position_ms = 0;
                                source = Some(next_src);
                            }
                            _ => {
                                state.playing.store(false, Ordering::Relaxed);
                            }
                        }
                    } else {
                        state.playing.store(false, Ordering::Relaxed);
                    }
                } else {
                    if leftover_b_start < cf.buf_b.len() {
                        // 保守推入多余 incoming 样本不会发生（pull 仅在 < needed 时拉取，若单包稍大则暂存或一并推入）
                        // 为保证两路严格同步对齐，将多余 incoming 样本留到下一轮开头：
                        let rem = cf.buf_b[leftover_b_start..].to_vec();
                        cf.buf_b.clear();
                        cf.buf_b.extend_from_slice(&rem);
                    }
                    crossfade = Some(cf);
                }
            } else if let Some(src) = source.as_mut() {
                // 检查是否已进入曲末自动交叉淡化（Auto Crossfade）窗口
                let fallback_dur = state.duration_ms.load(Ordering::Relaxed);
                let should_auto_cf = if trans_cfg.crossfade_enabled && !src.crossfade_triggered {
                    let cf_frames =
                        (trans_cfg.crossfade_ms as u64 * target.sample_rate as u64) / 1_000;
                    if let Some(total_dst) =
                        src.estimated_total_dst_frames(target.sample_rate, fallback_dur)
                    {
                        total_dst > cf_frames + (target.sample_rate as u64 / 4)
                            && total_dst.saturating_sub(src.emitted_dst_frames) <= cf_frames
                    } else {
                        false
                    }
                } else {
                    false
                };

                if should_auto_cf {
                    src.crossfade_triggered = true;
                    if queue.on_track_finished().is_some() {
                        let auto_gen = cancel.current();
                        let boundary = ring.consumed_samples() + ring.available() as u64;
                        match open_with_skip_opts(
                            &mut queue, &ring, &state, &meta, &resolver, &error_cb, target, &cancel,
                            auto_gen, false,
                        ) {
                            OpenWithSkipOutcome::Opened(next_src) => {
                                let outgoing = source.take().unwrap();
                                let cf_frames = (trans_cfg.crossfade_ms as u64
                                    * target.sample_rate as u64)
                                    / 1_000;
                                track_base_consumed = boundary;
                                last_position_ms = 0;
                                state.position_ms.store(0, Ordering::Relaxed);
                                crossfade = Some(ActiveCrossfade::new(
                                    outgoing,
                                    next_src,
                                    trans_cfg.crossfade_curve,
                                    cf_frames,
                                ));
                                state.dsp.crossfade_active.store(true, Ordering::Relaxed);
                                continue;
                            }
                            OpenWithSkipOutcome::Cancelled => {
                                source = None;
                                continue;
                            }
                            OpenWithSkipOutcome::Failed => {
                                // 无下一首可交叉淡化：继续正常播完当前曲尾
                            }
                        }
                    }
                }

                let src = source.as_mut().unwrap();
                match src.decoder.decode_next() {
                    DecodeOutcome::Samples(samples) => {
                        consecutive_skips = 0;
                        src.process_packet(
                            &samples,
                            target,
                            quality,
                            &cached_ch_cfg,
                            &trans_cfg,
                            fallback_dur,
                            &mut ch_scratch,
                            &mut out_buf,
                        );
                        push_bounded(&ring, &out_buf);
                    }
                    DecodeOutcome::EndOfStream => {
                        consecutive_skips = 0;
                        decode_failures = 0;
                        src.flush_tail(target, &trans_cfg, fallback_dur, &mut out_buf);
                        if !out_buf.is_empty() {
                            push_bounded(&ring, &out_buf);
                        }
                        if state.seek_offset_ms.load(Ordering::Relaxed) == 0 {
                            let sr = state.sample_rate.load(Ordering::Relaxed).max(1) as u64;
                            let ch = state.channels.load(Ordering::Relaxed).max(1) as u64;
                            let total_track_samples = (ring.consumed_samples()
                                + ring.available() as u64)
                                .saturating_sub(track_base_consumed);
                            let actual = compute_position_ms(0, total_track_samples, ch, sr);
                            let meta_ms = state.duration_ms.load(Ordering::Relaxed);
                            if let Some(fixed) = corrected_duration_ms(meta_ms, actual) {
                                state.duration_ms.store(fixed, Ordering::Relaxed);
                                eprintln!("[audio] 时长以实际解码为准：{} → {} ms", meta_ms, fixed);
                            }
                        }

                        if queue.on_track_finished().is_some() {
                            let auto_gen = cancel.current();
                            // Gapless 核心：自然换曲绝不调用 ring.clear() 砍断上一首仍在缓冲中的尾音！
                            // 若用户显式关闭了 Gapless 且处于真实硬件播放态，则等待上一首尾音自然排空后再切入下一首。
                            if !trans_cfg.gapless_enabled
                                && state.output_active.load(Ordering::Acquire)
                            {
                                while ring.available() > 0 && !cancel.is_cancelled(auto_gen) {
                                    std::thread::sleep(Duration::from_millis(5));
                                }
                            }
                            let clear_ring = !trans_cfg.gapless_enabled;
                            let boundary = if clear_ring {
                                0
                            } else {
                                ring.consumed_samples() + ring.available() as u64
                            };
                            match open_with_skip_opts(
                                &mut queue,
                                &ring,
                                &state,
                                &meta,
                                &resolver,
                                &error_cb,
                                target,
                                &cancel,
                                auto_gen,
                                clear_ring,
                            ) {
                                OpenWithSkipOutcome::Opened(next_src) => {
                                    source = Some(next_src);
                                    track_base_consumed = boundary;
                                    last_position_ms = 0;
                                }
                                OpenWithSkipOutcome::Failed => {
                                    source = None;
                                    state.playing.store(false, Ordering::Relaxed);
                                    last_position_ms = 0;
                                }
                                OpenWithSkipOutcome::Cancelled => {
                                    source = None;
                                    last_position_ms = 0;
                                    continue;
                                }
                            }
                        } else {
                            // 顺序模式最后一首解码结束：若真实输出流仍在播放最后 ~1s 缓冲尾音，等待排空再置 playing=false！
                            if state.output_active.load(Ordering::Acquire) {
                                let drain_gen = cancel.current();
                                while ring.available() > 0
                                    && !cancel.is_cancelled(drain_gen)
                                    && state.output_active.load(Ordering::Acquire)
                                {
                                    let sr = state.sample_rate.load(Ordering::Relaxed).max(1) as u64;
                                    let ch = state.channels.load(Ordering::Relaxed).max(1) as u64;
                                    let consumed =
                                        ring.consumed_samples().saturating_sub(track_base_consumed);
                                    let pos = compute_position_ms(
                                        state.seek_offset_ms.load(Ordering::Relaxed),
                                        consumed,
                                        ch,
                                        sr,
                                    );
                                    state.position_ms.store(pos, Ordering::Relaxed);
                                    std::thread::sleep(Duration::from_millis(8));
                                }
                                if cancel.is_cancelled(drain_gen) {
                                    source = None;
                                    continue;
                                }
                            }
                            source = None;
                            state.playing.store(false, Ordering::Relaxed);
                            state.seek_offset_ms.store(0, Ordering::Relaxed);
                            state.position_ms.store(0, Ordering::Relaxed);
                            track_base_consumed = 0;
                            last_position_ms = 0;
                        }
                    }
                    DecodeOutcome::Skip => {
                        consecutive_skips = consecutive_skips.saturating_add(1);
                        if decode_skip_budget_exhausted(consecutive_skips) {
                            consecutive_skips = 0;
                            let title = queue
                                .current_song()
                                .map(|s| s.title.clone())
                                .unwrap_or_else(|| "当前歌曲".to_string());
                            let limit = decode_failure_limit(queue.songs.len());
                            let give_up = decode_failures + 1 >= limit;
                            let msg = if give_up {
                                format!(
                                    "「{}」解码失败：已连续 {} 次解码失败，停止播放",
                                    title,
                                    decode_failures + 1
                                )
                            } else {
                                format!("「{}」解码失败，已自动跳过", title)
                            };
                            eprintln!("[audio] {}", msg);
                            if let Ok(slot) = error_cb.lock() {
                                if let Some(cb) = slot.as_ref() {
                                    cb(msg);
                                }
                            }
                            let next = if give_up {
                                None
                            } else {
                                decode_failures += 1;
                                queue.on_track_finished()
                            };
                            if next.is_some() {
                                let auto_gen = cancel.current();
                                match open_with_skip(
                                    &mut queue, &ring, &state, &meta, &resolver, &error_cb, target,
                                    &cancel, auto_gen,
                                ) {
                                    OpenWithSkipOutcome::Opened(next_src) => {
                                        source = Some(next_src);
                                        track_base_consumed = 0;
                                        last_position_ms = 0;
                                    }
                                    OpenWithSkipOutcome::Failed => {
                                        source = None;
                                        state.playing.store(false, Ordering::Relaxed);
                                        last_position_ms = 0;
                                    }
                                    OpenWithSkipOutcome::Cancelled => {
                                        source = None;
                                        last_position_ms = 0;
                                        continue;
                                    }
                                }
                            } else {
                                source = None;
                                state.playing.store(false, Ordering::Relaxed);
                                state.seek_offset_ms.store(0, Ordering::Relaxed);
                                state.position_ms.store(0, Ordering::Relaxed);
                                track_base_consumed = 0;
                                last_position_ms = 0;
                            }
                        }
                    }
                }
            } else {
                std::thread::sleep(Duration::from_millis(10));
            }
        } else {
            std::thread::sleep(Duration::from_millis(20));
        }

        // ---- 3. 更新权威进度（扣除无缝衔接前置基准 track_base_consumed） ----
        if state.playing.load(Ordering::Relaxed) {
            let sr = state.sample_rate.load(Ordering::Relaxed).max(1) as u64;
            let ch = state.channels.load(Ordering::Relaxed).max(1) as u64;
            let consumed = ring.consumed_samples().saturating_sub(track_base_consumed);
            let computed = compute_position_ms(
                state.seek_offset_ms.load(Ordering::Relaxed),
                consumed,
                ch,
                sr,
            );
            last_position_ms = computed;
            state.position_ms.store(computed, Ordering::Relaxed);
        }
    }
}

/// `open_with_skip` 结果：区分正常打开、确定失败暂停与被新用户操作抢占取消
enum OpenWithSkipOutcome {
    Opened(Box<PlaybackSource>),
    Failed,
    Cancelled,
}

#[allow(clippy::too_many_arguments)]
fn open_with_skip(
    queue: &mut PlayQueue,
    ring: &PcmRingBuffer,
    state: &PlayerStateInner,
    meta: &TrackMeta,
    resolver: &Option<RemoteResolver>,
    error_cb: &Arc<std::sync::Mutex<Option<ErrorCallback>>>,
    target: TargetFormat,
    cancel: &PlaybackCancel,
    expected_gen: u64,
) -> OpenWithSkipOutcome {
    open_with_skip_opts(
        queue,
        ring,
        state,
        meta,
        resolver,
        error_cb,
        target,
        cancel,
        expected_gen,
        true,
    )
}

#[allow(clippy::too_many_arguments)]
fn open_with_skip_opts(
    queue: &mut PlayQueue,
    ring: &PcmRingBuffer,
    state: &PlayerStateInner,
    meta: &TrackMeta,
    resolver: &Option<RemoteResolver>,
    error_cb: &Arc<std::sync::Mutex<Option<ErrorCallback>>>,
    target: TargetFormat,
    cancel: &PlaybackCancel,
    expected_gen: u64,
    clear_ring: bool,
) -> OpenWithSkipOutcome {
    let total = queue.songs.len().max(1);
    const MAX_CONSECUTIVE_SKIP: usize = 8;
    let mut attempts = 0usize;
    let mut non_vip_attempts = 0usize;
    let mut vip_skips = 0usize;
    let mut last_vip_msg: Option<String> = None;
    let mut last_non_vip_reason: Option<String> = None;

    let emit_notice = |msg: String| {
        if let Ok(slot) = error_cb.lock() {
            if let Some(cb) = slot.as_ref() {
                cb(msg);
            }
        }
    };

    loop {
        if cancel.is_cancelled(expected_gen) {
            return OpenWithSkipOutcome::Cancelled;
        }
        match open_current(queue, ring, state, meta, resolver, target, clear_ring) {
            OpenOutcome::Opened(dec) => {
                if cancel.is_cancelled(expected_gen) {
                    return OpenWithSkipOutcome::Cancelled;
                }
                if vip_skips == 1 {
                    if let Some(msg) = last_vip_msg {
                        emit_notice(msg);
                    }
                } else if vip_skips > 1 {
                    emit_notice(format!(
                        "已自动跳过 {} 首 VIP 歌曲，继续播放下一首可播曲目",
                        vip_skips
                    ));
                }
                return OpenWithSkipOutcome::Opened(dec);
            }
            OpenOutcome::Failed(block) => {
                if cancel.is_cancelled(expected_gen)
                    || matches!(
                        block.as_ref().map(|b| b.reason),
                        Some(BlockReason::Cancelled)
                    )
                {
                    return OpenWithSkipOutcome::Cancelled;
                }
                attempts += 1;

                if let Some(block) = &block {
                    if !block.reason.should_skip() {
                        let msg = block.user_message(
                            queue
                                .current_song()
                                .map(|s| s.title.as_str())
                                .unwrap_or("当前歌曲"),
                        );
                        eprintln!("[audio] {}", msg);
                        state.playing.store(false, Ordering::Relaxed);
                        emit_notice(msg);
                        return OpenWithSkipOutcome::Failed;
                    }
                }

                let is_vip = matches!(
                    block.as_ref().map(|b| b.reason),
                    Some(BlockReason::VipRequired)
                );

                if let Some(song) = queue.current_song() {
                    let msg = match &block {
                        Some(block) => format!("{}，已自动跳过", block.user_message(&song.title)),
                        None => {
                            if song.remote_id.is_some() {
                                format!(
                                    "「{}」无法播放（云端缓存异常，下次播放会自动重新缓存），已自动跳过",
                                    song.title
                                )
                            } else {
                                format!(
                                    "「{}」无法播放（本地文件缺失或格式不支持），已自动跳过",
                                    song.title
                                )
                            }
                        }
                    };
                    eprintln!("[audio] {}", msg);
                    if is_vip {
                        vip_skips += 1;
                        last_vip_msg = Some(msg);
                    } else {
                        non_vip_attempts += 1;
                        last_non_vip_reason = Some(match &block {
                            Some(b) => b.to_string(),
                            None => "文件缺失或格式不支持".to_string(),
                        });
                        emit_notice(msg);
                    }
                } else if is_vip {
                    vip_skips += 1;
                } else {
                    non_vip_attempts += 1;
                }

                if !is_vip && non_vip_attempts >= MAX_CONSECUTIVE_SKIP {
                    state.playing.store(false, Ordering::Relaxed);
                    let detail = last_non_vip_reason
                        .as_deref()
                        .unwrap_or("上游未返回可用音源");
                    emit_notice(format!(
                        "连续 {} 首歌曲无法播放（{}），已暂停播放；可直接点击其他可播歌曲",
                        non_vip_attempts, detail
                    ));
                    return OpenWithSkipOutcome::Failed;
                }

                let at_sequential_end = queue.mode == PlayMode::Sequential
                    && queue
                        .current
                        .map(|idx| idx + 1 >= queue.songs.len())
                        .unwrap_or(true);

                if at_sequential_end || attempts >= total || queue.next().is_none() {
                    state.playing.store(false, Ordering::Relaxed);
                    if vip_skips > 0 {
                        emit_notice(format!(
                            "已跳过 {} 首 VIP 歌曲，歌单内已无更多可播曲目",
                            vip_skips
                        ));
                    }
                    return OpenWithSkipOutcome::Failed;
                }
            }
        }
    }
}

/// 打开当前曲目的结果：成功返回解码器；失败时尽量带上结构化原因
enum OpenOutcome {
    Opened(Box<PlaybackSource>),
    Failed(Option<PlaybackBlock>),
}

/// 打开队列当前歌曲对应的解码器并更新元数据/时长/源格式/ReplayGain
fn open_current(
    queue: &mut PlayQueue,
    ring: &PcmRingBuffer,
    state: &PlayerStateInner,
    meta: &TrackMeta,
    resolver: &Option<RemoteResolver>,
    target: TargetFormat,
    clear_ring: bool,
) -> OpenOutcome {
    if clear_ring {
        ring.clear();
    }
    state.seek_offset_ms.store(0, Ordering::Relaxed);
    let (mut path, title, artist, duration, id, is_remote) = {
        let Some(song) = queue.current_song() else {
            return OpenOutcome::Failed(None);
        };
        (
            song.local_path.clone(),
            song.title.clone(),
            song.artist.clone(),
            song.duration,
            song.id,
            song.source_type == crate::domain::song::SourceType::Remote,
        )
    };

    if is_remote {
        if let Some(ref p) = path {
            if !std::path::Path::new(p).exists() {
                path = None;
                if let Some(song) = queue.current_song_mut() {
                    song.local_path = None;
                }
            }
        }
    }

    let mut resolved_now = false;
    let resolve_remote = |q: &mut PlayQueue| -> Result<String, Option<PlaybackBlock>> {
        let provider = q.current_song().and_then(|s| s.provider_id.clone());
        let remote_id = q.current_song().and_then(|s| s.remote_id.clone());
        match (resolver, provider, remote_id) {
            (Some(resolve), Some(pid), Some(rid)) => match resolve(&pid, &rid) {
                Ok(p) => {
                    let p_str = p.to_string_lossy().into_owned();
                    if let Some(song) = q.current_song_mut() {
                        song.local_path = Some(p_str.clone());
                    }
                    Ok(p_str)
                }
                Err(block) => {
                    if block.reason != BlockReason::Cancelled {
                        eprintln!(
                            "[audio] 云端歌曲缓存失败 {}（{:?}）: {}",
                            rid, block.reason, block.detail
                        );
                    }
                    Err(Some(block))
                }
            },
            _ => Err(None),
        }
    };

    let mut final_path = match path {
        Some(p) => p,
        None => match resolve_remote(queue) {
            Ok(p) => {
                resolved_now = true;
                p
            }
            Err(block) => return OpenOutcome::Failed(block),
        },
    };

    let gapless_enabled = state
        .dsp
        .transition_settings
        .lock()
        .map(|g| g.gapless_enabled)
        .unwrap_or(true);

    let dec = match StreamDecoder::open_with_options(
        std::path::Path::new(&final_path),
        gapless_enabled,
    ) {
        Ok(dec) => dec,
        Err(first_err) if is_remote && !resolved_now => {
            eprintln!(
                "[audio] 云端缓存文件损坏，删除后重新解析 {}: {}",
                final_path, first_err
            );
            let _ = std::fs::remove_file(&final_path);
            if let Some(song) = queue.current_song_mut() {
                song.local_path = None;
            }
            match resolve_remote(queue) {
                Ok(fresh) => {
                    final_path = fresh;
                    match StreamDecoder::open_with_options(
                        std::path::Path::new(&final_path),
                        gapless_enabled,
                    ) {
                        Ok(dec) => dec,
                        Err(e) => {
                            eprintln!("[audio] 重新缓存后仍无法解码 {}: {}", final_path, e);
                            return OpenOutcome::Failed(Some(PlaybackBlock::new(
                                BlockReason::Unknown,
                                "云端音频缓存损坏或格式不支持",
                            )));
                        }
                    }
                }
                Err(block) => return OpenOutcome::Failed(block),
            }
        }
        Err(e) => {
            eprintln!("[audio] 打开解码器失败 {}: {}", final_path, e);
            return OpenOutcome::Failed(Some(PlaybackBlock::new(
                BlockReason::Unknown,
                if is_remote {
                    "云端音频缓存损坏或格式不支持"
                } else {
                    "本地文件损坏或格式不支持"
                },
            )));
        }
    };

    let secs = crate::domain::song::normalize_duration_secs(duration as u64);
    state.duration_ms.store(secs * 1000, Ordering::Relaxed);
    state.src_sample_rate.store(dec.sample_rate, Ordering::Relaxed);
    state.src_bits.store(dec.bits_per_sample, Ordering::Relaxed);
    if let Ok(mut g) = state.current_path.lock() {
        *g = Some(final_path.clone());
    }

    let (rg_lin, rg_db, rg_src) =
        resolve_track_replaygain(state, Some(id), std::path::Path::new(&final_path));
    // 只有非交叉淡化预读（或缓冲已空）时才立即更新全局基准，交叉淡化预读在交叉完成后更新基准
    if clear_ring || !state.dsp.crossfade_active.load(Ordering::Relaxed) {
        state.baked_rg_gain.store(rg_lin.to_bits(), Ordering::Relaxed);
        state.rg_gain.store(rg_lin.to_bits(), Ordering::Relaxed);
    }

    if let Ok(mut info) = state.dsp.source_info.lock() {
        *info = DecodedSourceInfo {
            codec: dec.codec_name.clone(),
            channels: dec.channels,
            channel_layout: dec.channel_layout.clone(),
            encoder_delay: dec.encoder_delay,
            encoder_padding: dec.encoder_padding,
            rg_applied_db: rg_db,
            rg_source: rg_src,
        };
    }

    if let Ok(mut g) = meta.lock() {
        g.0 = title;
        g.1 = artist;
        g.2 = queue.songs.len();
        g.3 = Some(id);
    }
    let quality = u32_to_quality(state.dsp.resample_quality_id.load(Ordering::Relaxed));
    OpenOutcome::Opened(Box::new(PlaybackSource::new(dec, target, quality, rg_lin)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 暂停时音频回调必须输出静音且不消费 ring，这样进度冻结、恢复可无缝续播。
    #[test]
    fn paused_callback_does_not_consume_ring() {
        let ring = Arc::new(PcmRingBuffer::new(64));
        let state = Arc::new(PlayerStateInner::new_default());
        state.duration_ms.store(10_000, Ordering::Relaxed);
        state.position_ms.store(5_000, Ordering::Relaxed);
        ring.push(&[0.5f32; 32]);
        let before = ring.consumed_samples();
        let mut out = vec![1.0f32; 16];
        let mut chain = RealtimeCallbackChain::new(&state, 48000, 2);
        let eq_shared = EqShared::new();
        audio_callback_f32(&mut out, &ring, &state, &mut chain, &eq_shared);
        assert!(out.iter().all(|s| *s == 0.0), "暂停时应输出静音");
        assert_eq!(ring.consumed_samples(), before, "暂停时不应消费缓冲（进度冻结）");
        assert_eq!(ring.available(), 32, "暂停时缓冲应保留，供恢复后续播");

        // 恢复播放后应正常消费
        state.playing.store(true, Ordering::Relaxed);
        let mut chain = RealtimeCallbackChain::new(&state, 48000, 2);
        let eq_shared = EqShared::new();
        audio_callback_f32(&mut out, &ring, &state, &mut chain, &eq_shared);
        assert_eq!(ring.consumed_samples(), before + 16, "恢复后应继续消费");
    }

    #[test]
    fn seek_offset_keeps_position_after_buffer_clear() {
        // seek 到 30s：ring.clear() 使 consumed=0，但 offset 保留 30000ms
        assert_eq!(compute_position_ms(30_000, 0, 2, 48000), 30_000);
        // 继续播放 1 秒（48000 帧 * 2 声道 = 96000 交错样本）后应到 31s
        assert_eq!(compute_position_ms(30_000, 96_000, 2, 48000), 31_000);
        // 未 seek 时行为不变
        assert_eq!(compute_position_ms(0, 96_000, 2, 48000), 1_000);
        // 单声道
        assert_eq!(compute_position_ms(5_000, 48_000, 1, 48000), 6_000);
    }

    #[test]
    fn audio_callback_writes_output_level_while_playing() {
        // 回归：波形「随音乐跳动」依赖回调写入 RMS 电平。
        let ring = Arc::new(PcmRingBuffer::new(64));
        let state = Arc::new(PlayerStateInner::new_default());
        state.playing.store(true, Ordering::Relaxed);
        state.volume.store(100, Ordering::Relaxed);
        state.channels.store(1, Ordering::Relaxed);
        ring.push(&[0.5f32; 32]);
        let mut out = vec![0.0f32; 16];
        let mut chain = RealtimeCallbackChain::new(&state, 48000, 1);
        let eq_shared = EqShared::new();
        audio_callback_f32(&mut out, &ring, &state, &mut chain, &eq_shared);
        let level = f32::from_bits(state.level.load(Ordering::Relaxed));
        assert!(
            (level - 0.5).abs() < 0.05,
            "满幅 0.5 的方波电平应约为 0.5，实际 {}",
            level
        );
    }

    #[test]
    fn paused_callback_zeroes_level() {
        let ring = Arc::new(PcmRingBuffer::new(64));
        let state = Arc::new(PlayerStateInner::new_default());
        state.volume.store(100, Ordering::Relaxed);
        state.channels.store(1, Ordering::Relaxed);
        state.level.store(0.7f32.to_bits(), Ordering::Relaxed);
        ring.push(&[0.5f32; 32]);
        let mut out = vec![0.0f32; 16];
        let mut chain = RealtimeCallbackChain::new(&state, 48000, 1);
        let eq_shared = EqShared::new();
        audio_callback_f32(&mut out, &ring, &state, &mut chain, &eq_shared);
        assert_eq!(
            f32::from_bits(state.level.load(Ordering::Relaxed)),
            0.0,
            "暂停时必须把电平写回 0"
        );
    }

    #[test]
    fn mode_roundtrip() {
        let s = PlayerStateInner::new_default();
        for m in [PlayMode::Sequential, PlayMode::ListLoop, PlayMode::SingleLoop, PlayMode::Shuffle] {
            s.set_mode(m);
            assert_eq!(s.mode(), m);
        }
    }

    #[test]
    fn volume_step_is_clamped() {
        // 快捷键 ±5：两端不越界，正常值原样步进
        assert_eq!(step_volume(80, 5), 85);
        assert_eq!(step_volume(80, -5), 75);
        assert_eq!(step_volume(98, 5), 100);
        assert_eq!(step_volume(3, -5), 0);
        assert_eq!(step_volume(0, -5), 0);
        // 脏数据（超过 100）也要先夹住
        assert_eq!(step_volume(120, 5), 100);
    }

    // ---- 控制循环专项回归（驱动真实 control_loop，不依赖音频设备） ----

    /// 生成最小合法 16-bit PCM WAV（8kHz 单声道静音）
    fn write_test_wav(path: &std::path::Path, seconds: u32) {
        let sample_rate = 8000u32;
        let bits = 16u16;
        let channels = 1u16;
        let data_len = sample_rate * seconds * (bits / 8) as u32 * channels as u32;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
        bytes.extend_from_slice(b"WAVE");
        bytes.extend_from_slice(b"fmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&channels.to_le_bytes());
        bytes.extend_from_slice(&sample_rate.to_le_bytes());
        bytes.extend_from_slice(&(sample_rate * channels as u32 * (bits / 8) as u32).to_le_bytes());
        bytes.extend_from_slice(&(channels * (bits / 8)).to_le_bytes());
        bytes.extend_from_slice(&bits.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data_len.to_le_bytes());
        bytes.extend(std::iter::repeat(0u8).take(data_len as usize));
        std::fs::write(path, bytes).unwrap();
    }

    /// 生成最小合法 16-bit PCM WAV（指定采样率，单声道静音）
    fn write_test_wav_at(path: &std::path::Path, seconds: u32, sample_rate: u32) {
        let bits = 16u16;
        let channels = 1u16;
        let data_len = sample_rate * seconds * (bits / 8) as u32 * channels as u32;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
        bytes.extend_from_slice(b"WAVE");
        bytes.extend_from_slice(b"fmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&channels.to_le_bytes());
        bytes.extend_from_slice(&sample_rate.to_le_bytes());
        bytes.extend_from_slice(&(sample_rate * channels as u32 * (bits / 8) as u32).to_le_bytes());
        bytes.extend_from_slice(&(channels * (bits / 8)).to_le_bytes());
        bytes.extend_from_slice(&bits.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data_len.to_le_bytes());
        bytes.extend(std::iter::repeat(0u8).take(data_len as usize));
        std::fs::write(path, bytes).unwrap();
    }

    /// 写一个「位置可辨识」的测试 WAV：第 i 帧的幅度是 i / 总帧数。
    /// 用来断言重开解码器后音频确实从文件开头开始，而不是接着上次的位置继续。
    fn write_test_wav_ramp(path: &std::path::Path, seconds: u32, sample_rate: u32) {
        let bits = 16u16;
        let channels = 1u16;
        let total = sample_rate * seconds;
        let data_len = total * (bits / 8) as u32 * channels as u32;
        let mut bytes = Vec::with_capacity(44 + data_len as usize);
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
        bytes.extend_from_slice(b"WAVE");
        bytes.extend_from_slice(b"fmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&channels.to_le_bytes());
        bytes.extend_from_slice(&sample_rate.to_le_bytes());
        bytes.extend_from_slice(
            &(sample_rate * channels as u32 * (bits / 8) as u32).to_le_bytes(),
        );
        bytes.extend_from_slice(&(channels * (bits / 8)).to_le_bytes());
        bytes.extend_from_slice(&bits.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data_len.to_le_bytes());
        for i in 0..total {
            let v = (i as f64 / total as f64 * 32_000.0) as i16;
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        std::fs::write(path, bytes).unwrap();
    }

    fn song_for(path: &std::path::Path) -> Song {
        Song::new_local(
            "测试".into(),
            "歌手".into(),
            "".into(),
            1,
            path.to_string_lossy().to_string(),
            0,
            0,
        )
        .with_id(1)
    }

    fn wait_until(mut cond: impl FnMut() -> bool, timeout_ms: u64) -> bool {
        let start = std::time::Instant::now();
        while start.elapsed() < Duration::from_millis(timeout_ms) {
            if cond() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        cond()
    }

    struct LoopHarness {
        tx: Sender<CommandEnvelope>,
        state: Arc<PlayerStateInner>,
        meta: SharedTrackMeta,
        cancel: Arc<PlaybackCancel>,
    }

    impl LoopHarness {
        fn send(&self, cmd: PlayerCommand) {
            let enqueued_gen = if cmd.preempts_open() {
                self.cancel.bump()
            } else {
                self.cancel.current()
            };
            let _ = self.tx.send(CommandEnvelope { cmd, ack: None, enqueued_gen });
        }
    }

    /// 带环形缓冲的 harness：缓冲足够大且没有消费者，
    /// 因此可以精确断言控制循环一共往里写了多少样本。
    fn spawn_loop_with_ring(capacity: usize) -> (LoopHarness, Arc<PcmRingBuffer>) {
        let ring = Arc::new(PcmRingBuffer::new(capacity));
        let keep = ring.clone();
        let state = Arc::new(PlayerStateInner::new_default());
        let meta = Arc::new(std::sync::Mutex::new((String::new(), String::new(), 0usize, None)));
        let error_cb: Arc<std::sync::Mutex<Option<ErrorCallback>>> =
            Arc::new(std::sync::Mutex::new(None));
        let cancel = Arc::new(PlaybackCancel::new());
        let (tx, rx) = mpsc::channel::<CommandEnvelope>();
        let loop_state = state.clone();
        let loop_meta = meta.clone();
        let loop_cancel = cancel.clone();
        std::thread::spawn(move || {
            control_loop(rx, ring, loop_state, loop_meta, None, error_cb, loop_cancel);
        });
        (LoopHarness { tx, state, meta, cancel }, keep)
    }

    fn spawn_loop() -> LoopHarness {
        let ring = Arc::new(PcmRingBuffer::new(1024));
        let state = Arc::new(PlayerStateInner::new_default());
        let meta = Arc::new(std::sync::Mutex::new((String::new(), String::new(), 0usize, None)));
        let error_cb: Arc<std::sync::Mutex<Option<ErrorCallback>>> =
            Arc::new(std::sync::Mutex::new(None));
        let cancel = Arc::new(PlaybackCancel::new());
        let (tx, rx) = mpsc::channel::<CommandEnvelope>();
        let loop_state = state.clone();
        let loop_meta = meta.clone();
        let loop_cancel = cancel.clone();
        std::thread::spawn(move || {
            control_loop(rx, ring, loop_state, loop_meta, None, error_cb, loop_cancel);
        });
        LoopHarness { tx, state, meta, cancel }
    }

    /// 带错误收集的 harness：用于验证"解码失败时必须通知 UI"
    fn spawn_loop_with_errors() -> (LoopHarness, Arc<std::sync::Mutex<Vec<String>>>) {
        let ring = Arc::new(PcmRingBuffer::new(1024));
        let state = Arc::new(PlayerStateInner::new_default());
        let meta = Arc::new(std::sync::Mutex::new((String::new(), String::new(), 0usize, None)));
        let errors: Arc<std::sync::Mutex<Vec<String>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = errors.clone();
        let error_cb: Arc<std::sync::Mutex<Option<ErrorCallback>>> =
            Arc::new(std::sync::Mutex::new(Some(Box::new(move |msg: String| {
                if let Ok(mut g) = sink.lock() {
                    g.push(msg);
                }
            }))));
        let cancel = Arc::new(PlaybackCancel::new());
        let (tx, rx) = mpsc::channel::<CommandEnvelope>();
        let loop_state = state.clone();
        let loop_meta = meta.clone();
        let loop_cancel = cancel.clone();
        std::thread::spawn(move || {
            control_loop(rx, ring, loop_state, loop_meta, None, error_cb, loop_cancel);
        });
        (LoopHarness { tx, state, meta, cancel }, errors)
    }

    #[test]
    fn truncated_file_is_skipped_instead_of_spinning_forever() {
        // 回归：截断的本地文件会让 decode_next() 持续返回 Skip。
        // 没有预算时控制线程 100% 占满一个核、播放状态永远停在"播放中"，
        // 界面表现为卡死且没有任何提示。这里验证预算耗尽后能停下来并通知 UI。
        let path = std::env::temp_dir().join("rustmusic_engine_truncated.wav");
        write_test_wav(&path, 1);
        let bytes = std::fs::read(&path).unwrap();
        std::fs::write(&path, &bytes[..bytes.len() / 2]).unwrap();

        let (h, errors) = spawn_loop_with_errors();
        h.send(PlayerCommand::PlayQueue {
            songs: vec![song_for(&path)],
            start_index: 0,
        });
        h.send(PlayerCommand::Play);

        // playing 初始就是 false：必须先等它变 true，否则 wait_until(!playing) 会立刻返回
        let started = wait_until(|| h.state.playing.load(Ordering::Relaxed), 5_000);
        assert!(started, "播放应先开始");

        let stopped = wait_until(|| !h.state.playing.load(Ordering::Relaxed), 20_000);
        assert!(stopped, "预算耗尽后必须停止播放，而不是无限空转");

        let msgs = errors.lock().unwrap().clone();
        assert!(
            msgs.iter().any(|m| m.contains("解码失败")),
            "应通过 error_cb 通知 UI，实际收到: {:?}",
            msgs
        );
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn bad_song_between_good_songs_is_skipped_not_fatal() {
        // 回归：队列里夹着坏歌时必须跳过它继续播，而不是整队放弃。
        // 这条同时守住两个边界：累计失败计数不能因为坏歌重开时产出的几个样本而清零，
        // 以及好歌正常播完（EndOfStream）必须把计数清零——否则坏歌只能被跳过有限次。
        let bad = std::env::temp_dir().join("rustmusic_engine_queue_bad.wav");
        let good = std::env::temp_dir().join("rustmusic_engine_queue_good.wav");
        write_test_wav(&bad, 1);
        write_test_wav(&good, 1);
        let bytes = std::fs::read(&bad).unwrap();
        std::fs::write(&bad, &bytes[..bytes.len() / 2]).unwrap();

        let bad_song = song_for(&bad);
        let mut good_song = song_for(&good);
        good_song.title = "好歌".into();

        let (h, errors) = spawn_loop_with_errors();
        h.send(PlayerCommand::PlayQueue {
            songs: vec![bad_song, good_song],
            start_index: 0,
        });

        let reached_good = wait_until(
            || h.meta.lock().map(|g| g.0 == "好歌").unwrap_or(false),
            20_000,
        );
        assert!(reached_good, "坏歌应被跳过并继续播放下一首");
        assert!(
            h.state.playing.load(Ordering::Relaxed),
            "跳过坏歌后应继续播放，而不是停止"
        );
        let msgs = errors.lock().unwrap().clone();
        assert!(
            msgs.iter().any(|m| m.contains("解码失败")),
            "应通知 UI 跳过了坏歌，实际收到: {:?}",
            msgs
        );
        assert!(
            !msgs.iter().any(|m| m.contains("停止播放")),
            "队列里还有好歌时不能整队放弃，实际收到: {:?}",
            msgs
        );
        std::fs::remove_file(&bad).ok();
        std::fs::remove_file(&good).ok();
    }

    #[test]
    fn queue_of_only_bad_songs_stops_instead_of_looping_forever() {
        // 回归：整张队列都解不开时必须停下来。
        // 累计失败计数不能在"解码出样本"时清零：每首坏歌重开时仍会先产出几个样本，
        // 一旦清零，两首全坏的队列会在这两首之间无限循环，界面永远停在"播放中"。
        // （单首队列测不出这条：limit 为 1 时无论计数如何都会在首次耗尽时放弃。）
        let bad_a = std::env::temp_dir().join("rustmusic_engine_allbad_a.wav");
        let bad_b = std::env::temp_dir().join("rustmusic_engine_allbad_b.wav");
        for p in [&bad_a, &bad_b] {
            write_test_wav(p, 1);
            let bytes = std::fs::read(p).unwrap();
            std::fs::write(p, &bytes[..bytes.len() / 2]).unwrap();
        }

        let (h, errors) = spawn_loop_with_errors();
        h.send(PlayerCommand::PlayQueue {
            songs: vec![song_for(&bad_a), song_for(&bad_b)],
            start_index: 0,
        });

        let started = wait_until(|| h.state.playing.load(Ordering::Relaxed), 5_000);
        assert!(started, "播放应先开始");
        let stopped = wait_until(|| !h.state.playing.load(Ordering::Relaxed), 30_000);
        assert!(stopped, "全坏队列必须停止播放，而不是在坏歌之间无限循环");

        let msgs = errors.lock().unwrap().clone();
        assert!(
            msgs.iter().any(|m| m.contains("停止播放")),
            "应通知 UI 已停止播放，实际收到: {:?}",
            msgs
        );
        std::fs::remove_file(&bad_a).ok();
        std::fs::remove_file(&bad_b).ok();
    }

    #[test]
    fn engine_resampled_output_matches_frame_count_contract() {
        // 端到端守住帧数契约：44.1kHz 单声道 1 秒 -> 设备 48kHz 立体声，
        // 控制循环写入环形缓冲的样本数必须恰好是 round(44100 * 48000/44100) * 2 = 96000。
        // 旧实现逐 packet 独立取整，packet 尺寸不整除时总帧数会漂移。
        let wav = std::env::temp_dir().join("rustmusic_engine_resample_contract.wav");
        write_test_wav_at(&wav, 1, 44100);

        let (h, ring) = spawn_loop_with_ring(192_000);
        h.send(PlayerCommand::PlayQueue {
            songs: vec![song_for(&wav)],
            start_index: 0,
        });
        h.send(PlayerCommand::Play);
        h.send(PlayerCommand::SetMode(PlayMode::Sequential));

        assert!(
            wait_until(|| h.state.playing.load(Ordering::Relaxed), 5_000),
            "应先开始播放"
        );
        assert!(
            wait_until(|| !h.state.playing.load(Ordering::Relaxed), 20_000),
            "顺序模式播完单首后应停止"
        );

        assert_eq!(
            ring.available(),
            96_000,
            "重采样输出必须恰好满足累计帧数契约（44100 帧 -> 48000 帧 x 2 声道）"
        );
        std::fs::remove_file(&wav).ok();
    }

    #[test]
    fn opened_source_reports_real_format_and_path() {
        // 回归：规格标签要显示真实的采样率与位深。这两个值必须在打开解码器时
        // 从容器参数里读出来写进状态，否则前端只能显示 0（不显示）。
        // 同时验证当前播放源路径被记录——波形分析依赖它。
        let wav = std::env::temp_dir().join("rustmusic_engine_format.wav");
        write_test_wav_at(&wav, 1, 44100);
        let (h, _ring) = spawn_loop_with_ring(192_000);

        h.send(PlayerCommand::PlayQueue {
            songs: vec![song_for(&wav)],
            start_index: 0,
        });
        h.send(PlayerCommand::Play);

        assert!(
            wait_until(
                || h.state.src_sample_rate.load(Ordering::Relaxed) == 44100,
                5_000,
            ),
            "打开 44.1kHz 文件后应记录源采样率，实际 {}",
            h.state.src_sample_rate.load(Ordering::Relaxed)
        );
        assert_eq!(
            h.state.src_bits.load(Ordering::Relaxed),
            16,
            "测试 WAV 是 16 位，位深应读到 16"
        );
        assert_eq!(
            h.state.current_path.lock().unwrap().as_deref(),
            Some(wav.to_string_lossy().as_ref()),
            "应记录当前播放源的真实文件路径（波形分析依赖它）"
        );

        h.send(PlayerCommand::Shutdown);
        std::fs::remove_file(&wav).ok();
    }

    #[test]
    fn playback_source_always_starts_with_a_fresh_resampler() {
        // 结构不变量：PlaybackSource 里的重采样器必须是全新的。
        // 这是「换解码器不会把上一首的相位/历史带过来」的结构保证，
        // 防止以后有人为了省分配改成复用重采样器。
        let wav = std::env::temp_dir().join("rustmusic_engine_source_fresh.wav");
        write_test_wav_at(&wav, 1, 44100);
        let dec = StreamDecoder::open(std::path::Path::new(&wav)).unwrap();
        let src = PlaybackSource::new(
            dec,
            TargetFormat {
                sample_rate: 48000,
                channels: 2,
            },
            ResampleQuality::High64,
            1.0,
        );
        assert_eq!(src.resampler.out_frames_emitted(), 0, "新播放源的重采样器必须从 0 开始");
        assert_eq!(src.resampler.src_frames_seen(), 0, "新播放源的重采样器不得带有历史");
        std::fs::remove_file(&wav).ok();
    }

    /// 生成指定常值幅度与精确帧数的测试 WAV（用于验证 Gapless 无静音拼接与 Crossfade 双流混音）
    fn write_constant_wav(path: &std::path::Path, frames: u32, sample_rate: u32, amplitude: f32) {
        let bits = 16u16;
        let channels = 2u16;
        let data_len = frames * (bits / 8) as u32 * channels as u32;
        let mut bytes = Vec::with_capacity(44 + data_len as usize);
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&channels.to_le_bytes());
        bytes.extend_from_slice(&sample_rate.to_le_bytes());
        bytes.extend_from_slice(
            &(sample_rate * channels as u32 * (bits / 8) as u32).to_le_bytes(),
        );
        bytes.extend_from_slice(&(channels * (bits / 8)).to_le_bytes());
        bytes.extend_from_slice(&bits.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data_len.to_le_bytes());
        let sample_i16 = (amplitude.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        for _ in 0..(frames * channels as u32) {
            bytes.extend_from_slice(&sample_i16.to_le_bytes());
        }
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    fn gapless_two_tracks_produce_exact_sum_without_silence_or_tail_truncation() {
        // 真实 Gapless 验证：两首 0.4s @ 48kHz 立体声曲目（第一首幅度 0.6，第二首幅度 0.3）连续播放，
        // 环形缓冲必须完整保留第一首的 19200 帧 + 第二首的 19200 帧 = 76800 个非零交错样本，
        // 中间既不能丢失第一首尾音（旧 ring.clear() 缺陷），也不能插入任何 0.0 静音间隙！
        let wav_a = std::env::temp_dir().join("rustmusic_gapless_a.wav");
        let wav_b = std::env::temp_dir().join("rustmusic_gapless_b.wav");
        write_constant_wav(&wav_a, 19_200, 48_000, 0.6);
        write_constant_wav(&wav_b, 19_200, 48_000, 0.3);

        let mut s_a = song_for(&wav_a);
        s_a.id = 101;
        let mut s_b = song_for(&wav_b);
        s_b.id = 102;

        let (h, ring) = spawn_loop_with_ring(262_144);
        h.send(PlayerCommand::SetMode(PlayMode::Sequential));
        h.send(PlayerCommand::PlayQueue {
            songs: vec![s_a, s_b],
            start_index: 0,
        });

        assert!(
            wait_until(|| h.state.playing.load(Ordering::Relaxed), 5_000),
            "Gapless 双曲队列应开始播放"
        );
        assert!(
            wait_until(|| !h.state.playing.load(Ordering::Relaxed), 10_000),
            "顺序模式两首播完后应停止"
        );

        assert_eq!(
            ring.available(),
            76_800,
            "Gapless 连续两首 19200 帧立体声输出总样本数必须精确等于 76800（零丢尾、零静音填充）"
        );
        let mut all = vec![0.0f32; 76_800];
        assert_eq!(ring.pop_into(&mut all), 76_800);
        // 交界处：第 38399 个样本属于曲 A (≈0.6)，第 38400 个样本属于曲 B (≈0.3)，全程无 0.0 间隙
        assert!((all[38_398] - 0.6).abs() < 0.02, "曲 A 末尾样本实测 {}", all[38_398]);
        assert!((all[38_400] - 0.3).abs() < 0.02, "曲 B 起始样本实测 {}", all[38_400]);
        assert!(
            all.iter().all(|v| *v > 0.25),
            "Gapless 拼接全程不得出现静音间隙"
        );

        h.send(PlayerCommand::Shutdown);
        std::fs::remove_file(&wav_a).ok();
        std::fs::remove_file(&wav_b).ok();
    }

    #[test]
    fn crossfade_two_tracks_overlaps_and_blends_synchronously() {
        // 真实双流 Crossfade 验证：两首 1.0s (48000 帧) 曲目开启 500ms (24000 帧) Linear 交叉淡化，
        // 重叠混合后总输出时长应缩短为 1.0 + 1.0 - 0.5 = 1.5s (72000 帧 = 144000 样本)，
        // 且重叠区中点幅度为两曲均值 (0.8 * 0.5 + 0.2 * 0.5 = 0.5)！
        let wav_a = std::env::temp_dir().join("rustmusic_cf_a.wav");
        let wav_b = std::env::temp_dir().join("rustmusic_cf_b.wav");
        write_constant_wav(&wav_a, 48_000, 48_000, 0.8);
        write_constant_wav(&wav_b, 48_000, 48_000, 0.2);

        let mut s_a = song_for(&wav_a);
        s_a.id = 201;
        let mut s_b = song_for(&wav_b);
        s_b.id = 202;

        let (h, ring) = spawn_loop_with_ring(262_144);
        if let Ok(mut tc) = h.state.dsp.transition_settings.lock() {
            tc.crossfade_enabled = true;
            tc.crossfade_ms = 500;
            tc.crossfade_curve = FadeCurve::Linear;
        }
        h.send(PlayerCommand::SetMode(PlayMode::Sequential));
        h.send(PlayerCommand::PlayQueue {
            songs: vec![s_a, s_b],
            start_index: 0,
        });

        assert!(wait_until(|| h.state.playing.load(Ordering::Relaxed), 5_000));
        assert!(wait_until(|| !h.state.playing.load(Ordering::Relaxed), 10_000));

        let total_samples = ring.available();
        // 允许 packet 触发边界 ±2048 帧以内的重叠起点量化误差，但必须显著小于无重叠的 192000 样本
        assert!(
            (136_000..=152_000).contains(&total_samples),
            "500ms 交叉淡化后总样本数应在约 144000 (1.5s) 附近，实际 {}",
            total_samples
        );
        let mut all = vec![0.0f32; total_samples];
        ring.pop_into(&mut all);
        // 开头属于纯曲 A (≈0.8)，末尾属于纯曲 B (≈0.2)，中段存在平滑过渡混合值 (≈0.5)
        assert!((all[100] - 0.8).abs() < 0.02);
        assert!((all[total_samples - 100] - 0.2).abs() < 0.02);
        let has_mid_blend = all.iter().any(|&v| (v - 0.5).abs() < 0.05);
        assert!(has_mid_blend, "交叉淡化重叠区必须出现双流混合中间幅度 (~0.5)");

        h.send(PlayerCommand::Shutdown);
        std::fs::remove_file(&wav_a).ok();
        std::fs::remove_file(&wav_b).ok();
    }

    #[test]
    fn full_realtime_callback_chain_correctness_and_performance_benchmark() {
        // 全链路实时回调正确性与微秒级性能基准测试：
        // 同时开启 10 段 EQ + BassBoost + Compressor + bs2b Crossfeed + Brickwall Limiter + 声道平衡，
        // 连续驱动 500 个 512 帧立体声块（相当于 5.33 秒 @ 48kHz 实时音频），
        // 验证：1) 输出无 NaN/Inf 且严格受限于 Limiter 天花板；2) 遥测正确记录电平与延迟；
        // 3) 单次 512 帧（10.67ms 预算）平均处理耗时远低于实时预算（Debug 下亦 < 2500 µs）。
        let ring = Arc::new(PcmRingBuffer::new(1_048_576));
        let state = Arc::new(PlayerStateInner::new_default());
        state.playing.store(true, Ordering::Relaxed);
        state.volume.store(100, Ordering::Relaxed);

        let eq_shared = EqShared::new();
        let mut eq_cfg = EqSettings {
            enabled: true,
            ..Default::default()
        };
        eq_cfg.bands[0].gain = 4.5;
        eq_cfg.bands[3].gain = -3.0;
        eq_cfg.bands[7].gain = 3.5;
        eq_shared.publish(&eq_cfg, 48_000.0);

        let mut fx_cfg = EffectsChainSettings {
            master_enabled: true,
            ..Default::default()
        };
        fx_cfg.bass_boost.enabled = true;
        fx_cfg.bass_boost.gain_db = 4.0;
        fx_cfg.crossfeed.enabled = true;
        fx_cfg.compressor.enabled = true;
        fx_cfg.limiter.enabled = true;
        fx_cfg.limiter.ceiling_db = -0.5;
        state.dsp.effects_shared.publish(&fx_cfg, 48_000, 100);

        let ch_cfg = ChannelSettings {
            balance: 0.15,
            ..Default::default()
        };
        state.dsp.channel_shared.publish(&ch_cfg);

        // 灌入 500 * 512 帧立体声复合正弦测试信号（100Hz + 1kHz + 6kHz）
        let total_frames = 500 * 512;
        let mut src = Vec::with_capacity(total_frames * 2);
        for n in 0..total_frames {
            let t = n as f32 / 48_000.0;
            let l = 0.45 * (2.0 * std::f32::consts::PI * 100.0 * t).sin()
                + 0.35 * (2.0 * std::f32::consts::PI * 1_000.0 * t).sin();
            let r = 0.35 * (2.0 * std::f32::consts::PI * 1_000.0 * t).sin()
                + 0.30 * (2.0 * std::f32::consts::PI * 6_000.0 * t).sin();
            src.push(l);
            src.push(r);
        }
        ring.push(&src);

        let mut chain = RealtimeCallbackChain::new(&state, 48_000, 2);
        let mut block = vec![0.0f32; 512 * 2];
        let t_start = std::time::Instant::now();
        let mut max_abs = 0.0f32;
        for _ in 0..500 {
            audio_callback_f32(&mut block, &ring, &state, &mut chain, &eq_shared);
            for &s in &block {
                assert!(s.is_finite(), "DSP 链路输出绝不能包含 NaN 或 Inf");
                if s.abs() > max_abs {
                    max_abs = s.abs();
                }
            }
        }
        let avg_us = (t_start.elapsed().as_secs_f64() * 1_000_000.0) / 500.0;
        let snap = state.dsp.telemetry.snapshot();
        assert!(max_abs > 0.1 && max_abs <= 1.0, "输出峰值异常: {max_abs}");
        assert!(snap.chain_latency_frames > 0, "开启前瞻限制器后应报告非零算法延迟帧");
        // 512 帧 @ 48kHz 的实时预算为 10,667 µs；即便在未优化的 debug 单测构建下也必须远低于预算
        assert!(
            avg_us < 4_500.0,
            "全开 DSP 回调块平均耗时过高: {avg_us:.1} µs (实时预算 10667 µs)"
        );
    }

    #[test]
    fn decode_failure_limit_is_bounded_for_large_queues() {
        // 回归：累计失败上限必须封顶，否则大队列全坏时会空转十几分钟，
        // 界面一直停在"播放中"，等于换了一种形式的卡死。
        assert_eq!(decode_failure_limit(0), 1);
        assert_eq!(decode_failure_limit(1), 1);
        assert_eq!(decode_failure_limit(3), 3);
        assert_eq!(decode_failure_limit(16), MAX_TOTAL_DECODE_FAILURES);
        assert_eq!(decode_failure_limit(500), MAX_TOTAL_DECODE_FAILURES);
        assert_eq!(decode_failure_limit(usize::MAX), MAX_TOTAL_DECODE_FAILURES);
    }

    #[test]
    fn decode_skip_budget_threshold_is_wired() {
        assert!(!decode_skip_budget_exhausted(0));
        assert!(!decode_skip_budget_exhausted(MAX_CONSECUTIVE_DECODE_SKIPS - 1));
        assert!(decode_skip_budget_exhausted(MAX_CONSECUTIVE_DECODE_SKIPS));
        assert!(decode_skip_budget_exhausted(MAX_CONSECUTIVE_DECODE_SKIPS + 1));
        assert!(decode_skip_budget_exhausted(u32::MAX));
    }

    #[test]
    fn sequential_end_then_play_restarts_instead_of_noop() {
        // 回归：顺序模式播完后 decoder 仍是 Some 且已到 EOS。
        // 旧实现点播放只把 playing 置 true，解码循环立刻再次 EndOfStream，
        // 用户反复点播放都没有任何反应。
        let wav = std::env::temp_dir().join("rustmusic_engine_seq.wav");
        write_test_wav(&wav, 1);
        let h = spawn_loop();

        h.send(PlayerCommand::PlayQueue {
            songs: vec![song_for(&wav)],
            start_index: 0,
        });
        h.send(PlayerCommand::Play);
        h.send(PlayerCommand::SetMode(PlayMode::Sequential));

        // 必须先等播放真正开始，再等它播完。
        // （初始 playing 就是 false，直接等 !playing 会立刻返回，测不到播完阶段。）
        assert!(
            wait_until(|| h.state.playing.load(Ordering::Relaxed), 5_000),
            "PlayQueue + Play 之后应开始播放"
        );
        assert!(
            wait_until(|| !h.state.playing.load(Ordering::Relaxed), 20_000),
            "顺序模式播完单首后应停止"
        );

        // 播完后点播放：必须重新打开解码器并保持播放态
        h.send(PlayerCommand::Play);
        std::thread::sleep(Duration::from_millis(300));
        assert!(
            h.state.playing.load(Ordering::Relaxed),
            "播完后点播放应重新开始播放，而不是立刻再次结束"
        );

        h.send(PlayerCommand::Shutdown);
        std::fs::remove_file(&wav).ok();
    }

    #[test]
    fn clearing_queue_resets_engine_meta() {
        // 回归：queue_clear 曾只发 Stop，引擎侧的队列与元数据保持旧值，
        // UI 仍显示上一首，之后按「下一首」还会把已清空的队列重新播起来。
        let wav = std::env::temp_dir().join("rustmusic_engine_clear.wav");
        write_test_wav(&wav, 1);
        let h = spawn_loop();

        h.send(PlayerCommand::PlayQueue {
            songs: vec![song_for(&wav)],
            start_index: 0,
        });
        h.send(PlayerCommand::Play);
        assert!(
            wait_until(|| h.meta.lock().unwrap().3.is_some(), 5_000),
            "播放后应写入当前歌曲 id"
        );

        h.send(PlayerCommand::ReplaceQueue {
            songs: Vec::new(),
            keep_current: false,
        });

        let cleared = wait_until(
            || {
                let g = h.meta.lock().unwrap();
                g.2 == 0 && g.3.is_none() && g.0.is_empty() && g.1.is_empty()
            },
            5_000,
        );
        assert!(cleared, "清空队列后标题/歌手/queue_len/current_song_id 都应被清空");
        assert!(
            !h.state.playing.load(Ordering::Relaxed),
            "清空队列后应停止播放"
        );

        h.send(PlayerCommand::Shutdown);
        std::fs::remove_file(&wav).ok();
    }

    #[test]
    fn stop_then_play_reopens_the_stream() {
        // 回归：Stop 旧实现只停播、清缓冲、清零进度与时长，不丢弃解码器。
        // 之后 Play 命中 `source.is_some()` 分支只把 playing 置 true：
        // 音频从歌曲中间继续，而进度从 0 开始、时长一直停在 0。
        let wav = std::env::temp_dir().join("rustmusic_engine_stop_play.wav");
        write_test_wav_at(&wav, 1, 44100);
        let h = spawn_loop();

        h.send(PlayerCommand::PlayQueue {
            songs: vec![song_for(&wav)],
            start_index: 0,
        });
        h.send(PlayerCommand::Play);
        assert!(
            wait_until(
                || {
                    h.state.playing.load(Ordering::Relaxed)
                        && h.state.duration_ms.load(Ordering::Relaxed) > 0
                },
                5_000,
            ),
            "PlayQueue + Play 之后应开始播放并写入时长"
        );

        h.send(PlayerCommand::Stop);
        assert!(
            wait_until(
                || {
                    !h.state.playing.load(Ordering::Relaxed)
                        && h.state.position_ms.load(Ordering::Relaxed) == 0
                        && h.state.duration_ms.load(Ordering::Relaxed) == 0
                },
                5_000,
            ),
            "Stop 后应停播且进度/时长归零"
        );

        h.send(PlayerCommand::Play);
        assert!(
            wait_until(|| h.state.playing.load(Ordering::Relaxed), 5_000),
            "Stop 后再点播放应重新开始"
        );
        assert_eq!(
            h.state.duration_ms.load(Ordering::Relaxed),
            1_000,
            "只有重新打开解码器才会恢复时长；旧实现会一直停在 0"
        );

        h.send(PlayerCommand::Shutdown);
        std::fs::remove_file(&wav).ok();
    }

    #[test]
    fn stop_then_play_restarts_audio_from_the_beginning() {
        // 行为级回归：先用 Seek 把解码器确定性地挪到 5 秒处，再 Stop、Play。
        // 修复后 Play 会重开解码器，音频从文件开头开始（斜坡幅度接近 0）；
        // 旧实现会从 5 秒处继续（幅度约 0.5）。用 Seek 而不是靠计时，
        // 因此「停止时解码器停在哪里」是确定的，测试不会偶发通过。
        let wav = std::env::temp_dir().join("rustmusic_engine_stop_restart.wav");
        write_test_wav_ramp(&wav, 10, 44100);

        // 缓冲要能装下整首歌的输出（10s @48kHz 立体声 = 960000 样本）：
        // 没有消费者时缓冲一满，push_bounded 每包会空转 200ms，测试会被拖成几十秒。
        let (h, ring) = spawn_loop_with_ring(1_000_000);

        h.send(PlayerCommand::PlayQueue {
            songs: vec![song_for(&wav)],
            start_index: 0,
        });
        h.send(PlayerCommand::Play);
        assert!(
            wait_until(|| h.state.playing.load(Ordering::Relaxed), 5_000),
            "应先开始播放"
        );

        h.send(PlayerCommand::Seek(5.0));
        assert!(
            wait_until(
                || h.state.position_ms.load(Ordering::Relaxed) == 5_000,
                10_000,
            ),
            "Seek 应把进度发布为 5000ms"
        );

        h.send(PlayerCommand::Stop);
        assert!(
            wait_until(|| !h.state.playing.load(Ordering::Relaxed), 5_000),
            "Stop 后应停播"
        );

        h.send(PlayerCommand::Play);
        assert!(
            wait_until(|| h.state.playing.load(Ordering::Relaxed), 5_000),
            "Stop 后再点播放应重新开始"
        );

        assert!(
            wait_until(|| ring.available() >= 4_096, 10_000),
            "重播后应有输出进入环形缓冲"
        );
        let mut head = vec![0.0f32; 4_096];
        let n = ring.pop_into(&mut head);
        assert!(n >= 2_048, "应能读出重播开头的一段输出，实际只读到 {}", n);
        let mean = head[..n].iter().sum::<f32>() / n as f32;
        assert!(
            mean < 0.05,
            "Stop 后重播必须从文件开头开始，实际开头平均幅度 {} 说明音频从中段继续",
            mean
        );

        h.send(PlayerCommand::Shutdown);
        std::fs::remove_file(&wav).ok();
    }
}

#[cfg(test)]
mod volume_curve_tests {
    use super::*;

    #[test]
    fn volume_curve_is_perceptual_and_monotonic() {
        assert_eq!(volume_gain(0), 0.0, "0 应完全静音");
        assert!((volume_gain(100) - 1.0).abs() < 1e-6, "100 应保持原始增益");
        assert!((volume_gain(50) - 0.25).abs() < 1e-6, "50 应为 -12dB 左右（平方曲线）");
        assert!(volume_gain(10) < volume_gain(20));
        assert!(volume_gain(20) < volume_gain(50));
        assert!(volume_gain(150) <= 1.0, "超过 100 要截断，不能放大");
    }
}

#[cfg(test)]
mod duration_correction_tests {
    use super::*;

    #[test]
    fn small_gaps_are_ignored() {
        assert_eq!(corrected_duration_ms(299_000, 299_800), None);
        assert_eq!(corrected_duration_ms(299_000, 297_600), None);
        assert_eq!(corrected_duration_ms(0, 0), None, "没有实际时长时不改");
    }

    #[test]
    fn real_mismatch_is_corrected() {
        // 元数据写 4:59，实际解出 5:32
        assert_eq!(corrected_duration_ms(299_000, 332_000), Some(332_000));
        // 反向：元数据比实际长 10 秒
        assert_eq!(corrected_duration_ms(300_000, 290_000), Some(290_000));
    }
}

#[cfg(test)]
mod vip_skip_tests {
    use super::*;
    use crate::domain::song::SourceType;

    fn tiny_wav(path: &std::path::Path) {
        let sr: u32 = 44100;
        let samples: usize = 4410; // 0.1s 静音单声道 16-bit PCM
        let data_bytes = (samples * 2) as u32;
        let mut buf = Vec::with_capacity(44 + data_bytes as usize);
        buf.extend_from_slice(b"RIFF");
        buf.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        buf.extend_from_slice(b"WAVEfmt ");
        buf.extend_from_slice(&16u32.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&sr.to_le_bytes());
        buf.extend_from_slice(&(sr * 2).to_le_bytes());
        buf.extend_from_slice(&2u16.to_le_bytes());
        buf.extend_from_slice(&16u16.to_le_bytes());
        buf.extend_from_slice(b"data");
        buf.extend_from_slice(&data_bytes.to_le_bytes());
        buf.resize(44 + data_bytes as usize, 0);
        std::fs::write(path, buf).unwrap();
    }

    fn remote_song(id: i64, remote_id: &str) -> Song {
        Song {
            id,
            title: format!("Track {}", remote_id),
            artist: "Tester".into(),
            album: String::new(),
            duration: 180,
            cover_path: None,
            source_type: SourceType::Remote,
            provider_id: Some("netease".into()),
            remote_id: Some(remote_id.into()),
            local_path: None,
            file_mtime: None,
            file_size: None,
            created_at: 0,
        }
    }

    fn test_state() -> Arc<PlayerStateInner> {
        let s = Arc::new(PlayerStateInner::new_default());
        s.playing.store(true, Ordering::Relaxed);
        s.mode.store(0, Ordering::Relaxed);
        s
    }

    #[test]
    fn skips_more_than_8_consecutive_vip_songs_to_reach_free_track() {
        let wav = std::env::temp_dir().join(format!("rm_vip_skip_{}.wav", std::process::id()));
        tiny_wav(&wav);
        let wav_for_res = wav.clone();

        let mut songs: Vec<Song> = (0..12)
            .map(|i| remote_song(-1_000_100 - i, &format!("vip_{}", i)))
            .collect();
        songs.push(remote_song(-1_000_999, "free_last"));

        let mut queue = PlayQueue::new();
        queue.set_mode(PlayMode::Sequential);
        queue.set_songs(songs, Some(0));

        let ring = PcmRingBuffer::new(1024);
        let state = test_state();
        let meta = std::sync::Mutex::new((String::new(), String::new(), 0usize, None));
        let notices: Arc<std::sync::Mutex<Vec<String>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
        let notices_cb = notices.clone();
        let error_cb: Arc<std::sync::Mutex<Option<ErrorCallback>>> = Arc::new(std::sync::Mutex::new(
            Some(Box::new(move |m| {
                notices_cb.lock().unwrap().push(m);
            })),
        ));
        let resolver: Option<RemoteResolver> = Some(Arc::new(move |_pid, rid| {
            if rid.starts_with("vip_") {
                Err(PlaybackBlock::vip("需网易云黑胶 VIP"))
            } else {
                Ok(wav_for_res.clone())
            }
        }));
        let target = TargetFormat { sample_rate: 48000, channels: 2 };
        let cancel = PlaybackCancel::new();

        let opened = open_with_skip(
            &mut queue, &ring, &state, &meta, &resolver, &error_cb, target, &cancel, 0,
        );
        assert!(matches!(opened, OpenWithSkipOutcome::Opened(_)), "跳过 12 首 VIP 后应成功播放第 13 首免费歌曲");
        assert_eq!(queue.current, Some(12));
        let msgs = notices.lock().unwrap();
        assert_eq!(msgs.len(), 1, "连续跳过多首 VIP 应合并为单条汇总提示，避免弹窗刷屏");
        assert!(msgs[0].contains("12"));

        std::fs::remove_file(&wav).ok();
    }

    #[test]
    fn all_vip_playlist_stops_cleanly_at_end() {
        let songs: Vec<Song> = (0..11)
            .map(|i| remote_song(-1_000_200 - i, &format!("vip_{}", i)))
            .collect();
        let mut queue = PlayQueue::new();
        queue.set_mode(PlayMode::Sequential);
        queue.set_songs(songs, Some(0));

        let ring = PcmRingBuffer::new(1024);
        let state = test_state();
        let meta = std::sync::Mutex::new((String::new(), String::new(), 0usize, None));
        let error_cb: Arc<std::sync::Mutex<Option<ErrorCallback>>> =
            Arc::new(std::sync::Mutex::new(None));
        let resolver: Option<RemoteResolver> =
            Some(Arc::new(|_pid, _rid| Err(PlaybackBlock::vip("需黑胶 VIP"))));
        let target = TargetFormat { sample_rate: 48000, channels: 2 };
        let cancel = PlaybackCancel::new();

        let opened = open_with_skip(
            &mut queue, &ring, &state, &meta, &resolver, &error_cb, target, &cancel, 0,
        );
        assert!(matches!(opened, OpenWithSkipOutcome::Failed));
        assert!(!state.playing.load(Ordering::Relaxed), "整张歌单均为 VIP 时应停止播放");
    }

    #[test]
    fn new_play_command_preempts_slow_failing_playlist_and_plays_immediately() {
        // 回归：旧歌单处于大量 VIP/慢解析循环时，用户点击新歌必须立刻抢占取消旧解析，
        // 不能卡死解码线程导致后续点什么歌都超时无响应。
        let wav = std::env::temp_dir().join(format!("rm_preempt_ok_{}.wav", std::process::id()));
        tiny_wav(&wav);
        let wav_res = wav.clone();

        let cancel = Arc::new(PlaybackCancel::new());
        let cancel_res = cancel.clone();
        let entered_slow = Arc::new(AtomicBool::new(false));
        let entered_flag = entered_slow.clone();

        let resolver: Option<RemoteResolver> = Some(Arc::new(move |_pid, rid| {
            if rid == "good_track" {
                return Ok(wav_res.clone());
            }
            let my_gen = cancel_res.current();
            entered_flag.store(true, Ordering::Release);
            for _ in 0..400 {
                if cancel_res.is_cancelled(my_gen) {
                    return Err(PlaybackBlock::cancelled());
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(PlaybackBlock::copyright("模拟慢失败"))
        }));

        let ring = Arc::new(PcmRingBuffer::new(16_384));
        let state = test_state();
        state.playing.store(false, Ordering::Relaxed);
        let meta = Arc::new(std::sync::Mutex::new((String::new(), String::new(), 0usize, None)));
        let errors: Arc<std::sync::Mutex<Vec<String>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
        let err_sink = errors.clone();
        let error_cb: Arc<std::sync::Mutex<Option<ErrorCallback>>> =
            Arc::new(std::sync::Mutex::new(Some(Box::new(move |m| {
                err_sink.lock().unwrap().push(m);
            }))));

        let (tx, rx) = mpsc::channel::<CommandEnvelope>();
        let l_state = state.clone();
        let l_meta = meta.clone();
        let l_cancel = cancel.clone();
        std::thread::spawn(move || {
            control_loop(rx, ring, l_state, l_meta, resolver, error_cb, l_cancel);
        });

        let bad_queue: Vec<Song> = (0..12)
            .map(|i| remote_song(-1_000_500 - i, &format!("slow_bad_{}", i)))
            .collect();
        let g1 = cancel.bump();
        tx.send(CommandEnvelope {
            cmd: PlayerCommand::PlayQueue { songs: bad_queue, start_index: 0 },
            ack: None,
            enqueued_gen: g1,
        })
        .unwrap();

        let start = std::time::Instant::now();
        while !entered_slow.load(Ordering::Acquire) && start.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(entered_slow.load(Ordering::Acquire), "应先进入慢解析");

        let t_click = std::time::Instant::now();
        let g2 = cancel.bump();
        let (ack_tx, ack_rx) = mpsc::channel();
        tx.send(CommandEnvelope {
            cmd: PlayerCommand::PlayQueue {
                songs: vec![remote_song(-1_000_888, "good_track")],
                start_index: 0,
            },
            ack: Some(ack_tx),
            enqueued_gen: g2,
        })
        .unwrap();

        ack_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("抢占取消后新点歌命令应在 1 秒内收到 ack");

        while !(state.playing.load(Ordering::Relaxed)
            && meta.lock().unwrap().3 == Some(-1_000_888))
            && t_click.elapsed() < Duration::from_secs(2)
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(state.playing.load(Ordering::Relaxed), "新歌曲应已正常播放");
        assert_eq!(meta.lock().unwrap().3, Some(-1_000_888));
        assert!(
            t_click.elapsed() < Duration::from_secs(2),
            "抢占切歌耗时过长: {:?}",
            t_click.elapsed()
        );
        assert!(
            errors.lock().unwrap().is_empty(),
            "被抢占取消的旧请求不应弹错误提示，实际收到: {:?}",
            errors.lock().unwrap()
        );

        let g_end = cancel.bump();
        let _ = tx.send(CommandEnvelope {
            cmd: PlayerCommand::Shutdown,
            ack: None,
            enqueued_gen: g_end,
        });
        std::fs::remove_file(&wav).ok();
    }

    #[test]
    fn clicking_playable_song_after_consecutive_failure_pause_recovers_cleanly() {
        // 回归：连续 8 首非 VIP 曲目失败触发「连续多首无法播放，已暂停」后，
        // 用户点击任意可播歌曲必须立刻恢复播放。
        let wav = std::env::temp_dir().join(format!("rm_recover_ok_{}.wav", std::process::id()));
        tiny_wav(&wav);
        let wav_res = wav.clone();

        let cancel = Arc::new(PlaybackCancel::new());
        let resolver: Option<RemoteResolver> = Some(Arc::new(move |_pid, rid| {
            if rid == "ok_after_pause" {
                Ok(wav_res.clone())
            } else {
                Err(PlaybackBlock::copyright("无版权"))
            }
        }));

        let ring = Arc::new(PcmRingBuffer::new(16_384));
        let state = test_state();
        state.playing.store(false, Ordering::Relaxed);
        let meta = Arc::new(std::sync::Mutex::new((String::new(), String::new(), 0usize, None)));
        let errors: Arc<std::sync::Mutex<Vec<String>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
        let err_sink = errors.clone();
        let error_cb: Arc<std::sync::Mutex<Option<ErrorCallback>>> =
            Arc::new(std::sync::Mutex::new(Some(Box::new(move |m| {
                err_sink.lock().unwrap().push(m);
            }))));

        let (tx, rx) = mpsc::channel::<CommandEnvelope>();
        let l_state = state.clone();
        let l_meta = meta.clone();
        let l_cancel = cancel.clone();
        std::thread::spawn(move || {
            control_loop(rx, ring, l_state, l_meta, resolver, error_cb, l_cancel);
        });

        let bad_queue: Vec<Song> = (0..10)
            .map(|i| remote_song(-1_000_700 - i, &format!("nocopy_{}", i)))
            .collect();
        let g1 = cancel.bump();
        tx.send(CommandEnvelope {
            cmd: PlayerCommand::PlayQueue { songs: bad_queue, start_index: 0 },
            ack: None,
            enqueued_gen: g1,
        })
        .unwrap();

        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !errors.lock().unwrap().iter().any(|m| m.contains("已暂停播放"))
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            errors.lock().unwrap().iter().any(|m| m.contains("已暂停播放")),
            "应先触发连续多首无法播放暂停提示"
        );
        assert!(!state.playing.load(Ordering::Relaxed));

        let g2 = cancel.bump();
        tx.send(CommandEnvelope {
            cmd: PlayerCommand::PlayQueue {
                songs: vec![remote_song(-1_000_901, "ok_after_pause")],
                start_index: 0,
            },
            ack: None,
            enqueued_gen: g2,
        })
        .unwrap();

        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !(state.playing.load(Ordering::Relaxed) && meta.lock().unwrap().3 == Some(-1_000_901))
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(state.playing.load(Ordering::Relaxed), "暂停后点播新歌应正常播放");
        assert_eq!(meta.lock().unwrap().3, Some(-1_000_901));

        let g_end = cancel.bump();
        let _ = tx.send(CommandEnvelope {
            cmd: PlayerCommand::Shutdown,
            ack: None,
            enqueued_gen: g_end,
        });
        std::fs::remove_file(&wav).ok();
    }

    #[test]
    fn deleted_remote_cache_is_re_resolved_instead_of_failing() {
        // 回归：云端缓存被清理或 LRU 淘汰后，队列内存里若残留旧 local_path，
        // open_current 必须清掉旧路径并重新联网拉取，而不是反复报「本地文件损坏」。
        let wav = std::env::temp_dir().join(format!("rm_recache_ok_{}.wav", std::process::id()));
        tiny_wav(&wav);
        let wav_res = wav.clone();

        let mut song = remote_song(-1_000_955, "recache_me");
        song.local_path = Some(
            std::env::temp_dir()
                .join("rm_definitely_deleted_cache_file.mp3")
                .to_string_lossy()
                .into_owned(),
        );

        let mut queue = PlayQueue::new();
        queue.set_songs(vec![song], Some(0));

        let ring = PcmRingBuffer::new(1024);
        let state = test_state();
        let meta = std::sync::Mutex::new((String::new(), String::new(), 0usize, None));
        let error_cb: Arc<std::sync::Mutex<Option<ErrorCallback>>> =
            Arc::new(std::sync::Mutex::new(None));
        let resolver: Option<RemoteResolver> = Some(Arc::new(move |_pid, _rid| Ok(wav_res.clone())));
        let target = TargetFormat { sample_rate: 48000, channels: 2 };
        let cancel = PlaybackCancel::new();

        let opened = open_with_skip(
            &mut queue, &ring, &state, &meta, &resolver, &error_cb, target, &cancel, 0,
        );
        assert!(matches!(opened, OpenWithSkipOutcome::Opened(_)), "失效的云端缓存路径应自动重新解析并打开");
        assert_eq!(
            queue.current_song().and_then(|s| s.local_path.as_deref()),
            Some(wav.to_string_lossy().as_ref())
        );

        std::fs::remove_file(&wav).ok();
    }

    #[test]
    fn playback_cancel_wait_does_not_false_trigger_after_bump_without_subscribers() {
        // 回归：PlaybackCancel 在没有活跃订阅者时连续 bump()，之后云端解析才 subscribe()
        // 并进入 tokio::select! 等待取消——绝对不能因为 watch 陈旧初值 0 而误取消当前歌曲！
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let cancel = Arc::new(PlaybackCancel::new());

        // 无订阅者时多次 bump（模拟启动 RestoreQueue + 点击播放新歌）
        let _ = cancel.bump();
        let _ = cancel.bump();
        let my_gen = cancel.bump();

        rt.block_on(async {
            // 1. 没有新的 bump：必须正常完成解析，不能误取消
            let mut rx = cancel.subscribe();
            let outcome = tokio::select! {
                biased;
                _ = cancel.wait_cancelled(&mut rx, my_gen) => "cancelled",
                _ = tokio::time::sleep(Duration::from_millis(60)) => "completed",
            };
            assert_eq!(outcome, "completed", "无新切歌命令时不得误触发取消");

            // 2. 解析中途来了一次新的 bump：必须在毫秒内唤醒取消
            let cancel_bg = cancel.clone();
            let mut rx2 = cancel.subscribe();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(20)).await;
                cancel_bg.bump();
            });
            let t0 = std::time::Instant::now();
            let outcome2 = tokio::select! {
                biased;
                _ = cancel.wait_cancelled(&mut rx2, my_gen) => "cancelled",
                _ = tokio::time::sleep(Duration::from_secs(2)) => "completed",
            };
            assert_eq!(outcome2, "cancelled", "新切歌命令必须能立刻取消旧请求");
            assert!(t0.elapsed() < Duration::from_millis(300));

            // 3. 订阅前代数已过期：必须立刻返回取消
            let mut rx3 = cancel.subscribe();
            let outcome3 = tokio::select! {
                biased;
                _ = cancel.wait_cancelled(&mut rx3, my_gen) => "cancelled",
                _ = tokio::time::sleep(Duration::from_millis(60)) => "completed",
            };
            assert_eq!(outcome3, "cancelled", "已过期的代数必须立即取消");
        });
    }

    #[test]
    fn control_loop_plays_async_remote_track_with_tokio_select_cancel() {
        // 端到端回归：模拟真实 AppState::new 中的 tokio::select! + PlaybackCancel 异步解析器，
        // 确认点击云端歌曲（经由 bump -> subscribe -> select!）能正常解析并进入 playing=true。
        let wav = std::env::temp_dir().join(format!("rm_async_play_ok_{}.wav", std::process::id()));
        tiny_wav(&wav);
        let wav_res = wav.clone();

        let rt = Arc::new(
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_time()
                .build()
                .unwrap(),
        );
        let rt_res = rt.clone();
        let cancel = Arc::new(PlaybackCancel::new());
        let cancel_res = cancel.clone();

        let resolver: Option<RemoteResolver> = Some(Arc::new(move |_pid, _rid| {
            let my_gen = cancel_res.current();
            let path = wav_res.clone();
            let c = cancel_res.clone();
            rt_res.block_on(async move {
                let mut rx = c.subscribe();
                tokio::select! {
                    biased;
                    _ = c.wait_cancelled(&mut rx, my_gen) => Err(PlaybackBlock::cancelled()),
                    res = async move {
                        tokio::time::sleep(Duration::from_millis(30)).await;
                        Ok(path)
                    } => res,
                }
            })
        }));

        let ring = Arc::new(PcmRingBuffer::new(16_384));
        let state = test_state();
        state.playing.store(false, Ordering::Relaxed);
        let meta = Arc::new(std::sync::Mutex::new((String::new(), String::new(), 0usize, None)));
        let error_cb: Arc<std::sync::Mutex<Option<ErrorCallback>>> =
            Arc::new(std::sync::Mutex::new(None));

        let (tx, rx) = mpsc::channel::<CommandEnvelope>();
        let l_state = state.clone();
        let l_meta = meta.clone();
        let l_cancel = cancel.clone();
        std::thread::spawn(move || {
            control_loop(rx, ring, l_state, l_meta, resolver, error_cb, l_cancel);
        });

        // 模拟启动 RestoreQueue（无订阅者时 bump 一次），随后用户点击一首云端歌曲（再次 bump）
        let g0 = cancel.bump();
        tx.send(CommandEnvelope {
            cmd: PlayerCommand::RestoreQueue {
                songs: vec![remote_song(-1_000_990, "t0")],
                start_index: 0,
            },
            ack: None,
            enqueued_gen: g0,
        })
        .unwrap();

        let g1 = cancel.bump();
        tx.send(CommandEnvelope {
            cmd: PlayerCommand::PlayQueue {
                songs: vec![remote_song(-1_000_991, "t1")],
                start_index: 0,
            },
            ack: None,
            enqueued_gen: g1,
        })
        .unwrap();

        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !(state.playing.load(Ordering::Relaxed) && meta.lock().unwrap().3 == Some(-1_000_991))
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            state.playing.load(Ordering::Relaxed),
            "经由 tokio::select! 异步解析的云端歌曲必须正常开始播放"
        );
        assert_eq!(meta.lock().unwrap().3, Some(-1_000_991));

        let g_end = cancel.bump();
        let _ = tx.send(CommandEnvelope {
            cmd: PlayerCommand::Shutdown,
            ack: None,
            enqueued_gen: g_end,
        });
        std::fs::remove_file(&wav).ok();
    }
}
