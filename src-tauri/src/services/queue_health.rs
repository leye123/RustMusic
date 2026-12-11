//! 播放队列健康检查：剔除已经不存在的歌曲。
//!
//! 队列是运行时快照，和 `songs` / `remote_tracks` 两张表没有外键：
//! 删除歌曲、换盘、旧版本残留都会让队列里留下失效 id。
//! 失效条目最坏的表现是「点了没反应」或「跳错歌」，所以在这些时机做一次校验：
//! 启动恢复队列后、删除歌曲后、点播队列中某一首之前。

use std::collections::HashSet;

use rusqlite::Connection;

use crate::database::repositories::{song_repo, sync_repo};
use crate::domain::song::{Song, SourceType};

/// 云端歌曲所属平台（目前只接了酷狗；与 playback_state::load_queue 保持一致）
const PROVIDER: &str = "kugou";

/// 保留仍然存在的条目，顺序与重复项都保持原样。
///
/// - 本地歌曲：必须还在 `songs` 表里；
/// - 云端歌曲：必须还能按 `remote_id` 找到 `remote_tracks` 记录。
pub fn retain_existing(conn: &Connection, songs: &[Song]) -> rusqlite::Result<Vec<Song>> {
    if songs.is_empty() {
        return Ok(Vec::new());
    }
    let local_ids: Vec<i64> = songs
        .iter()
        .filter(|s| s.source_type == SourceType::Local)
        .map(|s| s.id)
        .collect();
    let existing_local: HashSet<i64> = if local_ids.is_empty() {
        HashSet::new()
    } else {
        song_repo::get_by_ids(conn, &local_ids)?
            .into_iter()
            .map(|s| s.id)
            .collect()
    };

    let remote_ids: Vec<String> = songs
        .iter()
        .filter(|s| s.source_type == SourceType::Remote)
        .filter_map(|s| s.remote_id.clone())
        .collect();
    let existing_remote = if remote_ids.is_empty() {
        HashSet::new()
    } else {
        sync_repo::find_remote_tracks(conn, PROVIDER, &remote_ids)?
            .into_keys()
            .collect()
    };

    Ok(songs
        .iter()
        .filter(|song| match song.source_type {
            SourceType::Local => existing_local.contains(&song.id),
            SourceType::Remote => song
                .remote_id
                .as_ref()
                .map(|rid| existing_remote.contains(rid))
                .unwrap_or(false),
        })
        .cloned()
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::connection::Db;

    fn local_song(id: i64) -> Song {
        Song {
            id,
            title: format!("song{id}"),
            artist: String::new(),
            album: String::new(),
            duration: 100,
            cover_path: None,
            source_type: SourceType::Local,
            provider_id: None,
            remote_id: None,
            local_path: Some(format!("C:/music/{id}.mp3")),
            file_mtime: None,
            file_size: None,
            created_at: 0,
        }
    }

    fn remote_song(id: i64, rid: &str) -> Song {
        Song {
            id,
            title: format!("remote{rid}"),
            artist: String::new(),
            album: String::new(),
            duration: 100,
            cover_path: None,
            source_type: SourceType::Remote,
            provider_id: Some(PROVIDER.into()),
            remote_id: Some(rid.into()),
            local_path: None,
            file_mtime: None,
            file_size: None,
            created_at: 0,
        }
    }

    fn seed_local(conn: &Connection, id: i64) {
        conn.execute(
            "INSERT INTO songs (id, title, artist, album, duration, source_type, created_at)
             VALUES (?1, 't', '', '', 100, 'local', 0)",
            rusqlite::params![id],
        )
        .unwrap();
    }

    fn seed_remote(conn: &Connection, rid: &str) {
        conn.execute(
            "INSERT INTO remote_tracks (provider_id, remote_id, title, artist, album, duration, synced_at)
             VALUES (?1, ?2, 't', '', '', 100, 0)",
            rusqlite::params![PROVIDER, rid],
        )
        .unwrap();
    }

    #[test]
    fn drops_missing_and_keeps_order() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        seed_local(&conn, 1);
        seed_local(&conn, 3);
        seed_remote(&conn, "r-alive");

        let queue = vec![
            local_song(1),
            local_song(2),          // 已从音乐库删除
            remote_song(-1_000_001, "r-alive"),
            remote_song(-1_000_002, "r-gone"), // 远端记录不存在
            local_song(3),
            local_song(1),          // 重复项要保留
        ];
        let kept = retain_existing(&conn, &queue).unwrap();
        let ids: Vec<i64> = kept.iter().map(|s| s.id).collect();
        assert_eq!(ids, vec![1, -1_000_001, 3, 1], "顺序与重复项都应保持");
    }

    #[test]
    fn empty_queue_is_fine() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        assert!(retain_existing(&conn, &[]).unwrap().is_empty());
    }
}