//! 云端数据查询与同步命令。
//! 数据均来自本地数据库的真实同步结果；无授权时不产生任何伪造数据。

use tauri::{AppHandle, Emitter, State};

use crate::database::repositories::sync_repo;
use crate::domain::{RemotePlaylist, RemoteTrack, SyncReport};
use crate::error::AppError;
use crate::providers::ProviderError;
use crate::state::AppState;

#[tauri::command]
pub fn get_remote_favorites(
    state: State<'_, AppState>,
    provider_id: String,
) -> Result<Vec<RemoteTrack>, AppError> {
    let conn = state.db.conn.lock().map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
    sync_repo::list_remote_favorites(&conn, &provider_id)
        .map_err(|e| AppError::new("DB_ERROR", e.to_string()))
}

#[tauri::command]
pub fn get_remote_playlists(
    state: State<'_, AppState>,
    provider_id: String,
) -> Result<Vec<RemotePlaylist>, AppError> {
    let conn = state.db.conn.lock().map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
    sync_repo::list_remote_playlists(&conn, &provider_id)
        .map_err(|e| AppError::new("DB_ERROR", e.to_string()))
}

#[tauri::command]
pub fn get_remote_tracks(
    state: State<'_, AppState>,
    provider_id: String,
) -> Result<Vec<RemoteTrack>, AppError> {
    let conn = state.db.conn.lock().map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
    sync_repo::list_remote_tracks(&conn, &provider_id)
        .map_err(|e| AppError::new("DB_ERROR", e.to_string()))
}

#[tauri::command]
pub fn get_sync_history(
    state: State<'_, AppState>,
    provider_id: String,
) -> Result<Vec<SyncReport>, AppError> {
    let conn = state.db.conn.lock().map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
    sync_repo::list_sync_history(&conn, &provider_id)
        .map_err(|e| AppError::new("DB_ERROR", e.to_string()))
}

/// 触发同步并返回完整报告（供需要同步统计的场景使用）。
/// 当前所有平台均无官方授权接口，会真实返回 UnsupportedCapability。
#[tauri::command]
pub async fn sync_provider_with_report(
    state: State<'_, AppState>,
    provider_id: String,
) -> Result<SyncReport, AppError> {
    let p = state.providers.get(&provider_id)
        .ok_or_else(|| ProviderError::Other(format!("未注册的平台: {}", provider_id)).to_app_error())?;
    p.sync_library().await.map_err(|e| e.to_app_error())
}

/// 同步酷狗云数据（「我喜欢」+ 用户歌单）到本地。
///
/// 使用社区登录会话读取真实接口数据；未登录时明确返回 AUTH_REQUIRED，
/// 不产生任何伪造数据。
#[tauri::command]
pub async fn sync_kugou(app: AppHandle, state: State<'_, AppState>) -> Result<SyncReport, AppError> {
    let auth = state.providers.kugou_community_auth();
    if !auth.has_session() {
        return Err(AppError::new("AUTH_REQUIRED", "请先登录酷狗账号后再同步"));
    }
    // 歌单可能有上百个，逐个拉取耗时较长：把进度推给界面，避免看起来像卡死
    let handle = app.clone();
    crate::services::sync::sync_kugou_cloud(&state.db, auth, "kugou", move |name, done, total| {
        let _ = handle.emit(
            "sync-progress",
            serde_json::json!({
                "stage": "playlists",
                "name": name,
                "done": done,
                "total": total,
            }),
        );
    })
    .await
    .map_err(|e| e.to_app_error())
}

/// 搜索酷狗歌曲：结果同时写入 remote_tracks，便于复用播放/入队/历史逻辑。
///
/// 写入走 `upsert_search_results`（只补齐缺失字段），不能用同步用的
/// `upsert_remote_tracks`——后者会把已同步曲目的 MixSongID 与元数据整行覆盖掉。
#[tauri::command]
pub async fn search_kugou_songs(
    state: State<'_, AppState>,
    keyword: String,
    limit: Option<u32>,
) -> Result<Vec<RemoteTrack>, AppError> {
    let auth = state.providers.kugou_community_auth();
    let tracks = auth
        .search_songs(&keyword, limit.unwrap_or(30))
        .await
        .map_err(|e| e.to_app_error())?;
    if tracks.is_empty() {
        return Ok(tracks);
    }
    let conn = state
        .db
        .conn
        .lock()
        .map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
    sync_repo::upsert_search_results(&conn, &tracks)
        .map_err(|e| AppError::new("DB_ERROR", e.to_string()))?;
    Ok(tracks)
}

/// 同步网易云音乐云端数据（「我喜欢的音乐」+ 全部自建/收藏歌单）到本地。
#[tauri::command]
pub async fn sync_netease(app: AppHandle, state: State<'_, AppState>) -> Result<SyncReport, AppError> {
    let auth = state.providers.netease_auth();
    if !auth.has_session() {
        return Err(AppError::new("AUTH_REQUIRED", "请先扫码登录网易云账号后再同步"));
    }
    let handle = app.clone();
    crate::services::sync::sync_netease_cloud(&state.db, auth, move |name, done, total| {
        let _ = handle.emit(
            "sync-progress",
            serde_json::json!({
                "providerId": "netease",
                "stage": "playlists",
                "name": name,
                "done": done,
                "total": total,
            }),
        );
    })
    .await
    .map_err(|e| e.to_app_error())
}

/// 搜索网易云单曲（结果写入 remote_tracks，便于统一播放/入队/加入本地歌单）。
#[tauri::command]
pub async fn search_netease_songs(
    state: State<'_, AppState>,
    keyword: String,
    limit: Option<u32>,
) -> Result<Vec<RemoteTrack>, AppError> {
    let auth = state.providers.netease_auth();
    let tracks = auth
        .search_songs(&keyword, limit.unwrap_or(30))
        .await
        .map_err(|e| e.to_app_error())?;
    if tracks.is_empty() {
        return Ok(tracks);
    }
    let conn = state
        .db
        .conn
        .lock()
        .map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
    sync_repo::upsert_search_results(&conn, &tracks)
        .map_err(|e| AppError::new("DB_ERROR", e.to_string()))?;
    Ok(tracks)
}
