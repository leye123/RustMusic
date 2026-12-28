pub mod audio;
pub mod cache;
pub mod commands;
pub mod database;
pub mod domain;
pub mod error;
pub mod library;
pub mod lyrics;
pub mod visual;
pub mod visualizer;
pub mod providers;
pub mod services;
pub mod state;
pub mod storage;
pub mod system;

use std::sync::Arc;

use serde::Serialize;
use tauri::{Emitter, Manager};

use crate::commands::audio_center as audio_center_commands;
use crate::commands::library as library_commands;
use crate::commands::player as player_commands;
use crate::commands::manage as manage_commands;
use crate::commands::media as media_commands;
use crate::commands::lyrics as lyrics_commands;
use crate::commands::provider as provider_commands;
use crate::commands::sync as sync_commands;
use crate::commands::system as system_commands;
use crate::commands::auth as auth_commands;
use crate::commands::storage as storage_commands;
use crate::commands::updater as updater_commands;
use crate::database::{connection::database_path, repositories::settings_repo, Db};
use crate::state::AppState;
use crate::system::{hotkey, tray, window as window_state};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub name: &'static str,
    pub version: &'static str,
    pub phase: &'static str,
}

/// 真实的后端信息查询命令，用于验证前端 <-> Rust IPC 链路。
#[tauri::command]
fn get_app_info() -> AppInfo {
    AppInfo {
        name: "RustMusic",
        version: env!("CARGO_PKG_VERSION"),
        phase: "Phase 9 - 系统级媒体集成",
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Windows 上 WebView2 需要一个确保可写的 User Data Folder：
    // 优先使用便携同级目录（前提是确实可写）；若程序被置于受保护只读目录（如 Program Files），
    // 自动回退到当前用户 `%LOCALAPPDATA%\com.rustmusic.app\webview-data`，彻底防止启动失败。
    #[cfg(windows)]
    {
        if std::env::var_os("WEBVIEW2_USER_DATA_FOLDER").is_none() {
            let exe_candidate = std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|d| d.join("webview-data")))
                .filter(|dir| crate::storage::ensure_writable(dir).is_ok());
            let local_fallback = std::env::var_os("LOCALAPPDATA")
                .or_else(|| std::env::var_os("APPDATA"))
                .filter(|v| !v.is_empty())
                .map(|p| std::path::PathBuf::from(p).join("com.rustmusic.app").join("webview-data"))
                .filter(|dir| crate::storage::ensure_writable(dir).is_ok());
            if let Some(dir) = exe_candidate.or(local_fallback) {
                std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", &dir);
            }
        }
        // 在首个 WebView2 窗口创建前注入单渲染进程共享、缓存裁剪及可选极致低内存参数
        crate::system::lifecycle::configure_webview2_process_args();
    }

    tauri::Builder::default()
        // 单实例必须最先注册：第二个实例会把启动参数转交给已运行的进程，然后自己退出。
        // 否则二次启动会开出第二个实例，两边各持一个音频输出设备，互相抢设备。
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            crate::system::lifecycle::show_main_window(app);
        }))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            let base_dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
            // 支持通过环境变量 RUSTMUSIC_DATA_DIR 覆盖数据目录（调试或受限沙箱环境可用）；
            // 否则读取默认目录下的 storage.json 指针。
            let mut data_dir = std::env::var_os("RUSTMUSIC_DATA_DIR")
                .filter(|v| !v.is_empty())
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| storage::resolve_data_dir(&base_dir));
            let mut db = Db::open(database_path(&data_dir));
            if let Err(ref first_err) = db {
                if data_dir != base_dir {
                    // 自定义目录不可用（外接盘未插、网络盘断开、或安全软件拦截）：
                    // 记录真实原因后回落到默认目录，指针保留，下次仍会尝试自定义位置
                    let diag = crate::database::connection::diagnose_open_error(&database_path(&data_dir));
                    eprintln!(
                        "[storage] 自定义数据目录不可用（{}）：{}（{}），本次使用默认目录",
                        data_dir.display(),
                        first_err,
                        diag
                    );
                    data_dir = base_dir.clone();
                    db = Db::open(database_path(&data_dir));
                }
            }
            let db = match db {
                Ok(db) => db,
                Err(e) => {
                    let diag = crate::database::connection::diagnose_open_error(&database_path(&data_dir));
                    // 数据目录不可写（只读 / 权限不足 / 安全软件拦截）时把真实系统原因一起输出
                    eprintln!(
                        "[storage] 无法打开音乐库数据库：{}（{}）\n  数据目录：{}\n  请确认该目录可写，且安全软件未拦截本程序访问 AppData。",
                        e,
                        diag,
                        data_dir.display()
                    );
                    return Err(format!(
                        "无法打开音乐库数据库（{}；{}）。数据目录：{}。",
                        e,
                        diag,
                        data_dir.display()
                    )
                    .into());
                }
            };
            std::fs::create_dir_all(&data_dir).ok();
            // 封面走 asset 协议渲染，而 tauri.conf.json 的 scope 是静态的：
            // 用户把数据目录迁到别的盘（或本例迁到 %TEMP%）后，
            // 静态 scope 覆盖不到，封面请求会被 403 拒绝（实测日志确认）。
            // 这里按实际数据目录动态放行，迁移后无需再改配置。
            if let Err(e) = app.asset_protocol_scope().allow_directory(&data_dir, true) {
                eprintln!("[asset] 无法把数据目录加入资源协议 scope：{}", e);
            }
            // 频谱分析线程：全进程唯一一条，切歌不重建；关闭频谱时只休眠不计算
            crate::visualizer::analyzer::spawn(app.handle().clone());
            let state = AppState::new(Arc::new(db), &data_dir);
            // 恢复上次的队列 / 音量 / 播放模式（不自动播放）
            crate::services::playback_state::restore(&state);
            // 队列自愈：库里已经不存在的曲目（删歌、换盘、旧版本残留）在启动时清掉，
            // 否则队列面板里会留下点了没反应的行
            let pruned = state.prune_queue();
            if pruned > 0 {
                eprintln!("[queue] 启动时剔除 {} 首已不存在的曲目", pruned);
            }

            // 启动 250ms 播放状态事件推送（低频 IPC）
            // 播放历史写入需要的 DB 句柄（在 state 被 manage 移走前克隆）
            let history_db = state.db.clone();
            let state_queue = state.queue_songs.clone();

            if let Some(engine) = &state.audio {
                let handle = app.handle().clone();
                // 记录"切歌"时的播放历史（含云端歌曲、自动连播、跳过后的下一首）
                // 只有真正播放满 5 秒才计入历史：
                // 避免"播放整个队列"时把尚未听过的歌瞬间写进最近播放。
                let recorded_id: Arc<std::sync::Mutex<Option<i64>>> =
                    Arc::new(std::sync::Mutex::new(None));
                // 云端预取：切歌时把队列里紧随其后的云端曲目提前解析+缓存（支持酷狗与网易云）
                let prefetch_db = state.db.clone();
                let prefetch_kugou = state.providers.kugou_community_auth().clone();
                let prefetch_netease = state.providers.netease_auth().clone();
                let prefetch_dir =
                    crate::providers::kugou::playback::audio_cache_dir(&state.data_dir);
                let prefetch_seen: Arc<std::sync::Mutex<Option<i64>>> =
                    Arc::new(std::sync::Mutex::new(None));

                // (song_id, 最新位置, 上次落库时间)：续播用的进度，5 秒节流
                let saved_pos: Arc<std::sync::Mutex<(Option<i64>, u64, std::time::Instant)>> =
                    Arc::new(std::sync::Mutex::new((None, 0, std::time::Instant::now())));
                engine.start_state_events(Box::new(move |ps| {
                    // 定向推送：只发给当前真正可见的窗口，绝不每秒 4 次唤醒处于低内存态的隐藏窗口
                    if crate::system::lifecycle::main_window_visible() {
                        let _ = handle.emit_to(
                            crate::system::lifecycle::MAIN,
                            "player-state",
                            ps.clone(),
                        );
                    }
                    if crate::system::mini::is_visible(&handle) {
                        let _ = handle.emit_to(
                            crate::system::mini::LABEL,
                            "player-state",
                            ps.clone(),
                        );
                    }
                    if crate::system::desktop_lyrics::is_visible() {
                        let _ = handle.emit_to(
                            crate::system::desktop_lyrics::LABEL,
                            "player-state",
                            ps.clone(),
                        );
                    }
                    // 统一同步到托盘 / 任务栏缩略图 / Windows SMTC（内部做差异与节流）
                    crate::system::state_sync::notify(ps.clone());

                    // ---- 每曲播放位置（续播用）----
                    // 播放中每 5 秒落一次；切歌时把上一首的最终位置补存一次。
                    // 放在"记播放历史（满 5 秒）"之前：短音频也要留下进度。
                    if let Some(id) = ps.current_song_id {
                        if let Ok(mut slot) = saved_pos.lock() {
                            let (last_id, last_pos, last_at) = &mut *slot;
                            if *last_id == Some(id) {
                                *last_pos = ps.position_ms;
                                if ps.playing
                                    && ps.position_ms > 3_000
                                    && last_at.elapsed() >= std::time::Duration::from_secs(5)
                                {
                                    *last_at = std::time::Instant::now();
                                    if let Ok(conn) = history_db.conn.lock() {
                                        let _ = crate::database::repositories::track_position_repo::save(
                                            &conn, id, ps.position_ms,
                                        );
                                    }
                                }
                            } else {
                                if let Some(prev) = *last_id {
                                    if *last_pos > 3_000 {
                                        if let Ok(conn) = history_db.conn.lock() {
                                            let _ = crate::database::repositories::track_position_repo::save(
                                                &conn, prev, *last_pos,
                                            );
                                        }
                                    }
                                }
                                *last_id = Some(id);
                                *last_pos = ps.position_ms;
                                *last_at = std::time::Instant::now();
                            }
                        }
                    }

                    // ---- 云端预取下一首 ----
                    // 下一首是云端歌时，切歌现场解析要 1 秒多，期间环形缓冲会被放干。
                    // 这里在当前曲一开始播时就把它缓存好，切过去直接命中缓存。
                    if let Some(id) = ps.current_song_id {
                        let changed = prefetch_seen
                            .lock()
                            .map(|mut seen| {
                                if *seen == Some(id) {
                                    false
                                } else {
                                    *seen = Some(id);
                                    true
                                }
                            })
                            .unwrap_or(false);
                        if changed {
                            // 若新切换的曲目或当前输出设备绑定了专属音效预设，自动热切换
                            if let Some(st) = handle.try_state::<AppState>() {
                                if let Some(eng) = &st.audio {
                                    crate::commands::audio_center::apply_auto_preset_for_song(
                                        &st.db, eng, id,
                                    );
                                }
                            }
                            let next = state_queue.lock().ok().and_then(|q| {
                                let idx = q.iter().position(|s| s.id == id)?;
                                q.get(idx + 1)
                                    .filter(|s| {
                                        s.source_type == crate::domain::song::SourceType::Remote
                                    })
                                    .cloned()
                            });
                            if let Some(song) = next {
                                if let Some(remote_id) = song.remote_id {
                                    let pid = song.provider_id.unwrap_or_else(|| "kugou".to_string());
                                    let kugou = prefetch_kugou.clone();
                                    let netease = prefetch_netease.clone();
                                    let db = prefetch_db.clone();
                                    let dir = prefetch_dir.clone();
                                    tauri::async_runtime::spawn(async move {
                                        let started = std::time::Instant::now();
                                        let fut = async {
                                            if pid == "netease" {
                                                crate::providers::netease::playback::ensure_cached_audio_async(
                                                    &netease, &db, &dir, &remote_id,
                                                )
                                                .await
                                            } else {
                                                crate::providers::kugou::playback::ensure_cached_audio_async(
                                                    &kugou, &db, &dir, &remote_id,
                                                )
                                                .await
                                            }
                                        };
                                        match tokio::time::timeout(
                                            std::time::Duration::from_secs(25),
                                            fut,
                                        )
                                        .await
                                        {
                                            Ok(Ok(_)) => eprintln!(
                                                "[prefetch] 下一首已就绪（{:.1}s）：{}:{}",
                                                started.elapsed().as_secs_f32(),
                                                pid,
                                                remote_id
                                            ),
                                            Ok(Err(e)) => eprintln!("[prefetch] 跳过：{}", e),
                                            Err(_) => eprintln!("[prefetch] 超时，放弃"),
                                        }
                                    });
                                }
                            }
                        }
                    }

                    let Some(id) = ps.current_song_id else { return; };
                    if ps.position_ms < 5_000 {
                        return;
                    }
                    let should_record = recorded_id
                        .lock()
                        .map(|mut g| {
                            if *g == Some(id) {
                                false
                            } else {
                                *g = Some(id);
                                true
                            }
                        })
                        .unwrap_or(false);
                    if !should_record {
                        return;
                    }

                    // 持久化当前索引，重启后能从同一首恢复
                    if let Ok(q) = state_queue.lock() {
                        if let Some(idx) = q.iter().position(|s| s.id == id) {
                            if let Ok(conn) = history_db.conn.lock() {
                                let _ = crate::services::playback_state::save_queue(&conn, &q, idx);
                            }
                        }
                    }

                    if let Ok(conn) = history_db.conn.lock() {
                        if id >= 0 {
                            let _ = crate::database::repositories::song_repo::record_play(&conn, id);
                        } else {
                            let row_id = -1_000_000 - id;
                            if let Ok(Some(track)) =
                                crate::database::repositories::sync_repo::find_remote_track_by_row_id(&conn, row_id)
                            {
                                let _ = crate::database::repositories::sync_repo::record_remote_play(&conn, &track);
                            }
                        }
                    }
                }));
                // 播放错误（如歌曲因版权限制被跳过）推送到前端
                let err_handle = app.handle().clone();
                engine.start_error_events(Box::new(move |msg| {
                    let _ = err_handle.emit("player-error", msg);
                }));
            }

            // 恢复酷狗与网易云社区登录会话（凭据均 DPAPI 加密存用户数据目录，不写入 SQLite）
            state.providers.kugou_community_auth().init_data_dir(data_dir.clone());
            state.providers.netease_auth().init_data_dir(data_dir.clone());

            app.manage(state);
            app.manage(crate::system::updater::UpdaterState::default());

            // 恢复所有 7 大音频处理模块设置（EQ / 音效链 / ReplayGain / 淡入淡出 / 声道 / 频谱 / 输出与重采样）
            if let Some(s) = app.try_state::<AppState>() {
                crate::commands::audio_center::restore_all_audio_settings(&s);
            }

            // 先注册生命周期全局句柄，确保窗口子类回调从首帧即可安全触发恢复刷新
            crate::system::lifecycle::init_app(app.handle());

            // 恢复窗口状态
            if let Some(window) = app.get_webview_window("main") {
                if let Some(s) = app.try_state::<AppState>() {
                    window_state::restore_window_state(&window, &s);
                }
                // 圆角要在恢复尺寸之后应用：区域按窗口实际尺寸算，
                // 顺序反了会先按默认尺寸裁一刀再重算。
                #[cfg(windows)]
                crate::system::window_shape::apply(&window);
                // 关闭按钮：按设置最小化到托盘或退出。
                // 每次关闭都重新读设置：旧实现只在启动时读一次，
                // 在设置页改完「关闭按钮行为」必须重启应用才生效。
                let window_clone = window.clone();
                let app_handle = app.handle().clone();
                window.on_window_event(move |event| {
                    // 尺寸/DPI 变了要重算圆角区域；最大化与全屏要恢复直角
                    #[cfg(windows)]
                    {
                        if matches!(
                            event,
                            tauri::WindowEvent::Resized(_)
                                | tauri::WindowEvent::ScaleFactorChanged { .. }
                        ) {
                            crate::system::window_shape::apply(&window_clone);
                        }
                    }
                    if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                        let minimize = app_handle
                            .try_state::<AppState>()
                            .and_then(|s| {
                                let conn = s.db.conn.lock().ok()?;
                                Some(
                                    settings_repo::get_or(&conn, "minimize_to_tray", "true")
                                        .ok()?
                                        == "true",
                                )
                            })
                            .unwrap_or(true);
                        if minimize {
                            api.prevent_close();
                            let _ = window_clone.hide();
                        }
                    }
                });
            }

            // 迷你播放器窗口改为懒创建：第一次悬停托盘图标时才建（见 system::mini）。
            // 启动就建一个隐藏 WebView 等于常驻一个渲染进程，实测多约 26 MB 私有内存。

            // 创建系统托盘 + 注册全局快捷键（逐项注册并记录冲突状态供设置页诊断与改键）
            let _ = tray::setup_tray(app.handle());
            hotkey::register_hotkeys(app.handle());

            // 系统级控制入口：状态同步（托盘/SMTC/任务栏）、任务栏缩略图按钮、系统媒体控制
            crate::system::init(app.handle());
            // 加载托盘悬停弹出迷你播放器设置（默认关闭，仅主动点击「迷你播放器」进入灵动岛）
            crate::system::mini::load_from_settings(app.handle());
            // 若用户上次开启了桌面悬浮歌词，则延迟懒恢复显示
            crate::system::desktop_lyrics::restore_on_startup(app.handle());

            // 音乐目录监听：文件变化 3 秒去抖后自动增量扫描（设置项可关闭）
            crate::library::watcher::start(app.handle().clone());

            // 后台定期静默续期云平台登录凭据（每 3 天按需续期，每 12 小时检查一次；
            // 启动延迟 8 秒以免抢占首屏资源，失败绝不清除本地凭据）
            if let Some(s) = app.try_state::<AppState>() {
                let kg_auth = s.providers.kugou_community_auth().clone();
                let ne_auth = s.providers.netease_auth().clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(8)).await;
                    loop {
                        kg_auth.auto_refresh_if_due().await;
                        ne_auth.auto_refresh_if_due().await;
                        tokio::time::sleep(std::time::Duration::from_secs(12 * 3600)).await;
                    }
                });
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_app_info,
            library_commands::add_music_directory,
            library_commands::remove_music_directory,
            library_commands::list_music_directories,
            library_commands::scan_music,
            library_commands::cancel_scan,
            library_commands::query_songs,
            library_commands::recently_added,
            library_commands::song_count,
            library_commands::delete_songs,
            library_commands::count_hidden_paths,
            library_commands::clear_hidden_paths,
            library_commands::list_albums,
            library_commands::list_artists,
            library_commands::songs_in_album,
            library_commands::songs_by_artist,
            player_commands::play_all,
            player_commands::play_song,
            player_commands::play_remote_song,
            player_commands::play_playlist,
            player_commands::play_local_ids,
            player_commands::play_remote_ids,
            player_commands::play_index,
            player_commands::get_queue,
            player_commands::queue_add_local,
            player_commands::queue_add_remote,
            player_commands::queue_remove,
            player_commands::queue_move,
            player_commands::queue_clear,
            player_commands::get_remote_playlist_tracks,
            player_commands::play,
            player_commands::pause,
            player_commands::stop,
            player_commands::next,
            player_commands::previous,
            player_commands::seek,
            player_commands::set_volume,
            player_commands::set_muted,
            player_commands::set_play_mode,
            player_commands::get_player_state,
            player_commands::get_current_song,
            player_commands::get_recently_played,
            player_commands::clear_recent_plays,
            player_commands::get_cloud_shuffle_summary,
            player_commands::preview_cloud_shuffle,
            player_commands::play_cloud_tracks_batch,
            manage_commands::create_playlist,
            manage_commands::rename_playlist,
            manage_commands::delete_playlist,
            manage_commands::list_playlists,
            manage_commands::playlist_songs,
            manage_commands::add_to_playlist,
            manage_commands::add_remote_to_playlist,
            manage_commands::remove_from_playlist,
            manage_commands::move_in_playlist,
            manage_commands::add_favorite,
            manage_commands::remove_favorite,
            manage_commands::is_favorite,
            manage_commands::get_favorites,
            manage_commands::add_favorites_batch,
            manage_commands::favorite_remote_songs,
            manage_commands::unfavorite_remote_song,
            manage_commands::favorite_remote_ids,
            manage_commands::remove_favorites_batch,
            manage_commands::get_recently_added,
            media_commands::get_lyrics,
            media_commands::get_current_lyrics,
            media_commands::get_lyric_offset,
            media_commands::set_lyric_offset,
            media_commands::export_song_lyrics,
            media_commands::export_song_audio,
            media_commands::export_song_bundle,
            media_commands::reveal_file_in_explorer,
            lyrics_commands::import_song_lyrics,
            lyrics_commands::import_song_translation,
            lyrics_commands::save_song_translations,
            lyrics_commands::fetch_platform_lyrics,
            lyrics_commands::clear_song_lyric_binding,
            lyrics_commands::read_song_audio_tags,
            lyrics_commands::search_local_lyrics,
            lyrics_commands::get_lyric_display_settings,
            lyrics_commands::set_lyric_display_settings,
            lyrics_commands::get_desktop_lyrics_config,
            lyrics_commands::set_desktop_lyrics_config,
            lyrics_commands::toggle_desktop_lyrics,
            lyrics_commands::set_desktop_lyrics_visible,
            lyrics_commands::set_desktop_lyrics_locked,
            lyrics_commands::set_desktop_lyrics_click_through,
            lyrics_commands::is_desktop_lyrics_visible,
            lyrics_commands::open_lyrics_settings,
            storage_commands::get_storage_info,
            storage_commands::migrate_storage,
            storage_commands::open_storage_dir,
            storage_commands::restart_app,
            crate::system::mini::mini_set_interacting,
            crate::system::mini::mini_set_pinned,
            crate::system::mini::mini_hide,
            crate::system::mini::mini_enter_island,
            crate::system::mini::mini_exit_island,
            crate::system::mini::mini_set_expanded,
            crate::system::mini::mini_get_mode,
            storage_commands::clear_cache,
            media_commands::get_cover,
            media_commands::get_current_cover,
            media_commands::backfill_remote_covers,
            media_commands::remote_cover_paths,
            media_commands::prefetch_remote_covers,
            media_commands::clear_cover_cache,
            crate::commands::visual::get_album_visual,
            crate::commands::visual::set_spectrum_enabled,
            crate::commands::visual::is_spectrum_enabled,
            crate::commands::visual::get_custom_background,
            crate::commands::visual::set_custom_background,
            crate::commands::visual::import_custom_background_image,
            crate::commands::visual::clear_custom_background_image,
            provider_commands::list_providers,
            provider_commands::get_provider_status,
            provider_commands::provider_login,
            provider_commands::provider_logout,
            provider_commands::provider_sync,
            sync_commands::get_remote_favorites,
            sync_commands::get_remote_playlists,
            sync_commands::get_remote_tracks,
            sync_commands::get_sync_history,
            sync_commands::sync_provider_with_report,
            sync_commands::sync_kugou,
            sync_commands::search_kugou_songs,
            sync_commands::sync_netease,
            sync_commands::search_netease_songs,
            system_commands::get_app_settings,
            system_commands::set_theme,
            system_commands::set_exit_behavior,
            system_commands::set_minimize_to_tray,
            system_commands::set_watch_music_dirs,
            system_commands::set_resume_position,
            system_commands::set_suspend_on_hide,
            system_commands::set_low_memory_mode,
            system_commands::set_mini_hover_enabled,
            system_commands::set_sleep_timer,
            system_commands::get_sleep_timer,
            system_commands::save_window_state,
            system_commands::set_window_bg_color,
            system_commands::minimize_to_tray,
            system_commands::show_main_window,
            system_commands::list_output_devices,
            system_commands::get_output_device,
            system_commands::set_replaygain_mode,
            system_commands::set_audio_quality,
            system_commands::set_netease_audio_quality,
            system_commands::set_output_device,
            system_commands::get_eq_meta,
            system_commands::get_eq_settings,
            system_commands::set_eq_settings,
            audio_center_commands::get_eq_frequency_response,
            audio_center_commands::set_eq_mode,
            audio_center_commands::export_eq_config,
            audio_center_commands::import_eq_config,
            audio_center_commands::get_effects_settings,
            audio_center_commands::set_effects_settings,
            audio_center_commands::get_effect_descriptors,
            audio_center_commands::get_preset_catalog,
            audio_center_commands::apply_audio_preset,
            audio_center_commands::save_custom_preset,
            audio_center_commands::delete_custom_preset,
            audio_center_commands::duplicate_audio_preset,
            audio_center_commands::rename_custom_preset,
            audio_center_commands::bind_preset_to_device,
            audio_center_commands::bind_preset_to_song,
            audio_center_commands::reset_audio_presets,
            audio_center_commands::export_audio_presets,
            audio_center_commands::import_audio_presets,
            audio_center_commands::get_replaygain_settings,
            audio_center_commands::set_replaygain_settings,
            audio_center_commands::get_song_loudness_info,
            audio_center_commands::analyze_song_loudness,
            audio_center_commands::analyze_album_loudness,
            audio_center_commands::scan_library_loudness,
            audio_center_commands::cancel_loudness_scan,
            audio_center_commands::list_analyzed_loudness,
            audio_center_commands::get_transition_settings,
            audio_center_commands::set_transition_settings,
            audio_center_commands::get_channel_settings,
            audio_center_commands::set_channel_settings,
            audio_center_commands::get_spectrum_config,
            audio_center_commands::set_spectrum_config,
            audio_center_commands::get_output_settings,
            audio_center_commands::set_output_settings,
            audio_center_commands::get_platform_output_capabilities,
            audio_center_commands::get_audio_pipeline_status,
            audio_center_commands::reset_audio_clip_counter,
            audio_center_commands::save_device_audio_profile,
            audio_center_commands::export_master_audio_config,
            audio_center_commands::import_master_audio_config,
            system_commands::get_global_shortcuts,
            system_commands::set_global_shortcuts_enabled,
            system_commands::update_global_shortcut,
            system_commands::reset_global_shortcuts,
            system_commands::set_global_shortcuts_recording,
            updater_commands::get_update_settings,
            updater_commands::set_update_settings,
            updater_commands::probe_update_routes,
            updater_commands::check_for_update,
            updater_commands::download_update,
            updater_commands::install_update,
            auth_commands::get_community_login_enabled,
            auth_commands::set_community_login_enabled,
            auth_commands::get_login_session,
            auth_commands::send_captcha,
            auth_commands::login_by_captcha,
            auth_commands::login_by_password,
            auth_commands::refresh_login,
            auth_commands::get_login_session_status,
            auth_commands::community_logout,
            auth_commands::qr_get_code,
            auth_commands::qr_check_state,
            auth_commands::netease_get_community_login_enabled,
            auth_commands::netease_set_community_login_enabled,
            auth_commands::netease_get_login_session,
            auth_commands::netease_get_login_session_status,
            auth_commands::netease_logout,
            auth_commands::netease_qr_get_code,
            auth_commands::netease_qr_check_state,
        ])
        .build(tauri::generate_context!())
        .expect("error while building RustMusic")
        .run(|app, event| {
            // 退出前释放 COM 与系统事件订阅
            if let tauri::RunEvent::Exit = event {
                // 顺手把当前进度落库：直接退出（不走暂停）时续播才准确
                if let Some(state) = app.try_state::<AppState>() {
                    let ps = state.player_state();
                    if let (Some(id), pos) = (ps.current_song_id, ps.position_ms) {
                        if pos > 3_000 {
                            if let Ok(conn) = state.db.conn.lock() {
                                let _ =
                                    crate::database::repositories::track_position_repo::save(
                                        &conn, id, pos,
                                    );
                            }
                        }
                    }
                }
                crate::system::desktop_lyrics::shutdown(app);
                crate::system::shutdown();
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_info_returns_real_metadata() {
        let info = get_app_info();
        assert_eq!(info.name, "RustMusic");
        assert_eq!(info.version, env!("CARGO_PKG_VERSION"));
        assert!(info.phase.contains("Phase 9"));
    }

    #[test]
    fn app_error_serializes() {
        use crate::error::AppError;
        let e = AppError::new("TEST_CODE", "test message");
        let json = serde_json::to_string(&e).unwrap();
        assert!(json.contains("TEST_CODE"));
        assert!(json.contains("test message"));
    }
}
