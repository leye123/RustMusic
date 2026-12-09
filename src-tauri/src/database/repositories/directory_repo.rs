use rusqlite::{params, Connection};

use crate::domain::song::now_secs;

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MusicDirectory {
    pub id: i64,
    pub path: String,
    pub enabled: bool,
    pub created_at: i64,
}

/// 添加音乐目录（去重）
pub fn add_directory(conn: &Connection, path: &str) -> rusqlite::Result<i64> {
    conn.execute(
        "INSERT OR IGNORE INTO music_directories (path, enabled, created_at) VALUES (?1, 1, ?2)",
        params![path, now_secs()],
    )?;
    let id: i64 = conn.query_row(
        "SELECT id FROM music_directories WHERE path = ?1",
        params![path],
        |r| r.get(0),
    )?;
    Ok(id)
}

/// 删除音乐目录
pub fn remove_directory(conn: &Connection, path: &str) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM music_directories WHERE path = ?1", params![path])?;
    Ok(())
}

/// 列出所有目录
pub fn list_directories(conn: &Connection) -> rusqlite::Result<Vec<MusicDirectory>> {
    let mut stmt = conn.prepare(
        "SELECT id, path, enabled, created_at FROM music_directories ORDER BY created_at DESC",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(MusicDirectory {
            id: r.get(0)?,
            path: r.get(1)?,
            enabled: r.get::<_, i64>(2)? != 0,
            created_at: r.get(3)?,
        })
    })?;
    rows.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::connection::Db;

    #[test]
    fn add_and_remove_directory() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        add_directory(&conn, "C:/Music").unwrap();
        add_directory(&conn, "C:/Music").unwrap(); // 去重
        assert_eq!(list_directories(&conn).unwrap().len(), 1);
        remove_directory(&conn, "C:/Music").unwrap();
        assert!(list_directories(&conn).unwrap().is_empty());
    }
}
