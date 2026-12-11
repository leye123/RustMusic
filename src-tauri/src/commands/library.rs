use tauri::{AppHandle, State};
use tauri::Emitter;

use crate::database::repositories::{directory_repo, song_repo};
use crate::domain::song::Song;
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
