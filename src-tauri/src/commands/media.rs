//! 歌词与封面命令。

use std::path::Path;

use tauri::State;

use crate::database::repositories::{lyric_offset_repo, song_repo, sync_repo};
use crate::lyrics::{load_lyrics, Lyrics};
use crate::state::AppState;

/// 歌词负缓存（"上次没拿到歌词"）的有效期：24 小时
const LYRICS_MISS_TTL_SECS: u64 = 24 * 60 * 60;

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 负缓存是否仍在有效期内（文件不存在或内容无法解析时一律视为已过期，允许重试）
fn negative_cache_is_fresh(path: &Path, ttl_secs: u64) -> bool {
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    let Ok(stamp) = text.trim().parse::<u64>() else {
        return false;
    };
    now_secs().saturating_sub(stamp) < ttl_secs
}

/// 根据歌曲 id 加载歌词。
/// - 本地歌曲：读取同名 .lrc
/// - 云端歌曲（负数 id 或已物化进 songs 表的云曲目）：在线搜索歌词并缓存为 LRC
#[tauri::command]
pub async fn get_lyrics(state: State<'_, AppState>, song_id: i64) -> Result<Lyrics, String> {
    let track = if song_id >= 0 {
        let song = {
            let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
            song_repo::get_by_ids(&conn, &[song_id])
                .map_err(|e| e.to_string())?
                .into_iter()
                .next()
        };
        let Some(song) = song else {
            return Ok(Lyrics::empty());
        };
        if let Some(p) = song.local_path {
            return Ok(load_lyrics(Path::new(&p)));
        }
        // 已物化进本地歌单的云端曲目：沿 (provider_id, remote_id) 查远端记录以拉取在线歌词
        match (song.provider_id.as_deref(), song.remote_id.as_deref()) {
            (Some(pid), Some(rid)) => {
                let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
                sync_repo::find_remote_track(&conn, pid, rid).map_err(|e| e.to_string())?
            }
            _ => return Ok(Lyrics::empty()),
        }
    } else {
        let row_id = -1_000_000 - song_id;
        let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
        sync_repo::find_remote_track_by_row_id(&conn, row_id).map_err(|e| e.to_string())?
    };
    let Some(track) = track else {
        return Ok(Lyrics::empty());
    };

    let dir = state.data_dir.join("remote_lyrics");
    let raw_stem = crate::providers::kugou::playback::sanitize_cache_name(&track.remote_id);
    let stem = if track.provider_id == "netease" {
        format!("ne_{}", raw_stem)
    } else {
        raw_stem
    };
    let file = dir.join(format!("{}.lrc", stem));
    let miss = dir.join(format!("{}.lrc.miss", stem));
    // 已有歌词：直接用。空文件不算——旧实现把"获取失败"写成空 .lrc，
    // 之后每次都命中它，这首歌被永久当成"无歌词"，上游恢复后也再也拿不到。
    if let Ok(text) = std::fs::read_to_string(&file) {
        if !text.trim().is_empty() {
            return Ok(crate::lyrics::lrc::parse(&text));
        }
    }
    // 负缓存未过期：不重复请求
    if negative_cache_is_fresh(&miss, LYRICS_MISS_TTL_SECS) {
        return Ok(Lyrics::empty());
    }

    let fetched = if track.provider_id == "netease" {
        state
            .providers
            .netease_auth()
            .fetch_lyrics(&track.remote_id)
            .await
    } else {
        let keyword = if track.artist.trim().is_empty() {
            track.title.clone()
        } else {
            format!("{} - {}", track.artist, track.title)
        };
        let auth = state.providers.kugou_community_auth();
        auth.fetch_lyrics(
            &track.remote_id,
            track.album_audio_id.unwrap_or(0),
            track.duration,
            &keyword,
        )
        .await
    };
    match fetched {
        Ok(lrc) if !lrc.trim().is_empty() => {
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(&file, &lrc);
            let _ = std::fs::remove_file(&miss);
            Ok(crate::lyrics::lrc::parse(&lrc))
        }
        _ => {
            // 记录"本次没拿到歌词"并带时间戳：TTL 内不重复请求，过期后自动重试。
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::remove_file(&file);
            let _ = std::fs::write(&miss, now_secs().to_string());
            Ok(Lyrics::empty())
        }
    }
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
        // 单行查询。旧实现加载整库（最多 10000 行）再线性查找，
        // 列表页每页 50 首 x 4 并发会放大成几十万行读取，且全程持 DB 互斥锁。
        song_repo::get_by_ids(&conn, &[song_id])
            .map_err(|e| e.to_string())?
            .into_iter()
            .find_map(|s| s.local_path)
    };
    let Some(p) = path else {
        return Ok(None);
    };
    // 提取 + 解码 + 缩放 + 写盘都是重活。同步命令跑在主线程，
    // 列表页并发补齐封面时窗口会直接卡顿；挪到阻塞线程池。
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
    // 批量接口一次 50 首，默认把缺封面的都补齐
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
///
/// 默认只读磁盘（不发网络）；`prefetch = true` 时对尚未缓存的封面做一次
/// 有界并发下载（最多 4 个并发），供首页这类"需要立刻显示封面"的场景使用。
/// 返回 `{ remote_id: 本地文件路径 }`，前端用资源协议直接渲染。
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

    // 先在锁内把 (remote_id, cover_url, 缓存路径) 取出来，避免下载时长时间持锁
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
/// 之后列表可以直接读本地文件，滚动/再次进入都不再等 CDN。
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

/// 保存歌词时间轴偏移（毫秒），返回实际写入的值（已限幅）。
#[tauri::command]
pub fn set_lyric_offset(
    state: State<'_, AppState>,
    song_id: i64,
    offset_ms: i64,
) -> Result<i64, String> {
    // 限幅 ±30s：再大就不是"微调"了，多半是点错或歌词文件本身错位
    let offset = offset_ms.clamp(-30_000, 30_000);
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    lyric_offset_repo::set(&conn, song_id, offset).map_err(|e| e.to_string())?;
    Ok(offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negative_cache_is_fresh_only_within_ttl() {
        // 回归：旧实现把歌词获取失败写成空 .lrc 并永久当成"无歌词"，
        // 上游恢复后也再也拿不到歌词。负缓存必须带时间戳并能过期。
        let dir = std::env::temp_dir().join("rm_lyrics_miss_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let miss = dir.join("x.lrc.miss");

        // 文件不存在：视为过期，可以请求
        assert!(!negative_cache_is_fresh(&miss, 60));

        // 刚写入：新鲜，不重复请求
        std::fs::write(&miss, now_secs().to_string()).unwrap();
        assert!(negative_cache_is_fresh(&miss, 60));

        // 超过 TTL：过期，重新请求
        std::fs::write(&miss, now_secs().saturating_sub(7_200).to_string()).unwrap();
        assert!(!negative_cache_is_fresh(&miss, 60));

        // 内容损坏：按过期处理，不能永久卡住
        std::fs::write(&miss, "not-a-number").unwrap();
        assert!(!negative_cache_is_fresh(&miss, 60));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
