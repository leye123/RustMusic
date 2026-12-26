//! 音乐目录监听：文件变化后自动增量扫描。
//!
//! 设计要点：
//! - 全进程一条监听线程，只监听用户添加的音乐目录（递归）；
//! - 事件先做去抖：一次复制/解压会连着产生几十个事件，3 秒内合并成一次扫描；
//! - 扫描复用现有 `Scanner`（与手动扫描同一条路径）。扫描器自带"同一时刻只跑一个"
//!   的保护，所以手动扫描进行中时这里只会顺延，不会并发；
//! - 设置项 `watch_music_dirs` 关闭时不监听任何目录（运行中切换也会生效）。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use notify::{RecursiveMode, Watcher};
use tauri::{AppHandle, Emitter, Manager};

use crate::library::scanner::ScanProgress;
use crate::state::AppState;

/// 去抖窗口：最后一次事件之后再等这么久才扫描
const DEBOUNCE: Duration = Duration::from_secs(3);
/// 扫描器忙时的重试间隔
const RETRY: Duration = Duration::from_secs(2);
/// 目录列表刷新间隔（用户在设置里加目录后不必重启）
const DIR_SYNC: Duration = Duration::from_secs(10);
/// 扫描完成后通知前端刷新列表
pub const EVENT_CHANGED: &str = "library-changed";

static RUNNING: AtomicBool = AtomicBool::new(false);

/// 去抖状态机：单独抽出来便于单测
#[derive(Debug, Default)]
pub struct Debouncer {
    deadline: Option<Instant>,
}

impl Debouncer {
    /// 收到一个文件事件：把截止时间往后推
    pub fn on_event(&mut self, now: Instant) {
        self.deadline = Some(now + DEBOUNCE);
    }

    /// 已经静默足够久，可以扫描了
    pub fn is_due(&self, now: Instant) -> bool {
        self.deadline.is_some_and(|d| now >= d)
    }

    /// 取走待办（调用方负责随后触发扫描或重试）
    pub fn take(&mut self) -> bool {
        let had = self.deadline.is_some();
        self.deadline = None;
        had
    }

    /// 暂停一会儿再看（扫描器忙时用）
    pub fn retry_later(&mut self, now: Instant) {
        self.deadline = Some(now + RETRY);
    }
}

pub fn start(app: AppHandle) {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    let handle = app.clone();
    if let Err(e) = std::thread::Builder::new()
        .name("rustmusic-watch".into())
        .spawn(move || run(handle))
    {
        RUNNING.store(false, Ordering::SeqCst);
        eprintln!("[watch] 启动目录监听线程失败: {e}");
    }
}

/// 当前应当监听的目录（设置项关闭时为空）
fn desired_dirs(app: &AppHandle) -> Vec<PathBuf> {
    let Some(state) = app.try_state::<AppState>() else {
        return Vec::new();
    };
    let enabled = {
        let Ok(conn) = state.db.conn.lock() else {
            return Vec::new();
        };
        crate::database::repositories::settings_repo::get_or(&conn, "watch_music_dirs", "true")
            .map(|v| v == "true")
            .unwrap_or(true)
    };
    if !enabled {
        return Vec::new();
    }
    let Ok(conn) = state.db.conn.lock() else {
        return Vec::new();
    };
    crate::database::repositories::directory_repo::list_directories(&conn)
        .map(|dirs| {
            dirs.into_iter()
                .filter(|d| d.enabled)
                .map(|d| PathBuf::from(d.path))
                .filter(|p| p.is_dir())
                .collect()
        })
        .unwrap_or_default()
}

/// 判断文件系统事件是否涉及音频文件或子目录结构变动：
/// 过滤掉 `.lrc`/`.krc`/`.jpg`/`desktop.ini`/`Thumbs.db` 等非音频伴随文件写入，
/// 避免用户导出/自动缓存同目录歌词时无谓触发全库递归重扫。
fn event_affects_audio_library(event: &notify::Event) -> bool {
    if !(event.kind.is_create() || event.kind.is_modify() || event.kind.is_remove()) {
        return false;
    }
    if event.paths.is_empty() {
        return true;
    }
    event.paths.iter().any(|p| {
        super::metadata::is_supported(p) || p.extension().is_none() || p.is_dir()
    })
}

fn run(app: AppHandle) {
    let (tx, rx) = mpsc::channel::<()>();
    let mut watcher = match notify::recommended_watcher(
        move |res: notify::Result<notify::Event>| {
            // 只关心音频文件或目录层面的增删改；歌词/封面伴随文件与元数据噪声一律忽略
            if let Ok(event) = res {
                if event_affects_audio_library(&event) {
                    let _ = tx.send(());
                }
            }
        },
    ) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("[watch] 创建文件监听器失败（目录监听不可用）: {e}");
            return;
        }
    };

    let mut watched: Vec<PathBuf> = Vec::new();
    let sync_dirs = |watcher: &mut notify::RecommendedWatcher,
                         watched: &mut Vec<PathBuf>,
                         desired: Vec<PathBuf>| {
        for dir in watched.iter().filter(|d| !desired.contains(d)) {
            let _ = watcher.unwatch(dir);
        }
        for dir in desired.iter().filter(|d| !watched.contains(d)) {
            if let Err(e) = watcher.watch(dir, RecursiveMode::Recursive) {
                eprintln!("[watch] 无法监听 {}: {e}", dir.display());
            }
        }
        *watched = desired;
    };

    sync_dirs(&mut watcher, &mut watched, desired_dirs(&app));
    eprintln!("[watch] 目录监听已启动，当前监听 {} 个目录", watched.len());

    let mut debouncer = Debouncer::default();
    let mut last_sync = Instant::now();

    loop {
        match rx.recv_timeout(Duration::from_millis(300)) {
            Ok(()) => debouncer.on_event(Instant::now()),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }

        let now = Instant::now();
        if now.duration_since(last_sync) >= DIR_SYNC {
            last_sync = now;
            let desired = desired_dirs(&app);
            if desired != watched {
                sync_dirs(&mut watcher, &mut watched, desired);
                eprintln!("[watch] 监听目录已更新为 {} 个", watched.len());
            }
        }

        if !debouncer.is_due(now) {
            continue;
        }
        let busy = app
            .try_state::<AppState>()
            .map(|s| s.scanner.is_busy())
            .unwrap_or(true);
        if busy {
            // 手动扫描或上一轮自动扫描还没结束：稍后再看
            debouncer.retry_later(now);
            continue;
        }
        debouncer.take();
        trigger_scan(&app);
    }
}

/// 触发一次自动增量扫描（独立线程，不阻塞监听循环）
fn trigger_scan(app: &AppHandle) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let scanner = state.scanner.clone();
    let handle = app.clone();
    let started = Instant::now();
    let _ = std::thread::Builder::new()
        .name("rustmusic-watch-scan".into())
        .spawn(move || {
            // 进度做 150ms 节流，与手动扫描一致的体验
            let mut last_emit = Instant::now() - Duration::from_secs(1);
            let result = scanner.scan(|progress: ScanProgress| {
                let terminal = progress.finished || progress.cancelled;
                if terminal || last_emit.elapsed() >= Duration::from_millis(150) {
                    last_emit = Instant::now();
                    let _ = handle.emit("scan-progress", progress);
                }
            });
            match result {
                Ok(report) => {
                    eprintln!(
                        "[watch] 自动扫描完成（{:.1}s）：扫描 {} 新增 {} 更新 {} 删除 {} 跳过 {}",
                        started.elapsed().as_secs_f32(),
                        report.scanned,
                        report.added,
                        report.updated,
                        report.removed,
                        report.skipped
                    );
                    let _ = handle.emit(EVENT_CHANGED, report);
                }
                Err(e) => eprintln!("[watch] 自动扫描失败: {e}"),
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debouncer_coalesces_events_into_one_scan() {
        let mut d = Debouncer::default();
        let t0 = Instant::now();
        assert!(!d.is_due(t0), "没有事件时不应该触发");

        // 连续三个事件：截止时间被不断后推，只在最后一次之后再等一个窗口
        d.on_event(t0);
        d.on_event(t0 + Duration::from_secs(1));
        d.on_event(t0 + Duration::from_secs(2));
        assert!(!d.is_due(t0 + Duration::from_secs(3)), "事件后 3s 内不应触发");
        assert!(d.is_due(t0 + Duration::from_secs(5) + Duration::from_millis(1)));
        assert!(d.take(), "到点应取走待办");
        assert!(!d.is_due(t0 + Duration::from_secs(10)), "取走后不应再次触发");
    }

    #[test]
    fn debouncer_retry_keeps_pending() {
        let mut d = Debouncer::default();
        let t0 = Instant::now();
        d.on_event(t0);
        assert!(d.is_due(t0 + Duration::from_secs(4)));
        d.retry_later(t0 + Duration::from_secs(4));
        assert!(!d.is_due(t0 + Duration::from_secs(4)), "重试应重新计时");
        assert!(d.is_due(t0 + Duration::from_secs(6) + Duration::from_millis(1)));
    }

    /// 真实文件系统事件（本机可用性验证；CI 上没有桌面也可运行）
    #[test]
    fn notify_delivers_write_events() {
        let dir = std::env::temp_dir().join(format!("rustmusic_watch_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let (tx, rx) = mpsc::channel::<()>();
        let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            if res.is_ok() {
                let _ = tx.send(());
            }
        })
        .expect("创建监听器失败");
        watcher.watch(&dir, RecursiveMode::Recursive).expect("监听失败");

        std::fs::write(dir.join("a.txt"), b"hello").expect("写文件失败");
        let got = rx.recv_timeout(Duration::from_secs(10)).is_ok();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(got, "写入文件后应收到监听事件");
    }

    #[test]
    fn event_filter_ignores_lyrics_and_images_but_keeps_audio_and_dirs() {
        use notify::event::{CreateKind, EventKind};

        let mk = |path: &str| {
            notify::Event::new(EventKind::Create(CreateKind::File)).add_path(PathBuf::from(path))
        };
        assert!(event_affects_audio_library(&mk("C:/Music/track.flac")));
        assert!(event_affects_audio_library(&mk("C:/Music/track.MP3")));
        assert!(event_affects_audio_library(&mk("C:/Music/NewAlbumFolder")));
        assert!(!event_affects_audio_library(&mk("C:/Music/track.krc")));
        assert!(!event_affects_audio_library(&mk("C:/Music/track.lrc")));
        assert!(!event_affects_audio_library(&mk("C:/Music/cover.jpg")));
        assert!(!event_affects_audio_library(&mk("C:/Music/Thumbs.db")));
    }
}
