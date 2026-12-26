use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::domain::song::{Song, SourceType};

/// 歌曲查询列（供其他仓储复用）
pub const SONG_COLUMNS: &str =
    "id, title, artist, album, duration, cover_path, source_type,
     provider_id, remote_id, local_path, file_mtime, file_size, created_at";

/// JOIN 查询时带 s. 前缀的版本，避免与其他表的同名字段冲突
pub const SONG_COLUMNS_PREFIXED: &str =
    "s.id, s.title, s.artist, s.album, s.duration, s.cover_path, s.source_type,
     s.provider_id, s.remote_id, s.local_path, s.file_mtime, s.file_size, s.created_at";

/// 从数据库行构造 Song
pub fn row_to_song(r: &Row<'_>) -> rusqlite::Result<Song> {
    let source_str: String = r.get("source_type")?;
    let source_type = if source_str == "remote" {
        SourceType::Remote
    } else {
        SourceType::Local
    };
    Ok(Song {
        id: r.get("id")?,
        title: r.get("title")?,
        artist: r.get("artist")?,
        album: r.get("album")?,
        duration: r.get::<_, i64>("duration")? as u32,
        cover_path: r.get("cover_path")?,
        source_type,
        provider_id: r.get("provider_id")?,
        remote_id: r.get("remote_id")?,
        local_path: r.get("local_path")?,
        file_mtime: r.get("file_mtime")?,
        file_size: r.get("file_size")?,
        created_at: r.get("created_at")?,
    })
}

/// 插入或更新一首本地歌曲（按 local_path 去重）。返回歌曲 id。
pub fn upsert_local(conn: &Connection, song: &Song) -> rusqlite::Result<i64> {
    let path = song.local_path.as_deref().unwrap_or("");
    conn.execute(
        "INSERT INTO songs (title, artist, album, duration, cover_path, source_type,
             local_path, file_mtime, file_size, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, 'local', ?6, ?7, ?8, ?9)
         ON CONFLICT(local_path) WHERE local_path IS NOT NULL DO UPDATE SET
             title=excluded.title, artist=excluded.artist, album=excluded.album,
             duration=excluded.duration, file_mtime=excluded.file_mtime,
             file_size=excluded.file_size",
        params![
            song.title,
            song.artist,
            song.album,
            song.duration as i64,
            song.cover_path,
            path,
            song.file_mtime,
            song.file_size,
            song.created_at,
        ],
    )?;
    let id: i64 = conn.query_row(
        "SELECT id FROM songs WHERE local_path = ?1",
        params![path],
        |r| r.get(0),
    )?;
    Ok(id)
}

/// 一次性加载所有本地歌曲的文件指纹，供扫描器在内存中比对，
/// 避免每首歌都查询数据库（10000 首规模下显著提速）。
pub fn all_local_fingerprints(
    conn: &Connection,
) -> rusqlite::Result<std::collections::HashMap<String, (i64, i64)>> {
    let mut stmt = conn.prepare(
        "SELECT local_path, file_mtime, file_size FROM songs
         WHERE source_type='local' AND local_path IS NOT NULL",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((r.get::<_, String>(0)?, (r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)))
    })?;
    let mut map = std::collections::HashMap::new();
    for row in rows {
        let (path, fp) = row?;
        map.insert(path, fp);
    }
    Ok(map)
}

/// 查询某路径下已存在的歌曲的 (mtime, size)，用于增量扫描跳过未变化文件。
pub fn get_file_fingerprint(
    conn: &Connection,
    path: &str,
) -> rusqlite::Result<Option<(i64, i64)>> {
    conn.query_row(
        "SELECT file_mtime, file_size FROM songs WHERE local_path = ?1",
        params![path],
        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
    )
    .optional()
}

/// 分页查询歌曲（全部来源，供播放队列按 id 定位使用）。
///
/// 界面上的「本地音乐库」请使用 `query_local_songs`：云端歌曲虽然会物化进 `songs`
/// 表以支持歌单，但不应出现在本地库列表里。
pub fn query_songs(
    conn: &Connection,
    query: Option<&str>,
    limit: i64,
    offset: i64,
) -> rusqlite::Result<Vec<Song>> {
    query_songs_scoped(conn, query, limit, offset, false)
}

/// 只查询本地歌曲（本地音乐库/最近添加等界面入口统一用它）
pub fn query_local_songs(
    conn: &Connection,
    query: Option<&str>,
    limit: i64,
    offset: i64,
) -> rusqlite::Result<Vec<Song>> {
    query_songs_scoped(conn, query, limit, offset, true)
}

fn query_songs_scoped(
    conn: &Connection,
    query: Option<&str>,
    limit: i64,
    offset: i64,
    local_only: bool,
) -> rusqlite::Result<Vec<Song>> {
    let scope = if local_only { "source_type='local' AND " } else { "" };
    if let Some(q) = query.filter(|q| !q.trim().is_empty()) {
        let pattern = format!("%{}%", q.trim());
        let sql = format!(
            "SELECT {} FROM songs
             WHERE {}(title LIKE ?1 OR artist LIKE ?1 OR album LIKE ?1)
             ORDER BY created_at DESC, id DESC LIMIT ?2 OFFSET ?3",
            SONG_COLUMNS, scope
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![pattern, limit, offset], row_to_song)?.collect();
        rows
    } else {
        let sql = format!(
            "SELECT {} FROM songs WHERE {}1=1 ORDER BY created_at DESC, id DESC LIMIT ?1 OFFSET ?2",
            SONG_COLUMNS,
            if local_only { "source_type='local' AND " } else { "" }
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![limit, offset], row_to_song)?.collect();
        rows
    }
}

/// 查询全部本地歌曲（按入库倒序，无硬编码 10000 截断，排除物化进 songs 表的云端行）
pub fn list_all_local_songs(conn: &Connection) -> rusqlite::Result<Vec<Song>> {
    let sql = format!(
        "SELECT {} FROM songs WHERE source_type='local' ORDER BY created_at DESC, id DESC",
        SONG_COLUMNS
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], row_to_song)?.collect();
    rows
}

/// 统计歌曲总数（可按查询过滤）
/// 单条 SQL 的绑定参数上限（老版本 SQLite 是 999），批量查询按 500 分块。
const PARAM_CHUNK: usize = 500;

/// 按 id 列表批量取歌曲，并保持传入顺序（用于"批量播放选中歌曲"）
///
/// - 传入重复 id 时会重复返回同一首歌（队列恢复依赖这一点）；
/// - 库里不存在的 id 会被跳过；
/// - 按 `PARAM_CHUNK` 分块，id 列表再长也不会撞上 SQLite 变量数上限。
pub fn get_by_ids(conn: &Connection, ids: &[i64]) -> rusqlite::Result<Vec<Song>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut by_id: std::collections::HashMap<i64, Song> = std::collections::HashMap::new();
    for chunk in ids.chunks(PARAM_CHUNK) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "SELECT {} FROM songs WHERE id IN ({})",
            SONG_COLUMNS, placeholders
        );
        let mut stmt = conn.prepare(&sql)?;
        let params: Vec<&dyn rusqlite::ToSql> =
            chunk.iter().map(|id| id as &dyn rusqlite::ToSql).collect();
        let rows = stmt.query_map(params.as_slice(), row_to_song)?;
        for r in rows {
            let song = r?;
            by_id.insert(song.id, song);
        }
    }
    // 用 get + cloned 而不是 remove：传入重复 id 时必须重复返回，
    // 否则队列里重复出现的曲目会在批量恢复时被合并成一首。
    Ok(ids.iter().filter_map(|id| by_id.get(id).cloned()).collect())
}

pub fn count_songs(conn: &Connection, query: Option<&str>) -> rusqlite::Result<i64> {
    count_songs_scoped(conn, query, false)
}

/// 只统计本地歌曲（与 `query_local_songs` 配套，保证分页总数与列表一致）
pub fn count_local_songs(conn: &Connection, query: Option<&str>) -> rusqlite::Result<i64> {
    count_songs_scoped(conn, query, true)
}

fn count_songs_scoped(
    conn: &Connection,
    query: Option<&str>,
    local_only: bool,
) -> rusqlite::Result<i64> {
    let scope = if local_only { "source_type='local' AND " } else { "" };
    if let Some(q) = query.filter(|q| !q.trim().is_empty()) {
        let pattern = format!("%{}%", q.trim());
        conn.query_row(
            &format!(
                "SELECT COUNT(*) FROM songs WHERE {}(title LIKE ?1 OR artist LIKE ?1 OR album LIKE ?1)",
                scope
            ),
            params![pattern],
            |r| r.get(0),
        )
    } else {
        conn.query_row(
            &format!("SELECT COUNT(*) FROM songs WHERE {}1=1", if local_only { "source_type='local' AND " } else { "" }),
            [],
            |r| r.get(0),
        )
    }
}

/// 删除所有本地歌曲（重新全量扫描前的清理，由调用方在事务中执行）
pub fn delete_all_local(conn: &Connection) -> rusqlite::Result<usize> {
    conn.execute("DELETE FROM songs WHERE source_type = 'local'", [])
}

/// 转义 LIKE 模式中的通配符，使路径按字面量匹配。
fn escape_like(s: &str) -> String {
    s.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
}

/// 生成「位于 root 目录内」的 LIKE 模式（反斜杠与正斜杠两种分隔符）。
///
/// 带分隔符边界：root=`C:/Music` 只匹配 `C:/Music/...`，不会误匹配 `C:/Music2/...`。
/// 路径中的 `%` / `_` 已转义，不会被当作通配符。
fn dir_prefix_patterns(root: &str) -> [String; 2] {
    let base = escape_like(root.trim_end_matches(['/', '\\']));
    let mut backslash = base.clone();
    // 分隔符要写成两个反斜杠：ESCAPE '\' 下 `\\` 才表示一个字面量反斜杠，
    // 只写一个会被当成 `%` 的转义符（模式变成字面百分号，匹配不到任何路径）。
    backslash.push(char::from(92));
    backslash.push(char::from(92));
    backslash.push('%');
    let mut slash = base;
    slash.push('/');
    slash.push('%');
    [backslash, slash]
}

/// 根据路径集合删除不再存在的本地歌曲（增量扫描清理）。返回删除数量。
///
/// 注意：这里的 LIKE 前缀匹配**故意不加分隔符边界、不转义通配符**。
/// 该函数删除的是「不在任何已启用目录内」的歌曲，模式放宽只会让更多歌曲被保护，
/// 属于安全方向；收紧边界反而会在「目录被改名成同前缀」时扩大删除范围。
/// 需要严格判定「已从磁盘删除」时请用 `list_local_paths_in_dirs`。
pub fn delete_local_not_in_dirs(
    conn: &Connection,
    roots: &[String],
) -> rusqlite::Result<usize> {
    if roots.is_empty() {
        return Ok(0);
    }
    // 构造 NOT LIKE 条件
    let conditions: Vec<String> = roots
        .iter()
        .map(|_| "local_path NOT LIKE ?".to_string())
        .collect();
    let sql = format!(
        "DELETE FROM songs WHERE source_type='local' AND ({})",
        conditions.join(" AND ")
    );
    let params_vec: Vec<String> = roots
        .iter()
        .map(|r| format!("{}%", r.trim_end_matches(['/', '\\'])))
        .collect();
    let params_refs: Vec<&dyn rusqlite::ToSql> = params_vec
        .iter()
        .map(|s| s as &dyn rusqlite::ToSql)
        .collect();
    conn.execute(&sql, params_refs.as_slice())
}

/// 列出位于给定目录范围内的所有本地歌曲 (id, local_path)。
/// 供扫描器对比"扫描中实际见到的文件"，精确识别被删除的文件。
///
/// 模式带分隔符边界并转义通配符：调用方据此判定「已删除」，
/// 范围放宽会直接导致误删，因此这里必须严格。
pub fn list_local_paths_in_dirs(
    conn: &Connection,
    roots: &[String],
) -> rusqlite::Result<Vec<(i64, String)>> {
    if roots.is_empty() {
        return Ok(Vec::new());
    }
    // 每个 root 两个模式（\ 与 / 两种分隔符），配合 ESCAPE '\' 按字面量匹配
    let conditions: Vec<String> = roots
        .iter()
        .map(|_| "(local_path LIKE ? ESCAPE '\\' OR local_path LIKE ? ESCAPE '\\')".to_string())
        .collect();
    let sql = format!(
        "SELECT id, local_path FROM songs WHERE source_type='local' AND ({})",
        conditions.join(" OR ")
    );
    let patterns: Vec<String> = roots.iter().flat_map(|r| dir_prefix_patterns(r)).collect();
    let refs: Vec<&dyn rusqlite::ToSql> = patterns
        .iter()
        .map(|s| s as &dyn rusqlite::ToSql)
        .collect();
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(refs.as_slice(), |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
    let mut result = Vec::new();
    for row in rows {
        result.push(row?);
    }
    Ok(result)
}

/// 删除歌曲并清理没有外键约束的附属表（续播位置、歌词偏移、自定义歌词绑定与手改译文）。
///
/// 歌单/收藏/播放历史由外键 ON DELETE CASCADE 自动清掉；
/// 后加的附属表没有外键，必须显式分块删，否则会随删除次数累积孤儿垃圾行或撞上 SQLite 变量上限。
pub fn delete_songs_and_orphans(conn: &Connection, ids: &[i64]) -> rusqlite::Result<usize> {
    if ids.is_empty() {
        return Ok(0);
    }

    let mut song_keys: Vec<String> = get_by_ids(conn, ids)?
        .iter()
        .map(crate::lyrics::finder::compute_song_key)
        .collect();
    for chunk in ids.chunks(PARAM_CHUNK) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "SELECT song_key FROM lyric_bindings WHERE song_id IN ({})",
            placeholders
        );
        let refs: Vec<&dyn rusqlite::ToSql> =
            chunk.iter().map(|i| i as &dyn rusqlite::ToSql).collect();
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(refs.as_slice(), |r| r.get::<_, String>(0))?;
        for r in rows {
            let k = r?;
            if !song_keys.contains(&k) {
                song_keys.push(k);
            }
        }
    }

    let removed = delete_songs_by_ids(conn, ids)?;

    for chunk in ids.chunks(PARAM_CHUNK) {
        let in_clause = vec!["?"; chunk.len()].join(",");
        let refs: Vec<&dyn rusqlite::ToSql> =
            chunk.iter().map(|i| i as &dyn rusqlite::ToSql).collect();
        conn.execute(
            &format!("DELETE FROM track_positions WHERE song_id IN ({in_clause})"),
            refs.as_slice(),
        )?;
        conn.execute(
            &format!("DELETE FROM lyric_offsets WHERE song_id IN ({in_clause})"),
            refs.as_slice(),
        )?;
        conn.execute(
            &format!("DELETE FROM lyric_bindings WHERE song_id IN ({in_clause})"),
            refs.as_slice(),
        )?;
    }

    for chunk in song_keys.chunks(PARAM_CHUNK) {
        let in_clause = vec!["?"; chunk.len()].join(",");
        let refs: Vec<&dyn rusqlite::ToSql> =
            chunk.iter().map(|k| k as &dyn rusqlite::ToSql).collect();
        conn.execute(
            &format!("DELETE FROM lyric_bindings WHERE song_key IN ({in_clause})"),
            refs.as_slice(),
        )?;
        conn.execute(
            &format!("DELETE FROM lyric_translations WHERE song_key IN ({in_clause})"),
            refs.as_slice(),
        )?;
    }

    Ok(removed)
}

/// 按 id 批量分块删除歌曲（避免超过 SQLite 单条语句变量数上限）
pub fn delete_songs_by_ids(conn: &Connection, ids: &[i64]) -> rusqlite::Result<usize> {
    if ids.is_empty() {
        return Ok(0);
    }
    let mut total_removed = 0usize;
    for chunk in ids.chunks(PARAM_CHUNK) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        let sql = format!("DELETE FROM songs WHERE id IN ({})", placeholders);
        let refs: Vec<&dyn rusqlite::ToSql> =
            chunk.iter().map(|i| i as &dyn rusqlite::ToSql).collect();
        total_removed += conn.execute(&sql, refs.as_slice())?;
    }
    Ok(total_removed)
}

/// 按平台标识查找已物化的云端歌曲行。
///
/// 收藏与歌单都只认 `songs.id`，云端歌曲必须先落成一行才能复用同一套逻辑。
pub fn find_id_by_remote(
    conn: &Connection,
    provider_id: &str,
    remote_id: &str,
) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT id FROM songs WHERE provider_id=?1 AND remote_id=?2 LIMIT 1",
        params![provider_id, remote_id],
        |r| r.get(0),
    )
    .optional()
}

/// 把云端曲目物化到 `songs` 表（本地收藏/歌单的统一载体）。
///
/// 幂等：同一 `(provider_id, remote_id)` 只会有一行，重复收藏复用同一 id；
/// 已存在时刷新标题/歌手/专辑/时长，避免云端改名后本地仍是旧信息。
pub fn upsert_remote_song(
    conn: &Connection,
    provider_id: &str,
    remote_id: &str,
    title: &str,
    artist: &str,
    album: &str,
    duration: u32,
) -> rusqlite::Result<i64> {
    if let Some(id) = find_id_by_remote(conn, provider_id, remote_id)? {
        conn.execute(
            "UPDATE songs SET title=?1, artist=?2, album=?3, duration=?4 WHERE id=?5",
            params![title, artist, album, duration, id],
        )?;
        return Ok(id);
    }
    conn.execute(
        "INSERT INTO songs
            (title, artist, album, duration, cover_path, source_type, provider_id, remote_id,
             local_path, file_mtime, file_size, created_at)
         VALUES (?1, ?2, ?3, ?4, NULL, 'remote', ?5, ?6, NULL, NULL, NULL, ?7)",
        params![
            title,
            artist,
            album,
            duration,
            provider_id,
            remote_id,
            crate::domain::song::now_secs()
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

/// 设置歌曲封面路径
pub fn set_cover_path(conn: &Connection, id: i64, cover_path: &str) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE songs SET cover_path = ?1 WHERE id = ?2",
        params![cover_path, id],
    )?;
    Ok(())
}

/// 获取最近添加（按 created_at 倒序，全部来源）。
/// 界面「最近添加」用 `recently_added_local`，避免物化的云端行混进本地库时间线。
pub fn recently_added(conn: &Connection, limit: i64) -> rusqlite::Result<Vec<Song>> {
    let sql = format!(
        "SELECT {} FROM songs ORDER BY created_at DESC, id DESC LIMIT ?1",
        SONG_COLUMNS
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![limit], row_to_song)?.collect();
    rows
}

/// 最近添加（仅本地歌曲）
pub fn recently_added_local(conn: &Connection, limit: i64) -> rusqlite::Result<Vec<Song>> {
    let sql = format!(
        "SELECT {} FROM songs WHERE source_type='local' ORDER BY created_at DESC, id DESC LIMIT ?1",
        SONG_COLUMNS
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![limit], row_to_song)?.collect();
    rows
}

/// 记录一次播放（更新播放次数与最后播放时间）
pub fn record_play(conn: &Connection, song_id: i64) -> rusqlite::Result<()> {
    let now = crate::domain::song::now_secs();
    conn.execute(
        "INSERT INTO recent_plays (song_id, play_count, last_played) VALUES (?1, 1, ?2)
         ON CONFLICT(song_id) DO UPDATE SET
             play_count = play_count + 1,
             last_played = excluded.last_played",
        params![song_id, now],
    )?;
    Ok(())
}

/// 查询最近播放的歌曲（按最后播放时间倒序）
/// 最近播放（含播放时间，供与云端历史合并排序）
pub fn recently_played_with_time(conn: &Connection, limit: i64) -> rusqlite::Result<Vec<(Song, i64)>> {
    let sql = format!(
        "SELECT {}, p.last_played FROM songs s
         INNER JOIN recent_plays p ON p.song_id = s.id
         ORDER BY p.last_played DESC LIMIT ?1",
        SONG_COLUMNS_PREFIXED
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![limit], |r| Ok((row_to_song(r)?, r.get::<_, i64>("last_played")?)))?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

/// 清空全部播放历史（本地 + 云端）
pub fn clear_recent_plays(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM recent_plays", [])?;
    conn.execute("DELETE FROM remote_recent_plays", [])?;
    Ok(())
}

pub fn recently_played(conn: &Connection, limit: i64) -> rusqlite::Result<Vec<Song>> {
    let sql = format!(
        "SELECT {} FROM songs s
         INNER JOIN recent_plays rp ON rp.song_id = s.id
         ORDER BY rp.last_played DESC LIMIT ?1",
        SONG_COLUMNS
    );
    let mut stmt = conn.prepare(&sql)?;
    let result = stmt.query_map(params![limit], row_to_song)?.collect();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::connection::Db;

    fn sample(path: &str) -> Song {
        Song::new_local(
            "歌曲".into(), "歌手".into(), "专辑".into(), 200,
            path.into(), 1000, 5000,
        )
    }

    #[test]
    fn local_scope_excludes_materialized_remote_songs() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        upsert_local(&conn, &sample("C:/local.mp3")).unwrap();
        upsert_remote_song(&conn, "kugou", "H1", "云歌", "歌手", "", 200).unwrap();

        // 本地音乐库 / 最近添加：只包含本地歌曲
        assert_eq!(query_local_songs(&conn, None, 10, 0).unwrap().len(), 1);
        assert_eq!(count_local_songs(&conn, None).unwrap(), 1);
        assert_eq!(recently_added_local(&conn, 10).unwrap().len(), 1);

        // 全量查询仍能看到两行（播放队列按 id 定位需要）
        assert_eq!(query_songs(&conn, None, 10, 0).unwrap().len(), 2);
    }

    #[test]
    fn upsert_and_query() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        let s = sample("C:/music/a.mp3");
        let id = upsert_local(&conn, &s).unwrap();
        assert!(id > 0);

        let all = query_songs(&conn, None, 10, 0).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].title, "歌曲");
        assert_eq!(count_songs(&conn, None).unwrap(), 1);
    }

    #[test]
    fn get_by_ids_keeps_order_duplicates_and_chunks() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        // 1200 行：超过 PARAM_CHUNK(500)，必须跨分块取回
        let mut ids = Vec::new();
        for i in 0..1200 {
            ids.push(upsert_local(&conn, &sample(&format!("C:/music/{}.mp3", i))).unwrap());
        }

        // 顺序按传入顺序，而不是 id 大小顺序
        let mut reversed = ids.clone();
        reversed.reverse();
        let got = get_by_ids(&conn, &reversed).unwrap();
        assert_eq!(got.len(), 1200);
        assert_eq!(got.iter().map(|s| s.id).collect::<Vec<_>>(), reversed);

        // 重复 id 必须重复返回：队列恢复依赖这一点，
        // 用 remove() 实现的旧版本会把重复项合并成一首
        let dup = vec![ids[0], ids[1], ids[0]];
        let got = get_by_ids(&conn, &dup).unwrap();
        assert_eq!(got.iter().map(|s| s.id).collect::<Vec<_>>(), dup);

        // 不存在的 id 被跳过，其余仍按传入顺序返回
        let mixed = vec![ids[2], 999_999_999, ids[3]];
        let got = get_by_ids(&conn, &mixed).unwrap();
        assert_eq!(got.iter().map(|s| s.id).collect::<Vec<_>>(), vec![ids[2], ids[3]]);

        assert!(get_by_ids(&conn, &[]).unwrap().is_empty());
    }

    #[test]
    fn record_and_query_recent_plays() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        let id = upsert_local(&conn, &sample("C:/music/a.mp3")).unwrap();
        assert!(recently_played(&conn, 10).unwrap().is_empty());
        record_play(&conn, id).unwrap();
        record_play(&conn, id).unwrap();
        let recent = recently_played(&conn, 10).unwrap();
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].id, id);
    }

    #[test]
    fn recently_played_with_time_returns_rows_and_order() {
        // 回归：曾因 SELECT 里写了不存在的 played_at 列，整条查询直接报错，
        // 导致"最近播放"里本地历史全部消失（看起来像被清空）。
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        let a = upsert_local(&conn, &sample("C:/music/a.mp3")).unwrap();
        let b = upsert_local(&conn, &sample("C:/music/b.mp3")).unwrap();
        record_play(&conn, a).unwrap();
        conn.execute("UPDATE recent_plays SET last_played = 100 WHERE song_id = ?1", params![a])
            .unwrap();
        record_play(&conn, b).unwrap();

        let list = recently_played_with_time(&conn, 10).unwrap();
        assert_eq!(list.len(), 2, "本地历史必须能查出来");
        assert_eq!(list[0].0.id, b, "最近播放的排前面");
        assert!(list[0].1 >= list[1].1);

        clear_recent_plays(&conn).unwrap();
        assert!(recently_played_with_time(&conn, 10).unwrap().is_empty());
    }

    #[test]
    fn upsert_dedupes_by_path() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        upsert_local(&conn, &sample("C:/music/a.mp3")).unwrap();
        upsert_local(&conn, &sample("C:/music/a.mp3")).unwrap();
        assert_eq!(count_songs(&conn, None).unwrap(), 1);
    }

    #[test]
    fn fingerprint_enables_incremental_scan() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        assert!(get_file_fingerprint(&conn, "C:/x.mp3").unwrap().is_none());
        upsert_local(&conn, &sample("C:/x.mp3")).unwrap();
        assert_eq!(
            get_file_fingerprint(&conn, "C:/x.mp3").unwrap(),
            Some((1000, 5000))
        );
    }

    #[test]
    fn search_filters_by_keyword() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        upsert_local(&conn, &Song::new_local("晴天".into(), "周杰伦".into(), "".into(), 1, "C:/a.mp3".into(), 1, 1)).unwrap();
        upsert_local(&conn, &Song::new_local("稻香".into(), "周杰伦".into(), "".into(), 1, "C:/b.mp3".into(), 1, 1)).unwrap();
        assert_eq!(count_songs(&conn, Some("晴天")).unwrap(), 1);
        assert_eq!(query_songs(&conn, Some("周杰伦"), 10, 0).unwrap().len(), 2);
    }

    #[test]
    fn pagination_works() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        for i in 0..5 {
            upsert_local(&conn, &Song::new_local(format!("s{}", i), "".into(), "".into(), 1, format!("C:/{}.mp3", i), 1, 1)).unwrap();
        }
        let page1 = query_songs(&conn, None, 2, 0).unwrap();
        let page2 = query_songs(&conn, None, 2, 2).unwrap();
        assert_eq!(page1.len(), 2);
        assert_eq!(page2.len(), 2);
        assert_ne!(page1[0].id, page2[0].id);
    }

    #[test]
    fn list_in_dirs_respects_separator_boundary() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        let mk = |p: &str| Song::new_local("t".into(), "".into(), "".into(), 1, p.into(), 1, 1);
        upsert_local(&conn, &mk("C:/Music/a.mp3")).unwrap();
        upsert_local(&conn, &mk("C:/Music2/b.mp3")).unwrap();
        let got = list_local_paths_in_dirs(&conn, &["C:/Music".into()]).unwrap();
        assert_eq!(got.len(), 1, "C:/Music2 不应被 C:/Music 匹配");
        assert!(got[0].1.ends_with("a.mp3"));
    }

    #[test]
    fn list_in_dirs_escapes_like_wildcards() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        let mk = |p: &str| Song::new_local("t".into(), "".into(), "".into(), 1, p.into(), 1, 1);
        upsert_local(&conn, &mk("C:/My_Music/a.mp3")).unwrap();
        upsert_local(&conn, &mk("C:/MyXMusic/b.mp3")).unwrap();
        let got = list_local_paths_in_dirs(&conn, &["C:/My_Music".into()]).unwrap();
        assert_eq!(got.len(), 1, "路径中的 _ 不能被当作 LIKE 通配符");
        assert!(got[0].1.ends_with("a.mp3"));
    }

    #[test]
    fn list_in_dirs_matches_backslash_paths() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        let mk = |p: &str| Song::new_local("t".into(), "".into(), "".into(), 1, p.into(), 1, 1);
        upsert_local(&conn, &mk("C:\\Music\\a.mp3")).unwrap();
        let got = list_local_paths_in_dirs(&conn, &["C:\\Music".into()]).unwrap();
        assert_eq!(got.len(), 1, "反斜杠路径也要能匹配");
    }

    #[test]
    fn delete_not_in_dirs() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        upsert_local(&conn, &sample("C:/keep/a.mp3")).unwrap();
        upsert_local(&conn, &sample("D:/remove/b.mp3")).unwrap();
        let n = delete_local_not_in_dirs(&conn, &["C:/keep".into()]).unwrap();
        assert_eq!(n, 1);
        assert_eq!(count_songs(&conn, None).unwrap(), 1);
    }

    #[test]
    fn delete_songs_and_orphans_chunks_and_cleans_lyric_tables() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        let mut ids = Vec::new();
        for i in 0..620 {
            let s = sample(&format!("C:/music/chunk_{}.mp3", i));
            let id = upsert_local(&conn, &s).unwrap();
            if i == 0 {
                let key = crate::lyrics::finder::compute_song_key(&s);
                conn.execute(
                    "INSERT INTO track_positions (song_id, position_ms, updated_at) VALUES (?1, 45000, 1)",
                    params![id],
                ).unwrap();
                conn.execute(
                    "INSERT INTO lyric_offsets (song_id, offset_ms) VALUES (?1, 500)",
                    params![id],
                ).unwrap();
                conn.execute(
                    "INSERT INTO lyric_bindings (song_key, song_id, title, artist, album, source, updated_at)
                     VALUES (?1, ?2, 't', 'a', 'al', 'userImported', 1)",
                    params![key, id],
                ).unwrap();
                conn.execute(
                    "INSERT INTO lyric_translations (song_key, line_index, time_ms, lang, text, source, updated_at)
                     VALUES (?1, 0, 1000, 'zh', '译文', 'manual', 1)",
                    params![key],
                ).unwrap();
            }
            ids.push(id);
        }

        let removed = delete_songs_and_orphans(&conn, &ids).unwrap();
        assert_eq!(removed, 620);
        assert_eq!(count_songs(&conn, None).unwrap(), 0);
        let pos_left: i64 = conn.query_row("SELECT COUNT(*) FROM track_positions", [], |r| r.get(0)).unwrap();
        let off_left: i64 = conn.query_row("SELECT COUNT(*) FROM lyric_offsets", [], |r| r.get(0)).unwrap();
        let bind_left: i64 = conn.query_row("SELECT COUNT(*) FROM lyric_bindings", [], |r| r.get(0)).unwrap();
        let tr_left: i64 = conn.query_row("SELECT COUNT(*) FROM lyric_translations", [], |r| r.get(0)).unwrap();
        assert_eq!((pos_left, off_left, bind_left, tr_left), (0, 0, 0, 0));
    }
}

// ===================== 专辑 / 艺术家聚合 =====================
// 口径：只看本地歌曲（source_type='local'），与「本地音乐」列表一致；
// 物化进 songs 表的云端歌曲不应出现在本地专辑视图里。

/// 专辑聚合结果（封面取该专辑下第一首有封面的歌）
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlbumSummary {
    pub album: String,
    pub artist: String,
    pub song_count: i64,
    pub cover_path: Option<String>,
    pub first_song_id: i64,
}

/// 艺术家聚合结果
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtistSummary {
    pub artist: String,
    pub song_count: i64,
    pub album_count: i64,
}

/// 专辑列表：同名专辑按艺术家分开（不同歌手的同名专辑不是同一张）
pub fn list_albums(
    conn: &Connection,
    limit: i64,
    offset: i64,
) -> rusqlite::Result<Vec<AlbumSummary>> {
    let mut stmt = conn.prepare(
        "SELECT s.album AS album,
                s.artist AS artist,
                COUNT(*) AS song_count,
                MIN(s.id) AS first_song_id,
                (SELECT s2.cover_path FROM songs s2
                  WHERE s2.source_type = 'local'
                    AND s2.album = s.album AND s2.artist = s.artist
                    AND s2.cover_path IS NOT NULL AND s2.cover_path <> ''
                  LIMIT 1) AS cover_path
           FROM songs s
          WHERE s.source_type = 'local' AND s.album <> ''
          GROUP BY s.album, s.artist
          ORDER BY s.album COLLATE NOCASE, s.artist COLLATE NOCASE
          LIMIT ?1 OFFSET ?2",
    )?;
    let rows = stmt.query_map(params![limit, offset], |r| {
        Ok(AlbumSummary {
            album: r.get("album")?,
            artist: r.get("artist")?,
            song_count: r.get("song_count")?,
            first_song_id: r.get("first_song_id")?,
            cover_path: r.get("cover_path")?,
        })
    })?;
    rows.collect()
}

/// 艺术家列表
pub fn list_artists(
    conn: &Connection,
    limit: i64,
    offset: i64,
) -> rusqlite::Result<Vec<ArtistSummary>> {
    let mut stmt = conn.prepare(
        "SELECT artist,
                COUNT(*) AS song_count,
                COUNT(DISTINCT album) AS album_count
           FROM songs
          WHERE source_type = 'local' AND artist <> ''
          GROUP BY artist
          ORDER BY artist COLLATE NOCASE
          LIMIT ?1 OFFSET ?2",
    )?;
    let rows = stmt.query_map(params![limit, offset], |r| {
        Ok(ArtistSummary {
            artist: r.get("artist")?,
            song_count: r.get("song_count")?,
            album_count: r.get("album_count")?,
        })
    })?;
    rows.collect()
}

/// 某张专辑下的本地歌曲（按 id 排序，保持入库顺序＝文件顺序）
pub fn songs_in_album(
    conn: &Connection,
    album: &str,
    artist: &str,
) -> rusqlite::Result<Vec<Song>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {} FROM songs
          WHERE source_type = 'local' AND album = ?1 AND artist = ?2
          ORDER BY id",
        SONG_COLUMNS
    ))?;
    let rows = stmt.query_map(params![album, artist], row_to_song)?;
    rows.collect()
}

/// 某个艺术家下的本地歌曲（按专辑名、id 排序）
pub fn songs_by_artist(conn: &Connection, artist: &str) -> rusqlite::Result<Vec<Song>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {} FROM songs
          WHERE source_type = 'local' AND artist = ?1
          ORDER BY album COLLATE NOCASE, id",
        SONG_COLUMNS
    ))?;
    let rows = stmt.query_map(params![artist], row_to_song)?;
    rows.collect()
}

#[cfg(test)]
mod album_aggregate_tests {
    use super::*;
    use crate::database::connection::Db;

    fn insert(conn: &Connection, title: &str, artist: &str, album: &str, source: &str) {
        conn.execute(
            "INSERT INTO songs (title, artist, album, duration, source_type, created_at)
             VALUES (?1, ?2, ?3, 200, ?4, 0)",
            params![title, artist, album, source],
        )
        .unwrap();
    }

    /// 同名专辑按艺术家分开；只看本地歌曲，空专辑名不进列表
    #[test]
    fn albums_group_by_album_and_artist() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        insert(&conn, "a1", "歌手A", "同名专辑", "local");
        insert(&conn, "a2", "歌手A", "同名专辑", "local");
        insert(&conn, "b1", "歌手B", "同名专辑", "local");
        insert(&conn, "c1", "歌手A", "另一张", "local");
        insert(&conn, "d1", "歌手C", "", "local");
        insert(&conn, "e1", "歌手D", "云端专辑", "remote");

        let albums = list_albums(&conn, 100, 0).unwrap();
        // 同名专辑(歌手A/B) + 另一张(歌手A) = 3 张；空专辑名与云端歌曲不计入
        assert_eq!(albums.len(), 3, "同名不同歌手算两张，空专辑名与云端歌曲不计入");
        let same = albums.iter().find(|a| a.album == "同名专辑" && a.artist == "歌手A").unwrap();
        assert_eq!(same.song_count, 2);
        let other = albums.iter().find(|a| a.album == "同名专辑" && a.artist == "歌手B").unwrap();
        assert_eq!(other.song_count, 1);
    }

    #[test]
    fn artists_count_distinct_albums() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        insert(&conn, "a1", "歌手A", "专辑1", "local");
        insert(&conn, "a2", "歌手A", "专辑1", "local");
        insert(&conn, "a3", "歌手A", "专辑2", "local");
        insert(&conn, "b1", "歌手B", "", "local");
        insert(&conn, "r1", "歌手C", "云端", "remote");
        insert(&conn, "x1", "", "", "local");

        let artists = list_artists(&conn, 100, 0).unwrap();
        assert_eq!(artists.len(), 2, "空艺术家与云端歌曲不计入");
        let a = artists.iter().find(|x| x.artist == "歌手A").unwrap();
        assert_eq!(a.song_count, 3);
        assert_eq!(a.album_count, 2, "同一张专辑的两首歌只算一张专辑");
    }

    #[test]
    fn songs_in_album_and_by_artist() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        insert(&conn, "a1", "歌手A", "专辑1", "local");
        insert(&conn, "a2", "歌手A", "专辑1", "local");
        insert(&conn, "b1", "歌手A", "专辑2", "local");
        insert(&conn, "c1", "歌手B", "专辑1", "local");

        let in_album = songs_in_album(&conn, "专辑1", "歌手A").unwrap();
        assert_eq!(in_album.len(), 2, "只看该歌手这张专辑");
        assert!(in_album.iter().all(|s| s.album == "专辑1" && s.artist == "歌手A"));

        let by_artist = songs_by_artist(&conn, "歌手A").unwrap();
        assert_eq!(by_artist.len(), 3);
        assert_eq!(by_artist[0].album, "专辑1", "按专辑名排序");
    }
}

#[cfg(test)]
mod delete_cascade_tests {
    use super::*;
    use crate::database::connection::Db;

    /// 删歌必须连带清掉歌单、收藏、播放历史（外键级联）以及续播位置、歌词偏移（手写清理）
    #[test]
    fn delete_cleans_relations_and_orphans() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO songs (id, title, artist, album, duration, source_type, created_at)
             VALUES (1, 't', 'a', 'al', 200, 'local', 0)",
            [],
        )
        .unwrap();
        conn.execute("INSERT INTO playlists (id, name, created_at) VALUES (1, 'p', 0)", [])
            .unwrap();
        conn.execute(
            "INSERT INTO playlist_songs (playlist_id, song_id, position) VALUES (1, 1, 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO favorites (song_id, source_type, created_at) VALUES (1, 'local', 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO recent_plays (song_id, play_count, last_played) VALUES (1, 3, 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO track_positions (song_id, position_ms, updated_at) VALUES (1, 42000, 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO lyric_offsets (song_id, offset_ms) VALUES (1, 500)",
            [],
        )
        .unwrap();

        let removed = delete_songs_and_orphans(&conn, &[1]).unwrap();
        assert_eq!(removed, 1);
        for (table, sql) in [
            ("songs", "SELECT COUNT(*) FROM songs"),
            ("playlist_songs", "SELECT COUNT(*) FROM playlist_songs"),
            ("favorites", "SELECT COUNT(*) FROM favorites"),
            ("recent_plays", "SELECT COUNT(*) FROM recent_plays"),
            ("track_positions", "SELECT COUNT(*) FROM track_positions"),
            ("lyric_offsets", "SELECT COUNT(*) FROM lyric_offsets"),
        ] {
            let left: i64 = conn.query_row(sql, [], |r| r.get(0)).unwrap();
            assert_eq!(left, 0, "{table} 应被清空");
        }
        // 歌单本身不能被误删
        let lists: i64 = conn.query_row("SELECT COUNT(*) FROM playlists", [], |r| r.get(0)).unwrap();
        assert_eq!(lists, 1);
    }
}
