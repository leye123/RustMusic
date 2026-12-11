//! 每首歌的上次播放位置。
//!
//! 用途：长音频/有声书续播。写入频率由调用方节流（播放中每 5 秒一次 + 切歌/退出时各一次），
//! 读取时由调用方做阈值判断（太靠前没意义、太靠后又等于直接放过），仓储本身只管存取。

use rusqlite::{params, Connection, OptionalExtension};

pub fn save(conn: &Connection, song_id: i64, position_ms: u64) -> rusqlite::Result<()> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    conn.execute(
        "INSERT INTO track_positions (song_id, position_ms, updated_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(song_id) DO UPDATE SET position_ms=excluded.position_ms, updated_at=excluded.updated_at",
        params![song_id, position_ms as i64, now],
    )?;
    Ok(())
}

pub fn get(conn: &Connection, song_id: i64) -> rusqlite::Result<Option<u64>> {
    Ok(conn
        .query_row(
            "SELECT position_ms FROM track_positions WHERE song_id=?1",
            params![song_id],
            |r| r.get::<_, i64>(0),
        )
        .optional()?
        .map(|v| v.max(0) as u64))
}

/// 播完后清掉，避免下次续播又从末尾开始
pub fn clear(conn: &Connection, song_id: i64) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM track_positions WHERE song_id=?1", params![song_id])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::connection::Db;

    #[test]
    fn position_roundtrip_and_overwrite() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        assert_eq!(get(&conn, 42).unwrap(), None);
        save(&conn, 42, 65_000).unwrap();
        assert_eq!(get(&conn, 42).unwrap(), Some(65_000));
        save(&conn, 42, 120_000).unwrap();
        assert_eq!(get(&conn, 42).unwrap(), Some(120_000), "再次保存应覆盖");
        clear(&conn, 42).unwrap();
        assert_eq!(get(&conn, 42).unwrap(), None);
    }
}
