use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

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
        // 等待短时锁竞争（如刚退出的实例或杀毒扫描暂占 WAL/DB 句柄）
        let _ = conn.busy_timeout(Duration::from_secs(5));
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

/// 当 SQLite 报 `unable to open database file` 时探测底层 OS 读写错误，
/// 便于一眼区分「杀软/火绒拒绝访问（os error 5）」「被占用（os error 32）」还是「路径不存在」。
pub fn diagnose_open_error(db_path: &Path) -> String {
    match std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(db_path)
    {
        Ok(_) => "文件本身可读写，可能是 WAL/SHM 伴随文件被拦截或锁定".to_string(),
        Err(io_err) => {
            if io_err.kind() == std::io::ErrorKind::PermissionDenied {
                format!(
                    "系统拒绝访问（{}）— 请检查安全软件（如火绒/Defender）是否拦截了该进程访问 AppData 目录",
                    io_err
                )
            } else {
                format!("系统 I/O 错误：{}", io_err)
            }
        }
    }
}

/// 根据应用数据目录计算数据库路径
pub fn database_path(app_data_dir: &std::path::Path) -> PathBuf {
    app_data_dir.join("rustmusic.db")
}
