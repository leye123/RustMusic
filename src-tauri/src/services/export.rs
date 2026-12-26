//! 歌曲歌词（`.lrc`）与音频（MP3 / 原容器）导出服务，以及系统文件管理器原生高亮定位。
//!
//! 从 `commands/media.rs` 下沉至服务层，使 Tauri IPC 命令层保持纯参数转发薄封装。

use std::path::{Path, PathBuf};

use tauri::AppHandle;
use tauri::Manager;

use crate::database::repositories::{lyric_offset_repo, song_repo, sync_repo};
use crate::state::AppState;

/// 歌词负缓存（"上次没拿到歌词"）的有效期：24 小时
pub const LYRICS_MISS_TTL_SECS: u64 = 24 * 60 * 60;

pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 负缓存是否仍在有效期内（文件不存在或内容无法解析时一律视为已过期，允许重试）
pub fn negative_cache_is_fresh(path: &Path, ttl_secs: u64) -> bool {
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    let Ok(stamp) = text.trim().parse::<u64>() else {
        return false;
    };
    now_secs().saturating_sub(stamp) < ttl_secs
}

/// 读取或在线拉取单首云端曲目的原始 LRC 文本（命中缓存零请求；成功写入缓存，失败写 24h 负缓存）。
pub async fn fetch_or_load_remote_lrc_text(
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
    if let Ok(text) = std::fs::read_to_string(&file) {
        if !text.trim().is_empty() {
            return Some(text);
        }
    }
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
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::remove_file(&file);
            let _ = std::fs::write(&miss, now_secs().to_string());
            None
        }
    }
}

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

pub enum ExportSource {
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
    pub fn stem(&self) -> String {
        match self {
            ExportSource::Local {
                song_id,
                title,
                artist,
                ..
            } => sanitize_export_stem(title, artist, &format!("track_{}", song_id)),
            ExportSource::Remote { track, .. } => sanitize_export_stem(
                &track.title,
                &track.artist,
                &format!("track_{}", track.remote_id),
            ),
        }
    }

    pub fn song_id_for_offset(&self) -> Option<i64> {
        match self {
            ExportSource::Local { song_id, .. } => Some(*song_id),
            ExportSource::Remote { song_id, track } => {
                song_id.or_else(|| if track.id > 0 { Some(-1_000_000 - track.id) } else { None })
            }
        }
    }
}

/// 生成安全合规的 Windows / 跨平台导出文件名主干：`歌名 - 歌手`
pub fn sanitize_export_stem(title: &str, artist: &str, fallback: &str) -> String {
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
    let trimmed = cleaned.trim_matches([' ', '.']);
    let mut out: String = trimmed.chars().take(120).collect();
    out = out.trim_end_matches([' ', '.']).to_string();
    if out.is_empty() {
        out = fallback.to_string();
    }
    let upper = out.to_ascii_uppercase();
    let is_reserved = matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    if is_reserved {
        format!("_{}", out)
    } else {
        out
    }
}

/// 通过文件魔数识别真实音频容器扩展名，避免把 FLAC/M4A 误标成 .mp3
pub fn detect_audio_ext(path: &Path) -> &'static str {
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
pub fn shift_lrc_timestamps(raw: &str, offset_ms: i64) -> String {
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

pub fn resolve_export_dir(app: &AppHandle, state: &AppState) -> Result<PathBuf, String> {
    let base = app
        .path()
        .download_dir()
        .unwrap_or_else(|_| state.data_dir.clone());
    let dir = base.join("RustMusic");
    std::fs::create_dir_all(&dir).map_err(|e| format!("无法创建导出目录：{}", e))?;
    Ok(dir)
}

pub fn resolve_export_source(
    state: &AppState,
    target: &ExportSongTarget,
) -> Result<ExportSource, String> {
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

pub async fn export_lyrics_inner(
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

pub async fn export_audio_inner(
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

/// 规范化 Windows Shell 路径：剥离 `\\?\` 扩展前缀并统一反斜杠，
/// 避免 `ILCreateFromPathW` 或 `explorer.exe` 拒绝带前缀或斜杠混用的路径。
pub fn normalize_windows_shell_path(path: &Path) -> String {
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
pub fn format_explorer_select_raw_arg(path: &Path) -> String {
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
                    child_pidls.push(child);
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

    let raw = format_explorer_select_raw_arg(primary);
    std::process::Command::new("explorer")
        .raw_arg(&raw)
        .spawn()
        .map_err(|e| format!("打开资源管理器失败：{}", e))?;
    Ok(())
}

/// 在系统文件管理器中打开并高亮定位文件（Windows 下在独立 STA 线程调用 `SHOpenFolderAndSelectItems`）
pub async fn reveal_in_explorer(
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
        let dir = std::env::temp_dir().join("rm_lyrics_miss_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let miss = dir.join("x.lrc.miss");

        assert!(!negative_cache_is_fresh(&miss, 60));

        std::fs::write(&miss, now_secs().to_string()).unwrap();
        assert!(negative_cache_is_fresh(&miss, 60));

        std::fs::write(&miss, now_secs().saturating_sub(7_200).to_string()).unwrap();
        assert!(!negative_cache_is_fresh(&miss, 60));

        std::fs::write(&miss, "not-a-number").unwrap();
        assert!(!negative_cache_is_fresh(&miss, 60));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
