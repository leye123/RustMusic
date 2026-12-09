//! 音乐管理命令：歌单 CRUD、收藏、批量操作、排序。

use tauri::State;

use crate::database::repositories::{playlist_repo, song_repo, sync_repo};
use crate::domain::song::{Song, SourceType};
use crate::state::AppState;

// ===== 歌单 =====

#[tauri::command]
pub fn create_playlist(state: State<'_, AppState>, name: String) -> Result<i64, String> {
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    playlist_repo::create_playlist(&conn, &name).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn rename_playlist(state: State<'_, AppState>, id: i64, name: String) -> Result<(), String> {
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    playlist_repo::rename_playlist(&conn, id, &name).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn delete_playlist(state: State<'_, AppState>, id: i64) -> Result<(), String> {
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    playlist_repo::delete_playlist(&conn, id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn list_playlists(state: State<'_, AppState>) -> Result<Vec<playlist_repo::Playlist>, String> {
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    playlist_repo::list_playlists(&conn).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn playlist_songs(state: State<'_, AppState>, playlist_id: i64) -> Result<Vec<Song>, String> {
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    playlist_repo::playlist_songs(&conn, playlist_id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn add_to_playlist(
    state: State<'_, AppState>,
    playlist_id: i64,
    song_ids: Vec<i64>,
) -> Result<usize, String> {
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    playlist_repo::add_songs(&conn, playlist_id, &song_ids).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn remove_from_playlist(
    state: State<'_, AppState>,
    playlist_id: i64,
    song_ids: Vec<i64>,
) -> Result<usize, String> {
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    playlist_repo::remove_songs(&conn, playlist_id, &song_ids).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn move_in_playlist(
    state: State<'_, AppState>,
    playlist_id: i64,
    song_id: i64,
    new_position: i32,
) -> Result<(), String> {
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    playlist_repo::move_song(&conn, playlist_id, song_id, new_position).map_err(|e| e.to_string())
}

// ===== 收藏 =====

#[tauri::command]
pub fn add_favorite(state: State<'_, AppState>, song_id: i64, source: SourceType) -> Result<(), String> {
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    playlist_repo::add_favorite(&conn, song_id, source).map_err(|e| e.to_string())
}

/// 取消本地收藏，返回实际删除条数（0 = 本来就没收藏，调用方按幂等处理）
#[tauri::command]
pub fn remove_favorite(state: State<'_, AppState>, song_id: i64) -> Result<usize, String> {
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    playlist_repo::remove_favorite(&conn, song_id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn is_favorite(state: State<'_, AppState>, song_id: i64) -> Result<bool, String> {
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    playlist_repo::is_favorite(&conn, song_id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_favorites(state: State<'_, AppState>, source: Option<SourceType>) -> Result<Vec<Song>, String> {
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    playlist_repo::favorites(&conn, source).map_err(|e| e.to_string())
}

/// 批量收藏结果（区分真正新增与重复跳过）
#[derive(Debug, Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchFavoriteResult {
    pub added: usize,
    pub skipped: usize,
}

/// 批量收藏（本地/已物化的云端歌曲都支持）。
///
/// 已收藏的条目计入 `skipped`，不重复插入；来源类型以歌曲行自身的 source_type 为准，
/// 避免把云端歌曲误记成 local。
#[tauri::command]
pub fn add_favorites_batch(
    state: State<'_, AppState>,
    song_ids: Vec<i64>,
) -> Result<BatchFavoriteResult, String> {
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    // 批量收藏必须原子：中途失败整体回滚，不留"只收藏了一半"的状态
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let mut out = BatchFavoriteResult::default();
    for id in song_ids {
        // 歌曲不存在（已被删除/扫库清理）时跳过，避免外键错误
        let Some(song) = song_repo::get_by_ids(&conn, &[id])
            .map_err(|e| e.to_string())?
            .into_iter()
            .next()
        else {
            out.skipped += 1;
            continue;
        };
        let source = song.source_type;
        if playlist_repo::is_favorite(&conn, id).map_err(|e| e.to_string())? {
            out.skipped += 1;
            continue;
        }
        playlist_repo::add_favorite(&conn, id, source).map_err(|e| e.to_string())?;
        out.added += 1;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(out)
}

/// 把云端歌曲加入本地歌单：先把曲目物化成 songs 行（不写入收藏），再建立歌单关联。
#[tauri::command]
pub fn add_remote_to_playlist(
    state: State<'_, AppState>,
    playlist_id: i64,
    provider_id: Option<String>,
    remote_ids: Vec<String>,
) -> Result<usize, String> {
    let provider = provider_id.unwrap_or_else(|| "kugou".to_string());
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    let map = sync_repo::find_remote_tracks(&conn, &provider, &remote_ids)
        .map_err(|e| e.to_string())?;
    let mut ids: Vec<i64> = Vec::new();
    for rid in &remote_ids {
        let Some(track) = map.get(rid) else {
            continue;
        };
        let song_id = song_repo::upsert_remote_song(
            &conn,
            &provider,
            &track.remote_id,
            &track.title,
            &track.artist,
            &track.album,
            track.duration,
        )
        .map_err(|e| e.to_string())?;
        ids.push(song_id);
    }
    if ids.is_empty() {
        return Ok(0);
    }
    playlist_repo::add_songs(&conn, playlist_id, &ids).map_err(|e| e.to_string())
}

/// 把云端歌曲保存到本地收藏的结果
#[derive(Debug, Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFavoriteResult {
    /// 本次新增的收藏数
    pub added: usize,
    /// 已在本地收藏、被跳过的数量（重复收藏）
    pub skipped: usize,
    /// 本地库里找不到的云端曲目数（未同步/已失效）
    pub missing: usize,
    /// 对应的 songs 行 id（可直接用于本地歌单）
    pub song_ids: Vec<i64>,
}

/// 把云端歌曲保存到本地收藏。
///
/// 云端歌曲先物化成 `songs` 表的一行（`source_type='remote'`，带 provider/remote 标识），
/// 再写入 `favorites`。这样本地收藏、歌单、播放队列都能复用同一套 song_id 逻辑，
/// 同时也保留了"这条本地收藏对应哪个平台哪首歌"的映射关系。
#[tauri::command]
pub fn favorite_remote_songs(
    state: State<'_, AppState>,
    provider_id: Option<String>,
    remote_ids: Vec<String>,
) -> Result<RemoteFavoriteResult, String> {
    let provider = provider_id.unwrap_or_else(|| "kugou".to_string());
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    // 批量物化 + 收藏必须原子：中途失败整体回滚
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let mut out = RemoteFavoriteResult::default();
    let map = sync_repo::find_remote_tracks(&conn, &provider, &remote_ids)
        .map_err(|e| e.to_string())?;

    for rid in &remote_ids {
        let Some(track) = map.get(rid) else {
            out.missing += 1;
            continue;
        };
        let song_id = song_repo::upsert_remote_song(
            &conn,
            &provider,
            &track.remote_id,
            &track.title,
            &track.artist,
            &track.album,
            track.duration,
        )
        .map_err(|e| e.to_string())?;

        let existed = playlist_repo::is_favorite(&conn, song_id).map_err(|e| e.to_string())?;
        playlist_repo::add_favorite(&conn, song_id, SourceType::Remote)
            .map_err(|e| e.to_string())?;

        out.song_ids.push(song_id);
        if existed {
            out.skipped += 1;
        } else {
            out.added += 1;
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(out)
}

/// 取消某首云端歌曲的本地收藏（只影响本机，不会改酷狗云端「我喜欢」）
#[tauri::command]
pub fn unfavorite_remote_song(
    state: State<'_, AppState>,
    provider_id: Option<String>,
    remote_id: String,
) -> Result<bool, String> {
    let provider = provider_id.unwrap_or_else(|| "kugou".to_string());
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    let Some(song_id) =
        song_repo::find_id_by_remote(&conn, &provider, &remote_id).map_err(|e| e.to_string())?
    else {
        return Ok(false);
    };
    let removed = playlist_repo::remove_favorite(&conn, song_id).map_err(|e| e.to_string())?;
    Ok(removed > 0)
}

/// 已在本地收藏的云端歌曲 remote_id 列表（用于在云端列表里标记"已保存"）
#[tauri::command]
pub fn favorite_remote_ids(
    state: State<'_, AppState>,
    provider_id: Option<String>,
) -> Result<Vec<String>, String> {
    let provider = provider_id.unwrap_or_else(|| "kugou".to_string());
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare(
            "SELECT s.remote_id FROM favorites f
             INNER JOIN songs s ON s.id = f.song_id
             WHERE s.source_type='remote' AND s.provider_id=?1 AND s.remote_id IS NOT NULL",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(rusqlite::params![provider], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| e.to_string())?);
    }
    Ok(out)
}

/// 批量取消收藏
#[tauri::command]
pub fn remove_favorites_batch(state: State<'_, AppState>, song_ids: Vec<i64>) -> Result<usize, String> {
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    // 批量取消必须原子：中途失败整体回滚，不留「只取消了一半」的状态
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let mut n = 0;
    for id in song_ids {
        n += playlist_repo::remove_favorite(&conn, id).map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(n)
}

/// 最近添加（复用 song_repo）
#[tauri::command]
pub fn get_recently_added(state: State<'_, AppState>, limit: i64) -> Result<Vec<Song>, String> {
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    song_repo::recently_added_local(&conn, limit.clamp(1, 200)).map_err(|e| e.to_string())
}
