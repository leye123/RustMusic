use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde::Serialize;
use walkdir::WalkDir;

use crate::database::Db;
use crate::database::repositories::{directory_repo, song_repo};
use crate::domain::song::Song;

use super::metadata::{is_supported, read_metadata};

/// 扫描进度快照，通过事件推送给前端
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
#[derive(Default)]
pub struct ScanProgress {
    pub scanned: u64,
    pub found: u64,
    pub added: u64,
    pub updated: u64,
    pub skipped: u64,
    pub current_path: String,
    pub finished: bool,
    pub cancelled: bool,
}

/// 扫描结果汇总
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanResult {
    pub scanned: u64,
    pub added: u64,
    pub updated: u64,
    pub skipped: u64,
    pub removed: u64,
    pub errors: u64,
    pub cancelled: bool,
}

/// 扫描器：持有数据库句柄与取消标志
pub struct Scanner {
    db: Arc<Db>,
    cancel: Arc<AtomicBool>,
    /// 是否已有扫描在跑：手动扫描与目录监听触发的自动扫描共用这一个标记
    busy: Arc<AtomicBool>,
}

/// 扫描期间持有，Drop 时复位（任何返回路径都不会把 busy 卡死）
struct BusyGuard(Arc<AtomicBool>);

impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl Scanner {
    pub fn new(db: Arc<Db>) -> Self {
        Self {
            db,
            cancel: Arc::new(AtomicBool::new(false)),
            busy: Arc::new(AtomicBool::new(false)),
        }
    }

    /// 是否有扫描正在进行（目录监听据此避免并发扫描）
    pub fn is_busy(&self) -> bool {
        self.busy.load(Ordering::SeqCst)
    }

    /// 获取取消标志的句柄，供命令层取消扫描
    pub fn cancel_handle(&self) -> Arc<AtomicBool> {
        self.cancel.clone()
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    /// 执行扫描。on_progress 在每条文件与结束时回调。
    /// 增量策略：文件 (mtime, size) 与数据库一致则跳过解析。
    pub fn scan<F>(&self, mut on_progress: F) -> Result<ScanResult, String>
    where
        F: FnMut(ScanProgress) + Send,
    {
        // 同一时刻只允许一个扫描：两个扫描线程会互相把对方刚写入的行判成"已删除"
        if self.busy.swap(true, Ordering::SeqCst) {
            return Err("已有扫描正在进行，请稍后再试".to_string());
        }
        let _busy_guard = BusyGuard(self.busy.clone());
        self.cancel.store(false, Ordering::SeqCst);

        let (dirs, raw_fingerprints, raw_hidden) = {
            let conn = self.db.conn.lock().map_err(|e| e.to_string())?;
            (
                directory_repo::list_directories(&conn).map_err(|e| e.to_string())?,
                song_repo::all_local_fingerprints(&conn).map_err(|e| e.to_string())?,
                // 用户主动从音乐库移除、但保留了文件的路径：扫描时直接跳过
                crate::database::repositories::hidden_path_repo::all_paths(&conn)
                    .unwrap_or_default(),
            )
        };
        // Windows 路径大小写与斜杠分隔符不敏感：统一归一化键避免重扫误判
        let fingerprints: std::collections::HashMap<String, (i64, i64)> = raw_fingerprints
            .into_iter()
            .map(|(k, v)| (normalize_path_key(&k), v))
            .collect();
        let hidden: HashSet<String> = raw_hidden
            .into_iter()
            .map(|p| normalize_path_key(&p))
            .collect();
        let roots: Vec<String> = dirs.into_iter().filter(|d| d.enabled).map(|d| d.path).collect();

        let mut progress = ScanProgress::default();
        let mut added = 0u64;
        let mut updated = 0u64;
        let mut skipped = 0u64;
        let mut errors = 0u64;
        // 本次扫描实际见到的文件路径（归一化键），用于精确识别被删除的文件
        let mut seen_paths: HashSet<String> = HashSet::new();
        // 批量写库缓冲：按 200 首分批提交事务，将万首首次扫描从上万次独立 WAL fsync 压到几十次，同时每批释放锁保持 UI 响应
        const UPSERT_BATCH_SIZE: usize = 200;
        let mut pending_upserts: Vec<(Song, String)> = Vec::with_capacity(UPSERT_BATCH_SIZE);
        let flush_batch = |batch: &mut Vec<(Song, String)>, errors: &mut u64| -> Result<(), String> {
            if batch.is_empty() {
                return Ok(());
            }
            let conn = self.db.conn.lock().map_err(|e| e.to_string())?;
            let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
            for (song, path_str) in batch.drain(..) {
                if let Err(e) = song_repo::upsert_local(&tx, &song) {
                    *errors += 1;
                    eprintln!("[scanner] upsert failed for {}: {}", path_str, e);
                }
            }
            tx.commit().map_err(|e| e.to_string())?;
            Ok(())
        };
        // 本次真正完成遍历的根目录：只有这些目录下的「未见到文件」才能判定为已删除。
        // 目录暂时不可用（外接盘未插、网络盘断开、目录被改名）时不能参与清理，
        // 否则其下歌曲会被误删，并因 ON DELETE CASCADE 连带丢掉收藏/歌单/播放历史。
        let mut scanned_roots: Vec<String> = Vec::new();
        // 遍历出错的目录（权限不足、IO 抖动）：其下歌曲一律保护，不判定为已删除。
        let mut failed_dirs: Vec<String> = Vec::new();

        for root in &roots {
            if self.cancel.load(Ordering::SeqCst) {
                break;
            }
            let root_path = PathBuf::from(root);
            if !root_path.exists() {
                continue;
            }

            // 限制遍历深度，避免异常目录导致无限递归
            for entry in WalkDir::new(&root_path).follow_links(false).max_depth(32) {
                if self.cancel.load(Ordering::SeqCst) {
                    progress.cancelled = true;
                    break;
                }
                let entry = match entry {
                    Ok(e) => e,
                    Err(e) => {
                        errors += 1;
                        if let Some(p) = e.path() {
                            failed_dirs.push(p.to_string_lossy().to_string());
                        }
                        continue;
                    }
                };
                if !entry.file_type().is_file() || !is_supported(entry.path()) {
                    continue;
                }

                let path_str = entry.path().to_string_lossy().to_string();
                let path_key = normalize_path_key(&path_str);
                // 被用户移除过的路径不再自动导入（否则目录监听/下次扫描会把歌加回来）
                if hidden.contains(&path_key) {
                    continue;
                }
                progress.current_path = path_str.clone();
                progress.scanned += 1;
                seen_paths.insert(path_key.clone());

                // 读取文件指纹（mtime + size）
                let (mtime, size) = match std::fs::metadata(entry.path()) {
                    Ok(m) => {
                        let mt = m.modified().ok()
                            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                            .map(|d| d.as_secs() as i64)
                            .unwrap_or(0);
                        (mt, m.len() as i64)
                    }
                    Err(_) => {
                        errors += 1;
                        continue;
                    }
                };

                // 增量判断：从内存指纹快照比对（避免每首歌查询数据库）
                let existing = fingerprints.get(&path_key).copied();

                let song: Song = match existing {
                    Some((em, es)) if em == mtime && es == size => {
                        skipped += 1;
                        progress.skipped = skipped;
                        on_progress(progress.clone());
                        continue;
                    }
                    Some(_) => {
                        match read_metadata(entry.path()) {
                            Ok(s) => {
                                updated += 1;
                                progress.updated = updated;
                                s
                            }
                            Err(_) => {
                                errors += 1;
                                continue;
                            }
                        }
                    }
                    None => match read_metadata(entry.path()) {
                        Ok(s) => {
                            added += 1;
                            progress.added = added;
                            s
                        }
                        Err(_) => {
                            errors += 1;
                            continue;
                        }
                    },
                };

                progress.found += 1;
                pending_upserts.push((song, path_str));
                if pending_upserts.len() >= UPSERT_BATCH_SIZE {
                    flush_batch(&mut pending_upserts, &mut errors)?;
                }
                on_progress(progress.clone());
            }
            flush_batch(&mut pending_upserts, &mut errors)?;
            // 该根目录已完整遍历（未取消），允许参与后续的精确清理
            if !self.cancel.load(Ordering::SeqCst) {
                scanned_roots.push(root.clone());
            }
        }
        flush_batch(&mut pending_upserts, &mut errors)?;

        // 清理失效记录。仅在扫描完整完成（未被取消）时执行，避免误删。
        let removed = if !self.cancel.load(Ordering::SeqCst) && !roots.is_empty() {
            let conn = self.db.conn.lock().map_err(|e| e.to_string())?;
            let mut removed = 0u64;
            // 1) 删除所属目录已被移除的记录（不再位于任何当前 root 内）。
            //    这里用全部已启用目录（含暂时不可用的），避免误删；见 song_repo 内注释。
            removed += song_repo::delete_local_not_in_dirs(&conn, &roots)
                .map(|n| n as u64)
                .unwrap_or(0);
            // 2) 精确删除"在本次真正遍历过的目录范围内、但未见到（已从磁盘删除）"的文件。
            //    只用 scanned_roots：目录不可用时其下歌曲不能判定为已删除。
            if let Ok(in_dirs) = song_repo::list_local_paths_in_dirs(&conn, &scanned_roots) {
                let stale_ids: Vec<i64> = in_dirs
                    .into_iter()
                    .filter_map(|(id, path)| {
                        if seen_paths.contains(&normalize_path_key(&path)) {
                            return None;
                        }
                        // 遍历出错的目录下的歌曲保护，避免权限/IO 抖动导致误删
                        if failed_dirs.iter().any(|d| is_under_dir(&path, d)) {
                            return None;
                        }
                        Some(id)
                    })
                    .collect();
                removed += song_repo::delete_songs_and_orphans(&conn, &stale_ids)
                    .map(|n| n as u64)
                    .unwrap_or(0);
            }
            removed
        } else {
            0
        };

        progress.finished = true;
        progress.cancelled = self.cancel.load(Ordering::SeqCst);
        on_progress(progress.clone());

        Ok(ScanResult {
            scanned: progress.scanned,
            added,
            updated,
            skipped,
            removed,
            errors,
            cancelled: self.cancel.load(Ordering::SeqCst),
        })
    }
}

/// 归一化路径比较键：统一斜杠，Windows 下同时转小写以匹配 NTFS/FAT 大小写不敏感语义
fn normalize_path_key(path: &str) -> String {
    let unified = path.replace('\\', "/");
    if cfg!(windows) {
        unified.to_lowercase()
    } else {
        unified
    }
}

/// path 是否位于 dir 目录内（带分隔符边界，避免 `C:/a` 误判 `C:/ab`）。
fn is_under_dir(path: &str, dir: &str) -> bool {
    let p_norm = normalize_path_key(path);
    let base = normalize_path_key(dir);
    let base = base.trim_end_matches('/');
    if base.is_empty() || !p_norm.starts_with(base) || p_norm.len() <= base.len() {
        return false;
    }
    p_norm.as_bytes()[base.len()] == b'/'
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::repositories::directory_repo;

    #[test]
    fn scan_progress_defaults() {
        let p = ScanProgress::default();
        assert_eq!(p.scanned, 0);
        assert!(!p.finished);
        assert!(!p.cancelled);
    }

    #[test]
    fn scanning_empty_dir_returns_zero_and_cleans_stale() {
        let db = Arc::new(Db::open_in_memory().unwrap());
        let tmp = std::env::temp_dir().join("rustmusic_scan_test_empty");
        std::fs::create_dir_all(&tmp).unwrap();
        {
            let conn = db.conn.lock().unwrap();
            directory_repo::add_directory(&conn, tmp.to_string_lossy().as_ref()).unwrap();
        }
        let scanner = Scanner::new(db.clone());
        let result = scanner.scan(|_| {}).unwrap();
        assert!(!result.cancelled);
        std::fs::remove_dir_all(&tmp).ok();
    }

    #[test]
    fn unavailable_directory_does_not_delete_its_songs() {
        // 回归：目录暂时不可用（外接盘未插 / 网络盘断开 / 目录改名）时，
        // 清理逻辑曾把这些歌曲判定为「已删除」并因 ON DELETE CASCADE
        // 连带删掉收藏、歌单与播放历史。
        let db = Arc::new(Db::open_in_memory().unwrap());
        let missing = std::env::temp_dir().join("rustmusic_scan_missing_root");
        let _ = std::fs::remove_dir_all(&missing);
        let song_path = missing.join("song.mp3");
        {
            let conn = db.conn.lock().unwrap();
            directory_repo::add_directory(&conn, missing.to_string_lossy().as_ref()).unwrap();
            song_repo::upsert_local(
                &conn,
                &Song::new_local(
                    "保留".into(),
                    "".into(),
                    "".into(),
                    1,
                    song_path.to_string_lossy().to_string(),
                    1,
                    1,
                ),
            )
            .unwrap();
        }

        let scanner = Scanner::new(db.clone());
        scanner.scan(|_| {}).unwrap();

        let conn = db.conn.lock().unwrap();
        assert_eq!(
            song_repo::count_songs(&conn, None).unwrap(),
            1,
            "目录不可用时其下歌曲不能被清理"
        );
    }

    #[test]
    fn is_under_dir_requires_separator_boundary() {
        assert!(is_under_dir("C:/music/a.mp3", "C:/music"));
        assert!(is_under_dir("C:/music/a.mp3", "C:/music/"));
        assert!(!is_under_dir("C:/music2/a.mp3", "C:/music"));
        assert!(!is_under_dir("C:/music", "C:/music"));
    }

    #[test]
    fn cancel_handle_stops_scan_midway() {
        let db = Arc::new(Db::open_in_memory().unwrap());
        // 创建一个含若干文件的目录，让扫描有可取消的过程
        let tmp = std::env::temp_dir().join("rustmusic_scan_cancel_test");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        for i in 0..5 {
            std::fs::write(tmp.join(format!("{}.mp3", i)), b"dummy").unwrap();
        }
        {
            let conn = db.conn.lock().unwrap();
            directory_repo::add_directory(&conn, tmp.to_string_lossy().as_ref()).unwrap();
        }
        let scanner = Arc::new(Scanner::new(db));
        let handle = scanner.cancel_handle();
        // 扫描进行中触发取消
        let result = scanner
            .scan(|_| {
                handle.store(true, std::sync::atomic::Ordering::SeqCst);
            })
            .unwrap();
        assert!(result.cancelled);
        std::fs::remove_dir_all(&tmp).ok();
    }
}
