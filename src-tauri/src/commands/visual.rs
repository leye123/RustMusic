//! 视觉体验命令：专辑氛围（配色 + 预处理模糊封面）。

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use tauri::State;

use crate::state::AppState;
use crate::visual::palette::{self, AlbumVisual};
use crate::visual::waveform;

/// 按封面路径缓存：同一张封面只处理一次（不同歌曲可能共用封面）。
static VISUAL_CACHE: OnceLock<Mutex<HashMap<String, AlbumVisual>>> = OnceLock::new();

fn cache() -> &'static Mutex<HashMap<String, AlbumVisual>> {
    VISUAL_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 解析歌曲的封面文件路径。
///
/// 优先用 `songs.cover_path`（本地歌曲、或已物化并写过封面的云端歌曲）。
/// 云端歌曲该列一直是 NULL，权威来源是 `remote_tracks.cover_url` 加上
/// 按 `md5(url)` 命名的缓存文件；少了这条回退，云端歌曲永远只能拿到兜底
/// 配色，动态氛围背景看起来和没有一样。
///
/// 抽成独立函数是为了能被单测直接覆盖，不必启动 Tauri。
/// 把云端曲目的 cover_url 换成已缓存的封面路径（文件不存在则返回 None）。
fn cached_cover_for(cover_dir: &Path, url: &str) -> Option<String> {
    let path = crate::providers::kugou::playback::cover_cache_path(cover_dir, url);
    if std::fs::metadata(&path).map(|m| m.len() > 0).unwrap_or(false) {
        Some(path.to_string_lossy().into_owned())
    } else {
        None
    }
}

fn resolve_cover_path(conn: &rusqlite::Connection, cover_dir: &Path, song_id: i64) -> Option<String> {
    // 云端歌曲在播放状态里用的是合成 id（-1_000_000 - remote_tracks.row_id），
    // 拿它去 songs 表查永远查不到——这是动态氛围背景一直显示兜底色的真正原因。
    // 转换规则与 get_current_cover / get_lyrics / state_sync 保持一致。
    if song_id < 0 {
        let row_id = -1_000_000 - song_id;
        // -2_000_000 - hash 这种历史 id 无法还原成行 id，查不到就返回 None
        let track = crate::database::repositories::sync_repo::find_remote_track_by_row_id(conn, row_id)
            .ok()
            .flatten()?;
        let url = track.cover_url.filter(|u| !u.trim().is_empty())?;
        return cached_cover_for(cover_dir, &url);
    }

    let song = crate::database::repositories::song_repo::get_by_ids(conn, &[song_id])
        .ok()?
        .into_iter()
        .next()?;

    if let Some(p) = song.cover_path {
        return Some(p);
    }

    // 已物化到 songs 表但 cover_path 仍为空的云端歌曲
    let rid = song.remote_id?;
    let provider = song.provider_id.unwrap_or_else(|| "kugou".to_string());
    let track = crate::database::repositories::sync_repo::find_remote_track(conn, &provider, &rid)
        .ok()
        .flatten()?;
    let url = track.cover_url.filter(|u| !u.trim().is_empty())?;
    cached_cover_for(cover_dir, &url)
}

/// 当前歌曲的专辑氛围：配色 + 预处理好的模糊封面。
///
/// 提取配色与生成模糊图都是纯 CPU 计算，放在阻塞线程池里跑，不占 UI 主线程；
/// 结果按封面路径缓存，重复请求直接命中。
/// 封面缺失时返回兜底配色，前端不需要区分「没有封面」和「处理失败」。
#[tauri::command]
pub async fn get_album_visual(state: State<'_, AppState>, song_id: i64) -> Result<AlbumVisual, String> {
    let cover_dir = state.data_dir.join("remote_covers");
    let cover = {
        let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
        resolve_cover_path(&conn, &cover_dir, song_id)
    };

    let Some(path) = cover else {
        eprintln!("[visual] song_id={} 解析不到封面，使用兜底配色", song_id);
        return Ok(AlbumVisual::fallback());
    };

    if let Ok(guard) = cache().lock() {
        if let Some(hit) = guard.get(&path) {
            return Ok(hit.clone());
        }
    }

    let p = path.clone();
    let built =
        tauri::async_runtime::spawn_blocking(move || palette::build(std::path::Path::new(&p)))
            .await
            .map_err(|e| format!("处理封面失败：{}", e))?;

    let visual = built.unwrap_or_else(|e| {
        eprintln!("[visual] 封面处理失败（{}）：{}", path, e);
        AlbumVisual::fallback()
    });

    if let Ok(mut guard) = cache().lock() {
        guard.insert(path.clone(), visual.clone());
    }
    eprintln!(
        "[visual] song_id={} 封面={} 主色={} 背景={}",
        song_id, path, visual.primary, visual.background
    );
    Ok(visual)
}

/// 开关实时频谱：关闭后分析线程停止计算、也不再发送频谱事件。
#[tauri::command]
pub fn set_spectrum_enabled(enabled: bool) {
    crate::visualizer::analyzer::set_enabled(enabled);
}

/// 频谱是否开启（前端初始化时对齐状态用）。
#[tauri::command]
pub fn is_spectrum_enabled() -> bool {
    crate::visualizer::analyzer::is_enabled()
}

/// 当前输出电平（RMS，0..≈1）。前端每帧读取，用于驱动波形柱跳动。
#[tauri::command]
pub fn get_audio_level(state: State<'_, AppState>) -> f32 {
    state.audio.as_ref().map(|e| e.audio_level()).unwrap_or(0.0)
}

/// 当前播放歌曲的波形峰值轮廓（0..=1，固定 200 点）。
///
/// 只对**当前正在播放**的歌曲返回数据：文件路径取自播放源，
/// 这样本地歌曲和云端缓存都能用，也不会因为 song_id 与路径不一致而分析错文件。
/// 分析在阻塞线程池里用独立解码器完成，不碰播放链路。
#[tauri::command]
pub async fn get_waveform(state: State<'_, AppState>, song_id: i64) -> Result<Vec<f32>, String> {
    let Some(engine) = &state.audio else {
        return Ok(Vec::new());
    };
    if state.player_state().current_song_id != Some(song_id) {
        return Ok(Vec::new());
    }
    let Some(path) = engine.current_source_path() else {
        return Ok(Vec::new());
    };

    if let Some(hit) = waveform::cached(&path) {
        return Ok(hit);
    }

    let p = path.clone();
    let analyzed = tauri::async_runtime::spawn_blocking(move || {
        waveform::analyze(std::path::Path::new(&p), 200)
    })
    .await
    .map_err(|e| format!("波形分析失败：{}", e))?;

    let data = analyzed.unwrap_or_else(|e| {
        eprintln!("[visual] 波形分析失败（{}）：{}", path, e);
        Vec::new()
    });
    if !data.is_empty() {
        waveform::store(path, data.clone());
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::RemoteTrack;

    fn remote_track(remote_id: &str, cover_url: Option<&str>) -> RemoteTrack {
        RemoteTrack {
            id: 0,
            provider_id: "kugou".into(),
            remote_id: remote_id.into(),
            album_audio_id: None,
            title: "测试歌曲".into(),
            artist: "测试歌手".into(),
            album: "测试专辑".into(),
            duration: 200,
            cover_url: cover_url.map(|s| s.to_string()),
            external_url: None,
            added_at: None,
            synced_at: 0,
        }
    }

    /// 回归：云端歌曲的 songs.cover_path 为 NULL，必须能通过
    /// remote_id → remote_tracks.cover_url → md5(url) 缓存文件解析到封面。
    /// 少了这条回退，动态氛围背景只会显示兜底色，用户看不到任何变化。
    #[test]
    fn cloud_song_cover_resolves_through_remote_cache() {
        let db = crate::database::connection::Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();

        let dir = std::env::temp_dir().join(format!("rm_visual_cover_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();

        let url = "http://example.invalid/cover/test.jpg";
        crate::database::repositories::sync_repo::upsert_remote_tracks(
            &conn,
            &[remote_track("RID1", Some(url))],
        )
        .unwrap();

        let song_id = crate::database::repositories::song_repo::upsert_remote_song(
            &conn, "kugou", "RID1", "测试歌曲", "测试歌手", "测试专辑", 200,
        )
        .unwrap();

        // 缓存文件还没落盘：应返回 None（而不是瞎猜一个不存在的路径）
        assert!(
            resolve_cover_path(&conn, &dir, song_id).is_none(),
            "缓存文件不存在时不应返回路径"
        );

        let expected = crate::providers::kugou::playback::cover_cache_path(&dir, url);
        std::fs::write(&expected, b"fake-jpeg").unwrap();

        let got = resolve_cover_path(&conn, &dir, song_id);
        assert_eq!(
            got.as_deref(),
            Some(expected.to_string_lossy().as_ref()),
            "云端歌曲必须能通过 remote_id 解析到缓存的封面文件"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// 回归：云端歌曲在播放状态里用合成 id（-1_000_000 - row_id），
    /// 拿它去 songs 表查永远查不到。必须按 row_id 去 remote_tracks 找封面。
    /// 这正是动态氛围背景一直显示兜底色的根因。
    #[test]
    fn synthetic_cloud_song_id_resolves_cover() {
        let db = crate::database::connection::Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();

        let dir = std::env::temp_dir().join(format!("rm_visual_synth_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();

        let url = "http://example.invalid/cover/synth.jpg";
        crate::database::repositories::sync_repo::upsert_remote_tracks(
            &conn,
            &[remote_track("RID-SYNTH", Some(url))],
        )
        .unwrap();

        // 取出 remote_tracks 的真实行 id，按播放链路的规则合成负数 id
        let row_id = crate::database::repositories::sync_repo::find_remote_track(
            &conn, "kugou", "RID-SYNTH",
        )
        .unwrap()
        .unwrap()
        .id;
        assert!(row_id > 0, "remote_tracks 行 id 应为正数");
        let synthetic = -1_000_000 - row_id;

        let expected = crate::providers::kugou::playback::cover_cache_path(&dir, url);
        std::fs::write(&expected, b"fake-jpeg").unwrap();

        assert_eq!(
            resolve_cover_path(&conn, &dir, synthetic).as_deref(),
            Some(expected.to_string_lossy().as_ref()),
            "合成 id（{}）必须能解析到封面",
            synthetic
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// songs.cover_path 有值时直接用它，不走云端回退。
    #[test]
    fn local_song_cover_uses_cover_path_column() {
        let db = crate::database::connection::Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        let song = crate::domain::song::Song::new_local(
            "本地".into(),
            "歌手".into(),
            "专辑".into(),
            100,
            "C:/music/a.flac".into(),
            0,
            0,
        );
        let id = crate::database::repositories::song_repo::upsert_local(&conn, &song).unwrap();
        crate::database::repositories::song_repo::set_cover_path(&conn, id, "C:/covers/a.jpg")
            .unwrap();

        let dir = std::env::temp_dir();
        assert_eq!(
            resolve_cover_path(&conn, &dir, id).as_deref(),
            Some("C:/covers/a.jpg")
        );
    }
}
