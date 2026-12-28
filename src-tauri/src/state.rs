use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use crate::audio::{AudioEngine, PlayMode, PlaybackCancel, PlayerCommand, PlayerState};
use crate::cache::CoverCache;
use crate::database::Db;
use crate::domain::Song;
use crate::library::scanner::Scanner;
use crate::providers::ProviderManager;

type FailedCache =
    Arc<Mutex<std::collections::HashMap<String, (crate::domain::PlaybackBlock, std::time::Instant)>>>;

/// 全局应用状态，通过 Tauri State 注入到所有命令。
pub struct AppState {
    pub db: Arc<Db>,
    pub scanner: Arc<Scanner>,
    pub scan_cancel: Arc<AtomicBool>,
    /// 后台 EBU R128 响度库扫描取消标志
    pub loudness_scan_cancel: Arc<AtomicBool>,
    /// 音频引擎（音频设备不可用时为 None，不影响本地音乐库等其他功能）
    pub audio: Option<AudioEngine>,
    /// 封面缓存
    pub cover_cache: CoverCache,
    /// 音乐平台 Provider 管理器
    pub providers: ProviderManager,
    /// 当前播放队列的歌曲 id 列表（用于恢复与前端展示）
    pub queue_ids: Mutex<Vec<i64>>,
    /// 当前播放队列完整快照（供"播放队列"面板展示）
    /// 用 Arc 包装：状态回调线程也要读它来做播放状态持久化
    pub queue_songs: std::sync::Arc<Mutex<Vec<Song>>>,
    /// 云端曲目短时解析失败缓存（登录、切音质或用户主动重播单曲时可立即失效）
    failed_cache: FailedCache,
    /// 应用数据目录（云端音频缓存等落盘位置）
    pub data_dir: std::path::PathBuf,
}

impl AppState {
    pub fn new(db: Arc<Db>, app_data_dir: &std::path::Path) -> Self {
        let scanner = Arc::new(Scanner::new(db.clone()));
        let scan_cancel = scanner.cancel_handle();
        let cover_cache = CoverCache::new(app_data_dir.join("covers"));

        // Provider 管理器要先建好：音频引擎需要借助它解析云端歌曲直链
        let providers = ProviderManager::new();
        let kugou_auth = providers.kugou_community_auth().clone();
        let netease_auth = providers.netease_auth().clone();
        let audio_db = db.clone();
        let audio_cache_root = app_data_dir.join("remote_audio");
        // 解析失败缓存：按原因区分缓存时长。
        // 版权/会员问题缓存久一点；频控只缓存 20 秒，避免用户"稍后再试"仍被挡住；
        // 登录失效与被抢占取消不缓存。
        let failed_cache: FailedCache = Arc::new(Mutex::new(std::collections::HashMap::new()));
        let failed_cache_for_resolver = failed_cache.clone();
        // 与 AudioEngine 共享的抢占取消令牌：新点歌/暂停/停止可在毫秒内中止正在进行的网络解析与下载
        let playback_cancel = Arc::new(PlaybackCancel::new());
        let cancel_for_resolver = playback_cancel.clone();
        let resolver: crate::audio::RemoteResolver = Arc::new(move |provider_id, remote_id| {
            use crate::domain::{BlockReason, PlaybackBlock};

            let my_gen = cancel_for_resolver.current();
            if provider_id != "kugou" && provider_id != "netease" {
                return Err(PlaybackBlock::new(
                    BlockReason::UnsupportedFormat,
                    format!("暂不支持该平台: {}", provider_id),
                ));
            }

            let key = format!("{}:{}", provider_id, remote_id);
            if let Ok(cache) = failed_cache_for_resolver.lock() {
                if let Some((block, at)) = cache.get(&key) {
                    let ttl = block.reason.cache_ttl_secs();
                    if ttl > 0 && at.elapsed() < std::time::Duration::from_secs(ttl) {
                        return Err(block.clone());
                    }
                }
            }

            if cancel_for_resolver.is_cancelled(my_gen) {
                return Err(PlaybackBlock::cancelled());
            }

            // 解析/下载整体限时并监听抢占取消，避免网络异常或旧歌单阻塞解码线程
            let mut result: std::result::Result<std::path::PathBuf, PlaybackBlock> =
                tauri::async_runtime::block_on(async {
                    let fut = async {
                        match provider_id {
                            "netease" => {
                                crate::providers::netease::playback::ensure_cached_audio_async(
                                    &netease_auth,
                                    &audio_db,
                                    &audio_cache_root,
                                    remote_id,
                                )
                                .await
                            }
                            _ => {
                                crate::providers::kugou::playback::ensure_cached_audio_async(
                                    &kugou_auth,
                                    &audio_db,
                                    &audio_cache_root,
                                    remote_id,
                                )
                                .await
                            }
                        }
                    };
                    let mut cancel_rx = cancel_for_resolver.subscribe();
                    // 结合底层 8–10s 连接超时与 15s 读超时防假死，整体上限 45s；
                    // 一旦用户点击新歌曲/暂停/停止，watch 通道在毫秒内唤醒并丢弃旧请求。
                    tokio::select! {
                        biased;
                        _ = cancel_for_resolver.wait_cancelled(&mut cancel_rx, my_gen) => {
                            Err(PlaybackBlock::cancelled())
                        }
                        timed = tokio::time::timeout(std::time::Duration::from_secs(45), fut) => {
                            match timed {
                                Ok(Ok(path)) => Ok(path),
                                Ok(Err(e)) => Err(block_from_provider_error(e)),
                                Err(_) => Err(PlaybackBlock::network("音频缓冲超时（网络较慢或文件较大）")),
                            }
                        }
                    }
                });

            if matches!(&result, Err(b) if b.reason == BlockReason::Cancelled) {
                return result;
            }

            // 会员限制时补一句账号状态，方便区分"没充会员"和"根本没版权"
            if let Err(block) = &mut result {
                if block.reason == BlockReason::VipRequired {
                    let vip = if provider_id == "netease" {
                        netease_auth.vip_type().filter(|t| *t > 0)
                    } else {
                        kugou_auth.vip_type().filter(|t| *t > 0)
                    };
                    let note = match vip {
                        Some(t) => format!("账号会员类型 {}", t),
                        None => "当前账号未开通 VIP".to_string(),
                    };
                    block.detail = if block.detail.trim().is_empty() {
                        note
                    } else {
                        format!("{}；{}", block.detail, note)
                    };
                }
            }

            if let Ok(mut cache) = failed_cache_for_resolver.lock() {
                match &result {
                    Ok(_) => {
                        cache.remove(&key);
                    }
                    Err(block) => {
                        if block.reason.cache_ttl_secs() > 0 {
                            cache.insert(key, (block.clone(), std::time::Instant::now()));
                        } else {
                            cache.remove(&key);
                        }
                    }
                }
            }
            result
        });

        // 上次选择的输出设备（空 = 系统默认）；设备不在了引擎会自动回退到默认
        let saved_device = {
            let conn = db.conn.lock();
            conn.ok()
                .and_then(|c| {
                    crate::database::repositories::settings_repo::get_or(&c, "output_device", "").ok()
                })
                .filter(|s| !s.is_empty())
        };
        let audio = match AudioEngine::with_resolver_device_and_cancel(
            Some(resolver),
            saved_device,
            playback_cancel,
        ) {
            Ok(engine) => {
                // 启动即套用上次的音量：不依赖随后 restore 的命令能否及时被控制线程处理
                if let Ok(conn) = db.conn.lock() {
                    if let Some(v) = crate::services::playback_state::load_volume(&conn) {
                        engine.set_initial_volume(v);
                    }
                }
                // 注入 SQLite EBU R128 响度缓存解析器：无内嵌 ReplayGain 标签的曲目自动回退本地扫描缓存
                let loud_db = db.clone();
                engine.set_loudness_resolver(Arc::new(move |song_id, path| {
                    let conn = loud_db.conn.lock().ok()?;
                    let row = crate::database::repositories::loudness_repo::get_by_path(&conn, path)
                        .ok()
                        .flatten()
                        .or_else(|| {
                            song_id.and_then(|sid| {
                                crate::database::repositories::loudness_repo::get_by_song_id(
                                    &conn, sid,
                                )
                                .ok()
                                .flatten()
                            })
                        })?;
                    Some(row.to_loudness_meta())
                }));
                eprintln!("[state] 音频引擎初始化成功");
                Some(engine)
            }
            Err(e) => {
                eprintln!("[state] 音频引擎初始化失败（本地音乐库仍可用）: {}", e);
                None
            }
        };
        Self {
            db,
            scanner,
            scan_cancel,
            loudness_scan_cancel: Arc::new(AtomicBool::new(false)),
            audio,
            cover_cache,
            providers,
            queue_ids: Mutex::new(Vec::new()),
            queue_songs: std::sync::Arc::new(Mutex::new(Vec::new())),
            failed_cache,
            data_dir: app_data_dir.to_path_buf(),
        }
    }

    /// 清空全部云端解析失败缓存（重新登录或切换音质后调用，避免旧失败记录继续拦路）
    pub fn clear_failed_cache(&self) {
        if let Ok(mut cache) = self.failed_cache.lock() {
            cache.clear();
        }
    }

    /// 清除单首云端曲目的解析失败缓存（用户主动点播该曲目时确保重新联网尝试）
    pub fn clear_failed_for(&self, provider_id: &str, remote_id: &str) {
        if let Ok(mut cache) = self.failed_cache.lock() {
            cache.remove(&format!("{}:{}", provider_id, remote_id));
        }
    }

    /// 记录当前播放队列快照（供队列面板展示），并持久化队列
    pub fn set_queue(&self, songs: Vec<Song>) {
        if let Ok(mut ids) = self.queue_ids.lock() {
            *ids = songs.iter().map(|s| s.id).collect();
        }
        // 持久化：当前播放曲在队列中的位置作为恢复索引
        let current = self.player_state().current_song_id;
        let index = current
            .and_then(|id| songs.iter().position(|s| s.id == id))
            .unwrap_or(0);
        if let Ok(conn) = self.db.conn.lock() {
            let _ = crate::services::playback_state::save_queue(&conn, &songs, index);
        }
        if let Ok(mut q) = self.queue_songs.lock() {
            *q = songs;
        }
    }

    /// 剔除队列里已经不存在的歌曲（删歌、换盘、旧版本残留都会留下失效 id）。
    ///
    /// 返回被剔除的数量；有变化时同步持久化，并把当前播放曲被删的情况交给引擎处理。
    pub fn prune_queue(&self) -> usize {
        let songs = self.queue();
        if songs.is_empty() {
            return 0;
        }
        let Ok(conn) = self.db.conn.lock() else {
            return 0;
        };
        let Ok(kept) = crate::services::queue_health::retain_existing(&conn, &songs) else {
            return 0;
        };
        drop(conn);
        if kept.len() == songs.len() {
            return 0;
        }
        let current = self.player_state().current_song_id;
        let current_gone = current
            .map(|id| !kept.iter().any(|s| s.id == id))
            .unwrap_or(false);
        if current_gone {
            let _ = self.send_audio(crate::audio::PlayerCommand::Stop);
        }
        let removed = songs.len() - kept.len();
        self.set_queue(kept.clone());
        let _ = self.send_audio(crate::audio::PlayerCommand::ReplaceQueue {
            songs: kept,
            keep_current: !current_gone,
        });
        removed
    }

    /// 切歌后记录当前索引（队列内容不变）
    pub fn save_playback_index(&self, song_id: i64) {
        let Ok(songs) = self.queue_songs.lock().map(|q| q.clone()) else {
            return;
        };
        let Some(index) = songs.iter().position(|s| s.id == song_id) else {
            return;
        };
        if let Ok(conn) = self.db.conn.lock() {
            let _ = crate::services::playback_state::save_queue(&conn, &songs, index);
        }
    }

    pub fn queue(&self) -> Vec<Song> {
        self.queue_songs
            .lock()
            .map(|q| q.clone())
            .unwrap_or_default()
    }

    /// 获取播放器状态；无音频引擎时返回默认状态
    pub fn player_state(&self) -> PlayerState {
        match &self.audio {
            Some(e) => e.player_state(),
            None => PlayerState {
                playing: false,
                position_ms: 0,
                duration_ms: 0,
                volume: 80,
                muted: false,
                mode: PlayMode::ListLoop,
                current_song_id: None,
                current_song_title: String::new(),
                current_song_artist: String::new(),
                queue_len: 0,
                sample_rate: 0,
                bits_per_sample: 0,
            },
        }
    }

    pub fn send_audio(&self, cmd: PlayerCommand) -> Result<(), String> {
        match &self.audio {
            Some(e) => e.send(cmd),
            None => Err("音频设备不可用".to_string()),
        }
    }

    /// 同步发送播放命令，等待控制线程应用完成后返回。
    /// Tauri 命令用它确保返回/广播的状态与操作结果一致。
    pub fn send_audio_sync(&self, cmd: PlayerCommand) -> Result<(), String> {
        match &self.audio {
            Some(e) => e.send_sync(cmd),
            None => Err("音频设备不可用".to_string()),
        }
    }
}

/// ProviderError -> 结构化不可播原因（保留"版权 / 会员 / 频控 / 登录"的区分）
fn block_from_provider_error(e: crate::providers::ProviderError) -> crate::domain::PlaybackBlock {
    use crate::domain::{BlockReason, PlaybackBlock};
    use crate::providers::ProviderError;

    match e {
        ProviderError::Playback(block) => block,
        ProviderError::Network(detail) => PlaybackBlock::network(detail),
        ProviderError::AuthRequired(detail) | ProviderError::Unauthorized(detail) => {
            PlaybackBlock::new(BlockReason::AuthRequired, detail)
        }
        ProviderError::UnsupportedCapability(detail) => {
            PlaybackBlock::new(BlockReason::UnsupportedFormat, detail)
        }
        other => PlaybackBlock::unknown(other.to_string()),
    }
}
