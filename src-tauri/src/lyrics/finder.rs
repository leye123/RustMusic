//! 本地多格式歌词文件发现、伴随翻译文件查找与稳定歌曲指纹生成。
//!
//! 兼容性：保留原有 `find_lrc_for` 与 `load_lyrics` 公开签名，不破坏外部调用。

use std::path::{Path, PathBuf};

use crate::domain::Song;
use crate::lyrics::model::{LyricSource, Lyrics};
use crate::lyrics::parser::parse_auto;

/// 自动查找顺序：优先带逐字/富结构的格式（`.ttml` → `.yrc` → `.krc` → `.elrc` → `.lrc`）
pub const AUTO_LYRIC_EXTENSIONS: &[&str] = &["ttml", "yrc", "krc", "elrc", "lrc"];

/// 常见伴随翻译后缀（例如 `歌名.zh.lrc`、`歌名.tr.lrc`、`歌名.trans.lrc`）
const TRANSLATION_SUFFIXES: &[(&str, &str)] = &[
    (".zh.lrc", "zh"),
    (".zh-cn.lrc", "zh"),
    (".chs.lrc", "zh"),
    (".cn.lrc", "zh"),
    (".tr.lrc", "zh"),
    (".trans.lrc", "zh"),
    (".t.lrc", "zh"),
    (".romaji.lrc", "romaji"),
];

const LYRIC_SUBDIRS: &[&str] = &["lyrics", "Lyrics", "歌词"];

/// 查找与音频文件同名的 `.lrc` 文件（保留原有 API 与导出功能兼容）
pub fn find_lrc_for(audio_path: &Path) -> Option<PathBuf> {
    let stem = audio_path.file_stem()?.to_str()?;
    let parent = audio_path.parent()?;
    let lrc_name = format!("{}.lrc", stem);

    let same_dir = parent.join(&lrc_name);
    if same_dir.is_file() {
        return Some(same_dir);
    }
    for sub in LYRIC_SUBDIRS {
        let candidate = parent.join(sub).join(&lrc_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// 按优先级查找与音频文件同名的多格式本地歌词（`.ttml` / `.yrc` / `.elrc` / `.lrc`）
pub fn find_local_lyric_for(audio_path: &Path) -> Option<PathBuf> {
    let stem = audio_path.file_stem()?.to_str()?;
    let parent = audio_path.parent()?;

    // 1) 音频同目录
    for ext in AUTO_LYRIC_EXTENSIONS {
        let candidate = parent.join(format!("{}.{}", stem, ext));
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    // 2) 常见歌词子目录
    for sub in LYRIC_SUBDIRS {
        let sub_dir = parent.join(sub);
        if !sub_dir.is_dir() {
            continue;
        }
        for ext in AUTO_LYRIC_EXTENSIONS {
            let candidate = sub_dir.join(format!("{}.{}", stem, ext));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// 查找与音频文件同名的伴随翻译歌词文件，返回 `(路径, 语言代码)`
pub fn find_companion_translation_for(audio_path: &Path) -> Option<(PathBuf, &'static str)> {
    let stem = audio_path.file_stem()?.to_str()?;
    let parent = audio_path.parent()?;

    for (suffix, lang) in TRANSLATION_SUFFIXES {
        let candidate = parent.join(format!("{}{}", stem, suffix));
        if candidate.is_file() {
            return Some((candidate, *lang));
        }
    }
    for sub in LYRIC_SUBDIRS {
        let sub_dir = parent.join(sub);
        if !sub_dir.is_dir() {
            continue;
        }
        for (suffix, lang) in TRANSLATION_SUFFIXES {
            let candidate = sub_dir.join(format!("{}{}", stem, suffix));
            if candidate.is_file() {
                return Some((candidate, *lang));
            }
        }
    }
    None
}

/// 读取并解析本地音频关联的歌词（同名多格式歌词文件 → 伴随翻译文件 → 音频内嵌标签）
pub fn load_lyrics(audio_path: &Path) -> Lyrics {
    if let Some(p) = find_local_lyric_for(audio_path) {
        if let Ok(text) = std::fs::read_to_string(&p) {
            let ext = p.extension().and_then(|e| e.to_str());
            if let Ok(mut lyrics) = parse_auto(&text, ext) {
                lyrics.source = LyricSource::LocalFile;
                lyrics.source_path = Some(p.to_string_lossy().into_owned());
                if let Some((tr_path, lang)) = find_companion_translation_for(audio_path) {
                    if let Ok(tr_text) = std::fs::read_to_string(&tr_path) {
                        let tr_ext = tr_path.extension().and_then(|e| e.to_str());
                        if let Ok(tr_lyrics) = parse_auto(&tr_text, tr_ext) {
                            crate::lyrics::bilingual::merge_translation_track(
                                &mut lyrics,
                                &tr_lyrics,
                                lang,
                                "local:companion",
                                lang == "zh",
                                crate::lyrics::bilingual::DEFAULT_ALIGN_TOLERANCE_MS,
                            );
                            lyrics.translation_path = Some(tr_path.to_string_lossy().into_owned());
                        }
                    }
                }
                lyrics.finalize();
                return lyrics;
            }
        }
    }

    // 兜底读取音频内嵌标签歌词（只读，不修改原音频）
    if let Some(embedded) = crate::lyrics::tags::load_embedded_lyrics(audio_path) {
        return embedded;
    }

    Lyrics::empty()
}

/// 为歌曲计算稳定的全局关联键（绝不单靠歌名关联，避免同名曲目串词）：
/// - 云端歌曲：`remote:<provider_id>:<remote_id>`
/// - 本地歌曲：`local:<归一化小写文件路径>`（缺失路径时退化到 `local_id:<id>`）
pub fn compute_song_key(song: &Song) -> String {
    if let (Some(pid), Some(rid)) = (
        song.provider_id.as_deref().filter(|s| !s.trim().is_empty()),
        song.remote_id.as_deref().filter(|s| !s.trim().is_empty()),
    ) {
        return format!("remote:{}:{}", pid.trim().to_ascii_lowercase(), rid.trim());
    }
    if let Some(path) = song.local_path.as_deref().filter(|s| !s.trim().is_empty()) {
        let norm = path.trim().replace('/', r"\").to_ascii_lowercase();
        return format!("local:{}", norm);
    }
    format!("song:{}", song.id)
}

/// 云端轨稳定关联键
pub fn compute_remote_key(provider_id: &str, remote_id: &str) -> String {
    format!(
        "remote:{}:{}",
        provider_id.trim().to_ascii_lowercase(),
        remote_id.trim()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_same_dir_lrc() {
        let dir = std::env::temp_dir().join("rm_lrc_find_test");
        let _ = std::fs::remove_dir_all(&dir);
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
    fn prefers_word_timed_ttml_over_lrc_and_merges_companion_translation() {
        let dir = std::env::temp_dir().join("rm_multi_lyric_find_test");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let audio = dir.join("track.flac");
        let lrc = dir.join("track.lrc");
        let ttml = dir.join("track.ttml");
        let zh = dir.join("track.zh.lrc");
        std::fs::write(&audio, b"").ok();
        std::fs::write(&lrc, "[00:01.00]plain").ok();
        std::fs::write(
            &ttml,
            r#"<tt xmlns="http://www.w3.org/ns/ttml"><body><div><p begin="00:01.000" end="00:02.000"><span begin="00:01.000" end="00:02.000">Hello</span></p></div></body></tt>"#,
        )
        .ok();
        std::fs::write(&zh, "[00:01.00]你好").ok();

        let lyrics = load_lyrics(&audio);
        assert_eq!(lyrics.format, crate::lyrics::model::LyricFormat::Ttml);
        assert!(lyrics.has_word_timing);
        assert_eq!(lyrics.lines[0].translation.as_deref(), Some("你好"));
        assert!(lyrics.translation_path.is_some());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn no_lrc_returns_empty() {
        let dir = std::env::temp_dir().join("rm_lrc_none_test");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let audio = dir.join("none.mp3");
        std::fs::write(&audio, b"").ok();
        assert!(find_lrc_for(&audio).is_none());
        assert!(load_lyrics(&audio).is_empty());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn song_key_distinguishes_same_title_tracks() {
        let s1 = Song::new_local(
            "Same Title".into(),
            "Artist A".into(),
            "Album 1".into(),
            180,
            r"D:\Music\A\Same Title.mp3".into(),
            0,
            0,
        );
        let s2 = Song::new_local(
            "Same Title".into(),
            "Artist B".into(),
            "Album 2".into(),
            180,
            r"D:\Music\B\Same Title.mp3".into(),
            0,
            0,
        );
        assert_ne!(compute_song_key(&s1), compute_song_key(&s2));
    }
}
