use std::path::PathBuf;
use std::sync::Mutex;

use rusqlite::Connection;

use super::migrations;

/// 数据库句柄。SQLite 单连接 + Mutex 串行化写入，
/// 对本项目规模（10000 首）足够，且保证写入安全。
pub struct Db {
    pub conn: Mutex<Connection>,
    pub path: PathBuf,
}

impl Db {
    /// 打开（或创建）数据库并执行迁移
    pub fn open(path: PathBuf) -> rusqlite::Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        let conn = Connection::open(&path)?;
        migrations::migrate(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
            path,
        })
    }

    /// 打开内存数据库，仅供测试使用
    #[cfg(test)]
    pub fn open_in_memory() -> rusqlite::Result<Self> {
        let conn = Connection::open_in_memory()?;
        migrations::migrate(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
            path: PathBuf::from(":memory:"),
        })
    }
}

/// 根据应用数据目录计算数据库路径
pub fn database_path(app_data_dir: &std::path::Path) -> PathBuf {
    app_data_dir.join("rustmusic.db")
}
