//! 用户主动隐藏的本地文件路径。
//!
//! 场景：用户在「本地音乐」里把某首歌从音乐库移除、但选择保留磁盘文件。
//! 如果只是删掉 songs 行，下一次扫描（手动或目录监听触发）会把同一路径重新导入，
//! 用户会觉得"删了又回来"。这里把路径记下来，扫描时直接跳过。
//!
//! 只影响自动导入，不阻止用户手动把文件移回来（换路径就会重新入库）。

use rusqlite::{params, Connection};

pub fn hide(conn: &Connection, path: &str) -> rusqlite::Result<()> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    conn.execute(
        "INSERT INTO hidden_paths (path, hidden_at) VALUES (?1, ?2)
         ON CONFLICT(path) DO UPDATE SET hidden_at=excluded.hidden_at",
        params![path, now],
    )?;
    Ok(())
}

/// 全部隐藏路径（扫描开始时一次性读入，循环里只做 HashSet 查找）
pub fn all_paths(conn: &Connection) -> rusqlite::Result<std::collections::HashSet<String>> {
    let mut stmt = conn.prepare("SELECT path FROM hidden_paths")?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
    let mut set = std::collections::HashSet::new();
    for row in rows {
        set.insert(row?);
    }
    Ok(set)
}

pub fn clear(conn: &Connection) -> rusqlite::Result<usize> {
    conn.execute("DELETE FROM hidden_paths", [])
}

pub fn count(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row("SELECT COUNT(*) FROM hidden_paths", [], |r| r.get(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::connection::Db;

    #[test]
    fn hide_then_clear() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        assert_eq!(count(&conn).unwrap(), 0);
        hide(&conn, "D:/Music/a.mp3").unwrap();
        hide(&conn, "D:/Music/b.mp3").unwrap();
        hide(&conn, "D:/Music/a.mp3").unwrap(); // 重复隐藏不应报错
        assert_eq!(count(&conn).unwrap(), 2);
        let paths = all_paths(&conn).unwrap();
        assert!(paths.contains("D:/Music/a.mp3"));
        assert_eq!(clear(&conn).unwrap(), 2);
        assert_eq!(count(&conn).unwrap(), 0);
    }
}
