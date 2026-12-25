//! 音频文件内嵌标签与内嵌歌词只读解析器（基于既有 `lofty` 0.25 依赖）。
//!
//! 安全原则：**只读不写**，绝不修改原始音频文件，避免破坏无损文件哈希或引起杀软拦截。
//! 支持：
//! - ID3v2 (`USLT`)
//! - Vorbis Comments / FLAC / OGG / Opus (`LYRICS` / `UNSYNCEDLYRICS`)
//! - MP4 / M4A (`©lyr`)
//! - APE (`Lyrics`)

use std::path::Path;

use lofty::file::TaggedFileExt;
use lofty::probe::Probe;
use lofty::tag::{Accessor, ItemKey};

use crate::lyrics::model::{AudioTagSummary, LyricSource, Lyrics};
use crate::lyrics::parser::parse_auto;

/// 从本地音频文件中只读提取内嵌歌词文本（优先 `ItemKey::Lyrics`，其次 `ItemKey::UnsyncLyrics`）。
pub fn extract_embedded_lyrics_text(audio_path: &Path) -> Option<String> {
    let tagged = Probe::open(audio_path).ok()?.read().ok()?;
    for tag in tagged.tags() {
        if let Some(s) = tag.get_string(ItemKey::Lyrics) {
            if !s.trim().is_empty() {
                return Some(s.to_string());
            }
        }
        if let Some(s) = tag.get_string(ItemKey::UnsyncLyrics) {
            if !s.trim().is_empty() {
                return Some(s.to_string());
            }
        }
    }
    None
}

/// 读取并解析音频文件内嵌歌词为统一 [`Lyrics`]
pub fn load_embedded_lyrics(audio_path: &Path) -> Option<Lyrics> {
    let raw = extract_embedded_lyrics_text(audio_path)?;
    let mut lyrics = parse_auto(&raw, None).ok()?;
    lyrics.source = LyricSource::EmbeddedTag;
    lyrics.source_path = Some(audio_path.to_string_lossy().into_owned());
    if lyrics.metadata.source_label.is_none() {
        lyrics.metadata.source_label = Some("音频内嵌标签".to_string());
    }
    lyrics.finalize();
    Some(lyrics)
}

/// 读取音频文件元数据与内嵌歌词摘要（供界面「标签与歌词信息」面板展示，只读）
pub fn read_audio_tag_summary(audio_path: &Path) -> Result<AudioTagSummary, String> {
    if !audio_path.is_file() {
        return Err("本地音频文件不存在或已被移动".to_string());
    }
    let tagged = Probe::open(audio_path)
        .map_err(|e| format!("无法打开音频文件：{}", e))?
        .read()
        .map_err(|e| format!("无法解析音频标签：{}", e))?;

    let mut summary = AudioTagSummary {
        path: audio_path.to_string_lossy().into_owned(),
        ..Default::default()
    };

    if let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) {
        summary.title = tag.title().map(|s| s.to_string()).filter(|s| !s.trim().is_empty());
        summary.artist = tag.artist().map(|s| s.to_string()).filter(|s| !s.trim().is_empty());
        summary.album = tag.album().map(|s| s.to_string()).filter(|s| !s.trim().is_empty());
        summary.lyricist = tag
            .get_string(ItemKey::Lyricist)
            .map(|s| s.to_string())
            .filter(|s| !s.trim().is_empty());
        summary.language = tag
            .get_string(ItemKey::Language)
            .map(|s| s.to_string())
            .filter(|s| !s.trim().is_empty());
        summary.year = tag.date().map(|d| d.year as u32);
        summary.track_number = tag.track();
    }

    if let Some(raw) = extract_embedded_lyrics_text(audio_path) {
        summary.has_embedded_lyrics = true;
        if let Ok(parsed) = parse_auto(&raw, None) {
            summary.embedded_lyrics_format = Some(parsed.format);
        }
        let preview: String = raw
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .take(4)
            .collect::<Vec<_>>()
            .join("\n");
        if !preview.is_empty() {
            summary.embedded_lyrics_preview = Some(preview);
        }
    }

    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_returns_clear_error() {
        let err = read_audio_tag_summary(Path::new("nonexistent_audio_12345.mp3")).unwrap_err();
        assert!(err.contains("不存在"));
        assert!(extract_embedded_lyrics_text(Path::new("nonexistent_audio_12345.mp3")).is_none());
    }
}
