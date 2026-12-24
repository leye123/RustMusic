//! 播放状态同步枢纽：把音频引擎的状态推送给托盘、任务栏缩略图与 SMTC。
//!
//! 设计要点：
//! - 引擎每 250ms 产生一次状态，这里只做「差异检测」后分发，避免多个系统模块
//!   各自维护一份状态、也避免高频刷新系统 UI；
//! - 时间轴按 500ms 节流，播放状态/歌曲信息只在变化时更新；
//! - 所有 Win32/WinRT 调用都通过 `run_on_main_thread` 回到 UI 线程执行；
//! - 封面只读取已有缓存（本地内嵌封面缓存 / 云端封面缓存），不新建图片缓存。

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Sender};
use std::sync::Mutex;
use std::sync::OnceLock;

use tauri::{AppHandle, Manager};

use crate::audio::PlayerState;
use crate::database::repositories::{song_repo, sync_repo};
use crate::state::AppState;
use crate::system::tray;
#[cfg(windows)]
use crate::system::{media_controls, taskbar};

/// 时间轴最小刷新间隔（毫秒）
const TIMELINE_INTERVAL_MS: u64 = 500;

static SENDER: OnceLock<Mutex<Option<Sender<PlayerState>>>> = OnceLock::new();

fn sender_slot() -> &'static Mutex<Option<Sender<PlayerState>>> {
    SENDER.get_or_init(|| Mutex::new(None))
}

/// 启动同步工作线程（只需调用一次）
pub fn init(app: &AppHandle) {
    let (tx, rx) = channel::<PlayerState>();
    if let Ok(mut slot) = sender_slot().lock() {
        *slot = Some(tx);
    }

    let app = app.clone();
    std::thread::Builder::new()
        .name("rustmusic-system-sync".into())
        .spawn(move || {
            let mut last_song: Option<Option<i64>> = None;
            let mut last_playing: Option<bool> = None;
            let mut last_queue_len: usize = usize::MAX;
            let mut last_position: u64 = 0;
            let mut last_duration: u64 = 0;

            while let Ok(ps) = rx.recv() {
                let song_changed = match last_song {
                    None => true,
                    Some(prev) => prev != ps.current_song_id,
                };
                let playing_changed = last_playing != Some(ps.playing);
                let queue_changed = last_queue_len != ps.queue_len;

                if song_changed {
                    last_song = Some(ps.current_song_id);
                }
                if playing_changed {
                    last_playing = Some(ps.playing);
                }
                if queue_changed {
                    last_queue_len = ps.queue_len;
                }

                let has_queue = ps.queue_len > 0;
                let update_playback = song_changed || playing_changed || queue_changed;

                // 时间轴：仅播放中、且位置变化超过 500ms（或换歌/时长变化）才刷新
                let mut timeline: Option<(u64, u64)> = None;
                if timeline_due(
                    ps.playing,
                    song_changed,
                    ps.duration_ms,
                    last_duration,
                    ps.position_ms,
                    last_position,
                ) {
                    timeline = Some((ps.position_ms, ps.duration_ms));
                    last_position = ps.position_ms;
                    last_duration = ps.duration_ms;
                }

                let track = if song_changed {
                    Some(resolve_track(
                        &app,
                        ps.current_song_id,
                        &ps.current_song_title,
                        &ps.current_song_artist,
                    ))
                } else {
                    None
                };

                let title = ps.current_song_title.clone();
                let artist = ps.current_song_artist.clone();
                let playing = ps.playing;
                let update_tray = song_changed || playing_changed || queue_changed;
                let ui_app = app.clone();

                // 没有任何系统 UI 需要更新时，不要派发主线程闭包。
                // 旧实现每 250ms 都 run_on_main_thread 一次，即使什么都没变。
                if track.is_none() && !update_playback && !update_tray && timeline.is_none() {
                    continue;
                }

                let _ = app.run_on_main_thread(move || {
                    if let Some(track) = &track {
                        let title = if track.title.trim().is_empty() {
                            "RustMusic"
                        } else {
                            track.title.as_str()
                        };
                        sync_metadata(title, &track.artist, &track.album, track.cover.as_deref());
                    }
                    if update_playback {
                        sync_playback(playing, has_queue);
                    }
                    if update_tray {
                        tray::update_now_playing(&ui_app, &title, &artist, playing, has_queue);
                    }
                    if let Some((pos, dur)) = timeline {
                        sync_timeline(pos, dur);
                    }
                });
            }
        })
        .ok();
}

/// 由引擎状态事件线程调用：非阻塞投递，避免拖慢播放状态广播
pub fn notify(ps: PlayerState) {
    if let Ok(slot) = sender_slot().lock() {
        if let Some(tx) = slot.as_ref() {
            let _ = tx.send(ps);
        }
    }
}

// ---- 平台适配：Windows 才有 SMTC 与任务栏缩略图按钮 ----

/// 是否需要刷新系统时间轴：换歌/时长变化立即刷新，其余按 500ms 节流且只在播放中刷新。
fn timeline_due(
    playing: bool,
    song_changed: bool,
    duration_ms: u64,
    last_duration_ms: u64,
    position_ms: u64,
    last_position_ms: u64,
) -> bool {
    if duration_ms == 0 {
        return false;
    }
    if song_changed || duration_ms != last_duration_ms {
        return true;
    }
    playing && position_ms.abs_diff(last_position_ms) >= TIMELINE_INTERVAL_MS
}

fn sync_metadata(title: &str, artist: &str, album: &str, cover: Option<&Path>) {
    #[cfg(windows)]
    media_controls::update_metadata(title, artist, album, cover);
    #[cfg(not(windows))]
    {
        let _ = (title, artist, album, cover);
    }
}

fn sync_playback(playing: bool, has_queue: bool) {
    #[cfg(windows)]
    {
        if has_queue {
            media_controls::update_playback(playing, has_queue);
        } else {
            // 队列为空：媒体控制面板显示 Stopped，按钮全部禁用
            media_controls::update_stopped();
        }
        taskbar::update(playing, has_queue);
    }
    #[cfg(not(windows))]
    {
        let _ = (playing, has_queue);
    }
}

fn sync_timeline(position_ms: u64, duration_ms: u64) {
    #[cfg(windows)]
    media_controls::update_timeline(position_ms, duration_ms);
    #[cfg(not(windows))]
    {
        let _ = (position_ms, duration_ms);
    }
}

struct TrackUi {
    title: String,
    artist: String,
    album: String,
    cover: Option<PathBuf>,
}

/// 解析歌曲的专辑与已缓存封面（仅读磁盘，不联网）
fn resolve_track(app: &AppHandle, song_id: Option<i64>, title: &str, artist: &str) -> TrackUi {
    let mut track = TrackUi {
        title: title.to_string(),
        artist: artist.to_string(),
        album: String::new(),
        cover: None,
    };

    let Some(id) = song_id else { return track };
    let Some(state) = app.try_state::<AppState>() else { return track };

    if id >= 0 {
        let info = {
            let Ok(conn) = state.db.conn.lock() else { return track };
            song_repo::get_by_ids(&conn, &[id])
                .ok()
                .and_then(|list| list.into_iter().next())
                .map(|song| {
                    let remote_cover = if song.local_path.is_none() {
                        song.remote_id.as_deref().and_then(|rid| {
                            let pid = song.provider_id.as_deref().unwrap_or("kugou");
                            sync_repo::find_remote_track(&conn, pid, rid)
                                .ok()
                                .flatten()
                                .and_then(|t| t.cover_url)
                        })
                    } else {
                        None
                    };
                    (song.album, song.local_path, song.title, song.artist, remote_cover)
                })
        };
        if let Some((album, local_path, local_title, local_artist, remote_cover)) = info {
            track.album = album;
            if track.title.trim().is_empty() {
                track.title = local_title;
            }
            if track.artist.trim().is_empty() {
                track.artist = local_artist;
            }
            if let Some(path) = local_path {
                track.cover = state.cover_cache.get_or_extract(id, Path::new(&path));
            } else if let Some(url) = remote_cover.filter(|u| !u.trim().is_empty()) {
                let dir = state.data_dir.join("remote_covers");
                let path = crate::providers::kugou::playback::cover_cache_path(&dir, &url);
                if std::fs::metadata(&path).map(|m| m.len() > 0).unwrap_or(false) {
                    track.cover = Some(path);
                }
            }
        }
    } else {
        let row_id = -1_000_000 - id;
        let info = {
            let Ok(conn) = state.db.conn.lock() else { return track };
            sync_repo::find_remote_track_by_row_id(&conn, row_id)
                .ok()
                .flatten()
                .map(|t| (t.album, t.cover_url, t.title, t.artist))
        };
        if let Some((album, cover_url, remote_title, remote_artist)) = info {
            track.album = album;
            if track.title.trim().is_empty() {
                track.title = remote_title;
            }
            if track.artist.trim().is_empty() {
                track.artist = remote_artist;
            }
            if let Some(url) = cover_url.filter(|u| !u.trim().is_empty()) {
                let dir = state.data_dir.join("remote_covers");
                let path = crate::providers::kugou::playback::cover_cache_path(&dir, &url);
                if std::fs::metadata(&path).map(|m| m.len() > 0).unwrap_or(false) {
                    track.cover = Some(path);
                }
            }
        }
    }

    track
}

#[cfg(test)]
mod tests {
    use super::timeline_due;

    #[test]
    fn timeline_updates_on_song_change_or_throttle() {
        // 换歌：立即刷新
        assert!(timeline_due(true, true, 200_000, 180_000, 0, 0));
        // 同曲播放中，进度差 >= 500ms：刷新
        assert!(timeline_due(true, false, 200_000, 200_000, 10_600, 10_000));
        // 进度差不足 500ms：跳过
        assert!(!timeline_due(true, false, 200_000, 200_000, 10_200, 10_000));
        // 暂停时不刷新进度
        assert!(!timeline_due(false, false, 200_000, 200_000, 30_000, 10_000));
        // 时长未知：不刷新
        assert!(!timeline_due(true, true, 0, 0, 0, 0));
    }
}
