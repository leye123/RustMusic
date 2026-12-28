use rusqlite::{Connection, Result};

/// 数据库 schema 版本。后续变更在此追加并提升版本号。
pub const SCHEMA_VERSION: i32 = 11;

/// 创建全部表与索引。使用 IF NOT EXISTS 保证幂等与版本迁移安全。
pub fn migrate(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "
        PRAGMA journal_mode = WAL;
        PRAGMA foreign_keys = ON;
        PRAGMA synchronous = NORMAL;

        -- 本地/统一歌曲表
        CREATE TABLE IF NOT EXISTS songs (
            id              INTEGER PRIMARY KEY AUTOINCREMENT,
            title           TEXT NOT NULL DEFAULT '',
            artist          TEXT NOT NULL DEFAULT '',
            album           TEXT NOT NULL DEFAULT '',
            duration        INTEGER NOT NULL DEFAULT 0,
            cover_path      TEXT,
            source_type     TEXT NOT NULL DEFAULT 'local',
            provider_id     TEXT,
            remote_id       TEXT,
            local_path      TEXT,
            file_mtime      INTEGER,
            file_size       INTEGER,
            created_at      INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_songs_source ON songs(source_type);
        CREATE INDEX IF NOT EXISTS idx_songs_title ON songs(title);
        CREATE INDEX IF NOT EXISTS idx_songs_artist ON songs(artist);
        CREATE INDEX IF NOT EXISTS idx_songs_local_album_artist ON songs(source_type, album, artist);
        CREATE INDEX IF NOT EXISTS idx_songs_created ON songs(created_at);
        CREATE UNIQUE INDEX IF NOT EXISTS idx_songs_local_path
            ON songs(local_path) WHERE local_path IS NOT NULL;
        CREATE UNIQUE INDEX IF NOT EXISTS idx_songs_remote_key
            ON songs(provider_id, remote_id)
            WHERE provider_id IS NOT NULL AND remote_id IS NOT NULL;

        -- 目录表
        CREATE TABLE IF NOT EXISTS music_directories (
            id        INTEGER PRIMARY KEY AUTOINCREMENT,
            path      TEXT NOT NULL UNIQUE,
            enabled   INTEGER NOT NULL DEFAULT 1,
            created_at INTEGER NOT NULL
        );

        -- 歌单表
        CREATE TABLE IF NOT EXISTS playlists (
            id           INTEGER PRIMARY KEY AUTOINCREMENT,
            name         TEXT NOT NULL,
            description  TEXT NOT NULL DEFAULT '',
            source_type  TEXT NOT NULL DEFAULT 'local',
            provider_id  TEXT,
            remote_id    TEXT,
            created_at   INTEGER NOT NULL
        );

        -- 歌单-歌曲关联（含排序）
        CREATE TABLE IF NOT EXISTS playlist_songs (
            playlist_id INTEGER NOT NULL,
            song_id     INTEGER NOT NULL,
            position    INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (playlist_id, song_id),
            FOREIGN KEY (playlist_id) REFERENCES playlists(id) ON DELETE CASCADE,
            FOREIGN KEY (song_id) REFERENCES songs(id) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS idx_playlist_songs_order
            ON playlist_songs(playlist_id, position);

        -- 收藏表
        CREATE TABLE IF NOT EXISTS favorites (
            song_id     INTEGER PRIMARY KEY,
            source_type TEXT NOT NULL DEFAULT 'local',
            created_at  INTEGER NOT NULL,
            FOREIGN KEY (song_id) REFERENCES songs(id) ON DELETE CASCADE
        );

        -- 播放历史
        CREATE TABLE IF NOT EXISTS recent_plays (
            song_id    INTEGER PRIMARY KEY,
            play_count INTEGER NOT NULL DEFAULT 1,
            last_played INTEGER NOT NULL,
            FOREIGN KEY (song_id) REFERENCES songs(id) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS idx_recent_plays_time ON recent_plays(last_played);

        -- 设置表
        CREATE TABLE IF NOT EXISTS settings (
            key   TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );

        -- 第三方平台相关表（Phase 6+ 使用，提前建好保证迁移稳定）
        CREATE TABLE IF NOT EXISTS platform_accounts (
            id                  INTEGER PRIMARY KEY AUTOINCREMENT,
            provider_id         TEXT NOT NULL,
            account_id          TEXT NOT NULL,
            account_name        TEXT NOT NULL DEFAULT '',
            authorization_status TEXT NOT NULL DEFAULT 'disconnected',
            last_sync_at        INTEGER,
            created_at          INTEGER NOT NULL,
            UNIQUE(provider_id, account_id)
        );

        CREATE TABLE IF NOT EXISTS remote_tracks (
            id           INTEGER PRIMARY KEY AUTOINCREMENT,
            provider_id  TEXT NOT NULL,
            remote_id    TEXT NOT NULL,
            -- 平台 MixSongID：酷狗播放地址接口必填（v3 新增）
            album_audio_id INTEGER,
            title        TEXT NOT NULL DEFAULT '',
            artist       TEXT NOT NULL DEFAULT '',
            album        TEXT NOT NULL DEFAULT '',
            duration     INTEGER NOT NULL DEFAULT 0,
            cover_url    TEXT,
            external_url TEXT,
            fee_type     TEXT,
            added_at     INTEGER,
            synced_at    INTEGER NOT NULL,
            is_deleted   INTEGER NOT NULL DEFAULT 0,
            UNIQUE(provider_id, remote_id)
        );
        CREATE INDEX IF NOT EXISTS idx_remote_tracks_provider ON remote_tracks(provider_id);

        CREATE TABLE IF NOT EXISTS remote_playlists (
            id           INTEGER PRIMARY KEY AUTOINCREMENT,
            provider_id  TEXT NOT NULL,
            remote_id    TEXT NOT NULL,
            name         TEXT NOT NULL DEFAULT '',
            description  TEXT NOT NULL DEFAULT '',
            cover_url    TEXT,
            track_count  INTEGER NOT NULL DEFAULT 0,
            -- 保留云端歌单的展示顺序（0 起）
            position     INTEGER NOT NULL DEFAULT 0,
            synced_at    INTEGER NOT NULL,
            is_deleted   INTEGER NOT NULL DEFAULT 0,
            UNIQUE(provider_id, remote_id)
        );

        CREATE TABLE IF NOT EXISTS remote_playlist_tracks (
            playlist_id INTEGER NOT NULL,
            track_id    INTEGER NOT NULL,
            position    INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (playlist_id, track_id),
            FOREIGN KEY (playlist_id) REFERENCES remote_playlists(id) ON DELETE CASCADE,
            FOREIGN KEY (track_id) REFERENCES remote_tracks(id) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS idx_remote_playlist_tracks_track
            ON remote_playlist_tracks(track_id);

        CREATE TABLE IF NOT EXISTS remote_favorites (
            provider_id  TEXT NOT NULL,
            track_id     INTEGER NOT NULL,
            created_at   INTEGER NOT NULL,
            -- 保留云端「我喜欢」的原始顺序（0 起）
            position     INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (provider_id, track_id),
            FOREIGN KEY (track_id) REFERENCES remote_tracks(id) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS idx_remote_favorites_track
            ON remote_favorites(track_id);

        -- 云端歌曲播放历史（本地歌曲仍写 recent_plays；此处不依赖 songs 外键）
        CREATE TABLE IF NOT EXISTS remote_recent_plays (
            provider_id  TEXT NOT NULL,
            remote_id    TEXT NOT NULL,
            title        TEXT NOT NULL DEFAULT '',
            artist       TEXT NOT NULL DEFAULT '',
            album        TEXT NOT NULL DEFAULT '',
            duration     INTEGER NOT NULL DEFAULT 0,
            cover_url    TEXT,
            played_at    INTEGER NOT NULL,
            PRIMARY KEY (provider_id, remote_id)
        );
        CREATE INDEX IF NOT EXISTS idx_remote_recent_time ON remote_recent_plays(played_at DESC);

        CREATE TABLE IF NOT EXISTS sync_history (
            id           INTEGER PRIMARY KEY AUTOINCREMENT,
            provider_id  TEXT NOT NULL,
            started_at   INTEGER NOT NULL,
            finished_at  INTEGER,
            status       TEXT NOT NULL,
            added        INTEGER NOT NULL DEFAULT 0,
            updated      INTEGER NOT NULL DEFAULT 0,
            removed      INTEGER NOT NULL DEFAULT 0,
            error        TEXT
        );

        -- 用户主动从音乐库移除、但保留了磁盘文件的路径：扫描时跳过，避免又被加回来
        CREATE TABLE IF NOT EXISTS hidden_paths (
            path      TEXT PRIMARY KEY,
            hidden_at INTEGER NOT NULL
        );

        -- 每首歌的上次播放位置（长音频/有声书续播；普通单曲也记着，续播有阈值保护）
        CREATE TABLE IF NOT EXISTS track_positions (
            song_id     INTEGER PRIMARY KEY,
            position_ms INTEGER NOT NULL,
            updated_at  INTEGER NOT NULL
        );

        -- 每首歌的歌词时间轴偏移（用户手动微调，单位毫秒）
        CREATE TABLE IF NOT EXISTS lyric_offsets (
            song_id   INTEGER PRIMARY KEY,
            offset_ms INTEGER NOT NULL DEFAULT 0
        );

        -- 歌曲与用户导入/指定歌词文件及翻译文件的稳定关联（v10 新增，按 song_key 区分同名曲）
        CREATE TABLE IF NOT EXISTS lyric_bindings (
            song_key         TEXT PRIMARY KEY,
            song_id          INTEGER,
            title            TEXT NOT NULL DEFAULT '',
            artist           TEXT NOT NULL DEFAULT '',
            album            TEXT NOT NULL DEFAULT '',
            lyric_path       TEXT,
            lyric_format     TEXT,
            translation_path TEXT,
            translation_lang TEXT,
            source           TEXT NOT NULL DEFAULT 'userImported',
            updated_at       INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_lyric_bindings_song_id ON lyric_bindings(song_id);

        -- 用户手动编辑的单曲逐行译文（v10 新增，优先级高于自动对齐，绝不被覆盖）
        CREATE TABLE IF NOT EXISTS lyric_translations (
            song_key   TEXT NOT NULL,
            line_index INTEGER NOT NULL,
            time_ms    INTEGER NOT NULL DEFAULT 0,
            lang       TEXT NOT NULL DEFAULT 'zh',
            text       TEXT NOT NULL,
            source     TEXT NOT NULL DEFAULT 'manual',
            updated_at INTEGER NOT NULL,
            PRIMARY KEY (song_key, line_index, lang)
        );
        CREATE INDEX IF NOT EXISTS idx_lyric_translations_song ON lyric_translations(song_key);

        -- EBU R128 / ITU-R BS.1770-4 响度与 4x 过采样真峰值分析缓存（v11 新增，与原音频文件分离存储）
        CREATE TABLE IF NOT EXISTS audio_loudness_cache (
            file_path          TEXT PRIMARY KEY,
            song_id            INTEGER,
            album              TEXT NOT NULL DEFAULT '',
            artist             TEXT NOT NULL DEFAULT '',
            file_mtime         INTEGER NOT NULL DEFAULT 0,
            file_size          INTEGER NOT NULL DEFAULT 0,
            integrated_lufs    REAL NOT NULL,
            loudness_range_lu  REAL NOT NULL DEFAULT 0,
            sample_peak        REAL NOT NULL,
            true_peak          REAL NOT NULL,
            true_peak_dbtp     REAL NOT NULL,
            track_gain_db      REAL NOT NULL,
            album_lufs         REAL,
            album_peak         REAL,
            album_gain_db      REAL,
            duration_ms        INTEGER NOT NULL DEFAULT 0,
            analyzed_at        INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_loudness_song_id ON audio_loudness_cache(song_id);
        CREATE INDEX IF NOT EXISTS idx_loudness_album_artist ON audio_loudness_cache(album, artist);

        -- 版本信息
        CREATE TABLE IF NOT EXISTS schema_meta (
            version INTEGER NOT NULL
        );
        INSERT OR IGNORE INTO schema_meta(version) VALUES (1);
        ",
    )?;

    // ---- v2/v3：远程表补列（老库需要补列，CREATE TABLE IF NOT EXISTS 不会改已有表） ----
    add_column_if_missing(conn, "remote_tracks", "album_audio_id", "INTEGER")?;
    add_column_if_missing(conn, "remote_favorites", "position", "INTEGER NOT NULL DEFAULT 0")?;
    // 历史遗留说明（0.6.x 之前这里有一条无条件清理）：
    //   DELETE FROM favorites WHERE song_id IN (SELECT id FROM songs WHERE source_type='remote')
    // 它在每次打开数据库时都执行，而 `favorite_remote_songs` 命令仍在写入这类行，
    // 结果是用户「存到本地收藏」的云端歌曲重启即被清空，`favorite_remote_ids` 读不到。
    // 现在不再删除：本地收藏列表由 `playlist_repo::favorites()` 用 `s.source_type='local'`
    // 过滤，不会被这些行污染；这些行由 `favorite_remote_ids` 正常读取。

    add_column_if_missing(conn, "remote_playlists", "position", "INTEGER NOT NULL DEFAULT 0")?;
    add_column_if_missing(conn, "remote_tracks", "fee_type", "TEXT")?;

    // v8 曾误把酷狗 pay_block_tpl=1 与 privilege=8（标准音质免费）记为 vip/paid；
    // 升级到 v9 时一次性清空历史脏标签，由新逻辑在同步/搜索时重新准确写入。
    let prev_version: i32 = conn
        .query_row("SELECT COALESCE(MAX(version), 0) FROM schema_meta", [], |r| r.get(0))
        .unwrap_or(0);
    if prev_version < 9 {
        conn.execute("UPDATE remote_tracks SET fee_type = NULL", [])?;
    }

    conn.execute("UPDATE schema_meta SET version = ?1", [SCHEMA_VERSION])?;
    Ok(())
}

/// 幂等补列：列已存在时直接跳过（SQLite 无 ADD COLUMN IF NOT EXISTS）
fn add_column_if_missing(
    conn: &Connection,
    table: &str,
    column: &str,
    definition: &str,
) -> Result<()> {
    // 用 PRAGMA table_info 读取列名（table 为内部常量，不接受外部输入）
    let mut exists = false;
    {
        let mut stmt = conn.prepare(&format!("PRAGMA table_info({})", table))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let name: String = row.get(1)?;
            if name == column {
                exists = true;
                break;
            }
        }
    }
    if !exists {
        conn.execute(
            &format!("ALTER TABLE {} ADD COLUMN {} {}", table, column, definition),
            [],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrate_creates_all_tables() {
        let conn = Connection::open_in_memory().unwrap();
        migrate(&conn).unwrap();
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        // 20 张业务表 + schema_meta = 21
        assert_eq!(count, 21, "expected 21 tables, got {}", count);
    }

    #[test]
    fn migrate_is_idempotent() {
        let conn = Connection::open_in_memory().unwrap();
        migrate(&conn).unwrap();
        migrate(&conn).unwrap(); // 重复执行不应报错
    }

    #[test]
    fn migrate_keeps_saved_remote_favorites() {
        // 回归：曾经每次启动都 DELETE 掉 source_type='remote' 的收藏行，
        // 而 favorite_remote_songs 命令仍在写这类行，导致「存到本地收藏」的
        // 云端歌曲重启即消失（favorite_remote_ids 读不到）。
        let conn = Connection::open_in_memory().unwrap();
        migrate(&conn).unwrap();
        conn.execute(
            "INSERT INTO songs (title, source_type, provider_id, remote_id, created_at)
             VALUES ('云端歌', 'remote', 'kugou', 'hash1', 1)",
            [],
        )
        .unwrap();
        let song_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO favorites (song_id, source_type, created_at) VALUES (?1, 'remote', 1)",
            [song_id],
        )
        .unwrap();

        // 再次执行迁移（模拟重启）
        migrate(&conn).unwrap();

        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM favorites WHERE song_id = ?1",
                [song_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 1, "云端歌曲的本地收藏不能被迁移清空");
    }

    #[test]
    fn migrate_adds_position_columns_to_legacy_db() {
        // 模拟 v1 老库：远程表没有 position 列
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "
            CREATE TABLE remote_favorites (
                provider_id TEXT NOT NULL,
                track_id INTEGER NOT NULL,
                created_at INTEGER NOT NULL,
                PRIMARY KEY (provider_id, track_id)
            );
            CREATE TABLE remote_playlists (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                provider_id TEXT NOT NULL,
                remote_id TEXT NOT NULL,
                name TEXT NOT NULL DEFAULT '',
                description TEXT NOT NULL DEFAULT '',
                cover_url TEXT,
                track_count INTEGER NOT NULL DEFAULT 0,
                synced_at INTEGER NOT NULL,
                is_deleted INTEGER NOT NULL DEFAULT 0,
                UNIQUE(provider_id, remote_id)
            );
            ",
        )
        .unwrap();

        migrate(&conn).unwrap();

        for (table, column) in [("remote_favorites", "position"), ("remote_playlists", "position")] {
            let mut stmt = conn
                .prepare(&format!("PRAGMA table_info({})", table))
                .unwrap();
            let names: Vec<String> = stmt
                .query_map([], |r| r.get::<_, String>(1))
                .unwrap()
                .filter_map(|r| r.ok())
                .collect();
            assert!(
                names.iter().any(|n| n == column),
                "{} 表应补上 {} 列，实际列：{:?}",
                table,
                column,
                names
            );
        }
        // 幂等：再跑一次不报错
        migrate(&conn).unwrap();
    }

    #[test]
    fn migrate_v8_to_v9_clears_stale_fee_type_once() {
        let conn = Connection::open_in_memory().unwrap();
        migrate(&conn).unwrap();
        // 模拟 v8 旧库里的错误 VIP 脏数据
        conn.execute("UPDATE schema_meta SET version = 8", []).unwrap();
        conn.execute(
            "INSERT INTO remote_tracks (provider_id, remote_id, title, artist, album, duration, fee_type, synced_at)
             VALUES ('kugou', 'h_stale', '免费老歌', '歌手', '', 200, 'vip', 1)",
            [],
        )
        .unwrap();

        migrate(&conn).unwrap();
        let cleared: Option<String> = conn
            .query_row(
                "SELECT fee_type FROM remote_tracks WHERE remote_id = 'h_stale'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(cleared, None, "v8→v9 迁移应清空历史错误 fee_type");

        // 写入新准确值后再次重启迁移（v9→v9），不能再被清空
        conn.execute(
            "UPDATE remote_tracks SET fee_type = 'free' WHERE remote_id = 'h_stale'",
            [],
        )
        .unwrap();
        migrate(&conn).unwrap();
        let kept: Option<String> = conn
            .query_row(
                "SELECT fee_type FROM remote_tracks WHERE remote_id = 'h_stale'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(kept.as_deref(), Some("free"), "v9 幂等迁移应保留准确 fee_type");
    }
}
