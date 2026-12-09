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
        }),
        crate::domain::song::SourceType::Local => {
            if song.id > 0 {
                Some(QueueEntry {
                    k: "l".into(),
                    id: Some(song.id),
                    rid: None,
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

    let mut songs: Vec<Song> = Vec::new();
    let mut index = 0usize;
    for (i, entry) in snapshot.items.iter().enumerate() {
        let song = match entry.k.as_str() {
            "l" => entry
                .id
                .and_then(|id| song_repo::get_by_ids(conn, &[id]).ok()?.into_iter().next()),
            "r" => entry.rid.as_ref().and_then(|rid| {
                sync_repo::find_remote_track(conn, "kugou", rid)
                    .ok()
                    .flatten()
                    .map(|t| crate::commands::player::remote_track_to_song(&t))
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
    fn broken_queue_json_is_ignored() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        settings_repo::set(&conn, KEY_QUEUE, "{not json").unwrap();
        assert!(load_queue(&conn).is_none());
    }
}
