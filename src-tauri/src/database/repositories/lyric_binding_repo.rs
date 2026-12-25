//! 歌曲 ↔ 自定义歌词文件 / 翻译文件关联，以及用户手动译文编辑仓储。
//!
//! 使用稳定的 `song_key`（`remote:<provider>:<id>` 或 `local:<归一化路径>`）作为主键，
//! 同时记录 title / artist / album 元数据用于审计与排障，避免同名歌曲串词。

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricBinding {
    pub song_key: String,
    pub song_id: Option<i64>,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub lyric_path: Option<String>,
    pub lyric_format: Option<String>,
    pub translation_path: Option<String>,
    pub translation_lang: Option<String>,
    pub source: String,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManualTranslationRow {
    pub song_key: String,
    pub line_index: usize,
    pub time_ms: u64,
    pub lang: String,
    pub text: String,
    pub source: String,
    pub updated_at: i64,
}

fn now_ts() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn get_binding(conn: &Connection, song_key: &str) -> rusqlite::Result<Option<LyricBinding>> {
    conn.query_row(
        "SELECT song_key, song_id, title, artist, album, lyric_path, lyric_format,
                translation_path, translation_lang, source, updated_at
         FROM lyric_bindings WHERE song_key = ?1",
        params![song_key],
        |r| {
            Ok(LyricBinding {
                song_key: r.get(0)?,
                song_id: r.get(1)?,
                title: r.get(2)?,
                artist: r.get(3)?,
                album: r.get(4)?,
                lyric_path: r.get(5)?,
                lyric_format: r.get(6)?,
                translation_path: r.get(7)?,
                translation_lang: r.get(8)?,
                source: r.get(9)?,
                updated_at: r.get(10)?,
            })
        },
    )
    .optional()
}

pub fn upsert_binding(conn: &Connection, binding: &LyricBinding) -> rusqlite::Result<()> {
    let ts = if binding.updated_at > 0 {
        binding.updated_at
    } else {
        now_ts()
    };
    conn.execute(
        "INSERT INTO lyric_bindings (
            song_key, song_id, title, artist, album, lyric_path, lyric_format,
            translation_path, translation_lang, source, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
         ON CONFLICT(song_key) DO UPDATE SET
            song_id = COALESCE(excluded.song_id, lyric_bindings.song_id),
            title = excluded.title,
            artist = excluded.artist,
            album = excluded.album,
            lyric_path = excluded.lyric_path,
            lyric_format = excluded.lyric_format,
            translation_path = excluded.translation_path,
            translation_lang = excluded.translation_lang,
            source = excluded.source,
            updated_at = excluded.updated_at",
        params![
            binding.song_key,
            binding.song_id,
            binding.title,
            binding.artist,
            binding.album,
            binding.lyric_path,
            binding.lyric_format,
            binding.translation_path,
            binding.translation_lang,
            binding.source,
            ts,
        ],
    )?;
    Ok(())
}

pub fn delete_binding(conn: &Connection, song_key: &str) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM lyric_bindings WHERE song_key = ?1",
        params![song_key],
    )?;
    Ok(())
}

pub fn list_manual_translations(
    conn: &Connection,
    song_key: &str,
) -> rusqlite::Result<Vec<ManualTranslationRow>> {
    let mut stmt = conn.prepare(
        "SELECT song_key, line_index, time_ms, lang, text, source, updated_at
         FROM lyric_translations
         WHERE song_key = ?1
         ORDER BY line_index ASC",
    )?;
    let rows = stmt.query_map(params![song_key], |r| {
        Ok(ManualTranslationRow {
            song_key: r.get(0)?,
            line_index: r.get::<_, i64>(1)?.max(0) as usize,
            time_ms: r.get::<_, i64>(2)?.max(0) as u64,
            lang: r.get(3)?,
            text: r.get(4)?,
            source: r.get(5)?,
            updated_at: r.get(6)?,
        })
    })?;
    Ok(rows.filter_map(|r| r.ok()).collect())
}

pub fn save_manual_translations(
    conn: &Connection,
    song_key: &str,
    lang: &str,
    edits: &[(usize, u64, String)],
) -> rusqlite::Result<()> {
    let ts = now_ts();
    let tx = conn.unchecked_transaction()?;
    for (line_index, time_ms, text) in edits {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            tx.execute(
                "DELETE FROM lyric_translations WHERE song_key = ?1 AND line_index = ?2 AND lang = ?3",
                params![song_key, *line_index as i64, lang],
            )?;
        } else {
            tx.execute(
                "INSERT INTO lyric_translations (song_key, line_index, time_ms, lang, text, source, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'manual', ?6)
                 ON CONFLICT(song_key, line_index, lang) DO UPDATE SET
                   time_ms = excluded.time_ms,
                   text = excluded.text,
                   source = 'manual',
                   updated_at = excluded.updated_at",
                params![song_key, *line_index as i64, *time_ms as i64, lang, trimmed, ts],
            )?;
        }
    }
    tx.commit()?;
    Ok(())
}

pub fn clear_manual_translations(conn: &Connection, song_key: &str) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM lyric_translations WHERE song_key = ?1",
        params![song_key],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::connection::Db;

    #[test]
    fn binding_and_manual_translation_roundtrip() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        let b = LyricBinding {
            song_key: "remote:netease:12345".into(),
            song_id: Some(-1000001),
            title: "Test".into(),
            artist: "Artist".into(),
            album: "Album".into(),
            lyric_path: Some(r"C:\lyrics\test.ttml".into()),
            lyric_format: Some("ttml".into()),
            translation_path: Some(r"C:\lyrics\test.zh.lrc".into()),
            translation_lang: Some("zh".into()),
            source: "userImported".into(),
            updated_at: 100,
        };
        upsert_binding(&conn, &b).unwrap();
        let loaded = get_binding(&conn, "remote:netease:12345").unwrap().unwrap();
        assert_eq!(loaded.lyric_path.as_deref(), Some(r"C:\lyrics\test.ttml"));
        assert_eq!(loaded.translation_path.as_deref(), Some(r"C:\lyrics\test.zh.lrc"));

        save_manual_translations(
            &conn,
            "remote:netease:12345",
            "zh",
            &[(0, 1000, "译文第一句".into()), (1, 3000, "译文第二句".into())],
        )
        .unwrap();
        let rows = list_manual_translations(&conn, "remote:netease:12345").unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].text, "译文第一句");

        // 传空字符串删除单行手改译文
        save_manual_translations(&conn, "remote:netease:12345", "zh", &[(0, 1000, "".into())])
            .unwrap();
        let rows2 = list_manual_translations(&conn, "remote:netease:12345").unwrap();
        assert_eq!(rows2.len(), 1);
        assert_eq!(rows2[0].line_index, 1);
    }
}
