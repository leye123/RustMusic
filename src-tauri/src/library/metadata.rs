use std::path::Path;

use lofty::file::{AudioFile, TaggedFileExt};
use lofty::probe::Probe;
use lofty::tag::Accessor;

use crate::domain::song::Song;

/// 支持的音频扩展名（小写，不含点）
pub const SUPPORTED_EXTENSIONS: &[&str] = &[
    "mp3", "flac", "wav", "aac", "m4a", "ogg", "opus", "ape",
];

pub fn is_supported(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| SUPPORTED_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

/// 解析音频文件元数据，构造本地 Song。
/// 缺少的字段用文件名 / 空串 / 0 填充（符合指令：缺元数据用文件名作歌名）。
pub fn read_metadata(path: &Path) -> Result<Song, String> {
    let file_name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("未知歌曲")
        .to_string();

    // 一次 stat 取齐 mtime 与 size（旧实现调用了两次 metadata，扫描时每个文件多一次系统调用）
    let (mtime, size) = match std::fs::metadata(path) {
        Ok(m) => (
            m.modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0),
            m.len() as i64,
        ),
        Err(_) => (0, 0),
    };

    // 用 Lofty 从路径探测并读取标签
    let tagged = Probe::open(path)
        .map_err(|e| format!("打开文件失败: {}", e))?
        .read()
        .map_err(|e| format!("解析失败: {}", e))?;

    let tag = tagged.primary_tag();
    let title = tag
        .and_then(|t| t.title())
        .map(|s| s.to_string())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| file_name.clone());
    let artist = tag
        .and_then(|t| t.artist())
        .map(|s| s.to_string())
        .unwrap_or_default();
    let album = tag
        .and_then(|t| t.album())
        .map(|s| s.to_string())
        .unwrap_or_default();
    let duration = tagged.properties().duration().as_secs() as u32;

    Ok(Song::new_local(
        title, artist, album, duration,
        path.to_string_lossy().to_string(), mtime, size,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_detection() {
        assert!(is_supported(Path::new("a.mp3")));
        assert!(is_supported(Path::new("b.FLAC")));
        assert!(is_supported(Path::new("c.m4a")));
        assert!(!is_supported(Path::new("d.txt")));
        assert!(!is_supported(Path::new("noext")));
    }

    #[test]
    fn supported_extensions_cover_spec() {
        for ext in ["mp3", "flac", "wav", "aac", "m4a", "ogg", "opus", "ape"] {
            assert!(SUPPORTED_EXTENSIONS.contains(&ext), "missing {}", ext);
        }
    }
}
