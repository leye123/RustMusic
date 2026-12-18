//! 播放状态持久化：队列、音量、播放模式。
//!
//! 队列只存"定位信息"（本地歌曲 id / 云端 remote_id），启动时再按库重建，
//! 这样歌曲被重新扫描后 id 变化也不会把整条队列搞坏。

use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::audio::PlayMode;
use crate::database::repositories::{settings_repo, song_repo, sync_repo};
use crate::domain::Song;

const KEY_QUEUE: &str = "playback_queue";
const KEY_VOLUME: &str = "playback_volume";
const KEY_MODE: &str = "playback_mode";

/// 队列上限：避免异常情况下把几万条写进设置表
const MAX_QUEUE_ITEMS: usize = 3000;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct QueueEntry {
    /// l = 本地歌曲，r = 云端歌曲
    k: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rid: Option<String>,
    /// 云端平台标识（kugou / netease；历史快照缺省时回退 kugou）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct QueueSnapshot {
    items: Vec<QueueEntry>,
    #[serde(default)]
    index: usize,
}

fn entry_of(song: &Song) -> Option<QueueEntry> {
    match song.source_type {
        crate::domain::song::SourceType::Remote => song.remote_id.as_ref().map(|rid| QueueEntry {
            k: "r".into(),
            id: None,
            rid: Some(rid.clone()),
            pid: song.provider_id.clone(),
        }),
        crate::domain::song::SourceType::Local => {
            if song.id > 0 {
                Some(QueueEntry {
                    k: "l".into(),
                    id: Some(song.id),
                    rid: None,
                    pid: None,
                })
            } else {
                None
            }
        }
    }
}

/// 保存队列与当前索引
pub fn save_queue(conn: &Connection, songs: &[Song], index: usize) -> rusqlite::Result<()> {
    let items: Vec<QueueEntry> = songs.iter().take(MAX_QUEUE_ITEMS).filter_map(entry_of).collect();
    let snapshot = QueueSnapshot {
        items,
        index: index.min(songs.len().saturating_sub(1)),
    };
    let text = serde_json::to_string(&snapshot)
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    settings_repo::set(conn, KEY_QUEUE, &text)
}

/// 读取队列：返回 (歌曲, 当前索引)，无法还原的条目会被跳过
pub fn load_queue(conn: &Connection) -> Option<(Vec<Song>, usize)> {
    let text = settings_repo::get(conn, KEY_QUEUE).ok().flatten()?;
    let snapshot: QueueSnapshot = serde_json::from_str(&text).ok()?;
    if snapshot.items.is_empty() {
        return None;
    }

    // 批量取回：本地 id 一次查询、云端按 provider_id 分组一次查询（兼容酷狗与网易云）。
    let local_ids: Vec<i64> = snapshot
        .items
        .iter()
        .filter(|e| e.k == "l")
        .filter_map(|e| e.id)
        .collect();
    let mut remote_by_provider: std::collections::HashMap<&str, Vec<String>> =
        std::collections::HashMap::new();
    for entry in snapshot.items.iter().filter(|e| e.k == "r") {
        if let Some(rid) = &entry.rid {
            let pid = entry.pid.as_deref().unwrap_or("kugou");
            remote_by_provider.entry(pid).or_default().push(rid.clone());
        }
    }

    let local_map: std::collections::HashMap<i64, Song> = song_repo::get_by_ids(conn, &local_ids)
        .ok()?
        .into_iter()
        .map(|s| (s.id, s))
        .collect();
    let mut remote_map: std::collections::HashMap<(String, String), crate::domain::RemoteTrack> =
        std::collections::HashMap::new();
    for (pid, rids) in remote_by_provider {
        if let Ok(found) = sync_repo::find_remote_tracks(conn, pid, &rids) {
            for (rid, track) in found {
                remote_map.insert((pid.to_string(), rid), track);
            }
        }
    }

    let mut songs: Vec<Song> = Vec::new();
    let mut index = 0usize;
    for (i, entry) in snapshot.items.iter().enumerate() {
        let song = match entry.k.as_str() {
            "l" => entry.id.and_then(|id| local_map.get(&id).cloned()),
            "r" => entry.rid.as_ref().and_then(|rid| {
                let pid = entry.pid.as_deref().unwrap_or("kugou");
                remote_map
                    .get(&(pid.to_string(), rid.clone()))
                    .map(crate::commands::player::remote_track_to_song)
            }),
            _ => None,
        };
        if let Some(song) = song {
            if i <= snapshot.index {
                index = songs.len();
            }
            songs.push(song);
        }
    }

    if songs.is_empty() {
        None
    } else {
        let index = index.min(songs.len() - 1);
        Some((songs, index))
    }
}

/// 启动时恢复上次的队列、音量与播放模式（不自动播放）。
pub fn restore(state: &crate::state::AppState) {
    let (queue, volume, mode) = {
        let Ok(conn) = state.db.conn.lock() else {
            return;
        };
        (load_queue(&conn), load_volume(&conn), load_mode(&conn))
    };

    if let Some((songs, index)) = queue {
        // set_queue 会顺手持久化（此时还不知道索引），这里再按恢复的索引写一次
        state.set_queue(songs.clone());
        if let Ok(conn) = state.db.conn.lock() {
            let _ = save_queue(&conn, &songs, index);
        }
        let _ = state.send_audio_sync(crate::audio::PlayerCommand::RestoreQueue {
            songs,
            start_index: index,
        });
    }
    if let Some(volume) = volume {
        let _ = state.send_audio_sync(crate::audio::PlayerCommand::SetVolume(volume));
    }
    if let Some(mode) = mode {
        let _ = state.send_audio_sync(crate::audio::PlayerCommand::SetMode(mode));
    }
}

pub fn save_volume(conn: &Connection, volume: u32) -> rusqlite::Result<()> {
    settings_repo::set(conn, KEY_VOLUME, &volume.to_string())
}

pub fn load_volume(conn: &Connection) -> Option<u32> {
    settings_repo::get(conn, KEY_VOLUME)
        .ok()
        .flatten()
        .and_then(|v| v.parse().ok())
        .filter(|v| *v <= 100)
}

pub fn save_mode(conn: &Connection, mode: PlayMode) -> rusqlite::Result<()> {
    let text = serde_json::to_string(&mode)
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    settings_repo::set(conn, KEY_MODE, &text)
}

pub fn load_mode(conn: &Connection) -> Option<PlayMode> {
    settings_repo::get(conn, KEY_MODE)
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_str(&v).ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::connection::Db;

    fn local(id: i64, title: &str) -> Song {
        let mut s = Song::new_local(
            title.into(),
            "歌手".into(),
            "专辑".into(),
            200,
            format!("C:/music/{}.mp3", title),
            1,
            100,
        );
        s.id = id;
        s
    }

    #[test]
    fn queue_roundtrip_keeps_order_and_index() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        let songs = vec![local(7, "a"), local(8, "b"), local(9, "c")];
        // 真实歌曲必须先在库里，否则恢复时会被跳过
        for s in &songs {
            song_repo::upsert_local(&conn, s).unwrap();
        }
        let saved = song_repo::query_songs(&conn, None, 10, 0).unwrap();
        let ids: Vec<i64> = saved.iter().map(|s| s.id).collect();

        save_queue(&conn, &saved, 1).unwrap();
        let (loaded, index) = load_queue(&conn).unwrap();
        assert_eq!(loaded.len(), 3);
        assert_eq!(index, 1);
        assert_eq!(loaded.iter().map(|s| s.id).collect::<Vec<_>>(), ids);
    }

    #[test]
    fn volume_and_mode_roundtrip() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        assert_eq!(load_volume(&conn), None);
        save_volume(&conn, 65).unwrap();
        assert_eq!(load_volume(&conn), Some(65));

        assert!(load_mode(&conn).is_none());
        save_mode(&conn, PlayMode::SingleLoop).unwrap();
        assert_eq!(load_mode(&conn), Some(PlayMode::SingleLoop));
    }

    #[test]
    fn load_queue_restores_duplicates_remote_and_skips_missing() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();

        // 本地 3 首
        let mut local_ids = Vec::new();
        for t in ["a", "b", "c"] {
            local_ids.push(song_repo::upsert_local(&conn, &local(0, t)).unwrap());
        }
        // 云端 2 首
        let mk_track = |rid: &str, title: &str| crate::domain::RemoteTrack {
            id: 0,
            provider_id: "kugou".into(),
            remote_id: rid.into(),
            album_audio_id: None,
            title: title.into(),
            artist: "歌手".into(),
            album: "专辑".into(),
            duration: 100,
            cover_url: None,
            external_url: None,
            fee_type: None,
            added_at: None,
            synced_at: crate::domain::song::now_secs(),
        };
        let tracks = vec![mk_track("r1", "云一"), mk_track("r2", "云二")];
        sync_repo::upsert_remote_tracks(&conn, &tracks).unwrap();
        let remote_songs: Vec<Song> = tracks
            .iter()
            .map(crate::commands::player::remote_track_to_song)
            .collect();

        let by_id = |id: i64| song_repo::get_by_ids(&conn, &[id]).unwrap()[0].clone();
        let mut queue = vec![
            by_id(local_ids[0]),
            remote_songs[0].clone(),
            by_id(local_ids[1]),
            remote_songs[1].clone(),
            by_id(local_ids[2]),
        ];
        // 队列里重复出现同一首：批量恢复不能把它合并掉
        queue.push(queue[0].clone());
        save_queue(&conn, &queue, 3).unwrap();

        let (loaded, index) = load_queue(&conn).unwrap();
        assert_eq!(loaded.len(), 6);
        assert_eq!(loaded[0].id, queue[0].id);
        assert_eq!(loaded[1].remote_id.as_deref(), Some("r1"));
        assert_eq!(loaded[3].remote_id.as_deref(), Some("r2"));
        assert_eq!(loaded[5].id, queue[0].id, "重复曲目必须重复恢复");
        assert_eq!(index, 3, "索引应指向原队列第 3 项");

        // 库里不存在的条目、未知类型都被跳过，其余保持顺序
        let snapshot = QueueSnapshot {
            items: vec![
                QueueEntry { k: "l".into(), id: Some(local_ids[0]), rid: None, pid: None },
                QueueEntry { k: "l".into(), id: Some(987_654_321), rid: None, pid: None },
                QueueEntry { k: "r".into(), id: None, rid: Some("r2".into()), pid: None },
                QueueEntry { k: "x".into(), id: None, rid: None, pid: None },
                QueueEntry { k: "r".into(), id: None, rid: Some("不存在的云端歌曲".into()), pid: None },
            ],
            index: 2,
        };
        settings_repo::set(&conn, KEY_QUEUE, &serde_json::to_string(&snapshot).unwrap()).unwrap();
        let (loaded, index) = load_queue(&conn).unwrap();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].id, local_ids[0]);
        assert_eq!(loaded[1].remote_id.as_deref(), Some("r2"));
        // 原 index=2 那一项（r2）恢复成功，它是最后一个 i<=index 的可恢复项
        assert_eq!(index, 1);
    }

    #[test]
    fn broken_queue_json_is_ignored() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        settings_repo::set(&conn, KEY_QUEUE, "{not json").unwrap();
        assert!(load_queue(&conn).is_none());
    }

    #[test]
    fn queue_roundtrip_restores_netease_and_kugou_providers() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        let kg = crate::domain::RemoteTrack {
            id: 0,
            provider_id: "kugou".into(),
            remote_id: "kg-hash".into(),
            album_audio_id: None,
            title: "酷狗曲目".into(),
            artist: "歌手".into(),
            album: "".into(),
            duration: 180,
            cover_url: None,
            external_url: None,
            fee_type: Some("free".into()),
            added_at: None,
            synced_at: crate::domain::song::now_secs(),
        };
        let ne = crate::domain::RemoteTrack {
            id: 0,
            provider_id: "netease".into(),
            remote_id: "405079779".into(),
            album_audio_id: None,
            title: "secret base".into(),
            artist: "SILENT SIREN".into(),
            album: "".into(),
            duration: 342,
            cover_url: None,
            external_url: None,
            fee_type: Some("free".into()),
            added_at: None,
            synced_at: crate::domain::song::now_secs(),
        };
        sync_repo::upsert_remote_tracks(&conn, &[kg.clone(), ne.clone()]).unwrap();
        let queue = vec![
            crate::commands::player::remote_track_to_song(&kg),
            crate::commands::player::remote_track_to_song(&ne),
        ];
        save_queue(&conn, &queue, 1).unwrap();
        let (loaded, index) = load_queue(&conn).unwrap();
        assert_eq!(loaded.len(), 2);
        assert_eq!(index, 1);
        assert_eq!(loaded[0].provider_id.as_deref(), Some("kugou"));
        assert_eq!(loaded[1].provider_id.as_deref(), Some("netease"));
        assert_eq!(loaded[1].remote_id.as_deref(), Some("405079779"));
    }
}
