//! 专辑封面缓存：从音频内嵌标签提取封面，缩放到固定尺寸后保存到磁盘。
//! 限制缓存文件数量与总容量，避免无限制缓存。

use std::path::{Path, PathBuf};

use image::imageops::FilterType;
use lofty::file::TaggedFileExt;
use lofty::probe::Probe;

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
    fn enforce_limits(&self, keep_id: i64) {
        let mut files: Vec<(PathBuf, u64, std::time::SystemTime)> = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&self.dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.extension().and_then(|e| e.to_str()) != Some("jpg") {
                    continue;
                }
                if p == self.cache_path(keep_id) {
                    continue;
                }
                if let Ok(meta) = std::fs::metadata(&p) {
                    files.push((p, meta.len(), meta.modified().unwrap_or(std::time::UNIX_EPOCH)));
                }
            }
        }
        // 按修改时间从旧到新
        files.sort_by_key(|(_, _, t)| *t);
        let mut total: u64 = std::fs::read_dir(&self.dir)
            .ok()
            .map(|e| e.flatten().filter_map(|x| std::fs::metadata(x.path()).ok()).map(|m| m.len()).sum())
            .unwrap_or(0);
        for (p, size, _) in files {
            if std::fs::read_dir(&self.dir).ok().map(|e| e.count()).unwrap_or(0) <= self.max_files && total <= self.max_bytes {
                break;
            }
            if std::fs::remove_file(&p).is_ok() {
                total = total.saturating_sub(size);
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
