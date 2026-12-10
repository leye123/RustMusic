//! 歌词时间轴偏移仓储：每首歌一条记录。
//!
//! 只存"比 LRC 自带的 [offset:] 再多调多少"，由前端换算后使用；
//! offset 为 0 时直接删行，避免表里堆一堆无意义的默认值。

use rusqlite::{params, Connection, OptionalExtension};

pub fn get(conn: &Connection, song_id: i64) -> rusqlite::Result<i64> {
    Ok(conn
        .query_row(
            "SELECT offset_ms FROM lyric_offsets WHERE song_id=?1",
            params![song_id],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0))
}

pub fn set(conn: &Connection, song_id: i64, offset_ms: i64) -> rusqlite::Result<()> {
    if offset_ms == 0 {
        conn.execute("DELETE FROM lyric_offsets WHERE song_id=?1", params![song_id])?;
        return Ok(());
    }
    conn.execute(
        "INSERT INTO lyric_offsets (song_id, offset_ms) VALUES (?1, ?2)
         ON CONFLICT(song_id) DO UPDATE SET offset_ms=excluded.offset_ms",
        params![song_id, offset_ms],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::connection::Db;

    #[test]
    fn offset_roundtrip_and_clear() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        assert_eq!(get(&conn, 7).unwrap(), 0, "没有记录时按 0 处理");
        set(&conn, 7, 500).unwrap();
        assert_eq!(get(&conn, 7).unwrap(), 500);
        set(&conn, 7, -300).unwrap();
        assert_eq!(get(&conn, 7).unwrap(), -300, "负偏移（歌词提前）也要能存");
        set(&conn, 7, 0).unwrap();
        assert_eq!(get(&conn, 7).unwrap(), 0);
        let rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM lyric_offsets", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 0, "归零后应当直接删行");
    }
}
