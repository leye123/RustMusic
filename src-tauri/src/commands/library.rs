use tauri::{AppHandle, State};
use tauri::Emitter;

use crate::database::repositories::{directory_repo, song_repo};
use crate::domain::song::{Song, SourceType};
use crate::library::scanner::{ScanProgress, ScanResult};
use crate::state::AppState;

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SongPage {
    pub songs: Vec<Song>,
    pub total: i64,
}

/// 添加音乐目录
#[tauri::command]
pub fn add_music_directory(state: State<'_, AppState>, path: String) -> Result<(), String> {
    if !std::path::Path::new(&path).is_dir() {
        return Err(format!("目录不存在: {}", path));
    }
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    directory_repo::add_directory(&conn, &path).map_err(|e| e.to_string())?;
    Ok(())
}

/// 删除音乐目录
#[tauri::command]
pub fn remove_music_directory(state: State<'_, AppState>, path: String) -> Result<(), String> {
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    directory_repo::remove_directory(&conn, &path).map_err(|e| e.to_string())?;
    Ok(())
}

/// 列出音乐目录
#[tauri::command]
pub fn list_music_directories(
    state: State<'_, AppState>,
) -> Result<Vec<directory_repo::MusicDirectory>, String> {
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    directory_repo::list_directories(&conn).map_err(|e| e.to_string())
}

/// 后台扫描音乐目录，进度通过事件 "scan-progress" 推送，结束返回汇总。
#[tauri::command]
pub async fn scan_music(app: AppHandle, state: State<'_, AppState>) -> Result<ScanResult, String> {
    let scanner = state.scanner.clone();
    tokio::task::spawn_blocking(move || {
        // 扫描器每处理一个文件就回调一次。旧实现每次都 emit，
        // 1 万个文件就是 1 万个 IPC 事件（每个还带 current_path 字符串克隆）。
        // 这里按 100ms 节流，结束/取消时必定补发一次，保证进度条能走到 100%。
        let mut last_emit = std::time::Instant::now() - std::time::Duration::from_secs(1);
        scanner.scan(|progress: ScanProgress| {
            let terminal = progress.finished || progress.cancelled;
            if terminal || last_emit.elapsed() >= std::time::Duration::from_millis(100) {
                last_emit = std::time::Instant::now();
                let _ = app.emit("scan-progress", progress);
            }
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 取消正在进行的扫描
#[tauri::command]
pub fn cancel_scan(state: State<'_, AppState>) -> Result<(), String> {
    state.scanner.cancel();
    Ok(())
}

/// 分页查询歌曲（含搜索）
#[tauri::command]
pub fn query_songs(
    state: State<'_, AppState>,
    query: Option<String>,
    limit: i64,
    offset: i64,
) -> Result<SongPage, String> {
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    let limit = limit.clamp(1, 500);
    let offset = offset.max(0);
    let songs = song_repo::query_local_songs(&conn, query.as_deref(), limit, offset)
        .map_err(|e| e.to_string())?;
    let total = song_repo::count_local_songs(&conn, query.as_deref())
        .map_err(|e| e.to_string())?;
    Ok(SongPage { songs, total })
}

/// 最近添加
#[tauri::command]
pub fn recently_added(
    state: State<'_, AppState>,
    limit: i64,
) -> Result<Vec<Song>, String> {
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    song_repo::recently_added_local(&conn, limit.clamp(1, 500)).map_err(|e| e.to_string())
}

/// 删除歌曲结果
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteSongsResult {
    /// 从音乐库移除的记录数
    pub removed: usize,
    /// 真正删掉的磁盘文件数（仅在 delete_files=true 时可能大于 0）
    pub files_deleted: usize,
    /// 没能删除的文件（不在音乐目录内 / 权限不足 / 文件已不存在）
    pub failed: Vec<String>,
}

/// 从音乐库删除歌曲（可同时删除磁盘文件）。
///
/// 安全约束：
/// - 只删数据库里登记过的 local_path，且路径必须落在已添加的音乐目录内；
/// - 目录边界用规范化路径比较，/music 不会误伤 /music2；
/// - 删除记录走事务，连带清掉歌单/收藏/播放历史（外键级联）与续播位置、歌词偏移。
#[tauri::command]
pub fn delete_songs(
    state: State<'_, AppState>,
    song_ids: Vec<i64>,
    delete_files: bool,
) -> Result<DeleteSongsResult, String> {
    if song_ids.is_empty() {
        return Ok(DeleteSongsResult { removed: 0, files_deleted: 0, failed: Vec::new() });
    }

    let songs = {
        let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
        song_repo::get_by_ids(&conn, &song_ids).map_err(|e| e.to_string())?
    };

    let mut files_deleted = 0usize;
    let mut failed: Vec<String> = Vec::new();
    // 想删但没删掉的文件：也要记住，否则下次扫描又会被导回音乐库
    let mut failed_paths: Vec<String> = Vec::new();

    if delete_files {
        let roots: Vec<std::path::PathBuf> = {
            let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
            directory_repo::list_directories(&conn)
                .map_err(|e| e.to_string())?
                .into_iter()
                .filter(|d| d.enabled)
                .map(|d| std::path::PathBuf::from(d.path))
                .collect()
        };
        for song in songs.iter().filter(|s| s.source_type == SourceType::Local) {
            let Some(path) = song.local_path.as_deref() else { continue };
            let candidate = std::path::Path::new(path);
            if !candidate.is_file() {
                continue; // 文件已不在，不算失败
            }
            if !crate::library::path_within_roots(candidate, &roots) {
                failed.push(format!("{}：不在已添加的音乐目录内，已跳过", path));
                continue;
            }
            match std::fs::remove_file(candidate) {
                Ok(_) => files_deleted += 1,
                Err(e) => {
                    failed.push(format!("{}：{}", path, e));
                    failed_paths.push(path.to_string());
                }
            }
        }
    }

    // 只删记录、保留文件时，把路径记进 hidden_paths：
    // 否则下次扫描（手动或目录监听触发）会把同一首歌重新导入，用户会觉得"删了又回来"。
    // 「同时删文件」但没删掉的，同样要记住，不然它下一次扫描还会回来。
    if delete_files {
        if !failed_paths.is_empty() {
            let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
            for path in &failed_paths {
                let _ = crate::database::repositories::hidden_path_repo::hide(&conn, path);
            }
        }
    } else {
        let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
        for song in songs.iter().filter(|s| s.source_type == SourceType::Local) {
            if let Some(path) = song.local_path.as_deref() {
                let _ = crate::database::repositories::hidden_path_repo::hide(&conn, path);
            }
        }
    }

    let removed = {
        let mut conn = state.db.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let removed =
            song_repo::delete_songs_and_orphans(&tx, &song_ids).map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        removed
    };

    // 队列同步：删掉的歌可能还在队列里，甚至正在播放
    let deleted: std::collections::HashSet<i64> = song_ids.iter().copied().collect();
    let queue = state.queue();
    let current = state.player_state().current_song_id;
    let current_deleted = current.map(|id| deleted.contains(&id)).unwrap_or(false);
    if current_deleted {
        let _ = state.send_audio(crate::audio::PlayerCommand::Stop);
    }
    let kept: Vec<Song> = queue.iter().filter(|s| !deleted.contains(&s.id)).cloned().collect();
    if kept.len() != queue.len() {
        state.set_queue(kept.clone());
        let _ = state.send_audio(crate::audio::PlayerCommand::ReplaceQueue {
            songs: kept,
            keep_current: !current_deleted,
        });
    }

    Ok(DeleteSongsResult { removed, files_deleted, failed })
}
/// 被隐藏（移除但保留文件）的路径数量
#[tauri::command]
pub fn count_hidden_paths(state: State<'_, AppState>) -> Result<i64, String> {
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    crate::database::repositories::hidden_path_repo::count(&conn).map_err(|e| e.to_string())
}

/// 清空隐藏列表：这些文件下次扫描会被重新导入
#[tauri::command]
pub fn clear_hidden_paths(state: State<'_, AppState>) -> Result<usize, String> {
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    crate::database::repositories::hidden_path_repo::clear(&conn).map_err(|e| e.to_string())
}
/// 歌曲总数统计
#[tauri::command]
pub fn song_count(state: State<'_, AppState>) -> Result<i64, String> {
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    song_repo::count_local_songs(&conn, None).map_err(|e| e.to_string())
}

/// 专辑列表（只聚合本地歌曲）
#[tauri::command]
pub fn list_albums(
    state: State<'_, AppState>,
    limit: Option<i64>,
    offset: Option<i64>,
) -> Result<Vec<song_repo::AlbumSummary>, String> {
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    song_repo::list_albums(
        &conn,
        limit.unwrap_or(500).clamp(1, 2000),
        offset.unwrap_or(0).max(0),
    )
    .map_err(|e| e.to_string())
}

/// 艺术家列表（只聚合本地歌曲）
#[tauri::command]
pub fn list_artists(
    state: State<'_, AppState>,
    limit: Option<i64>,
    offset: Option<i64>,
) -> Result<Vec<song_repo::ArtistSummary>, String> {
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    song_repo::list_artists(
        &conn,
        limit.unwrap_or(500).clamp(1, 2000),
        offset.unwrap_or(0).max(0),
    )
    .map_err(|e| e.to_string())
}

/// 某张专辑下的歌曲
#[tauri::command]
pub fn songs_in_album(
    state: State<'_, AppState>,
    album: String,
    artist: String,
) -> Result<Vec<Song>, String> {
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    song_repo::songs_in_album(&conn, &album, &artist).map_err(|e| e.to_string())
}

/// 某个艺术家下的歌曲
#[tauri::command]
pub fn songs_by_artist(state: State<'_, AppState>, artist: String) -> Result<Vec<Song>, String> {
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    song_repo::songs_by_artist(&conn, &artist).map_err(|e| e.to_string())
}
