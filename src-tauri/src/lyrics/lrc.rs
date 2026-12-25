//! LRC 与 Enhanced LRC（A2 逐字扩展）解析器。
//!
//! 能力：
//! - 标准 `[mm:ss.xx]` / `[mm:ss:xx]` / `[mm:ss.xxx]` / `[hh:mm:ss.xx]` 时间标签
//! - 一行多时间标签展开（如 `[00:10.00][01:20.00]副歌`）
//! - Enhanced LRC 逐字标签：`<mm:ss.xx>字<mm:ss.xx>词` 以及行内连续 `[mm:ss.xx]字[mm:ss.xx]词`
//! - 标准元数据标签 `[ti:]` `[ar:]` `[al:]` `[au:]` `[lyricist:]` `[by:]` `[re:]` `[ve:]` `[lang:]` `[offset:]`
//! - 完整保留全部未识别/私有标签至 `metadata.unknown_tags`（如酷狗 `[hash:]` `[id:]` `[qq:]`），不因未知标签丢弃文件
//! - 对异常时间戳、UTF-8 BOM、空歌词行与半截标签做安全容错，并记录非致命 `warnings`

use crate::lyrics::model::{LyricFormat, LyricLine, LyricWord, Lyrics};
use crate::lyrics::parser::{LyricParseError, LyricParser};

pub struct LrcParser;

impl LyricParser for LrcParser {
    fn name(&self) -> &'static str {
        "lrc"
    }

    fn format(&self) -> LyricFormat {
        LyricFormat::Lrc
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["lrc", "elrc"]
    }

    fn can_parse(&self, content: &str, ext_hint: Option<&str>) -> bool {
        if matches!(ext_hint, Some("lrc" | "elrc")) {
            return true;
        }
        // 内容嗅探：存在至少一个形如 `[数字:数字` 的时间戳
        content.lines().any(|raw| {
            let trimmed = raw.trim().trim_start_matches('\u{FEFF}');
            extract_leading_timestamp_peek(trimmed)
        })
    }

    fn parse(&self, content: &str) -> Result<Lyrics, LyricParseError> {
        let cleaned = content.trim_start_matches('\u{FEFF}');
        if cleaned.trim().is_empty() {
            return Err(LyricParseError::EmptyContent);
        }
        Ok(parse(cleaned))
    }
}

fn extract_leading_timestamp_peek(line: &str) -> bool {
    let Some(after) = line.strip_prefix('[') else {
        return false;
    };
    let Some(end) = after.find(']') else {
        return false;
    };
    parse_timestamp(&after[..end]).is_some()
}

/// 解析单个时间标签 `[mm:ss.xx]`、`[mm:ss:xx]`、`[mm:ss.xxx]` 或 `[hh:mm:ss.xx]`，返回毫秒
pub(crate) fn parse_timestamp(s: &str) -> Option<u64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    // 支持 hh:mm:ss.xx（3 段冒号且带小数）与 mm:ss.xx / mm:ss:xx
    let parts: Vec<&str> = s.split(':').collect();
    match parts.len() {
        2 => {
            let minutes: u64 = parts[0].trim().parse().ok()?;
            let (ss_str, frac_str) = parts[1].split_once('.').unwrap_or((parts[1], ""));
            let seconds: u64 = ss_str.trim().parse().ok()?;
            if seconds >= 60 && parts[0].trim() != "0" && parts[0].trim() != "00" {
                // 宽容：允许 00:65.00 等轻微超界，但拒绝明显荒谬的 99999 秒
                if seconds >= 600 {
                    return None;
                }
            }
            let millis = parse_fraction_ms(frac_str)?;
            Some(minutes * 60_000 + seconds * 1000 + millis)
        }
        3 => {
            let first: u64 = parts[0].trim().parse().ok()?;
            // 区分 [mm:ss:xx]（第三段不含小数点且 <= 3 位，传统 LRC 百分秒）
            // 与 [hh:mm:ss.xxx]（第三段含小数点）
            if let Some((ss_str, frac_str)) = parts[2].split_once('.') {
                let minutes: u64 = parts[1].trim().parse().ok()?;
                let seconds: u64 = ss_str.trim().parse().ok()?;
                let millis = parse_fraction_ms(frac_str)?;
                Some(first * 3_600_000 + minutes * 60_000 + seconds * 1000 + millis)
            } else {
                let seconds: u64 = parts[1].trim().parse().ok()?;
                let millis = parse_fraction_ms(parts[2].trim())?;
                Some(first * 60_000 + seconds * 1000 + millis)
            }
        }
        _ => None,
    }
}

fn parse_fraction_ms(frac: &str) -> Option<u64> {
    let frac = frac.trim();
    if frac.is_empty() {
        return Some(0);
    }
    if !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let clean: String = frac.chars().take(3).collect();
    let padded = format!("{:0<3}", clean);
    padded.parse().ok()
}

/// 解析 Enhanced LRC 行内逐字标签：
/// - A2 标准尖括号：`<00:12.00>Hello <00:12.50>world<00:13.20>`
/// - 方括号逐字变体：`Hello [00:12.50]world[00:13.20]`（首个字沿用行起始时间 `line_start_ms`）
fn parse_enhanced_words(line_start_ms: u64, body: &str) -> Option<(String, Vec<LyricWord>, Option<u64>)> {
    // 优先检测尖括号 `<mm:ss.xx>`（A2 Enhanced LRC）
    if body.contains('<') && body.contains('>') {
        if let Some(res) = parse_delimited_words(line_start_ms, body, '<', '>') {
            return Some(res);
        }
    }
    // 其次检测行内嵌入的 `[mm:ss.xx]`（部分工具生成的方括号逐字 LRC）
    if body.contains('[') && body.contains(']') {
        if let Some(res) = parse_delimited_words(line_start_ms, body, '[', ']') {
            return Some(res);
        }
    }
    None
}

fn parse_delimited_words(
    line_start_ms: u64,
    body: &str,
    open: char,
    close: char,
) -> Option<(String, Vec<LyricWord>, Option<u64>)> {
    let mut segments: Vec<(u64, String)> = Vec::new();
    let mut current_time = line_start_ms;
    let mut found_inline_tag = false;
    let mut trailing_end_ms: Option<u64> = None;

    let mut cursor = 0usize;
    let mut buf = String::new();
    while cursor < body.len() {
        let rest = &body[cursor..];
        if rest.starts_with(open) {
            if let Some(rel_close) = rest[open.len_utf8()..].find(close) {
                let tag_str = &rest[open.len_utf8()..open.len_utf8() + rel_close];
                if let Some(ts) = parse_timestamp(tag_str) {
                    if !buf.is_empty() {
                        segments.push((current_time, std::mem::take(&mut buf)));
                    }
                    found_inline_tag = true;
                    current_time = ts;
                    cursor += open.len_utf8() + rel_close + close.len_utf8();
                    continue;
                }
            }
        }
        let ch = rest.chars().next()?;
        buf.push(ch);
        cursor += ch.len_utf8();
    }

    if !found_inline_tag {
        return None;
    }

    if !buf.is_empty() {
        segments.push((current_time, buf));
    } else {
        // 尾部的闭合时间戳（如 `<00:13.20>` 后无文本）作为最后字词与整行的结束时间
        trailing_end_ms = Some(current_time);
    }

    if segments.is_empty() {
        return None;
    }

    let mut plain = String::new();
    let mut words: Vec<LyricWord> = Vec::with_capacity(segments.len());
    for i in 0..segments.len() {
        let (start, ref text) = segments[i];
        plain.push_str(text);
        let end = if i + 1 < segments.len() {
            segments[i + 1].0.max(start)
        } else {
            trailing_end_ms.unwrap_or(start + 350).max(start)
        };
        words.push(LyricWord::new(text.clone(), start, end));
    }

    let line_end = trailing_end_ms.or_else(|| words.last().map(|w| w.end_ms));
    Some((plain.trim().to_string(), words, line_end))
}

/// 判断是否属于已知标准 LRC 元数据键；若是则写入 `lyrics.metadata`
fn apply_metadata_tag(lyrics: &mut Lyrics, tag: &str) -> bool {
    let Some((raw_key, raw_val)) = tag.split_once(':') else {
        return false;
    };
    let key = raw_key.trim();
    if key.is_empty() || key.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let val = raw_val.trim();
    match key.to_ascii_lowercase().as_str() {
        "ti" | "title" => {
            if !val.is_empty() {
                lyrics.title = Some(val.to_string());
                lyrics.metadata.title = Some(val.to_string());
            }
            true
        }
        "ar" | "artist" => {
            if !val.is_empty() {
                lyrics.artist = Some(val.to_string());
                lyrics.metadata.artist = Some(val.to_string());
            }
            true
        }
        "al" | "album" => {
            if !val.is_empty() {
                lyrics.metadata.album = Some(val.to_string());
            }
            true
        }
        "au" | "lyricist" | "lr" => {
            if !val.is_empty() {
                lyrics.metadata.lyricist = Some(val.to_string());
            }
            true
        }
        "by" => {
            if !val.is_empty() {
                lyrics.metadata.by = Some(val.to_string());
            }
            true
        }
        "ve" | "version" => {
            if !val.is_empty() {
                lyrics.metadata.version = Some(val.to_string());
            }
            true
        }
        "la" | "lang" | "language" => {
            if !val.is_empty() {
                lyrics.metadata.language = Some(val.to_string());
            }
            true
        }
        "re" => {
            if !val.is_empty() {
                lyrics.metadata.source_label = Some(val.to_string());
            }
            true
        }
        "offset" => {
            if let Ok(off) = val.parse::<i64>() {
                lyrics.offset_ms = off;
                lyrics.metadata.offset_ms = off;
            } else if !val.is_empty() {
                lyrics
                    .warnings
                    .push(format!("无法解析 [offset:{}] 标签，已忽略", val));
            }
            true
        }
        _ => {
            // 未知扩展标签（例如酷狗 [hash:], [id:], [sign:], [qq:], [total:]）完整保留，不丢弃
            lyrics
                .metadata
                .unknown_tags
                .push((key.to_string(), val.to_string()));
            true
        }
    }
}

/// 解析 LRC / Enhanced LRC 文本（保留既有同步函数签名，零破坏兼容）
pub fn parse(text: &str) -> Lyrics {
    let mut lyrics = Lyrics::empty();
    let mut entries: Vec<LyricLine> = Vec::new();
    let mut has_enhanced = false;
    let mut malformed_tags = 0usize;

    let cleaned = text.trim_start_matches('\u{FEFF}');
    for raw in cleaned.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }

        // 收集行首连续的 [...] 标签
        let mut tags: Vec<&str> = Vec::new();
        let mut rest = line;
        while let Some(after_open) = rest.strip_prefix('[') {
            if let Some(end) = after_open.find(']') {
                let tag = &after_open[..end];
                tags.push(tag);
                rest = after_open[end + 1..].trim_start();
            } else {
                malformed_tags += 1;
                break;
            }
        }

        if tags.is_empty() {
            continue;
        }

        let mut timestamps: Vec<u64> = Vec::new();
        let mut saw_metadata = false;
        for tag in &tags {
            if let Some(ms) = parse_timestamp(tag) {
                timestamps.push(ms);
            } else if apply_metadata_tag(&mut lyrics, tag) {
                saw_metadata = true;
            } else {
                malformed_tags += 1;
            }
        }

        if timestamps.is_empty() {
            if !saw_metadata {
                malformed_tags += 1;
            }
            continue;
        }

        let raw_body = rest.trim();
        for (idx, ts) in timestamps.iter().copied().enumerate() {
            // 仅当只有一个时间戳（或首个时间戳）时尝试解析行内 Enhanced 逐字时间轴；
            // 多时间戳复用行若带有行内绝对时间，仅对首个时间戳有意义，其余保留纯文本避免错位
            let parsed_line = if idx == 0 {
                if let Some((plain, words, line_end)) = parse_enhanced_words(ts, raw_body) {
                    has_enhanced = true;
                    LyricLine::with_words(ts, line_end, plain, words)
                } else {
                    LyricLine::simple(ts, raw_body.to_string())
                }
            } else {
                let plain = if let Some((p, _, _)) = parse_enhanced_words(ts, raw_body) {
                    p
                } else {
                    raw_body.to_string()
                };
                LyricLine::simple(ts, plain)
            };
            entries.push(parsed_line);
        }
    }

    if malformed_tags > 0 {
        lyrics
            .warnings
            .push(format!("已容错跳过 {} 处异常或未闭合标签", malformed_tags));
    }

    // 稳定排序，保持同时间戳的双语行原顺序
    entries.sort_by_key(|l| l.time_ms);

    // 合并常见同时间戳双语 LRC（同一毫秒连续两行，前行为原文、后行为翻译）
    let mut merged: Vec<LyricLine> = Vec::with_capacity(entries.len());
    for entry in entries {
        let should_attach_translation = merged.last().map_or(false, |prev| {
            prev.time_ms == entry.time_ms
                && !prev.text.is_empty()
                && !entry.text.is_empty()
                && prev.translation.is_none()
                && prev.text != entry.text
                && !entry.is_word_timed
                && looks_like_bilingual_pair(&prev.text, &entry.text)
        });
        if should_attach_translation {
            if let Some(prev) = merged.last_mut() {
                prev.translation = Some(entry.text.clone());
                prev.translations.insert("zh".to_string(), entry.text);
                if lyrics.translation_source.is_none() {
                    lyrics.translation_source = Some("lrc:inline".to_string());
                }
            }
        } else {
            merged.push(entry);
        }
    }

    lyrics.format = if has_enhanced {
        LyricFormat::EnhancedLrc
    } else {
        LyricFormat::Lrc
    };
    lyrics.lines = merged;
    lyrics.finalize();
    lyrics
}

/// 启发式判断同时间戳两行是否像「外语原文 + 中文译文」双语配对
fn looks_like_bilingual_pair(first: &str, second: &str) -> bool {
    let has_cjk = |s: &str| {
        s.chars()
            .any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c))
    };
    let has_latin_or_kana = |s: &str| {
        s.chars().any(|c| {
            c.is_ascii_alphabetic()
                || ('\u{3040}'..='\u{30FF}').contains(&c)
                || ('\u{AC00}'..='\u{D7AF}').contains(&c)
        })
    };
    (has_latin_or_kana(first) && has_cjk(second))
        || (has_cjk(first) && has_latin_or_kana(second))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_basic_lrc() {
        let lrc = "[00:12.50]第一句\n[00:15.00]第二句";
        let lyrics = parse(lrc);
        assert_eq!(lyrics.format, LyricFormat::Lrc);
        assert_eq!(lyrics.lines.len(), 2);
        assert_eq!(lyrics.lines[0].time_ms, 12500);
        assert_eq!(lyrics.lines[0].end_ms, Some(15000));
        assert_eq!(lyrics.lines[0].text, "第一句");
        assert_eq!(lyrics.lines[1].time_ms, 15000);
    }

    #[test]
    fn parse_multiple_timestamps_one_line() {
        let lrc = "[00:01.00][00:03.00]重复歌词";
        let lyrics = parse(lrc);
        assert_eq!(lyrics.lines.len(), 2);
        assert_eq!(lyrics.lines[0].time_ms, 1000);
        assert_eq!(lyrics.lines[1].time_ms, 3000);
        assert_eq!(lyrics.lines[1].text, "重复歌词");
    }

    #[test]
    fn parse_metadata_offset_and_unknown_tags_preserved() {
        let lrc = "\u{FEFF}[ti:标题]\n[ar:歌手]\n[al:专辑]\n[au:词人]\n[by:制作]\n[lang:ja]\n[hash:abc123]\n[id:$00000000]\n[offset:500]\n[00:10.00]歌词";
        let lyrics = parse(lrc);
        assert_eq!(lyrics.title.as_deref(), Some("标题"));
        assert_eq!(lyrics.artist.as_deref(), Some("歌手"));
        assert_eq!(lyrics.metadata.album.as_deref(), Some("专辑"));
        assert_eq!(lyrics.metadata.lyricist.as_deref(), Some("词人"));
        assert_eq!(lyrics.metadata.by.as_deref(), Some("制作"));
        assert_eq!(lyrics.metadata.language.as_deref(), Some("ja"));
        assert_eq!(lyrics.offset_ms, 500);
        assert_eq!(lyrics.lines.len(), 1);
        assert!(lyrics
            .metadata
            .unknown_tags
            .contains(&("hash".to_string(), "abc123".to_string())));
        assert!(lyrics
            .metadata
            .unknown_tags
            .contains(&("id".to_string(), "$00000000".to_string())));
    }

    #[test]
    fn parse_enhanced_lrc_angle_brackets() {
        let elrc = "[00:10.00]<00:10.00>Switch <00:10.40>on <00:10.80>the <00:11.10>power<00:11.80>\n[00:12.00]Plain line";
        let lyrics = parse(elrc);
        assert_eq!(lyrics.format, LyricFormat::EnhancedLrc);
        assert!(lyrics.has_word_timing);
        assert_eq!(lyrics.lines.len(), 2);
        let l0 = &lyrics.lines[0];
        assert!(l0.is_word_timed);
        assert_eq!(l0.text, "Switch on the power");
        assert_eq!(l0.words.len(), 4);
        assert_eq!(l0.words[0].text, "Switch ");
        assert_eq!(l0.words[0].start_ms, 10_000);
        assert_eq!(l0.words[0].end_ms, 10_400);
        assert_eq!(l0.words[3].text, "power");
        assert_eq!(l0.words[3].start_ms, 11_100);
        assert_eq!(l0.words[3].end_ms, 11_800);
        assert_eq!(l0.end_ms, Some(11_800));
    }

    #[test]
    fn parse_same_timestamp_bilingual_lrc() {
        let lrc = "[00:12.00]Hello world\n[00:12.00]你好世界\n[00:15.00]Second line";
        let lyrics = parse(lrc);
        assert_eq!(lyrics.lines.len(), 2);
        assert!(lyrics.has_translation);
        assert_eq!(lyrics.lines[0].text, "Hello world");
        assert_eq!(lyrics.lines[0].translation.as_deref(), Some("你好世界"));
    }

    #[test]
    fn fault_tolerant_on_bad_timestamps_and_empty_lines() {
        let lrc = "[bad:ts\n[99:xx.00]坏时间戳\n[offset:notnum]\n\n[00:05.00]正常一句\n[00:08.00]";
        let lyrics = parse(lrc);
        assert_eq!(lyrics.lines.len(), 2);
        assert_eq!(lyrics.lines[0].text, "正常一句");
        assert_eq!(lyrics.lines[1].text, "");
        assert!(!lyrics.warnings.is_empty());
    }

    #[test]
    fn active_index_and_seek() {
        let lyrics = parse("[00:01.00]A\n[00:02.00]B\n[00:03.00]C");
        assert_eq!(lyrics.active_index(0), None);
        assert_eq!(lyrics.active_index(1000), Some(0));
        assert_eq!(lyrics.active_index(2500), Some(1));
        assert_eq!(lyrics.active_index(9999), Some(2));
        assert_eq!(lyrics.seek_time(1), Some(2000));
    }

    #[test]
    fn offset_affects_active_index() {
        let lyrics = parse("[offset:-1000]\n[00:02.00]A");
        // offset=-1000 表示歌词延后 1s：播放到 3000ms 时，2000ms 的歌词才生效
        assert_eq!(lyrics.active_index(2999), None);
        assert_eq!(lyrics.active_index(3000), Some(0));
    }

    #[test]
    fn colon_fraction_and_hour_timestamp_supported() {
        // LRC 第三部分为百分秒：50 = 0.50s = 500ms
        let lyrics = parse("[00:01:50]歌词\n[01:02:03.450]长音频");
        assert_eq!(lyrics.lines[0].time_ms, 1500);
        assert_eq!(lyrics.lines[1].time_ms, 3_723_450);
    }
}
