//! 歌词与封面命令。

use std::path::{Path, PathBuf};

use tauri::{AppHandle, Manager, State};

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

    let text = fetch_or_load_remote_lrc_text(&state, &track).await;
    match text {
        Some(lrc) => Ok(crate::lyrics::lrc::parse(&lrc)),
        None => Ok(Lyrics::empty()),
    }
}

/// 读取或在线拉取单首云端曲目的原始 LRC 文本（命中缓存零请求；成功写入缓存，失败写 24h 负缓存）。
async fn fetch_or_load_remote_lrc_text(
    state: &AppState,
    track: &crate::domain::RemoteTrack,
) -> Option<String> {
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
            return Some(text);
        }
    }
    // 负缓存未过期：不重复请求
    if negative_cache_is_fresh(&miss, LYRICS_MISS_TTL_SECS) {
        return None;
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
            Some(lrc)
        }
        _ => {
            // 记录"本次没拿到歌词"并带时间戳：TTL 内不重复请求，过期后自动重试。
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::remove_file(&file);
            let _ = std::fs::write(&miss, now_secs().to_string());
            None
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

// ===== 一键导出歌词（LRC）与音频（MP3） =====

#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportSongTarget {
    /// 歌曲 id（本地正数 id 或云端合成负数 id）；全空时默认导出当前正在播放的歌曲
    pub song_id: Option<i64>,
    pub provider_id: Option<String>,
    pub remote_id: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportFileResult {
    pub path: String,
    pub dir: String,
    pub file_name: String,
    pub format: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportBundleResult {
    pub dir: String,
    pub audio: Option<ExportFileResult>,
    pub lyrics: Option<ExportFileResult>,
    pub audio_error: Option<String>,
    pub lyrics_error: Option<String>,
}

enum ExportSource {
    Local {
        song_id: i64,
        title: String,
        artist: String,
        local_path: PathBuf,
    },
    Remote {
        song_id: Option<i64>,
        track: crate::domain::RemoteTrack,
    },
}

impl ExportSource {
    fn stem(&self) -> String {
        match self {
            ExportSource::Local { song_id, title, artist, .. } => {
                sanitize_export_stem(title, artist, &format!("track_{}", song_id))
            }
            ExportSource::Remote { track, .. } => {
                sanitize_export_stem(&track.title, &track.artist, &format!("track_{}", track.remote_id))
            }
        }
    }

    fn song_id_for_offset(&self) -> Option<i64> {
        match self {
            ExportSource::Local { song_id, .. } => Some(*song_id),
            ExportSource::Remote { song_id, track } => {
                song_id.or_else(|| if track.id > 0 { Some(-1_000_000 - track.id) } else { None })
            }
        }
    }
}

/// 生成安全合规的 Windows / 跨平台导出文件名主干：`歌名 - 歌手`
fn sanitize_export_stem(title: &str, artist: &str, fallback: &str) -> String {
    let t = title.trim();
    let a = artist.trim();
    let raw = match (t.is_empty(), a.is_empty()) {
        (false, false) => format!("{} - {}", t, a),
        (false, true) => t.to_string(),
        (true, false) => a.to_string(),
        (true, true) => fallback.to_string(),
    };
    let mut cleaned = String::with_capacity(raw.len());
    let mut prev_space = false;
    for ch in raw.chars() {
        let forbidden = matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
            || ch.is_control();
        if forbidden || ch.is_whitespace() {
            if !prev_space && !cleaned.is_empty() {
                cleaned.push(' ');
                prev_space = true;
            }
        } else {
            cleaned.push(ch);
            prev_space = false;
        }
    }
    let trimmed = cleaned.trim_matches(|c: char| c == ' ' || c == '.');
    let mut out: String = trimmed.chars().take(120).collect();
    out = out.trim_end_matches(|c: char| c == ' ' || c == '.').to_string();
    if out.is_empty() {
        out = fallback.to_string();
    }
    let upper = out.to_ascii_uppercase();
    let is_reserved = matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL"
            | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9"
            | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9"
    );
    if is_reserved {
        format!("_{}", out)
    } else {
        out
    }
}

/// 通过文件魔数识别真实音频容器扩展名，避免把 FLAC/M4A 误标成 .mp3
fn detect_audio_ext(path: &Path) -> &'static str {
    use std::io::Read;
    let mut buf = [0u8; 16];
    if let Ok(mut f) = std::fs::File::open(path) {
        if let Ok(n) = f.read(&mut buf) {
            if n >= 4 && &buf[0..4] == b"fLaC" {
                return "flac";
            }
            if n >= 3 && &buf[0..3] == b"ID3" {
                return "mp3";
            }
            if n >= 2 && buf[0] == 0xFF && (buf[1] & 0xE0) == 0xE0 {
                return "mp3";
            }
            if n >= 12 && &buf[0..4] == b"RIFF" && &buf[8..12] == b"WAVE" {
                return "wav";
            }
            if n >= 4 && &buf[0..4] == b"OggS" {
                return "ogg";
            }
            if n >= 8 && &buf[4..8] == b"ftyp" {
                return "m4a";
            }
        }
    }
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("flac") => "flac",
        Some("m4a") | Some("mp4") => "m4a",
        Some("ogg") => "ogg",
        Some("wav") => "wav",
        Some("aac") => "aac",
        Some("opus") => "opus",
        _ => "mp3",
    }
}

/// 按用户调整过的歌词时间轴偏移（毫秒）整体平移 LRC 里的 `[mm:ss.xx]` 时间标签
fn shift_lrc_timestamps(raw: &str, offset_ms: i64) -> String {
    if offset_ms == 0 {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'[' {
            if let Some(rel_end) = raw[i + 1..].find(']') {
                let tag = &raw[i + 1..i + 1 + rel_end];
                if let Some((ms, frac_len)) = parse_lrc_time_tag(tag) {
                    let shifted = (ms + offset_ms).max(0);
                    let mins = shifted / 60_000;
                    let secs = (shifted % 60_000) / 1000;
                    let rem = shifted % 1000;
                    if frac_len >= 3 {
                        out.push_str(&format!("[{:02}:{:02}.{:03}]", mins, secs, rem));
                    } else {
                        out.push_str(&format!("[{:02}:{:02}.{:02}]", mins, secs, rem / 10));
                    }
                    i += rel_end + 2;
                    continue;
                }
            }
        }
        let ch = raw[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn parse_lrc_time_tag(tag: &str) -> Option<(i64, usize)> {
    let (m_str, rest) = tag.split_once(':')?;
    if m_str.is_empty() || !m_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (s_str, f_str) = match rest.split_once('.').or_else(|| rest.split_once(':')) {
        Some((s, f)) => (s, f),
        None => (rest, ""),
    };
    if s_str.is_empty()
        || !s_str.bytes().all(|b| b.is_ascii_digit())
        || !f_str.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let mins: i64 = m_str.parse().ok()?;
    let secs: i64 = s_str.parse().ok()?;
    let frac_ms: i64 = match f_str.len() {
        0 => 0,
        1 => f_str.parse::<i64>().ok()? * 100,
        2 => f_str.parse::<i64>().ok()? * 10,
        _ => f_str[..3].parse::<i64>().ok()?,
    };
    Some((mins * 60_000 + secs * 1000 + frac_ms, f_str.len()))
}

fn resolve_export_dir(app: &AppHandle, state: &AppState) -> Result<PathBuf, String> {
    let base = app
        .path()
        .download_dir()
        .unwrap_or_else(|_| state.data_dir.clone());
    let dir = base.join("RustMusic");
    std::fs::create_dir_all(&dir).map_err(|e| format!("无法创建导出目录：{}", e))?;
    Ok(dir)
}

fn resolve_export_source(state: &AppState, target: &ExportSongTarget) -> Result<ExportSource, String> {
    if let (Some(pid), Some(rid)) = (
        target.provider_id.as_deref().filter(|s| !s.trim().is_empty()),
        target.remote_id.as_deref().filter(|s| !s.trim().is_empty()),
    ) {
        let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
        let track = sync_repo::find_remote_track(&conn, pid, rid)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "未找到该云端歌曲记录，请先同步对应平台曲库".to_string())?;
        return Ok(ExportSource::Remote {
            song_id: target.song_id,
            track,
        });
    }

    let song_id = target
        .song_id
        .or_else(|| state.player_state().current_song_id)
        .ok_or_else(|| "当前没有选中或正在播放的歌曲".to_string())?;

    if song_id < 0 {
        let row_id = -1_000_000 - song_id;
        let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
        let track = sync_repo::find_remote_track_by_row_id(&conn, row_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "未找到该云端歌曲记录".to_string())?;
        return Ok(ExportSource::Remote {
            song_id: Some(song_id),
            track,
        });
    }

    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    let song = song_repo::get_by_ids(&conn, &[song_id])
        .map_err(|e| e.to_string())?
        .into_iter()
        .next()
        .ok_or_else(|| "未找到该歌曲记录".to_string())?;
    if let Some(p) = song.local_path {
        return Ok(ExportSource::Local {
            song_id: song.id,
            title: song.title,
            artist: song.artist,
            local_path: PathBuf::from(p),
        });
    }
    if let (Some(pid), Some(rid)) = (song.provider_id.as_deref(), song.remote_id.as_deref()) {
        let track = sync_repo::find_remote_track(&conn, pid, rid)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "未找到该云端歌曲记录".to_string())?;
        return Ok(ExportSource::Remote {
            song_id: Some(song.id),
            track,
        });
    }
    Err("该歌曲缺少有效的本地文件或云端来源信息".to_string())
}

async fn export_lyrics_inner(
    state: &AppState,
    source: &ExportSource,
    dir: &Path,
) -> Result<ExportFileResult, String> {
    let raw_lrc = match source {
        ExportSource::Local { local_path, .. } => {
            let lrc_path = crate::lyrics::finder::find_lrc_for(local_path)
                .ok_or_else(|| "该本地歌曲暂无同名 .lrc 歌词文件".to_string())?;
            std::fs::read_to_string(&lrc_path)
                .map_err(|e| format!("读取本地歌词失败：{}", e))?
        }
        ExportSource::Remote { track, .. } => fetch_or_load_remote_lrc_text(state, track)
            .await
            .ok_or_else(|| "该歌曲暂未获取到在线歌词".to_string())?,
    };

    let offset_ms = source
        .song_id_for_offset()
        .and_then(|sid| {
            let conn = state.db.conn.lock().ok()?;
            lyric_offset_repo::get(&conn, sid).ok()
        })
        .unwrap_or(0);
    let final_lrc = shift_lrc_timestamps(&raw_lrc, offset_ms);

    let file_name = format!("{}.lrc", source.stem());
    let dest = dir.join(&file_name);
    std::fs::write(&dest, final_lrc.as_bytes()).map_err(|e| format!("写入歌词文件失败：{}", e))?;
    Ok(ExportFileResult {
        path: dest.to_string_lossy().into_owned(),
        dir: dir.to_string_lossy().into_owned(),
        file_name,
        format: "lrc".to_string(),
        bytes: final_lrc.len() as u64,
    })
}

async fn export_audio_inner(
    state: &AppState,
    source: &ExportSource,
    dir: &Path,
    prefer_mp3: bool,
) -> Result<ExportFileResult, String> {
    let cached_src = match source {
        ExportSource::Local { local_path, .. } => {
            if !local_path.is_file() {
                return Err("本地音频文件不存在或已被移动".to_string());
            }
            local_path.clone()
        }
        ExportSource::Remote { track, .. } => {
            let cache_dir = crate::providers::kugou::playback::audio_cache_dir(&state.data_dir);
            if track.provider_id == "netease" {
                let auth = state.providers.netease_auth();
                if prefer_mp3 {
                    // 若当前默认音质已是 128/320 直接复用，避免重复请求；若设为无损/Hi-Res 则请求 320k 原生 MP3
                    let cur_q = {
                        let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
                        crate::providers::netease::playback::preferred_netease_quality(&conn)
                    };
                    let override_q = if matches!(cur_q.as_str(), "128" | "320") {
                        None
                    } else {
                        Some("320")
                    };
                    crate::providers::netease::playback::ensure_cached_audio_with_quality_async(
                        auth,
                        &state.db,
                        &cache_dir,
                        &track.remote_id,
                        override_q,
                    )
                    .await
                    .map_err(|e| e.to_string())?
                } else {
                    crate::providers::netease::playback::ensure_cached_audio_async(
                        auth,
                        &state.db,
                        &cache_dir,
                        &track.remote_id,
                    )
                    .await
                    .map_err(|e| e.to_string())?
                }
            } else {
                let auth = state.providers.kugou_community_auth();
                if prefer_mp3 {
                    let cur_q = {
                        let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
                        crate::database::repositories::settings_repo::get_or(
                            &conn,
                            "audio_quality",
                            "128",
                        )
                        .unwrap_or_else(|_| "128".to_string())
                    };
                    let override_q = if matches!(cur_q.as_str(), "128" | "320") {
                        None
                    } else {
                        Some("320")
                    };
                    crate::providers::kugou::playback::ensure_cached_audio_with_quality_async(
                        auth,
                        &state.db,
                        &cache_dir,
                        &track.remote_id,
                        override_q,
                    )
                    .await
                    .map_err(|e| e.to_string())?
                } else {
                    crate::providers::kugou::playback::ensure_cached_audio_async(
                        auth,
                        &state.db,
                        &cache_dir,
                        &track.remote_id,
                    )
                    .await
                    .map_err(|e| e.to_string())?
                }
            }
        }
    };

    let ext = detect_audio_ext(&cached_src);
    let file_name = format!("{}.{}", source.stem(), ext);
    let dest = dir.join(&file_name);
    let dest_clone = dest.clone();
    let src_clone = cached_src.clone();
    let bytes = tauri::async_runtime::spawn_blocking(move || -> std::io::Result<u64> {
        let n = std::fs::copy(&src_clone, &dest_clone)?;
        // 刷新导出文件修改时间，避免沿用旧缓存的 mtime 导致按日期排序时沉底
        if let Ok(f) = std::fs::OpenOptions::new().write(true).open(&dest_clone) {
            let _ = f.set_modified(std::time::SystemTime::now());
        }
        Ok(n)
    })
    .await
    .map_err(|e| format!("导出音频任务失败：{}", e))?
    .map_err(|e| format!("保存音频文件失败：{}", e))?;

    Ok(ExportFileResult {
        path: dest.to_string_lossy().into_owned(),
        dir: dir.to_string_lossy().into_owned(),
        file_name,
        format: ext.to_string(),
        bytes,
    })
}

/// 一键导出单曲歌词（`.lrc`）到「下载/RustMusic」目录
#[tauri::command]
pub async fn export_song_lyrics(
    app: AppHandle,
    state: State<'_, AppState>,
    target: Option<ExportSongTarget>,
) -> Result<ExportFileResult, String> {
    let dir = resolve_export_dir(&app, &state)?;
    let source = resolve_export_source(&state, &target.unwrap_or_default())?;
    export_lyrics_inner(&state, &source, &dir).await
}

/// 一键导出单曲 MP3（或音频原格式）到「下载/RustMusic」目录
#[tauri::command]
pub async fn export_song_audio(
    app: AppHandle,
    state: State<'_, AppState>,
    target: Option<ExportSongTarget>,
    prefer_mp3: Option<bool>,
) -> Result<ExportFileResult, String> {
    let dir = resolve_export_dir(&app, &state)?;
    let source = resolve_export_source(&state, &target.unwrap_or_default())?;
    export_audio_inner(&state, &source, &dir, prefer_mp3.unwrap_or(true)).await
}

/// 一键同时导出单曲 MP3 与同名 `.lrc` 歌词到「下载/RustMusic」目录
#[tauri::command]
pub async fn export_song_bundle(
    app: AppHandle,
    state: State<'_, AppState>,
    target: Option<ExportSongTarget>,
    prefer_mp3: Option<bool>,
) -> Result<ExportBundleResult, String> {
    let dir = resolve_export_dir(&app, &state)?;
    let source = resolve_export_source(&state, &target.unwrap_or_default())?;
    let (audio_res, lyrics_res) = tokio::join!(
        export_audio_inner(&state, &source, &dir, prefer_mp3.unwrap_or(true)),
        export_lyrics_inner(&state, &source, &dir),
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

/// 规范化 Windows Shell 路径：剥离 `\\?\` 扩展前缀并统一反斜杠，
/// 避免 `ILCreateFromPathW` 或 `explorer.exe` 拒绝带前缀或斜杠混用的路径。
fn normalize_windows_shell_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let stripped = if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{}", unc)
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        raw.into_owned()
    };
    stripped.replace('/', r"\")
}

/// 构造 `explorer.exe /select,"<path>"` 的原始命令行参数。
///
/// 不能用 `Command::arg(format!("/select,{}", p))`：当文件名含空格（如 `歌名 - 歌手.mp3`）时，
/// Rust 会把整段包成 `"/select,C:\..."`，`explorer.exe` 无法识别带前置引号的 `/select,`
/// 开关，会静默回退打开「文档」或空白目录。必须用 `raw_arg` 让 `/select,` 保持在引号外。
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn format_explorer_select_raw_arg(path: &Path) -> String {
    let normalized = normalize_windows_shell_path(path).replace('"', "");
    format!("/select,\"{}\"", normalized)
}

#[cfg(target_os = "windows")]
fn reveal_in_explorer_windows(primary: &Path, extras: &[PathBuf]) -> Result<(), String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::process::CommandExt;
    use windows::core::PCWSTR;
    use windows::Win32::System::Com::{
        CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    };
    use windows::Win32::UI::Shell::Common::ITEMIDLIST;
    use windows::Win32::UI::Shell::{
        ILCreateFromPathW, ILFindLastID, ILFree, SHOpenFolderAndSelectItems,
    };

    if primary.is_dir() {
        let dir_str = normalize_windows_shell_path(primary);
        std::process::Command::new("explorer")
            .arg(&dir_str)
            .spawn()
            .map_err(|e| format!("打开资源管理器失败：{}", e))?;
        return Ok(());
    }

    // 优先使用原生 Win32 Shell API `SHOpenFolderAndSelectItems`：
    // 不经过命令行解析，100% 兼容空格、分号、括号、逗号、中日韩字符，并支持同时高亮 MP3 + LRC。
    let shell_res: Result<(), String> = (|| {
        let parent = primary
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .ok_or_else(|| "无法解析导出目录".to_string())?;

        struct ComGuard(bool);
        impl Drop for ComGuard {
            fn drop(&mut self) {
                if self.0 {
                    unsafe { CoUninitialize() };
                }
            }
        }
        struct PidlGuard(*mut ITEMIDLIST);
        impl Drop for PidlGuard {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    unsafe { ILFree(Some(self.0 as *const ITEMIDLIST)) };
                }
            }
        }

        let hr = unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)
        };
        let _com = ComGuard(hr.is_ok());

        let to_wide = |p: &Path| -> Vec<u16> {
            let s = normalize_windows_shell_path(p);
            OsStr::new(&s).encode_wide().chain(Some(0)).collect()
        };

        let folder_wide = to_wide(parent);
        let folder_pidl = PidlGuard(unsafe { ILCreateFromPathW(PCWSTR(folder_wide.as_ptr())) });
        if folder_pidl.0.is_null() {
            return Err("无法解析导出目录的 Shell PIDL".to_string());
        }

        let mut owned_pidls: Vec<PidlGuard> = Vec::new();
        let mut child_pidls: Vec<*const ITEMIDLIST> = Vec::new();
        let mut push_item = |p: &Path| {
            let wide = to_wide(p);
            let pidl = unsafe { ILCreateFromPathW(PCWSTR(wide.as_ptr())) };
            if !pidl.is_null() {
                let child = unsafe { ILFindLastID(pidl as *const ITEMIDLIST) };
                if !child.is_null() {
                    child_pidls.push(child as *const ITEMIDLIST);
                    owned_pidls.push(PidlGuard(pidl));
                } else {
                    unsafe { ILFree(Some(pidl as *const ITEMIDLIST)) };
                }
            }
        };

        push_item(primary);
        for extra in extras {
            if extra.is_file() && extra.parent() == Some(parent) && extra != primary {
                push_item(extra);
            }
        }

        if child_pidls.is_empty() {
            return Err("无法解析导出文件的 Shell PIDL".to_string());
        }

        unsafe {
            SHOpenFolderAndSelectItems(
                folder_pidl.0 as *const ITEMIDLIST,
                Some(&child_pidls),
                0,
            )
        }
        .map_err(|e| format!("SHOpenFolderAndSelectItems 失败：{}", e))
    })();

    if shell_res.is_ok() {
        return Ok(());
    }

    // 兜底：使用 `raw_arg` 让 `/select,` 保持在引号之外
    let raw = format_explorer_select_raw_arg(primary);
    std::process::Command::new("explorer")
        .raw_arg(&raw)
        .spawn()
        .map_err(|e| format!("打开资源管理器失败：{}", e))?;
    Ok(())
}

/// 在系统文件管理器中打开并高亮定位刚导出的文件（Windows 下支持同时高亮多个同目录文件）
#[tauri::command]
pub async fn reveal_file_in_explorer(
    path: String,
    extra_paths: Option<Vec<String>>,
) -> Result<(), String> {
    let raw_target = PathBuf::from(&path);
    let target = if raw_target.exists() {
        raw_target
    } else if let Some(parent) = raw_target.parent().filter(|p| p.exists()) {
        parent.to_path_buf()
    } else {
        return Err("文件不存在或已被移动".to_string());
    };
    let extras: Vec<PathBuf> = extra_paths
        .unwrap_or_default()
        .into_iter()
        .map(PathBuf::from)
        .filter(|p| p.exists())
        .collect();

    #[cfg(target_os = "windows")]
    {
        // 在全新独立线程执行 COM STA + SHOpenFolderAndSelectItems：
        // 避免复用可能已初始化为 MTA 的 tokio 阻塞线程，且不阻塞主线程 UI。
        let (tx, rx) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            let res = reveal_in_explorer_windows(&target, &extras);
            let _ = tx.send(res);
        });
        rx.await
            .map_err(|_| "打开资源管理器线程异常退出".to_string())?
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = extras;
        let open_path = if target.is_file() {
            target.parent().unwrap_or(&target)
        } else {
            target.as_path()
        };
        let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
        std::process::Command::new(opener)
            .arg(open_path.as_os_str())
            .spawn()
            .map_err(|e| format!("打开目录失败：{}", e))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_export_stem_strips_illegal_chars_and_reserved_names() {
        assert_eq!(
            sanitize_export_stem("secret base ~君がくれたもの~", "SILENT SIREN", "fb"),
            "secret base ~君がくれたもの~ - SILENT SIREN"
        );
        assert_eq!(
            sanitize_export_stem("A/B:C*D?\"<E>|F\\", "Artist...", "fb"),
            "A B C D E F - Artist"
        );
        assert_eq!(sanitize_export_stem("CON", "", "fb"), "_CON");
        assert_eq!(sanitize_export_stem("   ", "  ", "track_1"), "track_1");
    }

    #[test]
    fn detect_audio_ext_identifies_containers_by_magic_bytes() {
        let dir = std::env::temp_dir().join(format!("rm_magic_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);

        let mp3 = dir.join("a.bin");
        std::fs::write(&mp3, b"ID3\x03\x00\x00\x00\x00\x00\x00").unwrap();
        assert_eq!(detect_audio_ext(&mp3), "mp3");

        let flac = dir.join("b.bin");
        std::fs::write(&flac, b"fLaC\x00\x00\x00\x22").unwrap();
        assert_eq!(detect_audio_ext(&flac), "flac");

        let m4a = dir.join("c.bin");
        std::fs::write(&m4a, b"\x00\x00\x00\x20ftypM4A ").unwrap();
        assert_eq!(detect_audio_ext(&m4a), "m4a");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shift_lrc_timestamps_applies_offset_and_clamps_to_zero() {
        let sample = "[ti:测试]\n[00:01.00]第一行\n[01:02.50]第二行\n";
        assert_eq!(shift_lrc_timestamps(sample, 0), sample);
        assert_eq!(
            shift_lrc_timestamps(sample, 1500),
            "[ti:测试]\n[00:02.50]第一行\n[01:04.00]第二行\n"
        );
        assert_eq!(
            shift_lrc_timestamps(sample, -5000),
            "[ti:测试]\n[00:00.00]第一行\n[00:57.50]第二行\n"
        );
    }

    #[test]
    fn windows_shell_path_normalization_and_select_arg_keep_switch_unquoted() {
        let p = PathBuf::from(
            r"\\?\C:\Users\kexin\Downloads\RustMusic\world.execute(me); - Mili.mp3",
        );
        assert_eq!(
            normalize_windows_shell_path(&p),
            r"C:\Users\kexin\Downloads\RustMusic\world.execute(me); - Mili.mp3"
        );
        // `/select,` 必须在引号之外，否则 Windows explorer.exe 会解析失败并打开错误目录
        assert_eq!(
            format_explorer_select_raw_arg(&p),
            r#"/select,"C:\Users\kexin\Downloads\RustMusic\world.execute(me); - Mili.mp3""#
        );
        let unc = PathBuf::from(r"\\?\UNC\server\share/music/a, b.mp3");
        assert_eq!(
            normalize_windows_shell_path(&unc),
            r"\\server\share\music\a, b.mp3"
        );
    }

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
