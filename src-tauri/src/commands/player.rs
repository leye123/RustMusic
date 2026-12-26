//! 播放控制命令：把前端操作转发给音频引擎，并持久化播放历史。

use tauri::{AppHandle, Emitter, Manager, State};

use crate::audio::{PlayMode, PlayerCommand, PlayerState};
use crate::database::repositories::{song_repo, sync_repo};
use crate::domain::song::{Song, SourceType};
use crate::providers::kugou::playback;
use crate::state::AppState;

/// 定向推送播放状态：只发给当前真正可见的窗口（主窗口 / 迷你播放器 / 桌面悬浮歌词）。
/// 既保证主窗口隐藏在托盘时桌面悬浮歌词与灵动岛仍能毫秒级响应播放/暂停/跳转，
/// 又绝不唤醒处于低内存态的隐藏窗口。
fn emit_player_state(app: &AppHandle, ps: PlayerState) {
    if crate::system::lifecycle::main_window_visible() {
        let _ = app.emit_to(crate::system::lifecycle::MAIN, "player-state", ps.clone());
    }
    if crate::system::mini::is_visible(app) {
        let _ = app.emit_to(crate::system::mini::LABEL, "player-state", ps.clone());
    }
    if crate::system::desktop_lyrics::is_visible() {
        let _ = app.emit_to(crate::system::desktop_lyrics::LABEL, "player-state", ps);
    }
}

fn emit_state(app: &AppHandle, state: &AppState) {
    emit_player_state(app, state.player_state());
}

/// 播放全部本地歌曲（从第一首开始，异步下发避免阻塞 UI 主线程）
#[tauri::command]
pub async fn play_all(app: AppHandle, state: State<'_, AppState>) -> Result<PlayerState, String> {
    let songs = {
        let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
        song_repo::list_all_local_songs(&conn).map_err(|e| e.to_string())?
    };
    if songs.is_empty() {
        return Err("本地音乐库还没有歌曲".to_string());
    }
    let app_for_audio = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let st = app_for_audio.state::<AppState>();
        st.set_queue(songs.clone());
        st.send_audio_sync(PlayerCommand::PlayQueue { songs, start_index: 0 })
    })
    .await
    .map_err(|e| format!("下发播放命令失败：{}", e))??;
    let ps = state.player_state();
    emit_state(&app, &state);
    Ok(ps)
}

/// 续播：明确点播某一首时，如果上次听到一半，跳回上次的位置。
///
/// 只用于"点开某一首"的场景；自动连播与下一首不恢复（那是"听下一首"，不是"继续听"）。
/// 阈值：至少听过 30 秒才恢复；离结尾不到 15 秒则按从头播处理，并清掉旧记录。
fn restore_position(state: &AppState, song: &Song) {
    let enabled = {
        let Ok(conn) = state.db.conn.lock() else { return };
        crate::database::repositories::settings_repo::get_or(&conn, "resume_position", "true")
            .map(|v| v == "true")
            .unwrap_or(true)
    };
    if !enabled {
        return;
    }
    let stored = {
        let Ok(conn) = state.db.conn.lock() else { return };
        crate::database::repositories::track_position_repo::get(&conn, song.id)
            .ok()
            .flatten()
    };
    let Some(position_ms) = stored else { return };
    if position_ms < 30_000 {
        return;
    }
    let duration_ms =
        crate::domain::song::normalize_duration_secs(song.duration as u64) * 1000;
    if duration_ms > 0 && position_ms + 15_000 >= duration_ms {
        if let Ok(conn) = state.db.conn.lock() {
            let _ = crate::database::repositories::track_position_repo::clear(&conn, song.id);
        }
        return;
    }
    // 与 PlayQueue 同批入队：控制线程会先打开解码器，再按顺序执行这条 Seek
    let _ = state.send_audio(PlayerCommand::Seek(position_ms as f64 / 1000.0));
}

/// 播放指定歌曲（优先在完整本地音乐库中定位；若为物化云端曲目则单曲入队，异步下发防卡顿）
#[tauri::command]
pub async fn play_song(
    app: AppHandle,
    state: State<'_, AppState>,
    song_id: i64,
) -> Result<PlayerState, String> {
    let (songs, start) = {
        let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
        let locals = song_repo::list_all_local_songs(&conn).map_err(|e| e.to_string())?;
        if let Some(idx) = locals.iter().position(|s| s.id == song_id) {
            (locals, idx)
        } else {
            let single = song_repo::get_by_ids(&conn, &[song_id]).map_err(|e| e.to_string())?;
            if single.is_empty() {
                return Err("该歌曲已不在音乐库中，请刷新列表后重试".to_string());
            }
            (single, 0)
        }
    };
    let target = songs.get(start).cloned();
    if let Some(ref s) = target {
        if let (Some(pid), Some(rid)) = (s.provider_id.as_deref(), s.remote_id.as_deref()) {
            state.clear_failed_for(pid, rid);
        }
    }
    let app_for_audio = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let st = app_for_audio.state::<AppState>();
        st.set_queue(songs.clone());
        st.send_audio_sync(PlayerCommand::PlayQueue { songs, start_index: start })
    })
    .await
    .map_err(|e| format!("下发播放命令失败：{}", e))??;
    if let Some(song) = &target {
        restore_position(&state, song);
    }
    let ps = state.player_state();
    emit_state(&app, &state);
    Ok(ps)
}

#[tauri::command]
pub fn play(app: AppHandle, state: State<'_, AppState>) -> Result<PlayerState, String> {
    if !state.player_state().playing {
        if let Some(cur_id) = state.player_state().current_song_id {
            if let Some(song) = state.queue().into_iter().find(|s| s.id == cur_id) {
                if let (Some(pid), Some(rid)) =
                    (song.provider_id.as_deref(), song.remote_id.as_deref())
                {
                    state.clear_failed_for(pid, rid);
                }
            }
        }
    }
    state.send_audio_sync(PlayerCommand::Play)?;
    let ps = state.player_state();
    emit_state(&app, &state);
    Ok(ps)
}

#[tauri::command]
pub fn pause(app: AppHandle, state: State<'_, AppState>) -> Result<PlayerState, String> {
    state.send_audio_sync(PlayerCommand::Pause)?;
    let ps = state.player_state();
    emit_state(&app, &state);
    Ok(ps)
}

#[tauri::command]
pub fn stop(app: AppHandle, state: State<'_, AppState>) -> Result<PlayerState, String> {
    state.send_audio_sync(PlayerCommand::Stop)?;
    let ps = state.player_state();
    emit_state(&app, &state);
    Ok(ps)
}

#[tauri::command]
pub async fn next(app: AppHandle, state: State<'_, AppState>) -> Result<PlayerState, String> {
    send_change_track(app.clone(), PlayerCommand::Next, "切歌").await?;
    let ps = state.player_state();
    emit_state(&app, &state);
    Ok(ps)
}

#[tauri::command]
pub async fn previous(app: AppHandle, state: State<'_, AppState>) -> Result<PlayerState, String> {
    send_change_track(app.clone(), PlayerCommand::Previous, "上一首").await?;
    let ps = state.player_state();
    emit_state(&app, &state);
    Ok(ps)
}

/// 上/下一首这类命令会把控制线程占住数秒（云端歌曲要现场解析并缓存），
/// 而 `send_sync` 最多等 10s。同步命令跑在主线程上，等于整个界面跟着冻住——
/// 「点下一首卡一下」就是这么来的。和 seek 一样丢到阻塞线程池。
async fn send_change_track(app: AppHandle, cmd: PlayerCommand, what: &str) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let st = app.state::<AppState>();
        st.send_audio_sync(cmd)
    })
    .await
    .map_err(|e| format!("{what}下发失败：{e}"))?
}

#[tauri::command]
pub async fn seek(app: AppHandle, state: State<'_, AppState>, seconds: f64) -> Result<PlayerState, String> {
    // seek 要等控制线程真正跳到位才回 ack；放在阻塞线程池里，不占主线程。
    // 旧实现是同步命令 + 线性解码丢弃，松手后整个界面会冻结到 seek 完成。
    let app_for_audio = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let st = app_for_audio.state::<AppState>();
        st.send_audio_sync(PlayerCommand::Seek(seconds))
    })
    .await
    .map_err(|e| format!("seek 下发失败：{}", e))??;
    let ps = state.player_state();
    emit_state(&app, &state);
    Ok(ps)
}

#[tauri::command]
pub fn set_volume(app: AppHandle, state: State<'_, AppState>, volume: u32) -> Result<PlayerState, String> {
    let volume = volume.min(100);
    // 统一走播放控制器：落库 + 下发，与托盘/快捷键/系统媒体控制的音量行为一致
    crate::services::player_controller::set_volume(&app, volume);
    // 乐观返回：立刻把用户设定的值回给前端，避免滑杆被旧状态拽回。
    let mut ps = state.player_state();
    ps.volume = volume;
    emit_player_state(&app, ps.clone());
    Ok(ps)
}

#[tauri::command]
pub fn set_muted(app: AppHandle, state: State<'_, AppState>, muted: bool) -> Result<PlayerState, String> {
    state.send_audio_sync(PlayerCommand::SetMuted(muted))?;
    let ps = state.player_state();
    emit_state(&app, &state);
    Ok(ps)
}

#[tauri::command]
pub fn set_play_mode(app: AppHandle, state: State<'_, AppState>, mode: PlayMode) -> Result<PlayerState, String> {
    state.send_audio_sync(PlayerCommand::SetMode(mode))?;
    if let Ok(conn) = state.db.conn.lock() {
        let _ = crate::services::playback_state::save_mode(&conn, mode);
    }
    let ps = state.player_state();
    emit_state(&app, &state);
    Ok(ps)
}

#[tauri::command]
pub fn get_player_state(state: State<'_, AppState>) -> Result<PlayerState, String> {
    Ok(state.player_state())
}

/// 当前播放歌曲的完整信息（含 sourceType / providerId / remoteId）。
///
/// 播放器上的"收藏 / 加入歌单"需要这些字段才能区分本地与云端歌曲，
/// 而 `PlayerState` 只带了 id 与标题、歌手。
#[tauri::command]
pub fn get_current_song(state: State<'_, AppState>) -> Result<Option<Song>, String> {
    let Some(id) = state.player_state().current_song_id else {
        return Ok(None);
    };
    Ok(state.queue().into_iter().find(|s| s.id == id))
}

/// 最近播放列表：本地播放历史 + 云端歌曲播放历史，按时间合并排序
#[tauri::command]
pub fn get_recently_played(state: State<'_, AppState>, limit: i64) -> Result<Vec<Song>, String> {
    let limit = limit.clamp(1, 200);
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;

    let mut merged: Vec<(i64, Song)> = Vec::new();
    match song_repo::recently_played_with_time(&conn, limit) {
        Ok(local) => {
            for (song, played_at) in local {
                merged.push((played_at, song));
            }
        }
        // 查询失败不能静默吞掉，否则界面看起来像"历史被清空"
        Err(e) => eprintln!("[recent] 读取本地播放历史失败: {}", e),
    }
    match sync_repo::recently_played_remote_all(&conn, limit) {
        Ok(remote) => {
            for (track, played_at) in remote {
                merged.push((played_at, remote_track_to_song(&track)));
            }
        }
        Err(e) => eprintln!("[recent] 读取云端播放历史失败: {}", e),
    }
    merged.sort_by_key(|b| std::cmp::Reverse(b.0));
    merged.truncate(limit as usize);
    Ok(merged.into_iter().map(|(_, s)| s).collect())
}

/// 播放云端歌曲：按平台（酷狗 / 网易云）解析直链 → 下载到本地缓存 → 交给本地解码引擎。
///
/// 复用现有播放链路的好处是进度、seek、音量、播放模式全部无需改动；
/// 缓存文件名按平台与歌曲标识固定，重复播放不会重复下载。
#[tauri::command]
pub async fn play_remote_song(
    app: AppHandle,
    state: State<'_, AppState>,
    remote_id: String,
    provider_id: Option<String>,
) -> Result<PlayerState, String> {
    let track = {
        let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
        if let Some(ref pid) = provider_id {
            sync_repo::find_remote_track(&conn, pid, &remote_id).map_err(|e| e.to_string())?
        } else {
            sync_repo::find_remote_track_any(&conn, &remote_id).map_err(|e| e.to_string())?
        }
    }
    .ok_or_else(|| "未找到该云端歌曲，请先在对应平台页同步或重新搜索".to_string())?;

    state.clear_failed_for(&track.provider_id, &track.remote_id);
    let cache_dir = playback::audio_cache_dir(&state.data_dir);
    let file = if track.provider_id == "netease" {
        let auth = state.providers.netease_auth();
        crate::providers::netease::playback::ensure_cached_audio_async(
            auth,
            &state.db,
            &cache_dir,
            &track.remote_id,
        )
        .await
        .map_err(|e| e.to_string())?
    } else {
        let auth = state.providers.kugou_community_auth();
        playback::ensure_cached_audio_async(auth, &state.db, &cache_dir, &track.remote_id)
            .await
            .map_err(|e| e.to_string())?
    };

    // 云端歌曲使用稳定的负数 id，避免与本地歌曲 id 冲突
    let song = Song {
        id: -1_000_000 - track.id,
        title: track.title.clone(),
        artist: track.artist.clone(),
        album: track.album.clone(),
        duration: normalize_secs(track.duration),
        cover_path: None,
        source_type: SourceType::Remote,
        provider_id: Some(track.provider_id.clone()),
        remote_id: Some(track.remote_id.clone()),
        local_path: Some(file.to_string_lossy().into_owned()),
        file_mtime: None,
        file_size: std::fs::metadata(&file).ok().map(|m| m.len() as i64),
        created_at: crate::domain::song::now_secs(),
    };
    // set_queue 与两条阻塞发送都挪到阻塞线程池：send_audio_sync 要等控制线程回 ack
    // （最坏 recv_timeout 10 秒），直接在 async 命令里调用会占住 tokio 工作线程。
    // 契约不变：仍然等 ack 之后才返回，只是等待发生在阻塞线程池里。
    let app_for_audio = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let st = app_for_audio.state::<AppState>();
        st.set_queue(vec![song.clone()]);
        st.send_audio_sync(PlayerCommand::PlayQueue {
            songs: vec![song],
            start_index: 0,
        })
    })
    .await
    .map_err(|e| format!("下发播放命令失败：{}", e))??;
    let ps = state.player_state();
    emit_state(&app, &state);
    Ok(ps)
}

/// 读取某个云歌单的歌曲（按云端顺序，供 "我的收藏 → 酷狗" 分组展示）
#[tauri::command]
pub fn get_remote_playlist_tracks(
    state: State<'_, AppState>,
    provider_id: String,
    playlist_remote_id: String,
) -> Result<Vec<crate::domain::RemoteTrack>, String> {
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    sync_repo::list_playlist_tracks(&conn, &provider_id, &playlist_remote_id)
        .map_err(|e| e.to_string())
}

/// 时长归一化：酷狗部分接口返回毫秒（如 189000），统一转成秒
fn normalize_secs(v: u32) -> u32 {
    if v > 10_000 {
        v / 1000
    } else {
        v
    }
}

/// 远程歌曲的稳定负数 id。
///
/// 正常情况用远程表行 id（`-1_000_000 - row_id`，与封面/歌词查询约定一致）；
/// 云端播放历史里如果查不到对应行（曲目已被同步清理），用 remote_id 派生一个
/// 稳定的负数 id，避免整列表出现重复 id 把 UI 的 keyed each 弄崩。
fn remote_song_id(t: &crate::domain::RemoteTrack) -> i64 {
    if t.id > 0 {
        return -1_000_000 - t.id;
    }
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in t.remote_id.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    -2_000_000 - (h % 900_000_000) as i64
}

/// 克隆一条远程记录为可入队的 Song（云端歌曲 local_path 为空，由引擎现场解析）
pub(crate) fn remote_track_to_song(t: &crate::domain::RemoteTrack) -> Song {
    let duration = normalize_secs(t.duration);
    Song {
        id: remote_song_id(t),
        title: t.title.clone(),
        artist: t.artist.clone(),
        album: t.album.clone(),
        duration,
        cover_path: None,
        source_type: SourceType::Remote,
        provider_id: Some(t.provider_id.clone()),
        remote_id: Some(t.remote_id.clone()),
        local_path: None,
        file_mtime: None,
        file_size: None,
        created_at: crate::domain::song::now_secs(),
    }
}

/// 播放整个（本地）歌单：把歌单里的歌曲按顺序入队（支持含物化云端歌曲的混合歌单，异步下发避免主线程冻结）
#[tauri::command]
pub async fn play_playlist(
    app: AppHandle,
    state: State<'_, AppState>,
    playlist_id: i64,
    start_song_id: Option<i64>,
) -> Result<PlayerState, String> {
    let songs = {
        let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
        crate::database::repositories::playlist_repo::playlist_songs(&conn, playlist_id)
            .map_err(|e| e.to_string())?
    };
    if songs.is_empty() {
        return Err("该歌单还没有歌曲".to_string());
    }
    let start = match start_song_id {
        // 指定了起始歌曲却找不到：报错，别默默从第一首开始
        Some(id) => songs
            .iter()
            .position(|s| s.id == id)
            .ok_or_else(|| "该歌曲已不在这个歌单里".to_string())?,
        None => 0,
    };
    let target = songs.get(start).cloned();
    if let Some(ref s) = target {
        if let (Some(pid), Some(rid)) = (s.provider_id.as_deref(), s.remote_id.as_deref()) {
            state.clear_failed_for(pid, rid);
        }
    }
    let app_for_audio = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let st = app_for_audio.state::<AppState>();
        st.set_queue(songs.clone());
        st.send_audio_sync(PlayerCommand::PlayQueue { songs, start_index: start })
    })
    .await
    .map_err(|e| format!("下发歌单播放命令失败：{}", e))??;
    if let Some(song) = &target {
        restore_position(&state, song);
    }
    let ps = state.player_state();
    emit_state(&app, &state);
    Ok(ps)
}

/// 批量播放本地歌曲（按传入顺序入队，异步下发避免主线程阻塞）
#[tauri::command]
pub async fn play_local_ids(
    app: AppHandle,
    state: State<'_, AppState>,
    song_ids: Vec<i64>,
) -> Result<PlayerState, String> {
    let songs = {
        let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
        song_repo::get_by_ids(&conn, &song_ids).map_err(|e| e.to_string())?
    };
    if songs.is_empty() {
        return Err("没有可播放的歌曲".to_string());
    }
    let target = songs.first().cloned();
    if let Some(ref s) = target {
        if let (Some(pid), Some(rid)) = (s.provider_id.as_deref(), s.remote_id.as_deref()) {
            state.clear_failed_for(pid, rid);
        }
    }
    let app_for_audio = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let st = app_for_audio.state::<AppState>();
        st.set_queue(songs.clone());
        st.send_audio_sync(PlayerCommand::PlayQueue { songs, start_index: 0 })
    })
    .await
    .map_err(|e| format!("下发播放命令失败：{}", e))??;
    if let Some(song) = &target {
        restore_position(&state, song);
    }
    let ps = state.player_state();
    emit_state(&app, &state);
    Ok(ps)
}

/// 播放一批云端歌曲：整队列入队，引擎在切到某首时才解析并缓存（遇到 VIP 曲目自动跳过至下一首）
#[tauri::command]
pub async fn play_remote_ids(
    app: AppHandle,
    state: State<'_, AppState>,
    remote_ids: Vec<String>,
    start_remote_id: Option<String>,
    provider_id: Option<String>,
) -> Result<PlayerState, String> {
    let provider = provider_id.unwrap_or_else(|| "kugou".to_string());
    let tracks = {
        let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
        // 批量查询：按传入顺序取用，保留重复项（重复曲目在队列里是合法的）
        let map = sync_repo::find_remote_tracks(&conn, &provider, &remote_ids)
            .map_err(|e| e.to_string())?;
        remote_ids
            .iter()
            .filter_map(|rid| map.get(rid).cloned())
            .collect::<Vec<_>>()
    };
    if tracks.is_empty() {
        return Err("没有可播放的云端歌曲，请先在对应平台同步或重新搜索".to_string());
    }
    let songs: Vec<Song> = tracks.iter().map(remote_track_to_song).collect();
    let start = start_remote_id
        .and_then(|rid| songs.iter().position(|s| s.remote_id.as_deref() == Some(rid.as_str())))
        .unwrap_or(0);
    // 用户明确点播的目标歌曲清掉旧失败缓存，确保立刻重新尝试
    if let Some(target_rid) = songs.get(start).and_then(|s| s.remote_id.as_deref()) {
        state.clear_failed_for(&provider, target_rid);
    }
    // PlayQueue 会在引擎控制线程异步解析并缓存（且自动跳过 VIP 曲目并置 playing=true），
    // 不再追加多余的 Play 命令（避免 PlayQueue 连续失败暂停后又被 Play 二次触发）。
    let app_for_audio = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let st = app_for_audio.state::<AppState>();
        st.set_queue(songs.clone());
        st.send_audio_sync(PlayerCommand::PlayQueue { songs, start_index: start })
    })
    .await
    .map_err(|e| format!("下发播放命令失败：{}", e))??;
    let ps = state.player_state();
    emit_state(&app, &state);
    Ok(ps)
}

/// 播放队列中的第 index 首（队列面板点击使用；异步下发避免云端歌曲阻塞主线程）
#[tauri::command]
pub async fn play_index(
    app: AppHandle,
    state: State<'_, AppState>,
    index: usize,
) -> Result<PlayerState, String> {
    let queue = state.queue();
    let Some(target) = queue.get(index).cloned() else {
        return Err("该曲目已不在播放队列中，请刷新队列".to_string());
    };
    // 队列可能因外部删除而过期：点之前先确认这一首还在库里
    let alive = {
        let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
        crate::services::queue_health::retain_existing(&conn, std::slice::from_ref(&target))
            .map(|kept| !kept.is_empty())
            .map_err(|e| e.to_string())?
    };
    if !alive {
        state.prune_queue();
        return Err("该曲目已不在音乐库中，已从队列移除".to_string());
    }
    if let (Some(pid), Some(rid)) = (target.provider_id.as_deref(), target.remote_id.as_deref()) {
        state.clear_failed_for(pid, rid);
    }
    send_change_track(app.clone(), PlayerCommand::PlayIndex(index), "切歌").await?;
    restore_position(&state, &target);
    let ps = state.player_state();
    emit_state(&app, &state);
    Ok(ps)
}

/// 当前播放队列（供队列面板展示，顺序与队列一致）
#[tauri::command]
pub fn get_queue(state: State<'_, AppState>) -> Vec<Song> {
    state.queue()
}

// ===== 播放队列编辑（增删 / 排序 / 清空） =====

/// 用新队列替换当前队列；keep_current=true 时保留正在播放的曲目与进度
fn replace_queue(
    app: &AppHandle,
    state: &AppState,
    songs: Vec<Song>,
    keep_current: bool,
) -> Result<PlayerState, String> {
    state.set_queue(songs.clone());
    state.send_audio_sync(PlayerCommand::ReplaceQueue { songs, keep_current })?;
    let ps = state.player_state();
    emit_state(app, state);
    Ok(ps)
}

/// 把本地歌曲追加到播放队列
#[tauri::command]
pub fn queue_add_local(
    app: AppHandle,
    state: State<'_, AppState>,
    song_ids: Vec<i64>,
) -> Result<PlayerState, String> {
    let mut queue = state.queue();
    let additions = {
        let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
        song_repo::get_by_ids(&conn, &song_ids).map_err(|e| e.to_string())?
    };
    for song in additions {
        if !queue.iter().any(|s| s.id == song.id) {
            queue.push(song);
        }
    }
    replace_queue(&app, &state, queue, true)
}

/// 把云端歌曲追加到播放队列
#[tauri::command]
pub fn queue_add_remote(
    app: AppHandle,
    state: State<'_, AppState>,
    remote_ids: Vec<String>,
    provider_id: Option<String>,
) -> Result<PlayerState, String> {
    let provider = provider_id.unwrap_or_else(|| "kugou".to_string());
    let mut queue = state.queue();
    let tracks = {
        let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
        let map = sync_repo::find_remote_tracks(&conn, &provider, &remote_ids)
            .map_err(|e| e.to_string())?;
        remote_ids
            .iter()
            .filter_map(|rid| map.get(rid).cloned())
            .collect::<Vec<_>>()
    };
    for track in tracks {
        let song = remote_track_to_song(&track);
        if !queue.iter().any(|s| s.id == song.id) {
            queue.push(song);
        }
    }
    replace_queue(&app, &state, queue, true)
}

/// 从队列移除第 index 首
#[tauri::command]
pub fn queue_remove(
    app: AppHandle,
    state: State<'_, AppState>,
    index: usize,
) -> Result<PlayerState, String> {
    let mut queue = state.queue();
    if index < queue.len() {
        queue.remove(index);
    }
    replace_queue(&app, &state, queue, true)
}

/// 调整队列中歌曲顺序（把 from 移到 to）
#[tauri::command]
pub fn queue_move(
    app: AppHandle,
    state: State<'_, AppState>,
    from: usize,
    to: usize,
) -> Result<PlayerState, String> {
    let mut queue = state.queue();
    if from < queue.len() && to < queue.len() && from != to {
        let song = queue.remove(from);
        queue.insert(to, song);
    }
    replace_queue(&app, &state, queue, true)
}

/// 清空播放队列并停止播放
#[tauri::command]
pub fn queue_clear(app: AppHandle, state: State<'_, AppState>) -> Result<PlayerState, String> {
    state.set_queue(Vec::new());
    // 用 ReplaceQueue(空) 而不是 Stop：Stop 只停播放、清缓冲、丢弃解码器，
    // 不会清空引擎侧的队列与元数据，之后按「下一首」会把已清空的队列重新播起来。
    state.send_audio_sync(PlayerCommand::ReplaceQueue {
        songs: Vec::new(),
        keep_current: false,
    })?;
    let ps = state.player_state();
    emit_state(&app, &state);
    Ok(ps)
}

/// 清空播放历史（本地与云端）
#[tauri::command]
pub fn clear_recent_plays(state: State<'_, AppState>) -> Result<(), String> {
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    song_repo::clear_recent_plays(&conn).map_err(|e| e.to_string())
}

// ===== 跨平台云歌曲随机播放 =====

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteTrackRef {
    pub provider_id: String,
    pub remote_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QueuePlayMode {
    /// 替换当前播放队列并立即从第 1 首开始播放
    #[default]
    ReplaceAndPlay,
    /// 追加到当前播放队列末尾（保留正在播放的曲目）
    AppendToQueue,
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveToPlaylistOption {
    /// 目标已有本地歌单 id；为空时根据 new_name 创建新歌单
    pub playlist_id: Option<i64>,
    /// 新建本地歌单名称（playlist_id 为空时生效）
    pub new_name: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudShufflePlayResult {
    pub player_state: PlayerState,
    pub queued_count: usize,
    pub provider_counts: std::collections::HashMap<String, usize>,
    pub saved_playlist_id: Option<i64>,
    pub saved_playlist_name: Option<String>,
    pub saved_count: usize,
}

/// 查询各已同步云平台的随机抽选候选池统计（酷狗 / 网易云登录态、VIP 与可播曲目数）
#[tauri::command]
pub fn get_cloud_shuffle_summary(
    state: State<'_, AppState>,
) -> Result<Vec<crate::services::cloud_shuffle::ProviderPoolStats>, String> {
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    let mut out = Vec::with_capacity(crate::services::cloud_shuffle::SUPPORTED_CLOUD_PROVIDERS.len());
    for &(pid, name) in crate::services::cloud_shuffle::SUPPORTED_CLOUD_PROVIDERS {
        let (logged_in, is_vip) = if pid == "netease" {
            let auth = state.providers.netease_auth();
            (
                auth.has_session(),
                auth.vip_type().map(|t| t > 0).unwrap_or(false),
            )
        } else {
            let auth = state.providers.kugou_community_auth();
            (
                auth.has_session(),
                auth.vip_type().map(|t| t > 0).unwrap_or(false),
            )
        };
        let stats = crate::services::cloud_shuffle::query_provider_pool_stats(
            &conn, pid, name, logged_in, is_vip,
        )
        .map_err(|e| e.to_string())?;
        out.push(stats);
    }
    Ok(out)
}

/// 按条件跨平台随机抽选一批云曲目作为预览（不立刻修改当前队列，支持反复「换一批」）
#[tauri::command]
pub fn preview_cloud_shuffle(
    state: State<'_, AppState>,
    request: crate::services::cloud_shuffle::CloudShuffleRequest,
) -> Result<crate::services::cloud_shuffle::CloudShufflePreview, String> {
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    crate::services::cloud_shuffle::draw_preview(&conn, &request).map_err(|e| e.to_string())
}

/// 跨平台批量播放云歌曲（支持酷狗 + 网易云混排），并可选同步保存到新建或已有本地歌单。
#[tauri::command]
pub async fn play_cloud_tracks_batch(
    app: AppHandle,
    state: State<'_, AppState>,
    items: Vec<RemoteTrackRef>,
    mode: Option<QueuePlayMode>,
    save_to_playlist: Option<SaveToPlaylistOption>,
) -> Result<CloudShufflePlayResult, String> {
    if items.is_empty() {
        return Err("没有可播放的云端歌曲，请先同步至少一个云平台曲库".to_string());
    }
    let play_mode = mode.unwrap_or(QueuePlayMode::ReplaceAndPlay);

    // 按平台分批查出本地同步记录，同时严格保留传入顺序（已洗牌好的跨平台混排顺序）
    let mut by_provider: std::collections::HashMap<String, Vec<String>> =
        std::collections::HashMap::new();
    for item in &items {
        by_provider
            .entry(item.provider_id.clone())
            .or_default()
            .push(item.remote_id.clone());
    }

    let (ordered_tracks, saved_playlist_id, saved_playlist_name, saved_count, materialized_songs) = {
        let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
        let mut lookup: std::collections::HashMap<(String, String), crate::domain::RemoteTrack> =
            std::collections::HashMap::new();
        for (pid, rids) in &by_provider {
            let found = sync_repo::find_remote_tracks(&conn, pid, rids).map_err(|e| e.to_string())?;
            for (rid, track) in found {
                lookup.insert((pid.clone(), rid), track);
            }
        }
        let ordered: Vec<crate::domain::RemoteTrack> = items
            .iter()
            .filter_map(|it| lookup.get(&(it.provider_id.clone(), it.remote_id.clone())).cloned())
            .collect();
        if ordered.is_empty() {
            return Err("未在本地曲库中找到所选云端歌曲，请重新同步后再试".to_string());
        }

        // 若用户选择了「新建歌单并播放」或「加入已有歌单并播放」，原子物化并写入本地歌单
        if let Some(opt) = save_to_playlist {
            let (pl_id, pl_name) = if let Some(existing_id) = opt.playlist_id {
                let existing = crate::database::repositories::playlist_repo::list_playlists(&conn)
                    .map_err(|e| e.to_string())?
                    .into_iter()
                    .find(|p| p.id == existing_id)
                    .ok_or_else(|| "所选歌单不存在，请刷新歌单列表后重试".to_string())?;
                (existing.id, existing.name)
            } else {
                let name = opt
                    .new_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("云端随机歌单")
                    .to_string();
                let id = crate::database::repositories::playlist_repo::create_playlist(&conn, &name)
                    .map_err(|e| e.to_string())?;
                (id, name)
            };

            let mut song_ids: Vec<i64> = Vec::with_capacity(ordered.len());
            for track in &ordered {
                let sid = song_repo::upsert_remote_song(
                    &conn,
                    &track.provider_id,
                    &track.remote_id,
                    &track.title,
                    &track.artist,
                    &track.album,
                    normalize_secs(track.duration),
                )
                .map_err(|e| e.to_string())?;
                song_ids.push(sid);
            }
            let added = crate::database::repositories::playlist_repo::add_songs(
                &conn, pl_id, &song_ids,
            )
            .map_err(|e| e.to_string())?;
            let mat = song_repo::get_by_ids(&conn, &song_ids).map_err(|e| e.to_string())?;
            (ordered, Some(pl_id), Some(pl_name), added, Some(mat))
        } else {
            (ordered, None, None, 0, None)
        }
    };

    let mut provider_counts: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    for track in &ordered_tracks {
        *provider_counts.entry(track.provider_id.clone()).or_insert(0) += 1;
    }

    let songs: Vec<Song> = match materialized_songs {
        Some(mat) if !mat.is_empty() => mat,
        _ => ordered_tracks.iter().map(remote_track_to_song).collect(),
    };
    let queued_count = songs.len();

    // 清除首曲的失败缓存，确保立即联网尝试
    if let Some(first) = songs.first() {
        if let (Some(pid), Some(rid)) = (first.provider_id.as_deref(), first.remote_id.as_deref()) {
            state.clear_failed_for(pid, rid);
        }
    }

    let app_for_audio = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let st = app_for_audio.state::<AppState>();
        match play_mode {
            QueuePlayMode::ReplaceAndPlay => {
                st.set_queue(songs.clone());
                st.send_audio_sync(PlayerCommand::PlayQueue {
                    songs,
                    start_index: 0,
                })
            }
            QueuePlayMode::AppendToQueue => {
                let mut merged = st.queue();
                for song in songs {
                    let dup = merged.iter().any(|existing| {
                        existing.id == song.id
                            || (existing.source_type == SourceType::Remote
                                && song.source_type == SourceType::Remote
                                && existing.provider_id == song.provider_id
                                && existing.remote_id == song.remote_id)
                    });
                    if !dup {
                        merged.push(song);
                    }
                }
                st.set_queue(merged.clone());
                st.send_audio_sync(PlayerCommand::ReplaceQueue {
                    songs: merged,
                    keep_current: true,
                })
            }
        }
    })
    .await
    .map_err(|e| format!("下发跨平台随机播放命令失败：{}", e))??;

    let ps = state.player_state();
    emit_state(&app, &state);
    Ok(CloudShufflePlayResult {
        player_state: ps,
        queued_count,
        provider_counts,
        saved_playlist_id,
        saved_playlist_name,
        saved_count,
    })
}
