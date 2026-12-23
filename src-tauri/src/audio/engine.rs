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

use super::decoder::{DecodeOutcome, StreamDecoder};
use super::eq::{EqProcessor, EqSettings, EqShared};
use super::replaygain::{gain_for_file, RgMode};
use super::queue::{PlayMode, PlayQueue};
use super::resampler::Resampler;
use super::ring_buffer::PcmRingBuffer;
use crate::domain::song::Song;
use crate::domain::{BlockReason, PlaybackBlock};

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
    /// CPAL 输出流是否曾发生致命错误（设备拔出 / WASAPI 流失效）。
    /// 下次下发播放命令时自动重建输出流，避免之后点击任何歌曲都无声卡死。
    stream_broken: AtomicBool,
}

impl PlayerStateInner {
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
    eq_settings: std::sync::Mutex<EqSettings>,
    state: Arc<PlayerStateInner>,
    cmd_tx: Sender<CommandEnvelope>,
    /// 保存标题/艺术家（非原子，用 Mutex；仅低频访问，不在音频回调中）
    meta: Arc<std::sync::Mutex<(String, String, usize, Option<i64>)>>,
    /// 播放错误回调（由上层注入，用于向 UI 推送"某首歌无法播放"）
    error_cb: Arc<std::sync::Mutex<Option<ErrorCallback>>>,
    /// 输出流：换设备时整体替换，所以放在 Mutex 里
    output: std::sync::Mutex<Option<cpal::Stream>>,
    /// 当前实际使用的输出设备（回读给设置页）
    current_device: std::sync::Mutex<OutputDevice>,
    /// 用户首选输出设备 id（输出流异常自愈时优先重建该设备）
    preferred_device: std::sync::Mutex<Option<String>>,
    /// 抢占取消令牌：新切歌/暂停/停止命令入队前立即打断正在进行的云端解析/下载
    cancel: Arc<PlaybackCancel>,
}

/// 可选的输出设备。
///
/// id 是 cpal 0.18 的 DeviceId 字符串（host:设备id），用来跨启动稳定地记住选择；
/// name 只用于界面展示——设备名可能重复也可能带后缀，不适合当主键。
#[derive(Debug, Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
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

fn describe(device: &cpal::Device, is_default: bool) -> OutputDevice {
    OutputDevice {
        id: device_key(device).unwrap_or_default(),
        name: device_label(device),
        is_default,
    }
}

impl AudioEngine {
    /// 创建引擎：初始化 CPAL 输出 + 启动常驻解码控制线程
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
        let state = Arc::new(PlayerStateInner {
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
        });
        let meta = Arc::new(std::sync::Mutex::new((String::new(), String::new(), 0usize, None)));
        let error_cb: Arc<std::sync::Mutex<Option<ErrorCallback>>> =
            Arc::new(std::sync::Mutex::new(None));

        // 均衡器：系数无锁发布给回调，设置本身由命令线程持有
        let eq = Arc::new(EqShared::new());
        eq.publish(&EqSettings::default(), state.sample_rate.load(Ordering::Relaxed) as f32);

        // 构建 CPAL 输出流（指定设备不存在时自动回退到系统默认）
        let preferred = device.filter(|s| !s.is_empty());
        let (stream, actual_device) = Self::build_output_stream(
            ring.clone(),
            state.clone(),
            error_cb.clone(),
            eq.clone(),
            preferred.as_deref(),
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
            eq_settings: std::sync::Mutex::new(EqSettings::default()),
            state,
            cmd_tx,
            meta,
            error_cb,
            output: std::sync::Mutex::new(Some(stream)),
            current_device: std::sync::Mutex::new(actual_device),
            preferred_device: std::sync::Mutex::new(preferred),
            cancel,
        })
    }

    /// 输出流错误处理。
    ///
    /// 只有流已经不可用的错误才停止播放态并通知 UI，避免「完全静音但 UI 仍显示
    /// 播放中、进度冻结」而用户无从判断原因。
    /// 欠载（Xrun）、设备自动改路由、设备暂时被占用、实时优先级被拒这几种情况
    /// 流仍然可用，只记录日志——否则一次抖动就会把音乐中断。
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
            state.playing.store(false, Ordering::Relaxed);
            state.stream_broken.store(true, Ordering::Release);
            if let Ok(slot) = error_cb.lock() {
                if let Some(cb) = slot.as_ref() {
                    cb(format!("音频输出设备异常：{}", e));
                }
            }
        }
    }

    /// 构建音频输出：回调只读取环形缓冲并应用音量
    fn build_output_stream(
        ring: Arc<PcmRingBuffer>,
        state: Arc<PlayerStateInner>,
        error_cb: Arc<std::sync::Mutex<Option<ErrorCallback>>>,
        eq: Arc<EqShared>,
        device_name: Option<&str>,
    ) -> Result<(cpal::Stream, OutputDevice), String> {
        let host = cpal::default_host();
        let default_device = host.default_output_device();
        let default_key = default_device.as_ref().and_then(device_key);
        // 指定了设备就按 DeviceId 找（名字会重复、也可能变）；找不到 / 没指定都用系统默认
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
        let supported = device
            .default_output_config()
            .map_err(|e| format!("获取音频输出配置失败: {}", e))?;
        let sample_rate = supported.sample_rate();
        let channels = supported.channels() as u32;
        state.sample_rate.store(sample_rate, Ordering::Relaxed);
        state.channels.store(channels, Ordering::Relaxed);
        let sample_format = supported.sample_format();
        let stream_config: cpal::StreamConfig = supported.config();

        let build_result = match sample_format {
            cpal::SampleFormat::F32 => {
                let r = ring.clone();
                let s = state.clone();
                let e = eq.clone();
                let mut filter = EqProcessor::new(channels as usize);
                device.build_output_stream(
                    stream_config,
                    move |data: &mut [f32], _| {
                        audio_callback_f32(data, &r, &s, &mut filter, &e);
                    },
                    Self::stream_error_handler(state.clone(), error_cb.clone()),
                    None,
                )
            }
            cpal::SampleFormat::I16 => {
                let r = ring.clone();
                let s = state.clone();
                let e = eq.clone();
                let mut filter = EqProcessor::new(channels as usize);
                // 回调里不能分配：缓冲提到闭包外，长度对上就不动它
                let mut scratch: Vec<f32> = Vec::new();
                device.build_output_stream(
                    stream_config,
                    move |data: &mut [i16], _| {
                        if scratch.len() != data.len() {
                            scratch.resize(data.len(), 0.0);
                        }
                        audio_callback_f32(&mut scratch, &r, &s, &mut filter, &e);
                        for (out, sample) in data.iter_mut().zip(scratch.iter()) {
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
                let mut filter = EqProcessor::new(channels as usize);
                let mut scratch: Vec<f32> = Vec::new();
                device.build_output_stream(
                    stream_config,
                    move |data: &mut [u16], _| {
                        if scratch.len() != data.len() {
                            scratch.resize(data.len(), 0.0);
                        }
                        audio_callback_f32(&mut scratch, &r, &s, &mut filter, &e);
                        for (out, sample) in data.iter_mut().zip(scratch.iter()) {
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
        // 启动流（否则回调不会触发）
        stream.play().map_err(|e| format!("启动音频输出流失败: {}", e))?;
        Ok((stream, actual))
    }

    /// 若输出流曾因设备拔出/WASAPI 失效中断，则在下次播放前自动尝试重建（零开销快路径）
    fn ensure_output_stream(&self) {
        if !self.state.stream_broken.load(Ordering::Acquire) {
            return;
        }
        let wanted = self.preferred_device.lock().ok().and_then(|g| g.clone());
        eprintln!("[audio] 检测到输出流曾异常中断，尝试自动重建音频输出流...");
        if self.set_output_device(wanted).is_ok() || self.set_output_device(None).is_ok() {
            self.state.stream_broken.store(false, Ordering::Release);
            let eq = self.eq_settings();
            self.set_eq(eq);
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

    /// 启动 250ms 状态事件推送线程
    pub fn start_state_events(&self, callback: StateCallback) {
        let state = self.state.clone();
        let meta = self.meta.clone();
        std::thread::Builder::new()
            .name("rustmusic-state-events".into())
            .spawn(move || {
                let mut last: Option<PlayerState> = None;
                loop {
                    std::thread::sleep(Duration::from_millis(250));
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
                    // 只在有变化时推送。旧实现无条件每 250ms 发一次：
                    // 暂停/空闲/停止时每秒 4 次 IPC，前端再整体替换 $state，
                    // 所有依赖播放状态的组件跟着重渲染 4 次/秒，纯属浪费。
                    // 播放中 position_ms 持续变化，所以正常播放不受影响。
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
        self.state.rg_mode.store(mode.as_u32(), Ordering::Relaxed);
        if let Some(path) = self.state.current_path.lock().ok().and_then(|g| g.clone()) {
            apply_replaygain(&self.state, std::path::Path::new(&path));
        }
    }

    /// 当前生效的 ReplayGain 模式
    pub fn replaygain_mode(&self) -> RgMode {
        RgMode::from_u32(self.state.rg_mode.load(Ordering::Relaxed))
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

    /// 切换输出设备（id = None 表示系统默认）。
    ///
    /// 先丢旧流再建新流：两个流同时消费同一个环形缓冲会把音频撕碎。
    /// 新设备建不起来时退回系统默认，避免用户突然完全没声音。
    pub fn set_output_device(&self, id: Option<String>) -> Result<OutputDevice, String> {
        if let Ok(mut slot) = self.output.lock() {
            *slot = None;
        }
        let wanted = id.filter(|s| !s.is_empty());
        if let Ok(mut slot) = self.preferred_device.lock() {
            *slot = wanted.clone();
        }
        let built = Self::build_output_stream(
            self.ring.clone(),
            self.state.clone(),
            self.error_cb.clone(),
            self.eq.clone(),
            wanted.as_deref(),
        );
        match built {
            Ok((stream, actual)) => {
                if let Ok(mut slot) = self.output.lock() {
                    *slot = Some(stream);
                }
                if let Ok(mut slot) = self.current_device.lock() {
                    *slot = actual.clone();
                }
                self.state.stream_broken.store(false, Ordering::Release);
                Ok(actual)
            }
            Err(e) => {
                let fallback = Self::build_output_stream(
                    self.ring.clone(),
                    self.state.clone(),
                    self.error_cb.clone(),
                    self.eq.clone(),
                    None,
                );
                if let Ok((stream, actual)) = fallback {
                    if let Ok(mut slot) = self.output.lock() {
                        *slot = Some(stream);
                    }
                    if let Ok(mut slot) = self.current_device.lock() {
                        *slot = actual;
                    }
                    self.state.stream_broken.store(false, Ordering::Release);
                }
                Err(format!("切换输出设备失败：{}", e))
            }
        }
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

/// 按当前模式给这一首算归一化增益并写入状态。
///
/// 读标签是文件 IO，只在控制线程的换曲路径上做一次，绝不在音频回调里做。
fn apply_replaygain(state: &PlayerStateInner, path: &std::path::Path) {
    let mode = RgMode::from_u32(state.rg_mode.load(Ordering::Relaxed));
    let gain = match mode {
        RgMode::Off => 1.0,
        _ => gain_for_file(path, mode).unwrap_or(1.0),
    };
    state.rg_gain.store(gain.to_bits(), Ordering::Relaxed);
    if (gain - 1.0).abs() > 0.01 {
        eprintln!(
            "[audio] ReplayGain({:?}) {:.2} 倍：{}",
            mode,
            gain,
            path.display()
        );
    }
}

/// 元数据时长与实际解码时长差太多时，以实际为准。
///
/// 常见来源：VBR MP3 没有 Xing 头、带长尾静音、或标签里写错 duration。
/// 不修正的话进度条会一直停在 100%，而时间文本继续往上涨——看着像"时间不会更新只会累加"。
fn corrected_duration_ms(metadata_ms: u64, actual_ms: u64) -> Option<u64> {
    if actual_ms == 0 {
        return None;
    }
    // 1.5 秒以内算解码误差，不值得改
    if actual_ms.abs_diff(metadata_ms) < 1_500 {
        return None;
    }
    Some(actual_ms)
}

/// 音量滑块值（0-100）→ 线性增益。
///
/// 用平方曲线（音频锥形近似）：50 约等于 -12dB，听感上才像"一半"。
/// 线性映射在低音量段变化太猛——一格就能从"几乎听不见"跳到"太响"。
fn volume_gain(volume: u32) -> f32 {
    let v = volume.min(100) as f32 / 100.0;
    v * v
}

/// CPAL 音频回调：无锁读取 + 音量应用，绝不执行 I/O / DB / 等待锁
fn audio_callback_f32(
    data: &mut [f32],
    ring: &PcmRingBuffer,
    state: &PlayerStateInner,
    eq: &mut EqProcessor,
    eq_shared: &EqShared,
) {
    // 暂停时输出静音且不消费缓冲：这样 consumed_samples 冻结（进度不再推进），
    // 且已缓冲的音频保留，恢复播放时能从暂停点无缝继续。
    if !state.playing.load(Ordering::Relaxed) {
        for s in data.iter_mut() {
            *s = 0.0;
        }
        // 暂停时电平归零，波形停止跳动
        state.level.store(0.0f32.to_bits(), Ordering::Relaxed);
        return;
    }
    let n = ring.pop_into(data);
    // 缓冲不足部分填静音（欠载保护）
    if n < data.len() {
        for s in &mut data[n..] {
            *s = 0.0;
        }
    }
    // 均衡器：只处理真正读到的样本；bypass 时内部直接返回
    eq.process(&mut data[..n], eq_shared);

    let muted = state.muted.load(Ordering::Relaxed);
    // ReplayGain 是逐曲增益（默认 1.0），与音量一起做成一次乘法
    let replay_gain = f32::from_bits(state.rg_gain.load(Ordering::Relaxed));
    let gain = if muted {
        0.0
    } else {
        volume_gain(state.volume.load(Ordering::Relaxed)) * replay_gain
    };
    if (gain - 1.0).abs() > f32::EPSILON {
        for s in data.iter_mut() {
            *s *= gain;
        }
    }
    // 输出电平（RMS）：前端用它调制波形柱高度，做出随音乐起伏的效果。
    // 只做一次乘加，不分配、不加锁，放在音频回调里是安全的。
    let mut sum = 0.0f32;
    for s in &data[..n] {
        sum += s * s;
    }
    let rms = if n > 0 { (sum / n as f32).sqrt() } else { 0.0 };
    state.level.store(rms.to_bits(), Ordering::Relaxed);

    // 采样给频谱分析器：只做无锁位写入，零分配、不等待、不做 FFT。
    // 关闭频谱时分析线程自己停工，这里的写入开销可以忽略。
    crate::visualizer::analyzer::tap().push(
        &data[..n],
        state.sample_rate.load(Ordering::Relaxed),
        state.channels.load(Ordering::Relaxed) as usize,
    );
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

/// 一个播放源 = 解码器 + 与它绑定的重采样器。
///
/// 两者同生同灭：任何换解码器的位置都整体替换这个结构，
/// 因此不可能出现「换了解码器但重采样器的相位/历史还留着上一首」的串台问题。
/// 这比在十来个换解码器的位置各写一行 `resampler.reset()` 可靠得多。
struct PlaybackSource {
    decoder: StreamDecoder,
    resampler: Resampler,
}

/// 解码控制线程主循环（常驻，切歌只替换 decoder，不新建线程）
fn control_loop(
    rx: Receiver<CommandEnvelope>,
    ring: Arc<PcmRingBuffer>,
    state: Arc<PlayerStateInner>,
    meta: Arc<std::sync::Mutex<(String, String, usize, Option<i64>)>>,
    resolver: Option<RemoteResolver>,
    error_cb: Arc<std::sync::Mutex<Option<ErrorCallback>>>,
    cancel: Arc<PlaybackCancel>,
) {
    let mut queue = PlayQueue::new();
    let mut source: Option<PlaybackSource> = None;
    let mut target = TargetFormat {
        sample_rate: state.sample_rate.load(Ordering::Relaxed),
        channels: state.channels.load(Ordering::Relaxed) as usize,
    };
    // 重采样输出缓冲（复用，避免每个 packet 分配）
    let mut out_buf: Vec<f32> = Vec::new();
    // 上一次写入的权威进度；暂停时不重算，故进度自然冻结
    let mut last_position_ms = 0u64;
    // 连续 Skip 计数：解码出样本或到达流末尾即清零
    let mut consecutive_skips = 0u32;
    // 累计"解码预算耗尽"次数（连续坏歌计数）。
    // 不能在解码出样本时清零：坏歌重开时仍会先产出几个样本，清零就永远不触发。
    // 只有曲目正常播完（EndOfStream）或换解码器/换队列时才清零。
    let mut decode_failures = 0u32;

    loop {
        // ---- 1. 先一次性排空全部待处理命令并即时回 ack，再按最新意图执行（跳过被抢占的旧耗时打开） ----
        let mut should_break = false;
        let mut preempted_this_tick = false;
        let mut ack_after_apply: Vec<Sender<()>> = Vec::new();
        let mut pending: Vec<CommandEnvelope> = Vec::new();
        while let Ok(mut envelope) = rx.try_recv() {
            // PlayQueue / 切歌类命令可能触发云端歌曲的网络解析与下载。
            // 先回 ack（命令已被接受），再做耗时工作，避免调用方超时。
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
                    // 换了队列且解码器被丢弃：两个计数都必须从头开始
                    consecutive_skips = 0;
                    decode_failures = 0;
                    source = None;
                    ring.clear();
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
                    // 换了队列且解码器重开：两个计数都必须从头开始
                    consecutive_skips = 0;
                    decode_failures = 0;
                    queue.set_songs(songs, Some(start_index));
                    // 目标格式必须在打开解码器之前刷新：重采样器要按它构造。
                    target = TargetFormat {
                        sample_rate: state.sample_rate.load(Ordering::Relaxed),
                        channels: state.channels.load(Ordering::Relaxed) as usize,
                    };
                    last_position_ms = 0;
                    state.position_ms.store(0, Ordering::Relaxed);
                    if cancel.is_cancelled(cmd_gen) {
                        // 已有更新的切歌/暂停/停止入队：直接跳过旧的耗时网络解析
                        source = None;
                        ring.clear();
                        preempted_this_tick = true;
                    } else {
                        match open_with_skip(
                            &mut queue, &ring, &state, &meta, &resolver, &error_cb, target, &cancel, cmd_gen,
                        ) {
                            OpenWithSkipOutcome::Opened(src) => {
                                source = Some(src);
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
                    // 恢复队列后 source 为空：点播放时才真正打开当前曲
                    if source.is_none() && !queue.songs.is_empty() {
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
                    if source.is_some() {
                        state.playing.store(true, Ordering::Relaxed);
                    }
                }
                PlayerCommand::Pause => {
                    // 立即落盘当前进度，随后由音频回调冻结 consumed_samples
                    state.position_ms.store(last_position_ms, Ordering::Relaxed);
                    state.playing.store(false, Ordering::Relaxed);
                }
                PlayerCommand::Stop => {
                    state.playing.store(false, Ordering::Relaxed);
                    ring.clear();
                    state.seek_offset_ms.store(0, Ordering::Relaxed);
                    state.position_ms.store(0, Ordering::Relaxed);
                    state.duration_ms.store(0, Ordering::Relaxed);
                    last_position_ms = 0;
                    // 必须丢弃播放源：Stop 已经把进度与时长清零，
                    // 解码器若留着，下一次 Play 命中 `source.is_some()` 分支
                    // 只会把 playing 置 true——音频从歌曲中间继续，
                    // 而进度从 0 开始、时长一直停在 0。
                    // 与「顺序模式播完」的分支同理：丢弃后 Play 会重新打开当前曲。
                    source = None;
                    // 显式停止后的重新播放是一次全新尝试，不继承之前的失败历史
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
                    // 队列被整体替换：累计失败历史不再适用。
                    // consecutive_skips 要到真正重开解码器时才清零——
                    // 当前曲保留时解码器仍在跑，清零等于白送一次预算。
                    decode_failures = 0;

                    let mut reopen = false;
                    if let Some(cid) = current_id {
                        if let Some(idx) = queue.songs.iter().position(|s| s.id == cid) {
                            // 当前曲仍在队列中：只调整索引，不重开解码器（播放不中断）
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
                        state.playing.store(false, Ordering::Relaxed);
                        ring.clear();
                        state.position_ms.store(0, Ordering::Relaxed);
                        state.duration_ms.store(0, Ordering::Relaxed);
                        last_position_ms = 0;
                        // 队列清空后标题/歌手/当前歌曲 id 也要清掉，
                        // 否则 UI 仍显示上一首，且 queue_len 与 current_song_id 不一致。
                        if let Ok(mut g) = meta.lock() {
                            g.0.clear();
                            g.1.clear();
                            g.2 = 0;
                            g.3 = None;
                        }
                    }
                    // 如果原本在播放且当前曲保留，继续播放
                    if !reopen && was_playing && source.is_some() {
                        state.playing.store(true, Ordering::Relaxed);
                    }
                }
                PlayerCommand::PlayIndex(idx) => {
                    if queue.select(idx).is_some() {
                        // 用户显式选曲：换解码器，计数从头开始
                        consecutive_skips = 0;
                        decode_failures = 0;
                        last_position_ms = 0;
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
                }
                PlayerCommand::Next => {
                    if queue.next().is_some() {
                        consecutive_skips = 0;
                        decode_failures = 0;
                        last_position_ms = 0;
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
                }
                PlayerCommand::Previous => {
                    if queue.previous().is_some() {
                        consecutive_skips = 0;
                        decode_failures = 0;
                        last_position_ms = 0;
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
                }
                PlayerCommand::Seek(sec) => {
                    let target_sec = sec.max(0.0);
                    let offset_ms = (target_sec * 1000.0) as u64;
                    // 快速路径：在现有播放源上做容器级 seek，不重开解码器、不线性解码丢弃。
                    // 旧实现对长歌曲要解码几分钟音频，是「松手后界面冻结」的主要来源。
                    let mut seeked = false;
                    if let Some(src) = source.as_mut() {
                        if src.decoder.seek_to(target_sec).is_ok() {
                            // 位置变了：重采样器的相位与历史全部失效（reset 保留目标格式配置）
                            src.resampler.reset();
                            state.seek_offset_ms.store(offset_ms, Ordering::Relaxed);
                            ring.clear();
                            consecutive_skips = 0;
                            decode_failures = 0;
                            last_position_ms = offset_ms;
                            state.position_ms.store(offset_ms, Ordering::Relaxed);
                            seeked = true;
                        }
                    }
                    // 回退路径：容器不支持 seek（或当前没有播放源）时重新打开解码器并线性解码丢弃
                    if !seeked {
                    if let Some(path) = queue.current_song().and_then(|s| s.local_path.clone()) {
                        if let Ok(mut dec) = StreamDecoder::open(std::path::Path::new(&path)) {
                            let target_frames = (target_sec * dec.sample_rate as f64) as u64;
                            let mut skip = 0u64;
                            let mut seek_skips = 0u32;
                            // 解码丢弃到目标位置（本地文件，功能正确）
                            while skip < target_frames {
                                match dec.decode_next() {
                                    DecodeOutcome::Samples(s) => skip += (s.len() / dec.channels.max(1)) as u64,
                                    DecodeOutcome::EndOfStream => break,
                                    DecodeOutcome::Skip => {
                                        // 这里死循环会永久占住控制线程，播放与所有命令全部卡死
                                        seek_skips = seek_skips.saturating_add(1);
                                        if decode_skip_budget_exhausted(seek_skips) {
                                            break;
                                        }
                                    }
                                }
                            }
                            dec.frames_decoded = skip;
                            // 先设置偏移再清缓冲；二者都完成后统一更新权威 position_ms
                            state.seek_offset_ms.store(offset_ms, Ordering::Relaxed);
                            ring.clear();
                            // 换了新解码器：计数从头开始（Seek 自身的丢弃循环已有 seek_skips 预算）
                            consecutive_skips = 0;
                            decode_failures = 0;
                            // Seek 自己开解码器：同样要带上全新的重采样器，
                            // 否则会把上一首的相位与历史带到新位置
                            source = Some(PlaybackSource {
                                resampler: Resampler::new(
                                    dec.sample_rate,
                                    target.sample_rate,
                                    dec.channels,
                                    target.channels,
                                ),
                                decoder: dec,
                            });
                            // 立即发布目标位置，外部单次读取即可拿到正确值（无回滚）
                            last_position_ms = offset_ms;
                            state.position_ms.store(offset_ms, Ordering::Relaxed);
                        }
                    }
                    }
                }
                PlayerCommand::SetVolume(v) => {
                    state.volume.store(v.min(100), Ordering::Relaxed);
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
        // 命令已应用，通知同步调用方再回读状态
        for ack in ack_after_apply {
            let _ = ack.send(());
        }
        if should_break {
            break;
        }
        // 本轮有打开过程被新命令抢占取消：不休眠，立刻回到循环顶部消费新命令
        if preempted_this_tick {
            continue;
        }

        // ---- 2. 解码推进（仅在播放态） ----
        if state.playing.load(Ordering::Relaxed) {
            if let Some(src) = source.as_mut() {
                match src.decoder.decode_next() {
                    DecodeOutcome::Samples(samples) => {
                        // 只清零"连续 Skip"：累计失败计数不能在这里清零，
                        // 否则重开同一首坏歌时它产出的几个样本会把计数归零，守卫永远不触发。
                        consecutive_skips = 0;
                        // 重采样到设备格式（在解码线程完成，回调端不做）。
                        // 重采样器是有状态的：跨 packet 保留相位与历史，
                        // 并按累计目标决定本包产出多少帧，因此帧数漂移恒为 0。
                        src.resampler.set_target(target.sample_rate, target.channels);
                        out_buf.clear();
                        src.resampler.process(
                            &samples,
                            src.decoder.sample_rate,
                            src.decoder.channels,
                            &mut out_buf,
                        );
                        push_bounded(&ring, &out_buf);
                    }
                    DecodeOutcome::EndOfStream => {
                        consecutive_skips = 0;
                        // 有曲目正常播完：累计失败计数从头开始，
                        // 这样"坏歌夹在好歌之间"的列表循环可以一直跳过坏歌继续播。
                        decode_failures = 0;
                        // 流结束：把重采样器还欠着的输出帧补齐，否则每首歌都会少几毫秒
                        out_buf.clear();
                        src.resampler.flush(&mut out_buf);
                        if !out_buf.is_empty() {
                            push_bounded(&ring, &out_buf);
                        }
                        // 曲末校正时长：元数据短于实际音频时，进度条会卡在 100%、时间却继续涨
                        // 只有"从曲首完整播放到结尾"时，位置才等于真实时长；
                        // 拖过进度条的（seek_offset != 0）不能拿位置当长度，否则会把目标位置当总长。
                        if state.seek_offset_ms.load(Ordering::Relaxed) == 0 {
                            let sr = state.sample_rate.load(Ordering::Relaxed).max(1) as u64;
                            let ch = state.channels.load(Ordering::Relaxed).max(1) as u64;
                            let actual = compute_position_ms(
                                0,
                                ring.consumed_samples(),
                                ch,
                                sr,
                            );
                            let meta_ms = state.duration_ms.load(Ordering::Relaxed);
                            if let Some(fixed) = corrected_duration_ms(meta_ms, actual) {
                                state.duration_ms.store(fixed, Ordering::Relaxed);
                                eprintln!("[audio] 时长以实际解码为准：{} → {} ms", meta_ms, fixed);
                            }
                        }

                        // 当前歌曲结束：按模式选择下一首
                        if queue.on_track_finished().is_some() {
                            let auto_gen = cancel.current();
                            match open_with_skip(
                                &mut queue, &ring, &state, &meta, &resolver, &error_cb, target, &cancel, auto_gen,
                            ) {
                                OpenWithSkipOutcome::Opened(src) => {
                                    source = Some(src);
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
                            // 队列播完（顺序模式到末尾）。必须丢弃播放源：
                            // 否则下次 Play 命中 `source.is_some()` 只把 playing 置 true，
                            // 解码循环立刻再次 EndOfStream，用户点播放没有任何反应。
                            source = None;
                            state.playing.store(false, Ordering::Relaxed);
                            state.seek_offset_ms.store(0, Ordering::Relaxed);
                            state.position_ms.store(0, Ordering::Relaxed);
                            last_position_ms = 0;
                        }
                    }
                    DecodeOutcome::Skip => {
                        // 必须有预算：损坏文件上 next_packet() 会一直报错且不前进，
                        // 旧实现这里什么都不做就回到循环顶部，控制线程 100% 占满一个核，
                        // 界面表现为"卡住不动"且没有任何提示。
                        consecutive_skips = consecutive_skips.saturating_add(1);
                        if decode_skip_budget_exhausted(consecutive_skips) {
                            consecutive_skips = 0;
                            let title = queue
                                .current_song()
                                .map(|s| s.title.clone())
                                .unwrap_or_else(|| "当前歌曲".to_string());
                            // 每首歌只试一次：连续失败数（含本次）达到上限就停，
                            // 否则会在坏歌之间无限循环。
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
                                    &mut queue, &ring, &state, &meta, &resolver, &error_cb, target, &cancel, auto_gen,
                                ) {
                                    OpenWithSkipOutcome::Opened(src) => {
                                        source = Some(src);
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
                                last_position_ms = 0;
                            }
                        }
                    }
                }
            } else {
                std::thread::sleep(Duration::from_millis(10));
            }
        } else {
            // 暂停时降低 CPU 占用
            std::thread::sleep(Duration::from_millis(20));
        }

        // ---- 3. 更新权威进度（仅播放态推进；暂停时保持 last_position_ms 不变） ----
        if state.playing.load(Ordering::Relaxed) {
            let sr = state.sample_rate.load(Ordering::Relaxed).max(1) as u64;
            let ch = state.channels.load(Ordering::Relaxed).max(1) as u64;
            let consumed = ring.consumed_samples();
            let computed = compute_position_ms(
                state.seek_offset_ms.load(Ordering::Relaxed),
                consumed, ch, sr,
            );
            last_position_ms = computed;
            state.position_ms.store(computed, Ordering::Relaxed);
        }
    }
}

/// `open_with_skip` 结果：区分正常打开、确定失败暂停与被新用户操作抢占取消
enum OpenWithSkipOutcome {
    Opened(PlaybackSource),
    Failed,
    Cancelled,
}

/// 打开当前歌曲；若该曲无法播放（本地文件丢失 / 云端受版权或 VIP 限制），
/// 自动跳到下一首并通知 UI。
///
/// 跳过规则：
/// - 若有更新的用户切歌/暂停/停止操作到达（`cancel.is_cancelled(expected_gen)`），立刻静默中止，
///   确保控制线程始终在毫秒内响应最新点击；
/// - 频控 / 登录失效 / 网络异常：立即暂停并提示（继续跳过只会加重风控）；
/// - 非 VIP 账号遇到 VIP 曲目（`BlockReason::VipRequired`）：不受 `MAX_CONSECUTIVE_SKIP`
///   8 首上限限制，一直自动顺延跳过至下一首可播曲目，直到歌单结束；
/// - 其他可跳过故障（损坏文件 / 版权缺失 / 加密格式等）：连续超过 `MAX_CONSECUTIVE_SKIP` 时暂停保护，
///   并在提示中附带最近失败原因，同时保持引擎完全可随时点击其他歌曲继续播放。
#[allow(clippy::too_many_arguments)]
fn open_with_skip(
    queue: &mut PlayQueue,
    ring: &PcmRingBuffer,
    state: &PlayerStateInner,
    meta: &std::sync::Mutex<(String, String, usize, Option<i64>)>,
    resolver: &Option<RemoteResolver>,
    error_cb: &Arc<std::sync::Mutex<Option<ErrorCallback>>>,
    target: TargetFormat,
    cancel: &PlaybackCancel,
    expected_gen: u64,
) -> OpenWithSkipOutcome {
    let total = queue.songs.len().max(1);
    // 非 VIP 连续故障上限：避免整张损坏歌单长时间无声空转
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
        match open_current(queue, ring, state, meta, resolver, target) {
            OpenOutcome::Opened(dec) => {
                if cancel.is_cancelled(expected_gen) {
                    return OpenWithSkipOutcome::Cancelled;
                }
                if vip_skips == 1 {
                    if let Some(msg) = last_vip_msg {
                        emit_notice(msg);
                    }
                } else if vip_skips > 1 {
                    emit_notice(format!("已自动跳过 {} 首 VIP 歌曲，继续播放下一首可播曲目", vip_skips));
                }
                return OpenWithSkipOutcome::Opened(dec);
            }
            OpenOutcome::Failed(block) => {
                if cancel.is_cancelled(expected_gen)
                    || matches!(block.as_ref().map(|b| b.reason), Some(BlockReason::Cancelled))
                {
                    return OpenWithSkipOutcome::Cancelled;
                }
                attempts += 1;

                // 频控 / 登录失效 / 网络异常：继续跳只会加重风控，也容易让用户误以为"整片歌单没版权"
                if let Some(block) = &block {
                    if !block.reason.should_skip() {
                        let msg = block.user_message(
                            queue.current_song().map(|s| s.title.as_str()).unwrap_or("当前歌曲"),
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

                // 可跳过的原因（版权 / 会员 / 加密格式 / 未知）：提示后切下一首
                if let Some(song) = queue.current_song() {
                    let msg = match &block {
                        Some(block) => format!("{}，已自动跳过", block.user_message(&song.title)),
                        // 云端歌曲的"本地文件"其实是下载缓存：措辞要区分，
                        // 否则用户会以为自己的音乐文件坏了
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

                // 顺序播放模式下到达歌单最后一首即止，不回绕到开头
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
    Opened(PlaybackSource),
    Failed(Option<PlaybackBlock>),
}

/// 打开队列当前歌曲对应的解码器并更新元数据/时长
fn open_current(
    queue: &mut PlayQueue,
    ring: &PcmRingBuffer,
    state: &PlayerStateInner,
    meta: &std::sync::Mutex<(String, String, usize, Option<i64>)>,
    resolver: &Option<RemoteResolver>,
    target: TargetFormat,
) -> OpenOutcome {
    ring.clear();
    // 切歌时重置 seek 偏移，确保新歌从 0 开始计进度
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

    // 云端曲目若队列里记着的旧缓存路径已被清理或 LRU 淘汰，清掉旧路径后重新联网解析，
    // 避免反复把失效路径当成「本地文件损坏」而整队连续失败。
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
    let resolve_remote = |q: &mut PlayQueue| -> Result<String, OpenOutcome> {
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
                    Err(OpenOutcome::Failed(Some(block)))
                }
            },
            _ => Err(OpenOutcome::Failed(None)),
        }
    };

    // 云端歌曲没有本地文件：现场解析直链并下载到缓存
    let mut final_path = match path {
        Some(p) => p,
        None => match resolve_remote(queue) {
            Ok(p) => {
                resolved_now = true;
                p
            }
            Err(outcome) => return outcome,
        },
    };

    let dec = match StreamDecoder::open(std::path::Path::new(&final_path)) {
        Ok(dec) => dec,
        Err(first_err) if is_remote && !resolved_now => {
            // 内存队列里缓存的旧云端文件已损坏：删掉坏文件并重新拉取一次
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
                    match StreamDecoder::open(std::path::Path::new(&final_path)) {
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
                Err(outcome) => return outcome,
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

    // 时长异常（比如被误写成毫秒）时归一化成秒，避免进度条爆表
    let secs = crate::domain::song::normalize_duration_secs(duration as u64);
    state.duration_ms.store(secs * 1000, Ordering::Relaxed);
    // 记录源格式与实际文件路径：前者用于沉浸页的规格标签，
    // 后者用于波形分析（云端歌曲这里已是下载好的缓存文件）
    state.src_sample_rate.store(dec.sample_rate, Ordering::Relaxed);
    state.src_bits.store(dec.bits_per_sample, Ordering::Relaxed);
    if let Ok(mut g) = state.current_path.lock() {
        *g = Some(final_path.clone());
    }
    apply_replaygain(state, std::path::Path::new(&final_path));
    if let Ok(mut g) = meta.lock() {
        g.0 = title;
        g.1 = artist;
        g.2 = queue.songs.len();
        g.3 = Some(id);
    }
    // 重采样器与解码器一起构造：目标格式用设备配置，源格式用解码器当前值
    OpenOutcome::Opened(PlaybackSource {
        resampler: Resampler::new(
            dec.sample_rate,
            target.sample_rate,
            dec.channels,
            target.channels,
        ),
        decoder: dec,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 暂停时音频回调必须输出静音且不消费 ring，这样进度冻结、恢复可无缝续播。
    #[test]
    fn paused_callback_does_not_consume_ring() {
        let ring = Arc::new(PcmRingBuffer::new(64));
        let state = Arc::new(PlayerStateInner {
            playing: AtomicBool::new(false),
            muted: AtomicBool::new(false),
            volume: AtomicU32::new(80),
            sample_rate: AtomicU32::new(48000),
            channels: AtomicU32::new(2),
            duration_ms: AtomicU64::new(10_000),
            seek_offset_ms: AtomicU64::new(0),
            position_ms: AtomicU64::new(5_000),
            mode: AtomicU32::new(1),
            src_sample_rate: AtomicU32::new(0),
            src_bits: AtomicU32::new(0),
            level: AtomicU32::new(0),
            current_path: std::sync::Mutex::new(None),
            rg_gain: AtomicU32::new(1.0f32.to_bits()),
            rg_mode: AtomicU32::new(0),
            stream_broken: AtomicBool::new(false),
        });
        ring.push(&[0.5f32; 32]);
        let before = ring.consumed_samples();
        let mut out = vec![1.0f32; 16];
        let mut filter = EqProcessor::new(2);
        let eq_shared = EqShared::new();
        audio_callback_f32(&mut out, &ring, &state, &mut filter, &eq_shared);
        assert!(out.iter().all(|s| *s == 0.0), "暂停时应输出静音");
        assert_eq!(ring.consumed_samples(), before, "暂停时不应消费缓冲（进度冻结）");
        assert_eq!(ring.available(), 32, "暂停时缓冲应保留，供恢复后续播");

        // 恢复播放后应正常消费
        state.playing.store(true, Ordering::Relaxed);
        let mut filter = EqProcessor::new(2);
        let eq_shared = EqShared::new();
        audio_callback_f32(&mut out, &ring, &state, &mut filter, &eq_shared);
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
        // 没有这个写入，前端读到的永远是 0，柱子会一直是同样高度。
        let ring = Arc::new(PcmRingBuffer::new(64));
        let state = Arc::new(PlayerStateInner {
            playing: AtomicBool::new(true),
            muted: AtomicBool::new(false),
            volume: AtomicU32::new(100),
            sample_rate: AtomicU32::new(48000),
            channels: AtomicU32::new(1),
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
        });
        ring.push(&[0.5f32; 32]);
        let mut out = vec![0.0f32; 16];
        let mut filter = EqProcessor::new(2);
        let eq_shared = EqShared::new();
        audio_callback_f32(&mut out, &ring, &state, &mut filter, &eq_shared);
        let level = f32::from_bits(state.level.load(Ordering::Relaxed));
        assert!(
            (level - 0.5).abs() < 0.05,
            "满幅 0.5 的方波电平应约为 0.5，实际 {}",
            level
        );
    }

    #[test]
    fn paused_callback_zeroes_level() {
        // 暂停时波形必须静止，否则前端会看到「没在播却还在跳」
        let ring = Arc::new(PcmRingBuffer::new(64));
        let state = Arc::new(PlayerStateInner {
            playing: AtomicBool::new(false),
            muted: AtomicBool::new(false),
            volume: AtomicU32::new(100),
            sample_rate: AtomicU32::new(48000),
            channels: AtomicU32::new(1),
            duration_ms: AtomicU64::new(0),
            seek_offset_ms: AtomicU64::new(0),
            position_ms: AtomicU64::new(0),
            mode: AtomicU32::new(1),
            src_sample_rate: AtomicU32::new(0),
            src_bits: AtomicU32::new(0),
            level: AtomicU32::new(0.7f32.to_bits()),
            current_path: std::sync::Mutex::new(None),
            rg_gain: AtomicU32::new(1.0f32.to_bits()),
            rg_mode: AtomicU32::new(0),
            stream_broken: AtomicBool::new(false),
        });
        ring.push(&[0.5f32; 32]);
        let mut out = vec![0.0f32; 16];
        let mut filter = EqProcessor::new(2);
        let eq_shared = EqShared::new();
        audio_callback_f32(&mut out, &ring, &state, &mut filter, &eq_shared);
        assert_eq!(
            f32::from_bits(state.level.load(Ordering::Relaxed)),
            0.0,
            "暂停时必须把电平写回 0"
        );
    }

    #[test]
    fn mode_roundtrip() {
        let s = PlayerStateInner {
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
        };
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
        meta: Arc<std::sync::Mutex<(String, String, usize, Option<i64>)>>,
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
        let state = Arc::new(PlayerStateInner {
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
        });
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
        let state = Arc::new(PlayerStateInner {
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
        });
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
        let state = Arc::new(PlayerStateInner {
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
        });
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
        let src = PlaybackSource {
            resampler: Resampler::new(dec.sample_rate, 48000, dec.channels, 2),
            decoder: dec,
        };
        assert_eq!(src.resampler.out_frames_emitted(), 0, "新播放源的重采样器必须从 0 开始");
        assert_eq!(src.resampler.src_frames_seen(), 0, "新播放源的重采样器不得带有历史");
        std::fs::remove_file(&wav).ok();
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
        Arc::new(PlayerStateInner {
            playing: AtomicBool::new(true),
            muted: AtomicBool::new(false),
            volume: AtomicU32::new(80),
            sample_rate: AtomicU32::new(48000),
            channels: AtomicU32::new(2),
            duration_ms: AtomicU64::new(0),
            seek_offset_ms: AtomicU64::new(0),
            position_ms: AtomicU64::new(0),
            mode: AtomicU32::new(0),
            src_sample_rate: AtomicU32::new(0),
            src_bits: AtomicU32::new(0),
            level: AtomicU32::new(0),
            current_path: std::sync::Mutex::new(None),
            rg_gain: AtomicU32::new(1.0f32.to_bits()),
            rg_mode: AtomicU32::new(0),
            stream_broken: AtomicBool::new(false),
        })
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
