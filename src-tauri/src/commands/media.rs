//! 歌词、封面与导出 Tauri IPC 薄命令层（导出与 Win32 Shell 定位已下沉至 `services::export`）。

use std::path::Path;

use tauri::{AppHandle, Emitter, State};

use crate::database::repositories::{lyric_offset_repo, song_repo, sync_repo};
use crate::lyrics::Lyrics;
use crate::services::export::{
    self, ExportBundleResult, ExportFileResult, ExportSongTarget,
};
use crate::state::AppState;

/// 根据歌曲 id 加载统一歌词（含用户绑定、本地多格式/内嵌标签、云端逐字/双语与手动翻译覆盖）。
#[tauri::command]
pub async fn get_lyrics(state: State<'_, AppState>, song_id: i64) -> Result<Lyrics, String> {
    crate::lyrics::manager::load_song_lyrics(&state, song_id).await
}

/// 获取当前播放歌曲的歌词（复用 get_lyrics 的云端/本地分支）
#[tauri::command]
pub async fn get_current_lyrics(state: State<'_, AppState>) -> Result<Lyrics, String> {
    match state.player_state().current_song_id {
        Some(id) => get_lyrics(state, id).await,
        None => Ok(Lyrics::empty()),
    }
}

/// 获取封面缓存路径（自动提取+缩放+缓存）。
/// 返回 None 表示无内嵌封面，前端应使用默认封面。
#[tauri::command]
pub async fn get_cover(state: State<'_, AppState>, song_id: i64) -> Result<Option<String>, String> {
    let path: Option<String> = {
        let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
        song_repo::get_by_ids(&conn, &[song_id])
            .map_err(|e| e.to_string())?
            .into_iter()
            .find_map(|s| s.local_path)
    };
    let Some(p) = path else {
        return Ok(None);
    };
    let cache = state.cover_cache.clone();
    tauri::async_runtime::spawn_blocking(move || {
        cache
            .get_or_extract(song_id, Path::new(&p))
            .map(|p| p.to_string_lossy().to_string())
    })
    .await
    .map_err(|e| format!("提取封面失败：{}", e))
}

/// 当前播放歌曲的封面（本地从文件提取，云端下载并缓存）。
/// 兼容直接云端播放（负数 id）与已物化进本地歌单的云端曲目（正数 id + remote_id）。
#[tauri::command]
pub async fn get_current_cover(state: State<'_, AppState>) -> Result<Option<String>, String> {
    let Some(song_id) = state.player_state().current_song_id else {
        return Ok(None);
    };

    let track = if song_id >= 0 {
        let song = {
            let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
            song_repo::get_by_ids(&conn, &[song_id])
                .map_err(|e| e.to_string())?
                .into_iter()
                .next()
        };
        let Some(song) = song else {
            return Ok(None);
        };
        if let Some(path) = song.local_path {
            let cache = state.cover_cache.clone();
            return tauri::async_runtime::spawn_blocking(move || {
                cache
                    .get_or_extract(song_id, Path::new(&path))
                    .map(|p| p.to_string_lossy().to_string())
            })
            .await
            .map_err(|e| format!("提取当前封面失败：{}", e));
        }
        match (song.provider_id.as_deref(), song.remote_id.as_deref()) {
            (Some(pid), Some(rid)) => {
                let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
                sync_repo::find_remote_track(&conn, pid, rid).map_err(|e| e.to_string())?
            }
            _ => return Ok(None),
        }
    } else {
        let row_id = -1_000_000 - song_id;
        let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
        sync_repo::find_remote_track_by_row_id(&conn, row_id).map_err(|e| e.to_string())?
    };
    let Some(track) = track else {
        return Ok(None);
    };

    let mut cover_url = track
        .cover_url
        .clone()
        .filter(|u| !u.trim().is_empty());

    // 历史酷狗数据可能没有封面：按 hash 向封面接口补一次，并写回数据库
    if cover_url.is_none() && track.provider_id == "kugou" {
        let auth = state.providers.kugou_community_auth();
        if let Ok(map) = auth.fetch_covers(std::slice::from_ref(&track.remote_id)).await {
            if let Some(url) = map.get(&track.remote_id) {
                if let Ok(conn) = state.db.conn.lock() {
                    let _ = sync_repo::set_remote_cover(&conn, "kugou", &track.remote_id, url);
                }
                cover_url = Some(url.clone());
            }
        }
    }

    let Some(url) = cover_url else {
        return Ok(None);
    };
    let dir = state.data_dir.join("remote_covers");
    match crate::providers::kugou::playback::cached_cover(&dir, &url).await {
        Ok(p) => Ok(Some(p.to_string_lossy().to_string())),
        Err(_) => Ok(None),
    }
}

/// 清空封面缓存
#[tauri::command]
pub fn clear_cover_cache(state: State<'_, AppState>) -> Result<(), String> {
    state.cover_cache.clear();
    Ok(())
}

/// 批量补齐云端歌曲封面（按"歌名 歌手"搜索封面并写回数据库）。
/// 返回成功补齐的数量。
#[tauri::command]
pub async fn backfill_remote_covers(
    state: State<'_, AppState>,
    limit: Option<u32>,
) -> Result<u32, String> {
    let limit = limit.unwrap_or(300).clamp(1, 2000) as i64;
    let missing = {
        let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
        sync_repo::list_tracks_missing_cover(&conn, "kugou", limit)
            .map_err(|e| e.to_string())?
    };
    if missing.is_empty() {
        return Ok(0);
    }

    let hashes: Vec<String> = missing.iter().map(|t| t.remote_id.clone()).collect();
    let auth = state.providers.kugou_community_auth();
    let covers = auth
        .fetch_covers(&hashes)
        .await
        .map_err(|e| e.to_string())?;

    let mut updated = 0u32;
    if !covers.is_empty() {
        let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
        for track in &missing {
            if let Some(url) = covers.get(&track.remote_id) {
                if sync_repo::set_remote_cover(&conn, "kugou", &track.remote_id, url).is_ok() {
                    updated += 1;
                }
            }
        }
    }
    Ok(updated)
}

/// 批量查询云端歌曲封面路径。
#[tauri::command]
pub async fn remote_cover_paths(
    state: State<'_, AppState>,
    remote_ids: Vec<String>,
    prefetch: Option<bool>,
    provider_id: Option<String>,
) -> Result<std::collections::HashMap<String, String>, String> {
    use std::collections::HashMap;

    let dir = state.data_dir.join("remote_covers");
    let mut out: HashMap<String, String> = HashMap::new();
    if remote_ids.is_empty() {
        return Ok(out);
    }

    let mut missing: Vec<(String, String, std::path::PathBuf)> = Vec::new();
    {
        let Ok(conn) = state.db.conn.lock() else {
            return Ok(out);
        };
        for rid in &remote_ids {
            let found = if let Some(ref pid) = provider_id {
                sync_repo::find_remote_track(&conn, pid, rid).ok().flatten()
            } else {
                sync_repo::find_remote_track_any(&conn, rid).ok().flatten()
            };
            let Some(track) = found else {
                continue;
            };
            let Some(url) = track.cover_url.filter(|u| !u.trim().is_empty()) else {
                continue;
            };
            let path = crate::providers::kugou::playback::cover_cache_path(&dir, &url);
            if std::fs::metadata(&path).map(|m| m.len() > 0).unwrap_or(false) {
                out.insert(rid.clone(), path.to_string_lossy().into_owned());
            } else if prefetch.unwrap_or(false) {
                missing.push((rid.clone(), url, path));
            }
        }
    }

    if !missing.is_empty() {
        for chunk in missing.chunks(4) {
            let mut set = tokio::task::JoinSet::new();
            for (rid, url, path) in chunk {
                let rid = rid.clone();
                let url = url.clone();
                let path = path.clone();
                set.spawn(async move {
                    let ok = crate::providers::kugou::playback::download_cover(&url, &path)
                        .await
                        .is_ok();
                    (rid, path, ok)
                });
            }
            while let Some(res) = set.join_next().await {
                if let Ok((rid, path, true)) = res {
                    out.insert(rid, path.to_string_lossy().into_owned());
                }
            }
        }
    }

    Ok(out)
}

/// 把云端歌曲封面预下载到本地缓存（并发 8），返回本次新缓存的数量。
#[tauri::command]
pub async fn prefetch_remote_covers(
    state: State<'_, AppState>,
    limit: Option<u32>,
    provider_id: Option<String>,
) -> Result<u32, String> {
    let provider = provider_id.unwrap_or_else(|| "kugou".to_string());
    let limit = limit.unwrap_or(120).clamp(1, 1000) as i64;
    let tracks = {
        let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
        sync_repo::list_tracks_with_cover(&conn, &provider, limit)
            .map_err(|e| e.to_string())?
    };
    let dir = state.data_dir.join("remote_covers");
    let todo: Vec<(String, std::path::PathBuf)> = tracks
        .into_iter()
        .filter_map(|t| {
            let url = t.cover_url.filter(|u| !u.trim().is_empty())?;
            let path = crate::providers::kugou::playback::cover_cache_path(&dir, &url);
            let cached = std::fs::metadata(&path).map(|m| m.len() > 0).unwrap_or(false);
            if cached { None } else { Some((url, path)) }
        })
        .collect();

    let mut downloaded = 0u32;
    for chunk in todo.chunks(8) {
        let mut set = tokio::task::JoinSet::new();
        for (url, path) in chunk {
            let url = url.clone();
            let path = path.clone();
            set.spawn(async move {
                crate::providers::kugou::playback::download_cover(&url, &path)
                    .await
                    .is_ok()
            });
        }
        while let Some(res) = set.join_next().await {
            if matches!(res, Ok(true)) {
                downloaded += 1;
            }
        }
    }
    Ok(downloaded)
}

/// 读取某首歌的歌词时间轴偏移（毫秒）。0 表示用户没调过。
#[tauri::command]
pub fn get_lyric_offset(state: State<'_, AppState>, song_id: i64) -> Result<i64, String> {
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    lyric_offset_repo::get(&conn, song_id).map_err(|e| e.to_string())
}

/// 保存歌词时间轴偏移（毫秒），返回实际写入的值（已限幅），并跨窗口广播同步给悬浮歌词。
#[tauri::command]
pub fn set_lyric_offset(
    app: AppHandle,
    state: State<'_, AppState>,
    song_id: i64,
    offset_ms: i64,
) -> Result<i64, String> {
    let offset = offset_ms.clamp(-30_000, 30_000);
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    lyric_offset_repo::set(&conn, song_id, offset).map_err(|e| e.to_string())?;
    let _ = app.emit(
        "lyric-offset-changed",
        serde_json::json!({ "songId": song_id, "offsetMs": offset }),
    );
    Ok(offset)
}

// ===== 一键导出歌词（LRC）与音频（MP3） =====

/// 一键导出单曲歌词（`.lrc`）到「下载/RustMusic」目录
#[tauri::command]
pub async fn export_song_lyrics(
    app: AppHandle,
    state: State<'_, AppState>,
    target: Option<ExportSongTarget>,
) -> Result<ExportFileResult, String> {
    let dir = export::resolve_export_dir(&app, &state)?;
    let source = export::resolve_export_source(&state, &target.unwrap_or_default())?;
    export::export_lyrics_inner(&state, &source, &dir).await
}

/// 一键导出单曲 MP3（或音频原格式）到「下载/RustMusic」目录
#[tauri::command]
pub async fn export_song_audio(
    app: AppHandle,
    state: State<'_, AppState>,
    target: Option<ExportSongTarget>,
    prefer_mp3: Option<bool>,
) -> Result<ExportFileResult, String> {
    let dir = export::resolve_export_dir(&app, &state)?;
    let source = export::resolve_export_source(&state, &target.unwrap_or_default())?;
    export::export_audio_inner(&state, &source, &dir, prefer_mp3.unwrap_or(true)).await
}

/// 一键同时导出单曲 MP3 与同名 `.lrc` 歌词到「下载/RustMusic」目录
#[tauri::command]
pub async fn export_song_bundle(
    app: AppHandle,
    state: State<'_, AppState>,
    target: Option<ExportSongTarget>,
    prefer_mp3: Option<bool>,
) -> Result<ExportBundleResult, String> {
    let dir = export::resolve_export_dir(&app, &state)?;
    let source = export::resolve_export_source(&state, &target.unwrap_or_default())?;
    let (audio_res, lyrics_res) = tokio::join!(
        export::export_audio_inner(&state, &source, &dir, prefer_mp3.unwrap_or(true)),
        export::export_lyrics_inner(&state, &source, &dir),
    );
    let (audio, audio_error) = match audio_res {
        Ok(f) => (Some(f), None),
        Err(e) => (None, Some(e)),
    };
    let (lyrics, lyrics_error) = match lyrics_res {
        Ok(f) => (Some(f), None),
        Err(e) => (None, Some(e)),
    };
    if audio.is_none() && lyrics.is_none() {
        return Err(audio_error
            .or(lyrics_error)
            .unwrap_or_else(|| "导出音频与歌词失败".to_string()));
    }
    Ok(ExportBundleResult {
        dir: dir.to_string_lossy().into_owned(),
        audio,
        lyrics,
        audio_error,
        lyrics_error,
    })
}

/// 在系统文件管理器中打开并高亮定位刚导出的文件（Windows 下支持同时高亮多个同目录文件）
#[tauri::command]
pub async fn reveal_file_in_explorer(
    path: String,
    extra_paths: Option<Vec<String>>,
) -> Result<(), String> {
    export::reveal_in_explorer(path, extra_paths).await
}
