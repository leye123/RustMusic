//! 专辑封面缓存：从音频内嵌标签提取封面，缩放到固定尺寸后保存到磁盘。
//! 限制缓存文件数量与总容量，避免无限制缓存。

use std::path::{Path, PathBuf};

use image::imageops::FilterType;
use lofty::file::TaggedFileExt;
use lofty::probe::Probe;

/// 字段只有目录与三个上限，克隆成本可忽略；
/// 供命令层把提取工作整体挪到阻塞线程池（`get_cover` 不再占用 UI 线程）。
#[derive(Clone)]
pub struct CoverCache {
    dir: PathBuf,
    /// 最大缓存文件数
    max_files: usize,
    /// 最大总容量（字节）
    max_bytes: u64,
    /// 封面边长
    size: u32,
}

impl CoverCache {
    pub fn new(dir: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&dir);
        Self {
            dir,
            max_files: 300,
            max_bytes: 60 * 1024 * 1024,
            size: 320,
        }
    }

    fn cache_path(&self, song_id: i64) -> PathBuf {
        self.dir.join(format!("{}.jpg", song_id))
    }

    /// 获取封面缓存路径；若无缓存则从音频文件提取。
    /// 返回 None 表示无内嵌封面（调用方应使用默认封面）。
    pub fn get_or_extract(&self, song_id: i64, audio_path: &Path) -> Option<PathBuf> {
        let path = self.cache_path(song_id);
        if path.exists() {
            return Some(path);
        }
        // 先读内嵌封面，没有则用同目录的 cover.jpg / folder.jpg 等
        let bytes = extract_picture_bytes(audio_path).or_else(|| read_folder_cover(audio_path))?;
        let img = image::load_from_memory(&bytes).ok()?;
        let thumb = img.resize_exact(self.size, self.size, FilterType::Lanczos3);
        let mut buf = Vec::new();
        thumb
            .write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Jpeg)
            .ok()?;
        std::fs::write(&path, buf).ok()?;
        self.enforce_limits(song_id);
        Some(path)
    }

    /// 清理超出数量/容量限制的旧缓存（保留 keep_id）
    ///
    /// 只统计、只删除 `.jpg`：旧实现统计总容量时没有过滤扩展名，目录里任何杂散文件都会
    /// 被算进容量并挤掉真正的封面；判断是否超限时又每删一个文件就重新 `read_dir` 一次
    /// （O(n²)）。这里一次遍历收集完，之后只做算术。
    fn enforce_limits(&self, keep_id: i64) {
        let keep = self.cache_path(keep_id);
        let mut candidates: Vec<(PathBuf, u64, std::time::SystemTime)> = Vec::new();
        let mut jpg_count: usize = 0;
        let mut total: u64 = 0;

        if let Ok(entries) = std::fs::read_dir(&self.dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.extension().and_then(|e| e.to_str()) != Some("jpg") {
                    continue;
                }
                let Ok(meta) = std::fs::metadata(&p) else {
                    continue;
                };
                jpg_count += 1;
                total += meta.len();
                if p == keep {
                    continue;
                }
                candidates.push((p, meta.len(), meta.modified().unwrap_or(std::time::UNIX_EPOCH)));
            }
        }

        // 按修改时间从旧到新
        candidates.sort_by_key(|(_, _, t)| *t);
        for (p, size, _) in candidates {
            if jpg_count <= self.max_files && total <= self.max_bytes {
                break;
            }
            if std::fs::remove_file(&p).is_ok() {
                total = total.saturating_sub(size);
                jpg_count = jpg_count.saturating_sub(1);
            }
        }
    }

    /// 清空全部缓存
    pub fn clear(&self) {
        if let Ok(entries) = std::fs::read_dir(&self.dir) {
            for entry in entries.flatten() {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

/// 读取同目录的专辑图片（cover/folder/front/album 或与歌曲同名）
fn read_folder_cover(audio_path: &Path) -> Option<Vec<u8>> {
    let dir = audio_path.parent()?;
    let stem = audio_path.file_stem()?.to_string_lossy().to_string();
    const NAMES: [&str; 8] = [
        "cover", "folder", "front", "album", "AlbumArt", "albumart", "Cover", "Folder",
    ];
    const EXTS: [&str; 3] = ["jpg", "jpeg", "png"];

    for name in NAMES.iter().copied().chain(std::iter::once(stem.as_str())) {
        for ext in EXTS {
            let candidate = dir.join(format!("{}.{}", name, ext));
            if let Ok(bytes) = std::fs::read(&candidate) {
                if bytes.len() > 256 {
                    return Some(bytes);
                }
            }
        }
    }
    None
}

/// 从音频文件读取第一张内嵌封面
fn extract_picture_bytes(path: &Path) -> Option<Vec<u8>> {
    let tagged = Probe::open(path).ok()?.read().ok()?;
    let tag = tagged.primary_tag()?;
    let picture = tag.pictures().first()?;
    Some(picture.data().to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_path_is_jpg() {
        let c = CoverCache::new(std::env::temp_dir().join("rm_cover_test_path"));
        assert!(c.cache_path(42).to_string_lossy().ends_with("42.jpg"));
    }

    /// 写入若干张封面并给它们递增的修改时间（越靠后越新）
    fn seed(c: &CoverCache, ids: &[i64], bytes: usize) {
        let base =
            std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
        for (n, id) in ids.iter().enumerate() {
            let p = c.cache_path(*id);
            std::fs::write(&p, vec![b'x'; bytes]).unwrap();
            let f = std::fs::File::options().write(true).open(&p).unwrap();
            f.set_modified(base + std::time::Duration::from_secs(n as u64 * 60))
                .unwrap();
        }
    }

    #[test]
    fn enforce_limits_evicts_oldest_and_keeps_current() {
        let dir = std::env::temp_dir().join("rm_cover_test_count");
        let _ = std::fs::remove_dir_all(&dir);
        let mut c = CoverCache::new(dir.clone());
        c.max_files = 3;
        c.max_bytes = u64::MAX;
        seed(&c, &[0, 1, 2, 3, 4], 10);

        c.enforce_limits(4);

        assert!(c.cache_path(4).exists(), "当前封面必须保留");
        assert!(!c.cache_path(0).exists(), "最旧的应先被淘汰");
        assert!(!c.cache_path(1).exists());
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().flatten().count(),
            3,
            "淘汰后应只剩 max_files 张"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn enforce_limits_ignores_non_jpg_and_respects_byte_budget() {
        let dir = std::env::temp_dir().join("rm_cover_test_bytes");
        let _ = std::fs::remove_dir_all(&dir);
        let mut c = CoverCache::new(dir.clone());
        c.max_files = usize::MAX;
        c.max_bytes = 25;
        seed(&c, &[0, 1, 2, 3, 4], 10);
        // 杂散文件远大于预算：既不能被算进容量（否则封面会被全删光），也不能被删除
        let stray = dir.join("notes.txt");
        std::fs::write(&stray, vec![b'y'; 10_000]).unwrap();

        c.enforce_limits(4);

        assert!(stray.exists(), "非 jpg 文件不应被删除");
        assert!(c.cache_path(4).exists(), "当前封面必须保留");
        // 5 x 10 = 50 字节，淘汰 3 张后剩 20 字节 <= 25
        assert!(!c.cache_path(0).exists());
        assert!(!c.cache_path(1).exists());
        assert!(!c.cache_path(2).exists());
        assert!(c.cache_path(3).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn get_or_extract_returns_none_for_no_picture() {
        let dir = std::env::temp_dir().join("rm_cover_test_nopic");
        let c = CoverCache::new(dir.clone());
        // 一个不是音频的空文件 -> 无封面
        let dummy = dir.join("dummy.mp3");
        std::fs::write(&dummy, b"not audio").ok();
        assert!(c.get_or_extract(1, &dummy).is_none());
        std::fs::remove_dir_all(dir).ok();
    }
}
