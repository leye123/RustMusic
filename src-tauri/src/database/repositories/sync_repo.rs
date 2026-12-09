//! 第三方平台同步数据仓储：remote_tracks / remote_playlists / remote_favorites / sync_history。
//! 关键规则：按 provider_id + remote_id 去重；平台删除时标记 is_deleted，不物理删除。

use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::domain::song::now_secs;
use crate::domain::{RemotePlaylist, RemoteTrack, SyncReport};

/// 单条 SQL 的绑定参数上限。
///
/// SQLite 的 SQLITE_MAX_VARIABLE_NUMBER 在老版本是 999（3.32 之后才是 32766），
/// 批量查询按 500 分块，兼容老版本的同时也避免超长 IN 列表的解析开销。
const PARAM_CHUNK: usize = 500;

/// 从标准 12 列的 remote_tracks 查询结果构造 RemoteTrack。
///
/// 所有 `SELECT id, provider_id, remote_id, album_audio_id, title, artist, album,
/// duration, cover_url, external_url, added_at, synced_at` 都必须走这个映射，
/// 避免每个查询各写一份、列顺序一旦走偏就静默读错字段。
fn row_to_remote_track(r: &Row<'_>) -> rusqlite::Result<RemoteTrack> {
    Ok(RemoteTrack {
        id: r.get(0)?,
        provider_id: r.get(1)?,
        remote_id: r.get(2)?,
        album_audio_id: r.get(3)?,
        title: r.get(4)?,
        artist: r.get(5)?,
        album: r.get(6)?,
        duration: r.get::<_, i64>(7)? as u32,
        cover_url: r.get(8)?,
        external_url: r.get(9)?,
        added_at: r.get(10)?,
        synced_at: r.get(11)?,
    })
}

// ===== remote_tracks =====

/// 批量 upsert 远程歌曲（按 provider_id + remote_id 去重）。返回 (新增数, 更新数)
pub fn upsert_remote_tracks(conn: &Connection, tracks: &[RemoteTrack]) -> rusqlite::Result<(u32, u32)> {
    let mut added = 0;
    let mut updated = 0;
    for t in tracks {
        let exists: bool = conn.query_row(
            "SELECT 1 FROM remote_tracks WHERE provider_id=?1 AND remote_id=?2",
            params![t.provider_id, t.remote_id],
            |_| Ok(true),
        ).optional()?.unwrap_or(false);
        conn.execute(
            "INSERT INTO remote_tracks
                (provider_id, remote_id, album_audio_id, title, artist, album, duration, cover_url, external_url, added_at, synced_at, is_deleted)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,0)
             ON CONFLICT(provider_id, remote_id) DO UPDATE SET
                album_audio_id=excluded.album_audio_id,
                title=excluded.title, artist=excluded.artist, album=excluded.album,
                duration=excluded.duration,
                -- 新数据没有封面时保留已有封面，避免一次失败同步把封面清空
                cover_url=COALESCE(excluded.cover_url, remote_tracks.cover_url),
                external_url=excluded.external_url, synced_at=excluded.synced_at,
                is_deleted=0",
            params![t.provider_id, t.remote_id, t.album_audio_id, t.title, t.artist, t.album, t.duration as i64,
                t.cover_url, t.external_url, t.added_at, now_secs()],
        )?;
        if exists { updated += 1 } else { added += 1 }
    }
    Ok((added, updated))
}

/// 将本次同步未见到的歌曲标记为失效（is_deleted=1），不物理删除
pub fn mark_tracks_deleted(conn: &Connection, provider_id: &str, synced_before: i64) -> rusqlite::Result<u32> {
    conn.execute(
        "UPDATE remote_tracks SET is_deleted=1
         WHERE provider_id=?1 AND is_deleted=0 AND synced_at < ?2",
        params![provider_id, synced_before],
    ).map(|n| n as u32)
}

pub fn list_remote_tracks(conn: &Connection, provider_id: &str) -> rusqlite::Result<Vec<RemoteTrack>> {
    let mut stmt = conn.prepare(
        "SELECT id, provider_id, remote_id, album_audio_id, title, artist, album, duration, cover_url, external_url, added_at, synced_at
         FROM remote_tracks WHERE provider_id=?1 AND is_deleted=0 ORDER BY added_at DESC",
    )?;
    let rows = stmt.query_map(params![provider_id], row_to_remote_track)?;
    let mut out = Vec::new();
    for r in rows { out.push(r?); }
    Ok(out)
}

// ===== remote_playlists =====

pub fn upsert_remote_playlists(conn: &Connection, lists: &[RemotePlaylist]) -> rusqlite::Result<(u32, u32)> {
    let mut added = 0;
    let mut updated = 0;
    for p in lists {
        let exists: bool = conn.query_row(
            "SELECT 1 FROM remote_playlists WHERE provider_id=?1 AND remote_id=?2",
            params![p.provider_id, p.remote_id], |_| Ok(true),
        ).optional()?.unwrap_or(false);
        conn.execute(
            "INSERT INTO remote_playlists
                (provider_id, remote_id, name, description, cover_url, track_count, synced_at, is_deleted)
             VALUES (?1,?2,?3,?4,?5,?6,?7,0)
             ON CONFLICT(provider_id, remote_id) DO UPDATE SET
                name=excluded.name, description=excluded.description,
                cover_url=excluded.cover_url, track_count=excluded.track_count,
                synced_at=excluded.synced_at, is_deleted=0",
            params![p.provider_id, p.remote_id, p.name, p.description, p.cover_url,
                p.track_count as i64, now_secs()],
        )?;
        if exists { updated += 1 } else { added += 1 }
    }
    Ok((added, updated))
}

pub fn mark_playlists_deleted(conn: &Connection, provider_id: &str, synced_before: i64) -> rusqlite::Result<u32> {
    conn.execute(
        "UPDATE remote_playlists SET is_deleted=1
         WHERE provider_id=?1 AND is_deleted=0 AND synced_at < ?2",
        params![provider_id, synced_before],
    ).map(|n| n as u32)
}

pub fn list_remote_playlists(conn: &Connection, provider_id: &str) -> rusqlite::Result<Vec<RemotePlaylist>> {
    let mut stmt = conn.prepare(
        "SELECT id, provider_id, remote_id, name, description, cover_url, track_count, synced_at
         FROM remote_playlists WHERE provider_id=?1 AND is_deleted=0
         ORDER BY position ASC, id ASC",
    )?;
    let rows = stmt.query_map(params![provider_id], |r| Ok(RemotePlaylist {
        id: r.get(0)?, provider_id: r.get(1)?, remote_id: r.get(2)?,
        name: r.get(3)?, description: r.get(4)?, cover_url: r.get(5)?,
        track_count: r.get::<_, i64>(6)? as u32, synced_at: r.get(7)?,
    }))?;
    let mut out = Vec::new();
    for r in rows { out.push(r?); }
    Ok(out)
}

/// 按云端返回顺序写入歌单排序（0 起），保证界面分组顺序与酷狗一致
pub fn set_playlist_positions(
    conn: &Connection,
    provider_id: &str,
    remote_ids: &[String],
) -> rusqlite::Result<()> {
    for (pos, rid) in remote_ids.iter().enumerate() {
        conn.execute(
            "UPDATE remote_playlists SET position=?1 WHERE provider_id=?2 AND remote_id=?3",
            params![pos as i64, provider_id, rid],
        )?;
    }
    Ok(())
}

/// 读取某个云歌单的歌曲（按同步时保存的顺序）
pub fn list_playlist_tracks(
    conn: &Connection,
    provider_id: &str,
    playlist_remote_id: &str,
) -> rusqlite::Result<Vec<RemoteTrack>> {
    let mut stmt = conn.prepare(
        "SELECT t.id, t.provider_id, t.remote_id, t.album_audio_id, t.title, t.artist, t.album, t.duration,
                t.cover_url, t.external_url, t.added_at, t.synced_at
         FROM remote_tracks t
         INNER JOIN remote_playlist_tracks pt ON pt.track_id = t.id
         INNER JOIN remote_playlists p ON p.id = pt.playlist_id
         WHERE p.provider_id=?1 AND p.remote_id=?2 AND p.is_deleted=0 AND t.is_deleted=0
         ORDER BY pt.position ASC, t.id ASC",
    )?;
    let rows = stmt.query_map(params![provider_id, playlist_remote_id], row_to_remote_track)?;
    let mut out = Vec::new();
    for r in rows { out.push(r?); }
    Ok(out)
}

/// 按 remote_id 查单首远程歌曲（播放时使用）
pub fn find_remote_track(
    conn: &Connection,
    provider_id: &str,
    remote_id: &str,
) -> rusqlite::Result<Option<RemoteTrack>> {
    conn.query_row(
        "SELECT id, provider_id, remote_id, album_audio_id, title, artist, album, duration,
                cover_url, external_url, added_at, synced_at
         FROM remote_tracks WHERE provider_id=?1 AND remote_id=?2 AND is_deleted=0",
        params![provider_id, remote_id],
        row_to_remote_track,
    ).optional()
}

/// 按 remote_id 批量查远程歌曲，返回 `remote_id -> 记录`。
///
/// - 已标记失效（`is_deleted=1`）的记录不会返回，与 `find_remote_track` 一致；
/// - 按 `PARAM_CHUNK` 分块，id 列表再长也不会撞上 SQLite 变量数上限；
/// - 调用方按自己的 id 顺序查表即可保持顺序与重复项（队列恢复依赖这一点）。
pub fn find_remote_tracks(
    conn: &Connection,
    provider_id: &str,
    remote_ids: &[String],
) -> rusqlite::Result<std::collections::HashMap<String, RemoteTrack>> {
    let mut out = std::collections::HashMap::new();
    if remote_ids.is_empty() {
        return Ok(out);
    }
    for chunk in remote_ids.chunks(PARAM_CHUNK) {
        // 显式编号：provider_id 固定占 ?1，IN 列表从 ?2 开始，避免与自动编号混淆
        let placeholders: Vec<String> = (0..chunk.len()).map(|i| format!("?{}", i + 2)).collect();
        let sql = format!(
            "SELECT id, provider_id, remote_id, album_audio_id, title, artist, album, duration,
                    cover_url, external_url, added_at, synced_at
             FROM remote_tracks
             WHERE provider_id=?1 AND is_deleted=0 AND remote_id IN ({})",
            placeholders.join(",")
        );
        let mut stmt = conn.prepare(&sql)?;
        let mut args: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(chunk.len() + 1);
        args.push(&provider_id);
        for rid in chunk {
            args.push(rid);
        }
        let rows = stmt.query_map(args.as_slice(), row_to_remote_track)?;
        for r in rows {
            let t = r?;
            out.insert(t.remote_id.clone(), t);
        }
    }
    Ok(out)
}

/// 按远程表主键 id 查歌曲（云端歌曲在播放状态里用 -1_000_000-row_id 作为 song.id）
pub fn find_remote_track_by_row_id(
    conn: &Connection,
    row_id: i64,
) -> rusqlite::Result<Option<RemoteTrack>> {
    conn.query_row(
        "SELECT id, provider_id, remote_id, album_audio_id, title, artist, album, duration,
                cover_url, external_url, added_at, synced_at
         FROM remote_tracks WHERE id=?1",
        params![row_id],
        row_to_remote_track,
    ).optional()
}

/// 关联歌单与歌曲
pub fn set_playlist_tracks(
    conn: &Connection,
    playlist_id: i64,
    track_remote_ids: &[String],
    provider_id: &str,
) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM remote_playlist_tracks WHERE playlist_id=?1", params![playlist_id])?;
    for (pos, rid) in track_remote_ids.iter().enumerate() {
        let track_id: Option<i64> = conn.query_row(
            "SELECT id FROM remote_tracks WHERE provider_id=?1 AND remote_id=?2",
            params![provider_id, rid], |r| r.get(0),
        ).optional()?;
        if let Some(tid) = track_id {
            conn.execute(
                "INSERT OR IGNORE INTO remote_playlist_tracks (playlist_id, track_id, position) VALUES (?1,?2,?3)",
                params![playlist_id, tid, pos as i64],
            )?;
        }
    }
    Ok(())
}

// ===== remote_favorites =====

pub fn set_remote_favorites(conn: &Connection, provider_id: &str, track_remote_ids: &[String]) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM remote_favorites WHERE provider_id=?1", params![provider_id])?;
    // 顺序按云端「我喜欢」列表的返回顺序落库，界面不再按同步时间乱序
    for (pos, rid) in track_remote_ids.iter().enumerate() {
        let tid: Option<i64> = conn.query_row(
            "SELECT id FROM remote_tracks WHERE provider_id=?1 AND remote_id=?2",
            params![provider_id, rid], |r| r.get(0),
        ).optional()?;
        if let Some(tid) = tid {
            conn.execute(
                "INSERT OR IGNORE INTO remote_favorites (provider_id, track_id, created_at, position) VALUES (?1,?2,?3,?4)",
                params![provider_id, tid, now_secs(), pos as i64],
            )?;
        }
    }
    Ok(())
}

pub fn list_remote_favorites(conn: &Connection, provider_id: &str) -> rusqlite::Result<Vec<RemoteTrack>> {
    let mut stmt = conn.prepare(
        "SELECT t.id, t.provider_id, t.remote_id, t.album_audio_id, t.title, t.artist, t.album, t.duration,
                t.cover_url, t.external_url, t.added_at, t.synced_at
         FROM remote_tracks t
         INNER JOIN remote_favorites f ON f.track_id = t.id
         WHERE f.provider_id=?1 AND t.is_deleted=0
         ORDER BY f.position ASC, f.created_at DESC",
    )?;
    let rows = stmt.query_map(params![provider_id], row_to_remote_track)?;
    let mut out = Vec::new();
    for r in rows { out.push(r?); }
    Ok(out)
}

/// 更新单首远程歌曲的封面（补齐历史数据时使用）
pub fn set_remote_cover(
    conn: &Connection,
    provider_id: &str,
    remote_id: &str,
    cover_url: &str,
) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE remote_tracks SET cover_url=?1 WHERE provider_id=?2 AND remote_id=?3",
        params![cover_url, provider_id, remote_id],
    )?;
    Ok(())
}

/// 列出已有封面的远程歌曲（用于把封面预下载到本地缓存）
pub fn list_tracks_with_cover(
    conn: &Connection,
    provider_id: &str,
    limit: i64,
) -> rusqlite::Result<Vec<RemoteTrack>> {
    let mut stmt = conn.prepare(
        "SELECT id, provider_id, remote_id, album_audio_id, title, artist, album, duration,
                cover_url, external_url, added_at, synced_at
         FROM remote_tracks
         WHERE provider_id=?1 AND is_deleted=0 AND cover_url IS NOT NULL AND cover_url<>''
         ORDER BY id DESC LIMIT ?2",
    )?;
    let rows = stmt.query_map(params![provider_id, limit], row_to_remote_track)?;
    let mut out = Vec::new();
    for r in rows { out.push(r?); }
    Ok(out)
}

/// 列出缺少封面的远程歌曲（用于按需补齐）
pub fn list_tracks_missing_cover(
    conn: &Connection,
    provider_id: &str,
    limit: i64,
) -> rusqlite::Result<Vec<RemoteTrack>> {
    let mut stmt = conn.prepare(
        "SELECT id, provider_id, remote_id, album_audio_id, title, artist, album, duration,
                cover_url, external_url, added_at, synced_at
         FROM remote_tracks
         WHERE provider_id=?1 AND is_deleted=0 AND (cover_url IS NULL OR cover_url='')
         ORDER BY id DESC LIMIT ?2",
    )?;
    let rows = stmt.query_map(params![provider_id, limit], row_to_remote_track)?;
    let mut out = Vec::new();
    for r in rows { out.push(r?); }
    Ok(out)
}

// ===== remote_recent_plays（云端播放历史） =====

/// 记录一次云端歌曲播放（按 provider+remote_id 去重，刷新时间）
pub fn record_remote_play(conn: &Connection, t: &RemoteTrack) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO remote_recent_plays
            (provider_id, remote_id, title, artist, album, duration, cover_url, played_at)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8)
         ON CONFLICT(provider_id, remote_id) DO UPDATE SET
            title=excluded.title, artist=excluded.artist, album=excluded.album,
            duration=excluded.duration, cover_url=excluded.cover_url,
            played_at=excluded.played_at",
        params![
            t.provider_id, t.remote_id, t.title, t.artist, t.album,
            t.duration as i64, t.cover_url, now_secs()
        ],
    )?;
    Ok(())
}

/// 最近的云端播放记录：返回 (歌曲, 播放时间)
pub fn recently_played_remote(
    conn: &Connection,
    provider_id: &str,
    limit: i64,
) -> rusqlite::Result<Vec<(RemoteTrack, i64)>> {
    // 带上 remote_tracks 的真实行 id：前端用它生成唯一 song id，
    // 否则所有云端历史行都是同一个负数 id，列表 keyed each 会因重复 key 崩掉。
    let mut stmt = conn.prepare(
        "SELECT p.remote_id, p.title, p.artist, p.album, p.duration, p.cover_url, p.played_at,
                COALESCE(t.id, 0) AS track_row_id,
                t.album_audio_id
         FROM remote_recent_plays p
         LEFT JOIN remote_tracks t
                ON t.provider_id = p.provider_id AND t.remote_id = p.remote_id
         WHERE p.provider_id=?1 ORDER BY p.played_at DESC LIMIT ?2",
    )?;
    let rows = stmt.query_map(params![provider_id, limit], |r| {
        Ok((
            RemoteTrack {
                id: r.get::<_, i64>(7)?,
                provider_id: provider_id.to_string(),
                remote_id: r.get(0)?,
                album_audio_id: r.get(8)?,
                title: r.get(1)?,
                artist: r.get(2)?,
                album: r.get(3)?,
                duration: r.get::<_, i64>(4)? as u32,
                cover_url: r.get(5)?,
                external_url: None,
                added_at: None,
                synced_at: now_secs(),
            },
            r.get::<_, i64>(6)?,
        ))
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

// ===== sync_history =====

pub fn start_sync(conn: &Connection, provider_id: &str) -> rusqlite::Result<i64> {
    conn.execute(
        "INSERT INTO sync_history (provider_id, started_at, status) VALUES (?1, ?2, 'running')",
        params![provider_id, now_secs()],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn finish_sync(conn: &Connection, history_id: i64, report: &SyncReport) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE sync_history SET finished_at=?1, status=?2, added=?3, updated=?4, removed=?5, error=?6 WHERE id=?7",
        params![now_secs(), report.status, report.added as i64, report.updated as i64,
            report.removed as i64, report.error, history_id],
    )?;
    Ok(())
}

pub fn list_sync_history(conn: &Connection, provider_id: &str) -> rusqlite::Result<Vec<SyncReport>> {
    let mut stmt = conn.prepare(
        "SELECT provider_id, started_at, finished_at, status, added, updated, removed, error
         FROM sync_history WHERE provider_id=?1 ORDER BY started_at DESC LIMIT 20",
    )?;
    let rows = stmt.query_map(params![provider_id], |r| Ok(SyncReport {
        provider_id: r.get(0)?, started_at: r.get(1)?, finished_at: r.get(2)?,
        status: r.get(3)?, added: r.get::<_, i64>(4)? as u32,
        updated: r.get::<_, i64>(5)? as u32, removed: r.get::<_, i64>(6)? as u32,
        error: r.get(7)?,
    }))?;
    let mut out = Vec::new();
    for r in rows { out.push(r?); }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::connection::Db;

    fn track(id: &str) -> RemoteTrack {
        RemoteTrack {
            id: 0, provider_id: "kugou".into(), remote_id: id.into(),
            album_audio_id: None,
            title: format!("T{}", id), artist: "a".into(), album: "al".into(),
            duration: 100, cover_url: None, external_url: None, added_at: Some(1),
            synced_at: now_secs(),
        }
    }

    #[test]
    fn upsert_dedupes_and_marks_deleted() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        let (a, u) = upsert_remote_tracks(&conn, &[track("1"), track("2")]).unwrap();
        assert_eq!((a, u), (2, 0));
        let (a, u) = upsert_remote_tracks(&conn, &[track("1")]).unwrap();
        assert_eq!((a, u), (0, 1));
        assert_eq!(list_remote_tracks(&conn, "kugou").unwrap().len(), 2);

        // 模拟真实同步：1 号在本次同步中被见到（synced_at 较新），2 号仍是旧记录
        conn.execute("UPDATE remote_tracks SET synced_at=1000 WHERE remote_id='1'", []).unwrap();
        conn.execute("UPDATE remote_tracks SET synced_at=100 WHERE remote_id='2'", []).unwrap();
        // synced_before=1000：只有 synced_at < 1000 的（2 号）被标记失效
        let n = mark_tracks_deleted(&conn, "kugou", 1000).unwrap();
        assert_eq!(n, 1);
        // 1 号仍可见，2 号从可见列表消失（但没有被物理删除）
        let visible = list_remote_tracks(&conn, "kugou").unwrap();
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].remote_id, "1");
        let total: i64 = conn.query_row("SELECT COUNT(*) FROM remote_tracks", [], |r| r.get(0)).unwrap();
        assert_eq!(total, 2, "失效记录不应物理删除");
    }

    #[test]
    fn playlists_favorites_and_history() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        upsert_remote_tracks(&conn, &[track("t1")]).unwrap();
        let p = RemotePlaylist {
            id: 0, provider_id: "kugou".into(), remote_id: "p1".into(),
            name: "歌单".into(), description: "".into(), cover_url: None,
            track_count: 1, synced_at: now_secs(),
        };
        upsert_remote_playlists(&conn, &[p]).unwrap();
        let plist = list_remote_playlists(&conn, "kugou").unwrap();
        assert_eq!(plist.len(), 1);
        set_playlist_tracks(&conn, plist[0].id, &["t1".into()], "kugou").unwrap();
        set_remote_favorites(&conn, "kugou", &["t1".into()]).unwrap();
        assert_eq!(list_remote_favorites(&conn, "kugou").unwrap().len(), 1);

        let hid = start_sync(&conn, "kugou").unwrap();
        let report = SyncReport {
            provider_id: "kugou".into(), started_at: now_secs(), finished_at: None,
            status: "success".into(), added: 1, updated: 0, removed: 0, error: None,
        };
        finish_sync(&conn, hid, &report).unwrap();
        assert_eq!(list_sync_history(&conn, "kugou").unwrap().len(), 1);
    }

    #[test]
    fn playlist_track_mapping_is_isolated_per_playlist() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        upsert_remote_tracks(&conn, &[track("a"), track("b"), track("c")]).unwrap();
        let mk = |rid: &str, name: &str| RemotePlaylist {
            id: 0, provider_id: "kugou".into(), remote_id: rid.into(),
            name: name.into(), description: "".into(), cover_url: None,
            track_count: 0, synced_at: now_secs(),
        };
        // 两个同名歌单 + 一个空歌单：同名不能合并，key 用 remote_id
        upsert_remote_playlists(
            &conn,
            &[mk("p1", "同名歌单"), mk("p2", "同名歌单"), mk("p3", "空歌单")],
        )
        .unwrap();
        let lists = list_remote_playlists(&conn, "kugou").unwrap();
        assert_eq!(lists.len(), 3, "同名歌单必须作为独立歌单存在");

        let id_of = |rid: &str| lists.iter().find(|p| p.remote_id == rid).unwrap().id;
        // p1: a,b；p2: c,a（a 同时在两个歌单里是合法的）；p3 空
        set_playlist_tracks(&conn, id_of("p1"), &["a".into(), "b".into()], "kugou").unwrap();
        set_playlist_tracks(&conn, id_of("p2"), &["c".into(), "a".into()], "kugou").unwrap();

        let p1: Vec<String> = list_playlist_tracks(&conn, "kugou", "p1")
            .unwrap().into_iter().map(|t| t.remote_id).collect();
        let p2: Vec<String> = list_playlist_tracks(&conn, "kugou", "p2")
            .unwrap().into_iter().map(|t| t.remote_id).collect();
        assert_eq!(p1, vec!["a", "b"], "每个歌单只返回自己的曲目，且保持歌单内顺序");
        assert_eq!(p2, vec!["c", "a"]);
        assert!(list_playlist_tracks(&conn, "kugou", "p3").unwrap().is_empty(), "空歌单返回空列表");
    }

    #[test]
    fn favorites_keep_cloud_order() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        upsert_remote_tracks(&conn, &[track("a"), track("b"), track("c")]).unwrap();
        // 云端「我喜欢」顺序：c → a → b
        set_remote_favorites(&conn, "kugou", &["c".into(), "a".into(), "b".into()]).unwrap();
        let got: Vec<String> = list_remote_favorites(&conn, "kugou")
            .unwrap()
            .into_iter()
            .map(|t| t.remote_id)
            .collect();
        assert_eq!(got, vec!["c", "a", "b"]);
    }

    #[test]
    fn playlist_positions_and_track_order() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        upsert_remote_tracks(&conn, &[track("a"), track("b")]).unwrap();
        let mk = |rid: &str, name: &str| RemotePlaylist {
            id: 0, provider_id: "kugou".into(), remote_id: rid.into(),
            name: name.into(), description: "".into(), cover_url: None,
            track_count: 2, synced_at: now_secs(),
        };
        upsert_remote_playlists(&conn, &[mk("p1", "歌单一"), mk("p2", "歌单二")]).unwrap();
        // 云端顺序：p2 在 p1 前面
        set_playlist_positions(&conn, "kugou", &["p2".into(), "p1".into()]).unwrap();
        let lists = list_remote_playlists(&conn, "kugou").unwrap();
        assert_eq!(lists[0].remote_id, "p2");

        let p1 = lists.iter().find(|p| p.remote_id == "p1").unwrap();
        set_playlist_tracks(&conn, p1.id, &["b".into(), "a".into()], "kugou").unwrap();
        let tracks: Vec<String> = list_playlist_tracks(&conn, "kugou", "p1")
            .unwrap()
            .into_iter()
            .map(|t| t.remote_id)
            .collect();
        assert_eq!(tracks, vec!["b", "a"]);
    }

    #[test]
    fn remote_recent_plays_records_and_orders() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        let mk = |id: &str, title: &str| crate::domain::RemoteTrack {
            id: 0, provider_id: "kugou".into(), remote_id: id.into(),
            album_audio_id: Some(1), title: title.into(), artist: "a".into(),
            album: "al".into(), duration: 100, cover_url: None,
            external_url: None, added_at: None, synced_at: now_secs(),
        };
        // 历史行必须能拿到 remote_tracks 的真实行 id：前端用 -1_000_000-row_id 生成列表 id，
        // 拿不到的话所有行都会变成同一个负数 id，keyed each 直接崩（表现为列表一直"加载中"）
        upsert_remote_tracks(&conn, &[mk("h1", "第一首"), mk("h2", "第二首")]).unwrap();

        record_remote_play(&conn, &mk("h1", "第一首")).unwrap();
        conn.execute("UPDATE remote_recent_plays SET played_at = 100 WHERE remote_id='h1'", []).unwrap();
        record_remote_play(&conn, &mk("h2", "第二首")).unwrap();
        let list = recently_played_remote(&conn, "kugou", 10).unwrap();
        assert!(list[0].0.id > 0, "应关联到 remote_tracks 行 id");
        assert_ne!(list[0].0.id, list[1].0.id, "两首历史行的 id 必须不同");
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].0.remote_id, "h2", "最新播放应排在前面");
        // 重复播放同一首：只更新时间，不新增记录
        record_remote_play(&conn, &mk("h1", "第一首")).unwrap();
        let list2 = recently_played_remote(&conn, "kugou", 10).unwrap();
        assert_eq!(list2.len(), 2);
        assert_eq!(list2[0].0.remote_id, "h1");
    }

    #[test]
    fn find_remote_tracks_batches_across_chunks_and_skips_deleted() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        upsert_remote_tracks(&conn, &[track("b1"), track("b2")]).unwrap();
        // 失效记录不返回，与 find_remote_track 保持一致
        conn.execute("UPDATE remote_tracks SET is_deleted=1 WHERE remote_id='b2'", []).unwrap();

        let ids: Vec<String> = vec!["b1".into(), "b2".into(), "missing".into()];
        let map = find_remote_tracks(&conn, "kugou", &ids).unwrap();
        assert_eq!(map.len(), 1);
        assert_eq!(map["b1"].remote_id, "b1");
        assert!(!map.contains_key("b2"));
        assert!(!map.contains_key("missing"));

        // 1200 个 id 跨 PARAM_CHUNK 分块，必须全部取回
        let many: Vec<RemoteTrack> = (0..1200).map(|i| track(&format!("m{}", i))).collect();
        upsert_remote_tracks(&conn, &many).unwrap();
        let many_ids: Vec<String> = (0..1200).map(|i| format!("m{}", i)).collect();
        let map2 = find_remote_tracks(&conn, "kugou", &many_ids).unwrap();
        assert_eq!(map2.len(), 1200);
        assert_eq!(map2["m0"].title, "Tm0");
        assert_eq!(map2["m1199"].title, "Tm1199");

        // 空列表不产生 SQL
        assert!(find_remote_tracks(&conn, "kugou", &[]).unwrap().is_empty());
        // 其他平台的数据不串台
        assert!(find_remote_tracks(&conn, "other", &many_ids).unwrap().is_empty());
    }

    #[test]
    fn find_remote_track_returns_track() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        upsert_remote_tracks(&conn, &[track("x1")]).unwrap();
        assert!(find_remote_track(&conn, "kugou", "x1").unwrap().is_some());
        assert!(find_remote_track(&conn, "kugou", "missing").unwrap().is_none());
    }
}
