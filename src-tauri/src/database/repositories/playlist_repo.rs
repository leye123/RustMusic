use rusqlite::{params, Connection};

use crate::domain::song::{now_secs, Song, SourceType};
use super::song_repo::{row_to_song, SONG_COLUMNS_PREFIXED};

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Playlist {
    pub id: i64,
    pub name: String,
    pub description: String,
    pub source_type: String,
    pub provider_id: Option<String>,
    pub remote_id: Option<String>,
    pub created_at: i64,
    pub song_count: i64,
}

fn row_to_playlist(r: &Row<'_>) -> rusqlite::Result<Playlist> {
    Ok(Playlist {
        id: r.get("id")?,
        name: r.get("name")?,
        description: r.get("description")?,
        source_type: r.get("source_type")?,
        provider_id: r.get("provider_id")?,
        remote_id: r.get("remote_id")?,
        created_at: r.get("created_at")?,
        song_count: r.get("song_count")?,
    })
}

use rusqlite::Row;

/// 创建歌单
pub fn create_playlist(conn: &Connection, name: &str) -> rusqlite::Result<i64> {
    conn.execute(
        "INSERT INTO playlists (name, description, source_type, created_at) VALUES (?1, '', 'local', ?2)",
        params![name, now_secs()],
    )?;
    Ok(conn.last_insert_rowid())
}

/// 重命名歌单
pub fn rename_playlist(conn: &Connection, id: i64, name: &str) -> rusqlite::Result<()> {
    conn.execute("UPDATE playlists SET name = ?1 WHERE id = ?2 AND source_type='local'", params![name, id])?;
    Ok(())
}

/// 更新歌单描述
pub fn update_description(conn: &Connection, id: i64, desc: &str) -> rusqlite::Result<()> {
    conn.execute("UPDATE playlists SET description = ?1 WHERE id = ?2 AND source_type='local'", params![desc, id])?;
    Ok(())
}

/// 删除歌单（仅本地歌单；关联通过外键级联删除）
pub fn delete_playlist(conn: &Connection, id: i64) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM playlists WHERE id = ?1 AND source_type='local'", params![id])?;
    Ok(())
}

/// 列出所有歌单（含歌曲数）
pub fn list_playlists(conn: &Connection) -> rusqlite::Result<Vec<Playlist>> {
    let mut stmt = conn.prepare(
        "SELECT p.id, p.name, p.description, p.source_type, p.provider_id, p.remote_id, p.created_at,
                (SELECT COUNT(*) FROM playlist_songs ps WHERE ps.playlist_id = p.id) AS song_count
         FROM playlists p ORDER BY p.created_at DESC",
    )?;
    let rows = stmt.query_map([], row_to_playlist)?;
    let mut out = Vec::new();
    for r in rows { out.push(r?); }
    Ok(out)
}

/// 添加歌曲到歌单（去重，放到末尾）
pub fn add_songs(conn: &Connection, playlist_id: i64, song_ids: &[i64]) -> rusqlite::Result<usize> {
    // 批量入歌单必须原子：中途失败整体回滚，不留"只加了一半"的歌单
    let tx = conn.unchecked_transaction()?;
    let mut count = 0;
    for &sid in song_ids {
        let pos: i64 = conn.query_row(
            "SELECT COALESCE(MAX(position), -1) + 1 FROM playlist_songs WHERE playlist_id = ?1",
            params![playlist_id], |r| r.get(0),
        )?;
        let changed = conn.execute(
            "INSERT OR IGNORE INTO playlist_songs (playlist_id, song_id, position) VALUES (?1, ?2, ?3)",
            params![playlist_id, sid, pos],
        )?;
        count += changed;
    }
    tx.commit()?;
    Ok(count)
}

/// 从歌单移除歌曲
pub fn remove_songs(conn: &Connection, playlist_id: i64, song_ids: &[i64]) -> rusqlite::Result<usize> {
    // 批量移除必须原子：中途失败整体回滚
    let tx = conn.unchecked_transaction()?;
    let mut count = 0;
    for &sid in song_ids {
        count += conn.execute(
            "DELETE FROM playlist_songs WHERE playlist_id = ?1 AND song_id = ?2",
            params![playlist_id, sid],
        )?;
    }
    tx.commit()?;
    Ok(count)
}

/// 调整歌曲在歌单中的位置：移除后插入到目标位置，并重写全部 position 保证唯一连续
pub fn move_song(conn: &Connection, playlist_id: i64, song_id: i64, new_position: i32) -> rusqlite::Result<()> {
    // 重写全部 position 必须原子：中途失败会留下重复或跳号的 position
    let tx = conn.unchecked_transaction()?;
    let mut ids: Vec<i64> = conn.prepare(
        "SELECT song_id FROM playlist_songs WHERE playlist_id = ?1 ORDER BY position ASC",
    )?
    .query_map(params![playlist_id], |r| r.get::<_, i64>(0))?
    .collect::<rusqlite::Result<Vec<_>>>()?;

    if let Some(from) = ids.iter().position(|&id| id == song_id) {
        let item = ids.remove(from);
        let target = (new_position.max(0) as usize).min(ids.len());
        ids.insert(target, item);
        // 重写所有 position
        for (pos, &id) in ids.iter().enumerate() {
            conn.execute(
                "UPDATE playlist_songs SET position = ?1 WHERE playlist_id = ?2 AND song_id = ?3",
                params![pos as i64, playlist_id, id],
            )?;
        }
    }
    tx.commit()?;
    Ok(())
}

/// 列出歌单中的歌曲（按 position）
pub fn playlist_songs(conn: &Connection, playlist_id: i64) -> rusqlite::Result<Vec<Song>> {
    let sql = format!(
        "SELECT {} FROM songs s
         INNER JOIN playlist_songs ps ON ps.song_id = s.id
         WHERE ps.playlist_id = ?1 ORDER BY ps.position ASC",
        SONG_COLUMNS_PREFIXED
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![playlist_id], row_to_song)?;
    let mut out = Vec::new();
    for r in rows { out.push(r?); }
    Ok(out)
}

// ===== 收藏 =====

/// 收藏歌曲（区分本地与云端来源）
pub fn add_favorite(conn: &Connection, song_id: i64, source: SourceType) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO favorites (song_id, source_type, created_at) VALUES (?1, ?2, ?3)",
        params![song_id, source.to_string(), now_secs()],
    )?;
    Ok(())
}

/// 取消收藏，返回实际删除的收藏关系条数。
///
/// 返回 0 表示关系本来就不存在（重复取消是幂等的），调用方应当据此判断，
/// 而不是无条件当作成功——之前的实现返回 `()`，删除 0 行也报成功。
pub fn remove_favorite(conn: &Connection, song_id: i64) -> rusqlite::Result<usize> {
    conn.execute("DELETE FROM favorites WHERE song_id = ?1", params![song_id])
}

/// 是否已收藏
pub fn is_favorite(conn: &Connection, song_id: i64) -> rusqlite::Result<bool> {
    conn.query_row("SELECT 1 FROM favorites WHERE song_id = ?1", params![song_id], |_| Ok(()))
        .map(|_| true)
        .or_else(|e| match e { rusqlite::Error::QueryReturnedNoRows => Ok(false), other => Err(other) })
}

/// 收藏列表（只返回本地收藏）。
///
/// 云端收藏的权威数据是 `remote_favorites`（由平台同步维护），不写进 favorites。
/// 历史上「存到本地」会把云端歌曲写进 favorites，这些行在这里被统一排除，
/// 保证本地收藏、最近添加、歌单「我的收藏」看到的是同一批数据。
pub fn favorites(conn: &Connection, source: Option<SourceType>) -> rusqlite::Result<Vec<Song>> {
    // 云端收藏不在 favorites 里（权威数据是 remote_favorites），显式返回空更安全
    if matches!(source, Some(SourceType::Remote)) {
        return Ok(Vec::new());
    }
    let sql = format!(
        "SELECT {} FROM songs s INNER JOIN favorites f ON f.song_id = s.id
         WHERE s.source_type = 'local' ORDER BY f.created_at DESC",
        SONG_COLUMNS_PREFIXED
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], row_to_song)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::connection::Db;
    use crate::database::repositories::song_repo::upsert_local;

    fn add_song(conn: &Connection, path: &str) -> i64 {
        upsert_local(conn, &Song::new_local(path.into(), "".into(), "".into(), 1, path.into(), 0, 0)).unwrap()
    }

    #[test]
    fn playlist_crud_and_songs() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        let s1 = add_song(&conn, "C:/a.mp3");
        let s2 = add_song(&conn, "C:/b.mp3");
        let pid = create_playlist(&conn, "我的歌单").unwrap();
        assert_eq!(add_songs(&conn, pid, &[s1, s2, s1]).unwrap(), 2); // 去重
        let songs = playlist_songs(&conn, pid).unwrap();
        assert_eq!(songs.len(), 2);
        rename_playlist(&conn, pid, "改名").unwrap();
        assert_eq!(list_playlists(&conn).unwrap()[0].name, "改名");
        remove_songs(&conn, pid, &[s1]).unwrap();
        assert_eq!(playlist_songs(&conn, pid).unwrap().len(), 1);
        delete_playlist(&conn, pid).unwrap();
        assert!(list_playlists(&conn).unwrap().is_empty());
    }

    #[test]
    fn add_songs_rolls_back_when_insert_fails() {
        // 回归：批量入歌单必须原子。旧实现逐条写入，中途失败会留下"只加了一半"的歌单。
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        let s1 = add_song(&conn, "C:/a.mp3");
        let s2 = add_song(&conn, "C:/b.mp3");
        let pid = create_playlist(&conn, "我的歌单").unwrap();
        // 注入失败：第 2 条（position >= 1）插入时中止
        conn.execute_batch(
            "CREATE TRIGGER inject_fail BEFORE INSERT ON playlist_songs
             WHEN NEW.position >= 1
             BEGIN SELECT RAISE(ABORT, 'injected failure'); END;",
        )
        .unwrap();
        let r = add_songs(&conn, pid, &[s1, s2]);
        assert!(r.is_err(), "注入的失败应让整批写入失败");
        assert!(
            playlist_songs(&conn, pid).unwrap().is_empty(),
            "中途失败必须整体回滚，不能留下只加了一半的歌单"
        );
    }

    #[test]
    fn favorites_toggle_and_filter() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        let s1 = add_song(&conn, "C:/a.mp3");
        assert!(!is_favorite(&conn, s1).unwrap());
        add_favorite(&conn, s1, SourceType::Local).unwrap();
        assert!(is_favorite(&conn, s1).unwrap());
        assert_eq!(favorites(&conn, None).unwrap().len(), 1);
        assert_eq!(favorites(&conn, Some(SourceType::Local)).unwrap().len(), 1);
        assert_eq!(favorites(&conn, Some(SourceType::Remote)).unwrap().len(), 0);
        remove_favorite(&conn, s1).unwrap();
        assert!(!is_favorite(&conn, s1).unwrap());
    }

    #[test]
    fn remote_song_materializes_and_reuses_same_row() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();

        // 同一首云端歌曲重复保存：复用同一 songs 行，只刷新元数据
        let id1 = super::super::song_repo::upsert_remote_song(
            &conn, "kugou", "HASH_A", "旧歌名", "歌手", "专辑", 180,
        )
        .unwrap();
        let id2 = super::super::song_repo::upsert_remote_song(
            &conn, "kugou", "HASH_A", "新歌名", "歌手", "专辑", 181,
        )
        .unwrap();
        assert_eq!(id1, id2, "同一 provider+remote_id 不能产生第二行");

        // 云端歌曲即使写了收藏关系，也不会出现在任何「本地收藏」查询里
        add_favorite(&conn, id1, SourceType::Remote).unwrap();
        add_favorite(&conn, id1, SourceType::Remote).unwrap();
        assert!(favorites(&conn, None).unwrap().is_empty());
        assert!(favorites(&conn, Some(SourceType::Local)).unwrap().is_empty());
        assert!(favorites(&conn, Some(SourceType::Remote)).unwrap().is_empty());

        // 物化后的行本身仍保留，标题被刷新成最新
        let song = super::super::song_repo::get_by_ids(&conn, &[id1]).unwrap();
        assert_eq!(song[0].title, "新歌名");
        assert_eq!(song[0].remote_id.as_deref(), Some("HASH_A"));

        // 物化后可加入本地歌单，且重复添加去重
        let pid = create_playlist(&conn, "云端收藏").unwrap();
        assert_eq!(add_songs(&conn, pid, &[id1, id1]).unwrap(), 1);
        let in_list = playlist_songs(&conn, pid).unwrap();
        assert_eq!(in_list.len(), 1);
        assert_eq!(in_list[0].id, id1);
        assert_eq!(in_list[0].provider_id.as_deref(), Some("kugou"));
    }

    #[test]
    fn remove_favorite_reports_affected_rows() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        let s1 = add_song(&conn, "C:/a.mp3");
        add_favorite(&conn, s1, SourceType::Local).unwrap();
        // 第一次真的删掉 1 行
        assert_eq!(remove_favorite(&conn, s1).unwrap(), 1);
        // 再删一次是幂等的，返回 0，调用方不能把这个当成"删除成功"
        assert_eq!(remove_favorite(&conn, s1).unwrap(), 0);
        assert!(favorites(&conn, Some(SourceType::Local)).unwrap().is_empty());
    }

    #[test]
    fn local_favorites_exclude_remote_rows() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        let local = add_song(&conn, "C:/a.mp3");
        let remote = super::super::song_repo::upsert_remote_song(
            &conn, "kugou", "REMOTE_1", "云歌", "歌手", "专辑", 200,
        )
        .unwrap();
        add_favorite(&conn, local, SourceType::Local).unwrap();
        add_favorite(&conn, remote, SourceType::Remote).unwrap();

        // 无论带不带 source 过滤，本地收藏都只返回本地歌曲行
        let locals = favorites(&conn, Some(SourceType::Local)).unwrap();
        assert_eq!(locals.len(), 1);
        assert_eq!(locals[0].id, local);
        assert_eq!(favorites(&conn, None).unwrap().len(), 1);

        // 取消本地收藏不影响歌曲行（更不会删文件/云端缓存）
        assert_eq!(remove_favorite(&conn, local).unwrap(), 1);
        assert!(favorites(&conn, Some(SourceType::Local)).unwrap().is_empty());
        assert!(favorites(&conn, None).unwrap().is_empty());
        let remaining: i64 = conn
            .query_row("SELECT COUNT(*) FROM songs WHERE id=?1", params![remote], |r| r.get(0))
            .unwrap();
        assert_eq!(remaining, 1);
    }

    #[test]
    fn move_song_updates_position() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        let s1 = add_song(&conn, "C:/a.mp3");
        let s2 = add_song(&conn, "C:/b.mp3");
        let pid = create_playlist(&conn, "P").unwrap();
        add_songs(&conn, pid, &[s1, s2]).unwrap();
        move_song(&conn, pid, s2, 0).unwrap();
        let songs = playlist_songs(&conn, pid).unwrap();
        assert_eq!(songs[0].id, s2);
    }
}
