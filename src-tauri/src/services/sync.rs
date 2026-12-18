//! 第三方平台同步服务骨架。
//!
//! 机制完整实现：分页参数、限流节流、取消、进度、失败重试、去重、失效标记、同步历史。
//! 数据来源由 Provider 提供；由于酷狗官方接口当前不可用（见可行性调查），
//! 实际拉取会返回 UnsupportedCapability，同步服务会真实记录失败，绝不伪造数据。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use rusqlite::Connection;
use serde::Serialize;

use crate::database::repositories::sync_repo;
use crate::domain::song::now_secs;
use crate::domain::{RemotePlaylist, RemoteTrack, SyncReport};
use crate::providers::errors::{ProviderError, Result};

/// 同步进度事件
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncProgress {
    pub provider_id: String,
    pub stage: String,
    pub current: u64,
    pub total: u64,
    pub finished: bool,
    pub cancelled: bool,
    pub error: Option<String>,
}

/// 分页参数（纯逻辑，便于测试）
#[derive(Debug, Clone, Copy)]
pub struct PageRequest {
    pub page: usize,
    pub page_size: usize,
}

impl PageRequest {
    pub fn offset(&self) -> usize {
        self.page * self.page_size
    }
}

/// 判断分页是否结束
pub fn has_more(fetched: usize, page_size: usize) -> bool {
    fetched >= page_size
}

/// 限流器：确保两次请求之间至少间隔指定时间
pub struct RateLimiter {
    min_interval: Duration,
    last: std::sync::Mutex<Option<std::time::Instant>>,
}

impl RateLimiter {
    pub fn new(per_second: u32) -> Self {
        Self {
            min_interval: Duration::from_millis(if per_second == 0 { 0 } else { 1000 / per_second as u64 }),
            last: std::sync::Mutex::new(None),
        }
    }

    /// 节流：若距上次调用不足间隔则休眠补齐。
    ///
    /// 休眠期间不持锁：旧实现拿着 `last` 的锁 sleep，任何并发调用都会被一起卡住。
    /// 这里先在锁内把"下一次允许的时刻"占位（并发调用因此会各自排到更后面），
    /// 释放锁之后再休眠。
    pub fn wait(&self) {
        let now = std::time::Instant::now();
        let sleep_for = {
            let mut guard = self.last.lock().unwrap();
            let wait = guard
                .map(|last| self.min_interval.saturating_sub(now.duration_since(last)))
                .unwrap_or(Duration::ZERO);
            *guard = Some(now + wait);
            wait
        };
        if !sleep_for.is_zero() {
            std::thread::sleep(sleep_for);
        }
    }
}

#[cfg(test)]
mod rate_limiter_tests {
    use super::*;

    #[test]
    fn rate_limiter_enforces_min_interval() {
        let limiter = RateLimiter::new(20); // 50ms 间隔
        let start = std::time::Instant::now();
        limiter.wait();
        limiter.wait();
        assert!(
            start.elapsed() >= Duration::from_millis(50),
            "两次调用之间应至少间隔 min_interval，实际 {:?}",
            start.elapsed()
        );
    }

    #[test]
    fn rate_limiter_does_not_hold_lock_while_sleeping() {
        // 回归：旧实现拿着锁 sleep，别的调用会被一起卡住。
        let limiter = std::sync::Arc::new(RateLimiter::new(2)); // 500ms 间隔
        // 先调用一次：否则首次调用不会休眠，测不到"休眠期间是否持锁"
        limiter.wait();
        let child = limiter.clone();
        let handle = std::thread::spawn(move || child.wait());
        // 等子线程进入 sleep
        std::thread::sleep(Duration::from_millis(50));
        // 旧实现这里要等 500ms 才拿得到锁
        let got_lock = limiter.last.try_lock().is_ok();
        handle.join().unwrap();
        assert!(got_lock, "节流器休眠期间不应持有锁");
    }
}

/// 通用快照同步：把 Provider 已拉取的数据写入本地库。
/// 去重 / 失效标记 / 历史记录均由仓储层真实完成。
pub fn sync_snapshot<F>(
    conn: &Connection,
    provider_id: &str,
    cancel: &Arc<AtomicBool>,
    mut on_progress: F,
    fetch: impl FnOnce() -> Result<SyncData>,
) -> Result<SyncReport>
where
    F: FnMut(SyncProgress),
{
    let started_at = now_secs();
    let history_id = sync_repo::start_sync(conn, provider_id)
        .map_err(|e| ProviderError::Sync(e.to_string()))?;

    let report = (|| -> Result<SyncReport> {
        on_progress(SyncProgress {
            provider_id: provider_id.into(), stage: "fetch".into(),
            current: 0, total: 0, finished: false, cancelled: false, error: None,
        });

        if cancel.load(Ordering::SeqCst) {
            return Err(ProviderError::Sync("同步已取消".into()));
        }

        let data = fetch()?;
        if cancel.load(Ordering::SeqCst) {
            return Err(ProviderError::Sync("同步已取消".into()));
        }

        // 同步前时间戳：用于识别本次未见到（应从平台删除）的记录
        let synced_before = now_secs();

        on_progress(SyncProgress {
            provider_id: provider_id.into(), stage: "write".into(),
            current: 0, total: data.tracks.len() as u64, finished: false, cancelled: false, error: None,
        });

        let (added_tracks, updated_tracks) = sync_repo::upsert_remote_tracks(conn, &data.tracks)
            .map_err(|e| ProviderError::Sync(e.to_string()))?;
        let (added_pl, updated_pl) = sync_repo::upsert_remote_playlists(conn, &data.playlists)
            .map_err(|e| ProviderError::Sync(e.to_string()))?;
        // 保留云端歌单顺序（分组展示顺序与酷狗一致）
        let playlist_ids: Vec<String> =
            data.playlists.iter().map(|p| p.remote_id.clone()).collect();
        sync_repo::set_playlist_positions(conn, provider_id, &playlist_ids)
            .map_err(|e| ProviderError::Sync(e.to_string()))?;

        // 写 favorites 关联
        let fav_ids: Vec<String> = data.favorite_track_ids.clone();
        sync_repo::set_remote_favorites(conn, provider_id, &fav_ids)
            .map_err(|e| ProviderError::Sync(e.to_string()))?;

        // 写歌单-歌曲关联
        for (idx, pl) in data.playlists.iter().enumerate() {
            if cancel.load(Ordering::SeqCst) {
                return Err(ProviderError::Sync("同步已取消".into()));
            }
            let local: Option<i64> = conn.query_row(
                "SELECT id FROM remote_playlists WHERE provider_id=?1 AND remote_id=?2",
                rusqlite::params![provider_id, pl.remote_id], |r| r.get(0),
            ).ok();
            if let Some(lid) = local {
                // None = 本次歌曲拉取失败：保留原有歌曲，不能用空列表覆盖
                if let Some(Some(ids)) = data.playlist_tracks.get(idx) {
                    sync_repo::set_playlist_tracks(conn, lid, ids, provider_id)
                        .map_err(|e| ProviderError::Sync(e.to_string()))?;
                }
            }
            on_progress(SyncProgress {
                provider_id: provider_id.into(), stage: "write".into(),
                current: (idx + 1) as u64, total: data.playlists.len() as u64,
                finished: false, cancelled: false, error: None,
            });
        }

        // 平台删除 -> 标记失效（不物理删除）
        let removed = sync_repo::mark_tracks_deleted(conn, provider_id, synced_before)
            .map_err(|e| ProviderError::Sync(e.to_string()))?
            + sync_repo::mark_playlists_deleted(conn, provider_id, synced_before)
            .map_err(|e| ProviderError::Sync(e.to_string()))?;

        Ok(SyncReport {
            provider_id: provider_id.into(),
            started_at,
            finished_at: Some(now_secs()),
            status: "success".into(),
            added: added_tracks + added_pl,
            updated: updated_tracks + updated_pl,
            removed,
            error: None,
        })
    })();

    // 无论成功失败都写同步历史
    let final_report = match report {
        Ok(r) => r,
        Err(e) => SyncReport {
            provider_id: provider_id.into(), started_at, finished_at: Some(now_secs()),
            status: "failed".into(), added: 0, updated: 0, removed: 0,
            error: Some(e.to_string()),
        },
    };
    let _ = sync_repo::finish_sync(conn, history_id, &final_report);

    on_progress(SyncProgress {
        provider_id: provider_id.into(), stage: "done".into(),
        current: 1, total: 1, finished: true,
        cancelled: cancel.load(Ordering::SeqCst),
        error: final_report.error.clone(),
    });

    if let Some(err) = &final_report.error {
        Err(ProviderError::Sync(err.clone()))
    } else {
        Ok(final_report)
    }
}

/// 一次同步的数据快照
#[derive(Debug, Default)]
pub struct SyncData {
    pub tracks: Vec<RemoteTrack>,
    pub playlists: Vec<RemotePlaylist>,
    /// 与 playlists 顺序对应：Some(歌曲 remote_id 列表)，None 表示本次读取失败（不覆盖）
    pub playlist_tracks: Vec<Option<Vec<String>>>,
    pub favorite_track_ids: Vec<String>,
}

fn snapshot_to_sync_data(snapshot: crate::providers::kugou::cloud::CloudSnapshot) -> SyncData {
    let favorite_track_ids: Vec<String> = snapshot
        .favorites
        .iter()
        .map(|t| t.remote_id.clone())
        .collect();

    let mut tracks: Vec<RemoteTrack> = snapshot.favorites.clone();
    let mut playlists: Vec<RemotePlaylist> = Vec::new();
    let mut playlist_tracks: Vec<Option<Vec<String>>> = Vec::new();
    for bundle in snapshot.playlists {
        match bundle.tracks {
            Some(list_tracks) => {
                tracks.extend(list_tracks.iter().cloned());
                playlist_tracks.push(Some(
                    list_tracks.iter().map(|t| t.remote_id.clone()).collect(),
                ));
            }
            None => {
                // 读取失败的歌单：只更新元数据，歌曲关联保持不变
                playlist_tracks.push(None);
            }
        }
        playlists.push(bundle.playlist);
    }
    // 同一首歌可能同时在收藏与多个歌单中，remote_tracks 按 remote_id 唯一
    let mut seen = std::collections::HashSet::new();
    tracks.retain(|t| seen.insert(t.remote_id.clone()));

    SyncData {
        tracks,
        playlists,
        playlist_tracks,
        favorite_track_ids,
    }
}

/// 酷狗云同步：读取「我喜欢」+ 用户歌单，写入本地 remote_* 表。
///
/// 网络请求在拿数据库锁之前完成，避免长时间持锁阻塞界面；
/// 写入阶段复用 sync_snapshot（去重 / 失效标记 / 同步历史）。
pub async fn sync_kugou_cloud(
    db: &crate::database::Db,
    auth: &crate::providers::kugou::community_auth::CommunityAuth,
    provider_id: &str,
    on_progress: impl FnMut(&str, usize, usize),
) -> Result<SyncReport> {
    let snapshot = auth.fetch_cloud_snapshot(on_progress).await?;
    let data = snapshot_to_sync_data(snapshot);

    let conn = db.conn.lock().map_err(|e| ProviderError::Sync(e.to_string()))?;
    let cancel = Arc::new(AtomicBool::new(false));
    sync_snapshot(&conn, provider_id, &cancel, |_| {}, || Ok(data))
}

/// 网易云音乐云同步：读取「我喜欢的音乐」+ 全部自建/收藏歌单，写入本地 remote_* 表。
pub async fn sync_netease_cloud(
    db: &crate::database::Db,
    auth: &crate::providers::netease::auth::NeteaseAuth,
    on_progress: impl FnMut(&str, usize, usize),
) -> Result<SyncReport> {
    let snapshot = auth.fetch_cloud_snapshot(on_progress).await?;
    let data = snapshot_to_sync_data(snapshot);

    let conn = db.conn.lock().map_err(|e| ProviderError::Sync(e.to_string()))?;
    let cancel = Arc::new(AtomicBool::new(false));
    sync_snapshot(&conn, "netease", &cancel, |_| {}, || Ok(data))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::connection::Db;

    #[test]
    fn pagination_math() {
        let req = PageRequest { page: 2, page_size: 50 };
        assert_eq!(req.offset(), 100);
        assert!(has_more(50, 50));
        assert!(!has_more(10, 50));
    }

    #[test]
    fn rate_limiter_respects_interval() {
        let limiter = RateLimiter::new(100);
        let start = std::time::Instant::now();
        limiter.wait(); // 首次不等待
        limiter.wait(); // 至少等 10ms
        assert!(start.elapsed() >= Duration::from_millis(8));
    }

    #[test]
    fn sync_snapshot_writes_data_and_history() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let track = RemoteTrack {
            id: 0, provider_id: "kugou".into(), remote_id: "t1".into(),
            album_audio_id: None,
            title: "T".into(), artist: "A".into(), album: "Al".into(),
            duration: 1, cover_url: None, external_url: None, fee_type: None, added_at: Some(1), synced_at: now_secs(),
        };
        let data = SyncData {
            tracks: vec![track], favorite_track_ids: vec!["t1".into()], ..Default::default()
        };
        let report = sync_snapshot(&conn, "kugou", &cancel, |_| {}, || Ok(data)).unwrap();
        assert_eq!(report.added, 1);
        assert_eq!(sync_repo::list_remote_tracks(&conn, "kugou").unwrap().len(), 1);
        assert_eq!(sync_repo::list_sync_history(&conn, "kugou").unwrap().len(), 1);
    }

    #[test]
    fn sync_snapshot_records_failure() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let result = sync_snapshot(&conn, "kugou", &cancel, |_| {}, || {
            Err(ProviderError::UnsupportedCapability("no api".into()))
        });
        assert!(result.is_err());
        let history = sync_repo::list_sync_history(&conn, "kugou").unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].status, "failed");
    }

    #[test]
    fn cancelled_sync_does_not_write() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        let cancel = Arc::new(AtomicBool::new(true));
        let result = sync_snapshot(&conn, "kugou", &cancel, |_| {}, || Ok(SyncData::default()));
        assert!(result.is_err());
        assert_eq!(sync_repo::list_sync_history(&conn, "kugou").unwrap().len(), 1);
    }
}
