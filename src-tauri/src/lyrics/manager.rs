//! 统一歌词管理服务（编排文件发现、云端多轨道获取、用户绑定、翻译关联、手动编辑与本地检索）。
//!
//! 职责清晰解耦：
//! - 解析器（`lrc` / `ttml` / `yrc`）只负责文本 → `Lyrics`；
//! - 绑定仓储（`lyric_binding_repo`）只负责 SQLite 读写；
//! - 本模块按确定优先级装配最终 `Lyrics`，并确保用户绑定与手动编辑翻译绝不被在线同步覆盖。

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::database::repositories::{
    directory_repo, lyric_binding_repo, song_repo, sync_repo,
};
use crate::database::repositories::lyric_binding_repo::LyricBinding;
use crate::domain::RemoteTrack;
use crate::lyrics::bilingual::{
    apply_manual_translations, merge_translation_track, DEFAULT_ALIGN_TOLERANCE_MS,
};
use crate::lyrics::finder::{compute_remote_key, compute_song_key, load_lyrics};
use crate::lyrics::model::{LyricFormat, LyricSource, Lyrics};
use crate::lyrics::parser::parse_auto;
use crate::providers::netease::cloud::NeteaseLyricBundle;
use crate::state::AppState;

const LYRICS_MISS_TTL_SECS: u64 = 24 * 60 * 60;
/// 允许直接通过本地路径导入的最大歌词文件体积（2 MiB），防止误传超大二进制文件撑爆内存
const MAX_IMPORT_LYRIC_BYTES: u64 = 2 * 1024 * 1024;
const ALLOWED_LYRIC_EXTS: &[&str] = &["lrc", "elrc", "ttml", "xml", "yrc", "krc", "txt"];

/// 解析 `lyric_bindings` 中记录的歌词/翻译路径：
/// - 若绑定文件位于 `imported_lyrics/` 托管子目录下（含历史绝对路径或相对路径），优先重定向到当前
///   `data_dir/imported_lyrics/<文件名>`，确保用户执行「数据目录迁移」并删除旧目录后自定义歌词依然无缝可用；
/// - 若为用户外部磁盘上的独立歌词文件，则保持原路径读取。
pub fn resolve_managed_lyric_path(data_dir: &Path, stored_path: &str) -> PathBuf {
    let raw = Path::new(stored_path);
    if !raw.is_absolute() {
        return data_dir.join(raw);
    }
    let in_managed_subdir = raw
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .map(|n| n.eq_ignore_ascii_case("imported_lyrics"))
        .unwrap_or(false);
    if in_managed_subdir {
        if let Some(fname) = raw.file_name() {
            let candidate = data_dir.join("imported_lyrics").join(fname);
            if candidate.is_file() || !raw.is_file() {
                return candidate;
            }
        }
    }
    raw.to_path_buf()
}

/// 校验用户通过路径直接导入的歌词文件合法性（扩展名白名单 + 体积上限）
fn read_validated_lyric_file(path: &Path, label: &str) -> Result<(String, Option<String>), String> {
    if !path.is_file() {
        return Err(format!("指定的{}不存在", label));
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    let allowed = ext
        .as_deref()
        .map(|e| ALLOWED_LYRIC_EXTS.contains(&e))
        .unwrap_or(false);
    if !allowed {
        return Err(format!(
            "不支持的{}格式（仅支持 .lrc / .elrc / .ttml / .xml / .yrc / .krc / .txt）",
            label
        ));
    }
    let len = std::fs::metadata(path)
        .map_err(|e| format!("无法读取{}信息：{}", label, e))?
        .len();
    if len > MAX_IMPORT_LYRIC_BYTES {
        return Err(format!("{}体积过大（上限 2 MB）", label));
    }
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("读取{}失败（请确认为 UTF-8 文本）：{}", label, e))?;
    Ok((text, ext))
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn negative_cache_is_fresh(path: &Path, ttl_secs: u64) -> bool {
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    let Ok(stamp) = text.trim().parse::<u64>() else {
        return false;
    };
    now_secs().saturating_sub(stamp) < ttl_secs
}

/// 统一歌曲定位信息（既用于精准计算 `song_key`，也用于云端拉取和元数据记录）
pub struct ResolvedSongRef {
    pub song_id: i64,
    pub song_key: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration: u32,
    pub local_path: Option<PathBuf>,
    pub remote_track: Option<RemoteTrack>,
}

/// 解析 song_id（本地正数 / 已物化云曲目正数 / 合成负数）为统一歌曲定位
pub fn resolve_song_ref(state: &AppState, song_id: i64) -> Result<Option<ResolvedSongRef>, String> {
    if song_id >= 0 {
        let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
        let Some(song) = song_repo::get_by_ids(&conn, &[song_id])
            .map_err(|e| e.to_string())?
            .into_iter()
            .next()
        else {
            return Ok(None);
        };
        let song_key = compute_song_key(&song);
        if let Some(local) = song.local_path {
            return Ok(Some(ResolvedSongRef {
                song_id,
                song_key,
                title: song.title,
                artist: song.artist,
                album: song.album,
                duration: song.duration,
                local_path: Some(PathBuf::from(local)),
                remote_track: None,
            }));
        }
        let remote_track = match (song.provider_id.as_deref(), song.remote_id.as_deref()) {
            (Some(pid), Some(rid)) => sync_repo::find_remote_track(&conn, pid, rid)
                .map_err(|e| e.to_string())?,
            _ => None,
        };
        return Ok(Some(ResolvedSongRef {
            song_id,
            song_key,
            title: song.title,
            artist: song.artist,
            album: song.album,
            duration: song.duration,
            local_path: None,
            remote_track,
        }));
    }

    let row_id = -1_000_000 - song_id;
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    let Some(track) = sync_repo::find_remote_track_by_row_id(&conn, row_id)
        .map_err(|e| e.to_string())?
    else {
        return Ok(None);
    };
    let song_key = compute_remote_key(&track.provider_id, &track.remote_id);
    Ok(Some(ResolvedSongRef {
        song_id,
        song_key,
        title: track.title.clone(),
        artist: track.artist.clone(),
        album: track.album.clone(),
        duration: track.duration,
        local_path: None,
        remote_track: Some(track),
    }))
}

/// 加载指定歌曲的完整统一歌词（含逐字、双语、用户绑定与手动翻译覆盖）
pub async fn load_song_lyrics(state: &AppState, song_id: i64) -> Result<Lyrics, String> {
    let Some(song_ref) = resolve_song_ref(state, song_id)? else {
        return Ok(Lyrics::empty());
    };

    let (binding, manual_rows) = {
        let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
        let b = lyric_binding_repo::get_binding(&conn, &song_ref.song_key)
            .map_err(|e| e.to_string())?;
        let m = lyric_binding_repo::list_manual_translations(&conn, &song_ref.song_key)
            .map_err(|e| e.to_string())?;
        (b, m)
    };

    // 1) 优先读取用户显式绑定的主歌词文件（支持数据目录迁移后的 imported_lyrics 自愈定位）
    let mut lyrics = if let Some(ref path_str) = binding.as_ref().and_then(|b| b.lyric_path.clone()) {
        let p = resolve_managed_lyric_path(&state.data_dir, path_str);
        match std::fs::read_to_string(&p) {
            Ok(text) => {
                let ext = p.extension().and_then(|e| e.to_str());
                match parse_auto(&text, ext) {
                    Ok(mut parsed) => {
                        parsed.source = LyricSource::UserImported;
                        parsed.source_path = Some(p.to_string_lossy().into_owned());
                        parsed
                    }
                    Err(err) => {
                        let mut empty = Lyrics::empty();
                        empty.warnings.push(format!("已绑定歌词解析失败（{}），已回退默认源", err));
                        empty
                    }
                }
            }
            Err(_) => {
                let mut empty = Lyrics::empty();
                empty.warnings.push("已绑定的歌词文件不存在或无法读取，已回退默认源".to_string());
                empty
            }
        }
    } else {
        Lyrics::empty()
    };

    // 2) 若无有效用户绑定，则按歌曲来源加载（平台优先获取逐字/双语并落盘到本地缓存，再回退本地文件/内嵌标签）
    if lyrics.is_empty() {
        let prev_warnings = std::mem::take(&mut lyrics.warnings);
        if let Some(ref local_path) = song_ref.local_path {
            lyrics = load_local_with_platform_first(state, &song_ref, local_path, false).await;
        } else if let Some(ref track) = song_ref.remote_track {
            lyrics = load_remote_lyrics(state, track, false).await;
        }
        if !prev_warnings.is_empty() {
            let mut merged = prev_warnings;
            merged.extend(lyrics.warnings);
            lyrics.warnings = merged;
        }
    }

    // 3) 若用户单独绑定了外部翻译文件，合并对齐到主歌词上
    if let Some(ref tr_path_str) = binding.as_ref().and_then(|b| b.translation_path.clone()) {
        let tr_path = resolve_managed_lyric_path(&state.data_dir, tr_path_str);
        let lang = binding
            .as_ref()
            .and_then(|b| b.translation_lang.clone())
            .unwrap_or_else(|| "zh".to_string());
        match std::fs::read_to_string(&tr_path) {
            Ok(tr_text) => {
                let ext = tr_path.extension().and_then(|e| e.to_str());
                match parse_auto(&tr_text, ext) {
                    Ok(tr_lyrics) => {
                        merge_translation_track(
                            &mut lyrics,
                            &tr_lyrics,
                            &lang,
                            "user:translationFile",
                            true,
                            DEFAULT_ALIGN_TOLERANCE_MS,
                        );
                        lyrics.translation_path = Some(tr_path.to_string_lossy().into_owned());
                    }
                    Err(e) => {
                        lyrics
                            .warnings
                            .push(format!("已关联的翻译文件解析失败：{}", e));
                    }
                }
            }
            Err(_) => {
                lyrics
                    .warnings
                    .push("已关联的翻译文件不存在或无法读取".to_string());
            }
        }
    }

    // 4) 叠加用户手动编辑的翻译（最高优先级，永不被在线/本地源覆盖）
    if !manual_rows.is_empty() && !lyrics.is_empty() {
        let edits: Vec<(usize, u64, String, String)> = manual_rows
            .into_iter()
            .map(|r| (r.line_index, r.time_ms, r.lang, r.text))
            .collect();
        apply_manual_translations(&mut lyrics, &edits);
    }

    lyrics.finalize();
    Ok(lyrics)
}

/// 歌词丰富度评分：同时具备逐字 + 双语 > 逐字 > 双语 > 普通行级 > 空
fn lyric_richness_score(l: &Lyrics) -> u8 {
    if l.is_empty() {
        return 0;
    }
    let mut s = 1u8;
    if l.has_translation {
        s += 2;
    }
    if l.has_word_timing {
        s += 3;
    }
    s
}

/// 为本地歌曲执行「先查平台逐字/双语，存在则下载保存到本地」策略，同时完整保留本地回退：
/// 1. 若本地同名文件已同时具备逐字 + 双语，直接本地加载；
/// 2. 否则先看已下载到本地的平台富歌词缓存（`remote_lyrics/local_<hash>.*`），命中则零联网秒开；
/// 3. 未命中且未在负缓存期内时，依次向酷狗 KRC 与网易云 `/api/song/lyric/v1` 查询逐字/双语歌词，
///    只要平台存在比本地更完整的逐字或双语歌词，就立即落盘保存到本地并返回；
/// 4. 平台不可用或无更优歌词时，无损回退本地 `.lrc` / 音频内嵌标签。
async fn load_local_with_platform_first(
    state: &AppState,
    song_ref: &ResolvedSongRef,
    local_path: &Path,
    force_refresh: bool,
) -> Lyrics {
    let local_lyrics = load_lyrics(local_path);
    if !force_refresh && local_lyrics.has_word_timing && local_lyrics.has_translation {
        return local_lyrics;
    }

    let dir = state.data_dir.join("remote_lyrics");
    use md5::{Digest, Md5};
    let stem = format!("local_{}", &hex::encode(Md5::digest(song_ref.song_key.as_bytes()))[..16]);
    let krc_cache = dir.join(format!("{}.krc.txt", stem));
    let ne_cache = dir.join(format!("{}.bundle.json", stem));
    let miss_file = dir.join(format!("{}.platform.miss", stem));

    // 先读已落盘到本地的平台逐字/双语缓存
    if !force_refresh {
        if let Ok(text) = std::fs::read_to_string(&krc_cache) {
            if let Ok(mut parsed) = crate::lyrics::krc::parse_krc_text(&text) {
                parsed.source = LyricSource::RemoteKugou;
                parsed.source_path = Some(krc_cache.to_string_lossy().into_owned());
                parsed.finalize();
                if lyric_richness_score(&parsed) >= lyric_richness_score(&local_lyrics) {
                    return parsed;
                }
            }
        }
        if let Ok(json) = std::fs::read_to_string(&ne_cache) {
            if let Ok(bundle) = serde_json::from_str::<NeteaseLyricBundle>(&json) {
                let parsed = assemble_netease_bundle(&bundle, Some(ne_cache.to_string_lossy().into_owned()));
                if lyric_richness_score(&parsed) >= lyric_richness_score(&local_lyrics) {
                    return parsed;
                }
            }
        }
        if negative_cache_is_fresh(&miss_file, LYRICS_MISS_TTL_SECS) {
            return local_lyrics;
        }
    }

    // 平台优先获取：1) 酷狗 KRC（无需登录，支持逐字 + 内嵌中文翻译与罗马音）
    let mut best_platform: Option<Lyrics> = None;
    if let Ok(krc_text) = state
        .providers
        .kugou_community_auth()
        .search_krc_by_keyword(&song_ref.title, &song_ref.artist, song_ref.duration)
        .await
    {
        if let Ok(mut parsed) = crate::lyrics::krc::parse_krc_text(&krc_text) {
            parsed.source = LyricSource::RemoteKugou;
            parsed.finalize();
            if lyric_richness_score(&parsed) > lyric_richness_score(&local_lyrics) {
                let _ = std::fs::create_dir_all(&dir);
                let _ = std::fs::write(&krc_cache, &krc_text);
                let _ = std::fs::remove_file(&miss_file);
                parsed.source_path = Some(krc_cache.to_string_lossy().into_owned());
                best_platform = Some(parsed);
            }
        }
    }

    // 2) 若酷狗未拿到同时带逐字+翻译的结果，再尝试网易云 `/api/song/lyric/v1`（YRC + YTLRC + TLYRIC）
    let need_netease = best_platform
        .as_ref()
        .map(|l| !(l.has_word_timing && l.has_translation))
        .unwrap_or(true);
    if need_netease {
        if let Some(ne_id) = state
            .providers
            .netease_auth()
            .find_song_id_for_lyrics(&song_ref.title, &song_ref.artist, song_ref.duration)
            .await
        {
            if let Ok(bundle) = state.providers.netease_auth().fetch_lyric_bundle(&ne_id).await {
                if !bundle.is_empty() {
                    let parsed = assemble_netease_bundle(&bundle, Some(ne_cache.to_string_lossy().into_owned()));
                    let cur_score = best_platform
                        .as_ref()
                        .map(lyric_richness_score)
                        .unwrap_or_else(|| lyric_richness_score(&local_lyrics));
                    if lyric_richness_score(&parsed) > cur_score {
                        let _ = std::fs::create_dir_all(&dir);
                        if let Ok(json) = serde_json::to_string(&bundle) {
                            let _ = std::fs::write(&ne_cache, json);
                        }
                        let _ = std::fs::remove_file(&miss_file);
                        best_platform = Some(parsed);
                    }
                }
            }
        }
    }

    if let Some(found) = best_platform {
        return found;
    }

    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(&miss_file, now_secs().to_string());
    local_lyrics
}

/// 主动从平台重新拉取当前歌曲的逐字/双语歌词并保存到本地（忽略旧负缓存；可选顺带写入音频同目录）
pub async fn refresh_platform_lyrics_for_song(
    state: &AppState,
    song_id: i64,
    save_next_to_audio: bool,
) -> Result<Lyrics, String> {
    let song_ref = resolve_song_ref(state, song_id)?
        .ok_or_else(|| "未找到该歌曲记录".to_string())?;

    let mut fresh = if let Some(ref local_path) = song_ref.local_path {
        load_local_with_platform_first(state, &song_ref, local_path, true).await
    } else if let Some(ref track) = song_ref.remote_track {
        load_remote_lyrics(state, track, true).await
    } else {
        Lyrics::empty()
    };

    // 若用户要求把本地歌曲拉取到的逐字/双语文件直接保存到音频同目录（如 `歌名.krc` / `歌名.yrc`）
    if save_next_to_audio && !fresh.is_empty() {
        if let (Some(ref local_audio), Some(ref src_path)) = (&song_ref.local_path, &fresh.source_path) {
            if let (Some(parent), Some(stem)) = (
                local_audio.parent(),
                local_audio.file_stem().and_then(|s| s.to_str()),
            ) {
                let src = Path::new(src_path);
                if src.is_file() {
                    if fresh.format == LyricFormat::Krc {
                        let dest = parent.join(format!("{}.krc", stem));
                        if std::fs::copy(src, &dest).is_ok() {
                            fresh.source_path = Some(dest.to_string_lossy().into_owned());
                        }
                    } else if fresh.format == LyricFormat::Yrc {
                        if let Ok(json) = std::fs::read_to_string(src) {
                            if let Ok(bundle) = serde_json::from_str::<NeteaseLyricBundle>(&json) {
                                if let Some(ref yrc) = bundle.yrc {
                                    let dest = parent.join(format!("{}.yrc", stem));
                                    if std::fs::write(&dest, yrc.as_bytes()).is_ok() {
                                        fresh.source_path = Some(dest.to_string_lossy().into_owned());
                                    }
                                }
                                if let Some(tr) = bundle.ytlrc.as_deref().or(bundle.tlyric.as_deref()) {
                                    let tr_dest = parent.join(format!("{}.zh.lrc", stem));
                                    let _ = std::fs::write(&tr_dest, tr.as_bytes());
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // 重新叠加用户手动翻译
    let manual_rows = {
        let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
        lyric_binding_repo::list_manual_translations(&conn, &song_ref.song_key)
            .map_err(|e| e.to_string())?
    };
    if !manual_rows.is_empty() && !fresh.is_empty() {
        let edits: Vec<(usize, u64, String, String)> = manual_rows
            .into_iter()
            .map(|r| (r.line_index, r.time_ms, r.lang, r.text))
            .collect();
        apply_manual_translations(&mut fresh, &edits);
    }

    fresh.finalize();
    Ok(fresh)
}

/// 加载云端曲目的多轨道歌词（平台优先获取逐字+双语并保存到本地，再回退旧缓存）
async fn load_remote_lyrics(state: &AppState, track: &RemoteTrack, force_refresh: bool) -> Lyrics {
    let dir = state.data_dir.join("remote_lyrics");
    let raw_stem = crate::providers::kugou::playback::sanitize_cache_name(&track.remote_id);

    if track.provider_id == "netease" {
        let bundle_file = dir.join(format!("ne_{}.bundle.json", raw_stem));
        let legacy_lrc = dir.join(format!("ne_{}.lrc", raw_stem));
        let miss = dir.join(format!("ne_{}.lrc.miss", raw_stem));

        let cached_bundle = if force_refresh {
            None
        } else {
            std::fs::read_to_string(&bundle_file)
                .ok()
                .and_then(|s| serde_json::from_str::<NeteaseLyricBundle>(&s).ok())
                .filter(|b| !b.is_empty() && b.schema_version >= 2)
        };

        let bundle = if let Some(b) = cached_bundle {
            Some(b)
        } else if force_refresh || !negative_cache_is_fresh(&miss, LYRICS_MISS_TTL_SECS) {
            match state
                .providers
                .netease_auth()
                .fetch_lyric_bundle(&track.remote_id)
                .await
            {
                Ok(b) if !b.is_empty() => {
                    let _ = std::fs::create_dir_all(&dir);
                    if let Ok(json) = serde_json::to_string(&b) {
                        let _ = std::fs::write(&bundle_file, json);
                    }
                    // 同步写一份标准 .lrc 缓存，保持一键导出 LRC 的 100% 兼容性
                    if let Some(ref lrc) = b.lrc {
                        let _ = std::fs::write(&legacy_lrc, lrc);
                    }
                    let _ = std::fs::remove_file(&miss);
                    Some(b)
                }
                _ => {
                    // 网络异常时若存在旧版单文件 .lrc 或 v1 bundle 仍降级复用，不丢已有歌词
                    std::fs::read_to_string(&bundle_file)
                        .ok()
                        .and_then(|s| serde_json::from_str::<NeteaseLyricBundle>(&s).ok())
                        .filter(|b| !b.is_empty())
                        .or_else(|| {
                            std::fs::read_to_string(&legacy_lrc)
                                .ok()
                                .filter(|t| !t.trim().is_empty())
                                .map(|text| NeteaseLyricBundle {
                                    lrc: Some(text),
                                    ..Default::default()
                                })
                        })
                        .or_else(|| {
                            let _ = std::fs::create_dir_all(&dir);
                            let _ = std::fs::write(&miss, now_secs().to_string());
                            None
                        })
                }
            }
        } else if let Ok(text) = std::fs::read_to_string(&legacy_lrc) {
            if !text.trim().is_empty() {
                Some(NeteaseLyricBundle {
                    lrc: Some(text),
                    ..Default::default()
                })
            } else {
                None
            }
        } else {
            None
        };

        return match bundle {
            Some(b) => assemble_netease_bundle(&b, Some(bundle_file.to_string_lossy().into_owned())),
            None => Lyrics::empty(),
        };
    }

    // 酷狗云端歌词：优先从平台拉取 KRC（逐字 + 内嵌中文翻译与罗马音）并保存到本地 `<hash>.krc.txt`
    let krc_file = dir.join(format!("{}.krc.txt", raw_stem));
    let krc_miss = dir.join(format!("{}.krc.miss", raw_stem));
    let lrc_file = dir.join(format!("{}.lrc", raw_stem));
    let miss = dir.join(format!("{}.lrc.miss", raw_stem));

    let keyword = if track.artist.trim().is_empty() {
        track.title.clone()
    } else {
        format!("{} - {}", track.artist, track.title)
    };

    // 1) 优先读取已落盘的本地 KRC 缓存
    if !force_refresh {
        if let Ok(krc_text) = std::fs::read_to_string(&krc_file) {
            if let Ok(mut parsed) = crate::lyrics::krc::parse_krc_text(&krc_text) {
                parsed.source = LyricSource::RemoteKugou;
                parsed.source_path = Some(krc_file.to_string_lossy().into_owned());
                parsed.finalize();
                return parsed;
            }
        }
    }

    // 2) 未缓存 KRC 时先向酷狗平台请求逐字 + 双语 KRC，存在即落盘到本地
    if force_refresh || !negative_cache_is_fresh(&krc_miss, LYRICS_MISS_TTL_SECS) {
        let auth = state.providers.kugou_community_auth();
        match auth
            .fetch_krc_lyrics(
                &track.remote_id,
                track.album_audio_id.unwrap_or(0),
                track.duration,
                &keyword,
            )
            .await
        {
            Ok(krc_text) if !krc_text.trim().is_empty() => {
                if let Ok(mut parsed) = crate::lyrics::krc::parse_krc_text(&krc_text) {
                    let _ = std::fs::create_dir_all(&dir);
                    let _ = std::fs::write(&krc_file, &krc_text);
                    let _ = std::fs::remove_file(&krc_miss);
                    let _ = std::fs::remove_file(&miss);
                    parsed.source = LyricSource::RemoteKugou;
                    parsed.source_path = Some(krc_file.to_string_lossy().into_owned());
                    parsed.finalize();
                    return parsed;
                }
            }
            _ => {
                let _ = std::fs::create_dir_all(&dir);
                let _ = std::fs::write(&krc_miss, now_secs().to_string());
            }
        }
    }

    // 3) KRC 不可用时平滑回退到传统 LRC 缓存/拉取
    let raw_text = if !force_refresh {
        std::fs::read_to_string(&lrc_file)
            .ok()
            .filter(|t| !t.trim().is_empty())
    } else {
        None
    };

    let raw_text = match raw_text {
        Some(t) => Some(t),
        None if !force_refresh && negative_cache_is_fresh(&miss, LYRICS_MISS_TTL_SECS) => None,
        None => {
            let auth = state.providers.kugou_community_auth();
            match auth
                .fetch_lyrics(
                    &track.remote_id,
                    track.album_audio_id.unwrap_or(0),
                    track.duration,
                    &keyword,
                )
                .await
            {
                Ok(lrc) if !lrc.trim().is_empty() => {
                    let _ = std::fs::create_dir_all(&dir);
                    let _ = std::fs::write(&lrc_file, &lrc);
                    let _ = std::fs::remove_file(&miss);
                    Some(lrc)
                }
                _ => {
                    let _ = std::fs::create_dir_all(&dir);
                    let _ = std::fs::remove_file(&lrc_file);
                    let _ = std::fs::write(&miss, now_secs().to_string());
                    None
                }
            }
        }
    };

    match raw_text {
        Some(text) => {
            let mut parsed = crate::lyrics::lrc::parse(&text);
            parsed.source = LyricSource::RemoteKugou;
            parsed.source_path = Some(lrc_file.to_string_lossy().into_owned());
            parsed.finalize();
            parsed
        }
        None => Lyrics::empty(),
    }
}

/// 将网易云多轨道包装配为统一 [`Lyrics`]（优先 YRC 逐字，降级标准 LRC，自动合并中文翻译与罗马音）
pub fn assemble_netease_bundle(bundle: &NeteaseLyricBundle, source_path: Option<String>) -> Lyrics {
    let mut primary = if let Some(ref yrc_text) = bundle.yrc {
        match crate::lyrics::yrc::parse_netease_yrc(yrc_text) {
            Ok(parsed) if !parsed.is_empty() => parsed,
            _ => bundle
                .lrc
                .as_deref()
                .map(crate::lyrics::lrc::parse)
                .unwrap_or_else(Lyrics::empty),
        }
    } else if let Some(ref lrc_text) = bundle.lrc {
        crate::lyrics::lrc::parse(lrc_text)
    } else {
        Lyrics::empty()
    };

    if primary.is_empty() {
        return primary;
    }

    primary.source = LyricSource::RemoteNetease;
    primary.source_path = source_path;

    // 翻译轨道：逐字 YRC 优先对齐 `ytlrc`，否则对齐 `tlyric`
    let trans_raw = if primary.format == LyricFormat::Yrc {
        bundle.ytlrc.as_deref().or(bundle.tlyric.as_deref())
    } else {
        bundle.tlyric.as_deref().or(bundle.ytlrc.as_deref())
    };
    if let Some(tr_text) = trans_raw {
        let tr_parsed = crate::lyrics::lrc::parse(tr_text);
        merge_translation_track(
            &mut primary,
            &tr_parsed,
            "zh",
            "netease:tlyric",
            true,
            DEFAULT_ALIGN_TOLERANCE_MS,
        );
    }

    // 罗马音轨道：逐字 YRC 优先对齐 `yromalrc`，否则对齐 `romalrc`
    let roma_raw = if primary.format == LyricFormat::Yrc {
        bundle.yromalrc.as_deref().or(bundle.romalrc.as_deref())
    } else {
        bundle.romalrc.as_deref().or(bundle.yromalrc.as_deref())
    };
    if let Some(roma_text) = roma_raw {
        let roma_parsed = crate::lyrics::lrc::parse(roma_text);
        let set_primary = !primary.has_translation;
        merge_translation_track(
            &mut primary,
            &roma_parsed,
            "romaji",
            "netease:romalrc",
            set_primary,
            DEFAULT_ALIGN_TOLERANCE_MS,
        );
    }

    primary.finalize();
    primary
}

/// 持久化导入的文本内容到 `<data_dir>/imported_lyrics/`，返回落盘路径
fn persist_imported_file(
    data_dir: &Path,
    song_key: &str,
    role: &str,
    file_name: &str,
    content: &str,
) -> Result<PathBuf, String> {
    let dir = data_dir.join("imported_lyrics");
    std::fs::create_dir_all(&dir).map_err(|e| format!("无法创建歌词导入目录：{}", e))?;
    let ext = Path::new(file_name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .filter(|e| matches!(e.as_str(), "lrc" | "elrc" | "ttml" | "xml" | "yrc" | "krc" | "txt"))
        .unwrap_or_else(|| "lrc".to_string());
    // 用确定性哈希避免路径超长或特殊字符冲突
    use md5::{Digest, Md5};
    let hash = hex::encode(Md5::digest(song_key.as_bytes()));
    let dest = dir.join(format!("{}_{}.{}", &hash[..16], role, ext));
    std::fs::write(&dest, content.as_bytes())
        .map_err(|e| format!("保存导入歌词失败：{}", e))?;
    Ok(dest)
}

/// 为指定歌曲导入主歌词（支持直接传本地路径，或由前端文件选择器读取文本后上传）
pub async fn import_lyric_for_song(
    state: &AppState,
    song_id: i64,
    file_path: Option<String>,
    file_name: Option<String>,
    content: Option<String>,
) -> Result<Lyrics, String> {
    let song_ref = resolve_song_ref(state, song_id)?
        .ok_or_else(|| "未找到该歌曲记录".to_string())?;

    let (resolved_path, text, ext_hint) = if let Some(raw_text) = content {
        let fname = file_name.unwrap_or_else(|| "imported.lrc".to_string());
        let ext = Path::new(&fname)
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_string);
        // 先校验再落盘，避免坏文件污染绑定
        parse_auto(&raw_text, ext.as_deref()).map_err(|e| e.to_string())?;
        let saved = persist_imported_file(&state.data_dir, &song_ref.song_key, "main", &fname, &raw_text)?;
        (saved, raw_text, ext)
    } else if let Some(path_str) = file_path {
        let p = PathBuf::from(&path_str);
        let (raw_text, ext) = read_validated_lyric_file(&p, "歌词文件")?;
        parse_auto(&raw_text, ext.as_deref()).map_err(|e| e.to_string())?;
        (p, raw_text, ext)
    } else {
        return Err("请提供要导入的歌词文件或内容".to_string());
    };

    let parsed_preview = parse_auto(&text, ext_hint.as_deref()).map_err(|e| e.to_string())?;
    let format_str = parsed_preview.format.extension().to_string();

    {
        let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
        let existing = lyric_binding_repo::get_binding(&conn, &song_ref.song_key)
            .map_err(|e| e.to_string())?;
        let binding = LyricBinding {
            song_key: song_ref.song_key.clone(),
            song_id: Some(song_id),
            title: song_ref.title.clone(),
            artist: song_ref.artist.clone(),
            album: song_ref.album.clone(),
            lyric_path: Some(resolved_path.to_string_lossy().into_owned()),
            lyric_format: Some(format_str),
            translation_path: existing.as_ref().and_then(|b| b.translation_path.clone()),
            translation_lang: existing.as_ref().and_then(|b| b.translation_lang.clone()),
            source: LyricSource::UserImported.as_key().to_string(),
            updated_at: now_secs() as i64,
        };
        lyric_binding_repo::upsert_binding(&conn, &binding).map_err(|e| e.to_string())?;
    }

    load_song_lyrics(state, song_id).await
}

/// 为指定歌曲导入并关联翻译歌词文件
pub async fn import_translation_for_song(
    state: &AppState,
    song_id: i64,
    lang: String,
    file_path: Option<String>,
    file_name: Option<String>,
    content: Option<String>,
) -> Result<Lyrics, String> {
    let song_ref = resolve_song_ref(state, song_id)?
        .ok_or_else(|| "未找到该歌曲记录".to_string())?;
    let lang_clean = if lang.trim().is_empty() {
        "zh".to_string()
    } else {
        lang.trim().to_ascii_lowercase()
    };

    let resolved_path = if let Some(raw_text) = content {
        let fname = file_name.unwrap_or_else(|| "translation.lrc".to_string());
        let ext = Path::new(&fname).extension().and_then(|e| e.to_str());
        parse_auto(&raw_text, ext).map_err(|e| e.to_string())?;
        persist_imported_file(
            &state.data_dir,
            &song_ref.song_key,
            &format!("tr_{}", lang_clean),
            &fname,
            &raw_text,
        )?
    } else if let Some(path_str) = file_path {
        let p = PathBuf::from(&path_str);
        let (raw_text, ext) = read_validated_lyric_file(&p, "翻译歌词文件")?;
        parse_auto(&raw_text, ext.as_deref()).map_err(|e| e.to_string())?;
        p
    } else {
        return Err("请提供要导入的翻译歌词文件".to_string());
    };

    {
        let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
        let existing = lyric_binding_repo::get_binding(&conn, &song_ref.song_key)
            .map_err(|e| e.to_string())?;
        let binding = LyricBinding {
            song_key: song_ref.song_key.clone(),
            song_id: Some(song_id),
            title: song_ref.title.clone(),
            artist: song_ref.artist.clone(),
            album: song_ref.album.clone(),
            lyric_path: existing.as_ref().and_then(|b| b.lyric_path.clone()),
            lyric_format: existing.as_ref().and_then(|b| b.lyric_format.clone()),
            translation_path: Some(resolved_path.to_string_lossy().into_owned()),
            translation_lang: Some(lang_clean),
            source: existing
                .map(|b| b.source)
                .unwrap_or_else(|| LyricSource::UserImported.as_key().to_string()),
            updated_at: now_secs() as i64,
        };
        lyric_binding_repo::upsert_binding(&conn, &binding).map_err(|e| e.to_string())?;
    }

    load_song_lyrics(state, song_id).await
}

/// 保存用户手动编辑的单行或多行翻译
pub async fn save_manual_translations_for_song(
    state: &AppState,
    song_id: i64,
    lang: String,
    edits: Vec<(usize, u64, String)>,
) -> Result<Lyrics, String> {
    let song_ref = resolve_song_ref(state, song_id)?
        .ok_or_else(|| "未找到该歌曲记录".to_string())?;
    let lang_clean = if lang.trim().is_empty() {
        "zh".to_string()
    } else {
        lang.trim().to_ascii_lowercase()
    };

    {
        let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
        lyric_binding_repo::save_manual_translations(&conn, &song_ref.song_key, &lang_clean, &edits)
            .map_err(|e| e.to_string())?;
    }

    load_song_lyrics(state, song_id).await
}

/// 解除歌曲的自定义歌词/翻译绑定（可选同时清空手动译文），回退自动发现源
pub async fn clear_binding_for_song(
    state: &AppState,
    song_id: i64,
    clear_lyric: bool,
    clear_translation: bool,
    clear_manual: bool,
) -> Result<Lyrics, String> {
    let song_ref = resolve_song_ref(state, song_id)?
        .ok_or_else(|| "未找到该歌曲记录".to_string())?;

    {
        let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
        if let Some(mut b) = lyric_binding_repo::get_binding(&conn, &song_ref.song_key)
            .map_err(|e| e.to_string())?
        {
            if clear_lyric {
                b.lyric_path = None;
                b.lyric_format = None;
            }
            if clear_translation {
                b.translation_path = None;
                b.translation_lang = None;
            }
            if b.lyric_path.is_none() && b.translation_path.is_none() {
                lyric_binding_repo::delete_binding(&conn, &song_ref.song_key)
                    .map_err(|e| e.to_string())?;
            } else {
                lyric_binding_repo::upsert_binding(&conn, &b).map_err(|e| e.to_string())?;
            }
        }
        if clear_manual {
            lyric_binding_repo::clear_manual_translations(&conn, &song_ref.song_key)
                .map_err(|e| e.to_string())?;
        }
    }

    load_song_lyrics(state, song_id).await
}

/// 本地歌词文件检索结果项
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalLyricCandidate {
    pub path: String,
    pub file_name: String,
    pub format: String,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub line_count: usize,
    pub has_word_timing: bool,
    pub has_translation: bool,
}

/// 在已配置的本地音乐目录及导入目录中搜索本地歌词文件（`.lrc`/`.elrc`/`.ttml`/`.yrc`）
pub fn search_local_lyric_files(
    state: &AppState,
    query: &str,
    limit: usize,
) -> Result<Vec<LocalLyricCandidate>, String> {
    let q = query.trim().to_ascii_lowercase();
    let max_items = limit.clamp(1, 100);

    let mut roots: Vec<PathBuf> = {
        let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
        directory_repo::list_directories(&conn)
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter(|d| d.enabled)
            .map(|d| PathBuf::from(d.path))
            .collect()
    };
    let imported = state.data_dir.join("imported_lyrics");
    if imported.is_dir() {
        roots.push(imported);
    }

    let mut out = Vec::new();
    for root in roots {
        if !root.is_dir() {
            continue;
        }
        for entry in walkdir::WalkDir::new(&root)
            .max_depth(6)
            .follow_links(false)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.path();
            let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
                continue;
            };
            let ext_low = ext.to_ascii_lowercase();
            if !matches!(ext_low.as_str(), "lrc" | "elrc" | "ttml" | "yrc" | "krc") {
                continue;
            }
            let file_name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string();
            let name_matches = q.is_empty() || file_name.to_ascii_lowercase().contains(&q);
            if !name_matches {
                continue;
            }

            let parsed = std::fs::read_to_string(path)
                .ok()
                .and_then(|txt| parse_auto(&txt, Some(&ext_low)).ok());
            out.push(LocalLyricCandidate {
                path: path.to_string_lossy().into_owned(),
                file_name,
                format: parsed
                    .as_ref()
                    .map(|p| p.format.label())
                    .unwrap_or_else(|| ext_low.to_ascii_uppercase()),
                title: parsed.as_ref().and_then(|p| p.title.clone()),
                artist: parsed.as_ref().and_then(|p| p.artist.clone()),
                line_count: parsed.as_ref().map(|p| p.lines.len()).unwrap_or(0),
                has_word_timing: parsed.as_ref().map(|p| p.has_word_timing).unwrap_or(false),
                has_translation: parsed.as_ref().map(|p| p.has_translation).unwrap_or(false),
            });
            if out.len() >= max_items {
                return Ok(out);
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assemble_netease_bundle_prefers_yrc_and_merges_translation_and_romaji() {
        let bundle = NeteaseLyricBundle {
            lrc: Some("[00:10.00]fallback".into()),
            yrc: Some(
                "[10000,2000](10000,1000,0)Hel(11000,1000,0)lo\n[13000,1500](13000,1500,0)World"
                    .into(),
            ),
            ytlrc: Some("[00:10.05]你好\n[00:13.00]世界".into()),
            tlyric: None,
            romalrc: Some("[00:10.00]ha lo".into()),
            yromalrc: None,
            schema_version: 2,
        };
        let lyrics = assemble_netease_bundle(&bundle, None);
        assert_eq!(lyrics.format, LyricFormat::Yrc);
        assert!(lyrics.has_word_timing);
        assert!(lyrics.has_translation);
        assert_eq!(lyrics.lines[0].translation.as_deref(), Some("你好"));
        assert_eq!(
            lyrics.lines[0].translations.get("romaji").map(String::as_str),
            Some("ha lo")
        );
        assert_eq!(lyrics.lines[1].translation.as_deref(), Some("世界"));
    }

    #[test]
    fn resolve_managed_lyric_path_heals_migrated_imported_lyrics_dir() {
        let new_root = std::env::temp_dir().join(format!("rm_lyric_migrated_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&new_root);
        std::fs::create_dir_all(new_root.join("imported_lyrics")).unwrap();
        let migrated_file = new_root.join("imported_lyrics").join("abc123_main.lrc");
        std::fs::write(&migrated_file, "[00:01.00]migrated").unwrap();

        // 数据库里存的是迁移前旧盘符下的绝对路径，应自动重定向到新 data_dir/imported_lyrics/
        let old_stored = r"C:\OldAppData\com.rustmusic.app\imported_lyrics\abc123_main.lrc";
        assert_eq!(resolve_managed_lyric_path(&new_root, old_stored), migrated_file);

        // 用户外部独立路径（非 imported_lyrics 子目录）保持不变
        let external = r"D:\MyMusic\Album\song.ttml";
        assert_eq!(resolve_managed_lyric_path(&new_root, external), PathBuf::from(external));

        let _ = std::fs::remove_dir_all(&new_root);
    }
}
