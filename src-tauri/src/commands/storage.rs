//! 存储位置相关命令：查看 / 迁移 / 打开目录 / 重启。

use std::path::{Path, PathBuf};

use serde::Serialize;
use tauri::{AppHandle, Manager, State};

use crate::database::Db;
use crate::state::AppState;
use crate::storage;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageItem {
    /// 机器可读的键（covers / remote_audio / ...），清理缓存时用
    pub key: String,
    /// 展示名
    pub name: String,
    pub path: String,
    pub bytes: u64,
    /// db / cache / session
    pub kind: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageInfo {
    /// 默认位置（指针文件所在目录，永远是应用数据目录）
    pub base_dir: String,
    /// 当前实际数据目录
    pub data_dir: String,
    /// 是否使用了自定义位置
    pub is_custom: bool,
    pub db_bytes: u64,
    pub cache_bytes: u64,
    pub total_bytes: u64,
    pub items: Vec<StorageItem>,
}

fn bytes_of_file(path: &Path) -> u64 {
    std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

fn gather(base: &Path, data_dir: &Path) -> StorageInfo {
    let db_path = data_dir.join("rustmusic.db");
    let db_bytes = bytes_of_file(&db_path)
        + bytes_of_file(&data_dir.join("rustmusic.db-wal"))
        + bytes_of_file(&data_dir.join("rustmusic.db-shm"));

    let mut items = vec![StorageItem {
        key: "db".into(),
        name: "音乐库数据库".into(),
        path: db_path.to_string_lossy().into_owned(),
        bytes: db_bytes,
        kind: "db".into(),
    }];

    let labels = [
        ("covers", "本地封面缓存"),
        ("remote_audio", "云端音频缓存"),
        ("remote_covers", "云端封面缓存"),
        ("remote_lyrics", "云端歌词缓存"),
    ];
    let mut cache_bytes = 0u64;
    for (dir, label) in labels {
        let path = data_dir.join(dir);
        let bytes = storage::dir_size(&path);
        cache_bytes += bytes;
        items.push(StorageItem {
            key: dir.into(),
            name: label.into(),
            path: path.to_string_lossy().into_owned(),
            bytes,
            kind: "cache".into(),
        });
    }

    // 用户主动导入的数据资源（随数据目录迁移保留，清理缓存时绝不误删）
    let mut extra_bytes = 0u64;
    for (dir, label) in [
        ("backgrounds", "自定义背景资源"),
        ("imported_lyrics", "导入与绑定歌词"),
    ] {
        let path = data_dir.join(dir);
        if path.exists() {
            let bytes = storage::dir_size(&path);
            extra_bytes += bytes;
            items.push(StorageItem {
                key: dir.into(),
                name: label.into(),
                path: path.to_string_lossy().into_owned(),
                bytes,
                kind: "user".into(),
            });
        }
    }

    // 酷狗会话：优先检测 DPAPI 加密的 kugou_session.bin，兼容历史遗留 kugou_session.json
    let kg_bin = data_dir.join("kugou_session.bin");
    let kg_legacy = data_dir.join("kugou_session.json");
    if kg_bin.exists() || kg_legacy.exists() {
        let primary = if kg_bin.exists() { &kg_bin } else { &kg_legacy };
        let bytes = bytes_of_file(&kg_bin) + bytes_of_file(&kg_legacy);
        extra_bytes += bytes;
        items.push(StorageItem {
            key: "session".into(),
            name: "酷狗登录会话".into(),
            path: primary.to_string_lossy().into_owned(),
            bytes,
            kind: "session".into(),
        });
    }

    let ne_session = data_dir.join("netease_session.json");
    if ne_session.exists() {
        let bytes = bytes_of_file(&ne_session);
        extra_bytes += bytes;
        items.push(StorageItem {
            key: "netease_session".into(),
            name: "网易云登录会话".into(),
            path: ne_session.to_string_lossy().into_owned(),
            bytes,
            kind: "session".into(),
        });
    }

    StorageInfo {
        base_dir: base.to_string_lossy().into_owned(),
        data_dir: data_dir.to_string_lossy().into_owned(),
        is_custom: data_dir != base,
        db_bytes,
        cache_bytes,
        total_bytes: db_bytes + cache_bytes + extra_bytes,
        items,
    }
}

/// 解析当前生效的数据目录（优先遵循 `RUSTMUSIC_DATA_DIR` 环境变量覆盖，否则读取指针）
fn active_data_dir(base: &Path, state: &AppState) -> PathBuf {
    if std::env::var_os("RUSTMUSIC_DATA_DIR")
        .map(|v| !v.is_empty())
        .unwrap_or(false)
    {
        state.data_dir.clone()
    } else {
        storage::resolve_data_dir(base)
    }
}

#[tauri::command]
pub fn get_storage_info(app: AppHandle, state: State<'_, AppState>) -> Result<StorageInfo, String> {
    let base = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("无法获取应用数据目录：{}", e))?;
    let data_dir = active_data_dir(&base, &state);
    Ok(gather(&base, &data_dir))
}

/// 迁移到新目录（复制数据 + 写指针），完成后需要重启应用生效。
#[tauri::command]
pub async fn migrate_storage(
    app: AppHandle,
    state: State<'_, AppState>,
    target: String,
) -> Result<StorageInfo, String> {
    let base = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("无法获取应用数据目录：{}", e))?;
    let current = active_data_dir(&base, &state);

    let raw = target.trim().trim_matches('"');
    if raw.is_empty() {
        return Err("请填写目标目录".into());
    }
    let target_path = PathBuf::from(raw);
    if !target_path.is_absolute() {
        return Err("请填写绝对路径，例如 D:\\RustMusicData".into());
    }
    if target_path == current {
        return Err("目标目录与当前目录相同，无需迁移".into());
    }
    if storage::is_inside(&target_path, &current) {
        return Err("不能选择当前数据目录的子目录".into());
    }
    if storage::is_inside(&current, &target_path) {
        return Err("目标目录包含当前数据目录，请换一个目录".into());
    }
    storage::ensure_writable(&target_path)?;

    let db = state.db.clone();
    let from = current.clone();
    let to = target_path.clone();
    tauri::async_runtime::spawn_blocking(move || migrate_blocking(&db, &from, &to))
        .await
        .map_err(|e| format!("迁移任务异常：{}", e))??;

    // 迁回默认目录时直接删掉指针，配置更干净
    if target_path == base {
        storage::clear_pointer(&base).map_err(|e| format!("清理位置配置失败：{}", e))?;
    } else {
        storage::save_pointer(&base, &target_path)
            .map_err(|e| format!("写入位置配置失败：{}", e))?;
    }

    Ok(gather(&base, &target_path))
}

/// 实际拷贝：数据库用 VACUUM INTO 导出（保证一致性），缓存目录递归复制。
fn migrate_blocking(db: &Db, current: &Path, target: &Path) -> Result<(), String> {
    std::fs::create_dir_all(target).map_err(|e| format!("创建目标目录失败：{}", e))?;

    // 目标已有数据库：先备份，避免覆盖用户数据
    let target_db = target.join("rustmusic.db");
    if target_db.exists() {
        let backup = target.join(format!(
            "rustmusic.db.bak-{}",
            crate::domain::song::now_secs()
        ));
        std::fs::rename(&target_db, &backup)
            .map_err(|e| format!("备份目标位置已有数据库失败：{}", e))?;
    }

    let tmp_db = target.join("rustmusic.db.migrating");
    let _ = std::fs::remove_file(&tmp_db);
    {
        let conn = db
            .conn
            .lock()
            .map_err(|e| format!("数据库忙：{}", e))?;
        // 先把 WAL 合并回主库，导出内容才是完整的
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        let path = tmp_db.to_string_lossy().replace('\\', "/");
        conn.execute("VACUUM INTO ?1", rusqlite::params![path])
            .map_err(|e| format!("导出数据库失败：{}", e))?;
    }
    std::fs::rename(&tmp_db, &target_db).map_err(|e| format!("写入目标数据库失败：{}", e))?;

    for sub in storage::DATA_SUBDIRS {
        storage::copy_dir_all(&current.join(sub), &target.join(sub))
            .map_err(|e| format!("复制缓存目录 {} 失败：{}", sub, e))?;
    }

    for file in storage::DATA_FILES {
        if file == "rustmusic.db" {
            continue; // 已用 VACUUM INTO 处理
        }
        let src = current.join(file);
        if src.exists() {
            std::fs::copy(&src, target.join(file))
                .map_err(|e| format!("复制 {} 失败：{}", file, e))?;
        }
    }

    Ok(())
}

/// 清理某一类缓存，返回释放的字节数。
///
/// kind: covers / remote_audio / remote_covers / remote_lyrics / all
#[tauri::command]
pub async fn clear_cache(
    app: AppHandle,
    state: State<'_, AppState>,
    kind: String,
) -> Result<u64, String> {
    let base = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("无法获取应用数据目录：{}", e))?;
    let data_dir = active_data_dir(&base, &state);

    let targets: Vec<&str> = match kind.as_str() {
        "all" => storage::CACHE_SUBDIRS.to_vec(),
        "covers" => vec!["covers"],
        "remote_audio" => vec!["remote_audio"],
        "remote_covers" => vec!["remote_covers"],
        "remote_lyrics" => vec!["remote_lyrics"],
        other => return Err(format!("未知的缓存类型：{}", other)),
    };

    // 删除 GB 级缓存是纯磁盘 I/O：同步命令跑在主线程，窗口会直接卡死；
    // 放到阻塞线程池里做，UI 保持响应。
    tauri::async_runtime::spawn_blocking(move || {
        let mut freed = 0u64;
        for name in targets {
            let dir = data_dir.join(name);
            freed += clear_dir(&dir);
        }
        freed
    })
    .await
    .map_err(|e| format!("清理缓存失败：{}", e))
}

/// 删除目录下的文件（保留目录本身）。占用中的文件删不掉就跳过。
fn clear_dir(dir: &Path) -> u64 {
    let mut freed = 0u64;
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            freed += clear_dir(&path);
            let _ = std::fs::remove_dir(&path); // 空了就顺便删掉
            continue;
        }
        let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
        if std::fs::remove_file(&path).is_ok() {
            freed += size;
        }
    }
    freed
}

/// 在资源管理器里打开当前数据目录
#[tauri::command]
pub fn open_storage_dir(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let base = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("无法获取应用数据目录：{}", e))?;
    let data_dir = active_data_dir(&base, &state);
    let path = if data_dir.exists() { data_dir } else { base };

    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(path.as_os_str())
            .spawn()
            .map_err(|e| format!("打开目录失败：{}", e))?;
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
        std::process::Command::new(opener)
            .arg(path.as_os_str())
            .spawn()
            .map_err(|e| format!("打开目录失败：{}", e))?;
        Ok(())
    }
}

/// 重启应用（迁移后生效）
#[tauri::command]
pub fn restart_app(app: AppHandle) {
    app.restart();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrate_copies_database_and_caches() {
        let base = std::env::temp_dir().join(format!("rm_migrate_src_{}", std::process::id()));
        let target = std::env::temp_dir().join(format!("rm_migrate_dst_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let _ = std::fs::remove_dir_all(&target);
        std::fs::create_dir_all(base.join("covers")).unwrap();
        std::fs::create_dir_all(base.join("backgrounds")).unwrap();
        std::fs::create_dir_all(base.join("imported_lyrics")).unwrap();
        std::fs::write(base.join("covers/a.jpg"), b"img").unwrap();
        std::fs::write(base.join("backgrounds/bg-1.jpg"), b"bg").unwrap();
        std::fs::write(base.join("imported_lyrics/song_main.lrc"), b"[00:01.00]hi").unwrap();
        std::fs::write(base.join("kugou_session.bin"), b"dpapi_kg").unwrap();
        std::fs::write(base.join("kugou_session.json"), b"{\"token\":\"x\"}").unwrap();
        std::fs::write(base.join("netease_session.json"), b"{\"v\":1,\"encrypted\":\"ne\"}").unwrap();

        // 在源目录建库并写一首歌
        let db = Db::open(base.join("rustmusic.db")).unwrap();
        {
            let conn = db.conn.lock().unwrap();
            let song = crate::domain::song::Song::new_local(
                "歌".into(), "手".into(), "专".into(), 180,
                "C:/music/a.mp3".into(), 1, 1,
            );
            crate::database::repositories::song_repo::upsert_local(&conn, &song).unwrap();
        }

        migrate_blocking(&db, &base, &target).unwrap();

        // 目标库存在且内容完整
        let moved = Db::open(target.join("rustmusic.db")).unwrap();
        {
            let conn = moved.conn.lock().unwrap();
            let count = crate::database::repositories::song_repo::count_songs(&conn, None).unwrap();
            assert_eq!(count, 1, "迁移后的数据库应保留歌曲");
        }
        assert!(target.join("covers/a.jpg").exists());
        assert!(target.join("backgrounds/bg-1.jpg").exists());
        assert!(target.join("imported_lyrics/song_main.lrc").exists());
        assert!(target.join("kugou_session.bin").exists());
        assert!(target.join("kugou_session.json").exists());
        assert!(target.join("netease_session.json").exists());

        let _ = std::fs::remove_dir_all(&base);
        let _ = std::fs::remove_dir_all(&target);
    }

    #[test]
    fn gather_reports_sizes() {
        let base = std::env::temp_dir().join(format!("rm_gather_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("covers")).unwrap();
        std::fs::write(base.join("rustmusic.db"), b"1234567890").unwrap();
        std::fs::write(base.join("covers/a.jpg"), b"12345").unwrap();

        let info = gather(&base, &base);
        assert_eq!(info.db_bytes, 10);
        assert_eq!(info.cache_bytes, 5);
        assert_eq!(info.total_bytes, 15);
        assert!(!info.is_custom);

        std::fs::remove_dir_all(&base).ok();
    }
}
