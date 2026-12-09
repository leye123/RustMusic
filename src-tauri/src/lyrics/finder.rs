//! 同名 LRC 歌词文件查找：优先音频同目录，其次其下 "lyrics"/"歌词" 子目录。

use std::path::{Path, PathBuf};

/// 查找与音频文件同名的 .lrc 文件
pub fn find_lrc_for(audio_path: &Path) -> Option<PathBuf> {
    let stem = audio_path.file_stem()?.to_str()?;
    let parent = audio_path.parent()?;
    let lrc_name = format!("{}.lrc", stem);

    // 1) 同目录
    let same_dir = parent.join(&lrc_name);
    if same_dir.is_file() {
        return Some(same_dir);
    }
    // 2) 常见歌词子目录
    for sub in ["lyrics", "Lyrics", "歌词"] {
        let candidate = parent.join(sub).join(&lrc_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// 读取并解析歌词：找到同名 lrc 则解析，否则返回空歌词
pub fn load_lyrics(audio_path: &Path) -> super::Lyrics {
    match find_lrc_for(audio_path) {
        Some(p) => match std::fs::read_to_string(&p) {
            Ok(text) => super::lrc::parse(&text),
            Err(_) => super::Lyrics::empty(),
        },
        None => super::Lyrics::empty(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_same_dir_lrc() {
        let dir = std::env::temp_dir().join("rm_lrc_find_test");
        let _ = std::fs::create_dir_all(&dir);
        let audio = dir.join("song.mp3");
        let lrc = dir.join("song.lrc");
        std::fs::write(&audio, b"").ok();
        std::fs::write(&lrc, "[00:01.00]hi").ok();
        assert_eq!(find_lrc_for(&audio), Some(lrc));
        let lyrics = load_lyrics(&audio);
        assert_eq!(lyrics.lines.len(), 1);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn no_lrc_returns_empty() {
        let dir = std::env::temp_dir().join("rm_lrc_none_test");
        std::fs::create_dir_all(&dir).ok();
        let audio = dir.join("none.mp3");
        std::fs::write(&audio, b"").ok();
        assert!(find_lrc_for(&audio).is_none());
        assert!(load_lyrics(&audio).is_empty());
        std::fs::remove_dir_all(dir).ok();
    }
}
