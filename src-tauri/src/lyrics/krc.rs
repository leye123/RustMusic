//! 酷狗 KRC 逐字歌词解码与双语解析器。
//!
//! 公开标准酷狗 KRC 规范：
//! 1. 二进制封装：4 字节魔数 `"krc1"` + 固定 16 字节密钥循环 XOR + Zlib 压缩流；
//! 2. 解压后 UTF-8 文本格式：
//!    - 元数据标签：`[ti:]` `[ar:]` `[al:]` `[by:]` `[offset:]` `[hash:]` 等；
//!    - 多语言扩展标签：`[language:<base64 JSON>]`，JSON 中 `content` 数组包含：
//!      - `type == 1`：按行一一对应的中文翻译（`lyricContent[i]`）；
//!      - `type == 0`：按字/行对应的音译/罗马音（`lyricContent[i]`）；
//!    - 逐字歌词行：`[lineStartMs,lineDurationMs]<wordRelOffsetMs,wordDurationMs,0>字...`
//!      （注意与网易云 YRC 不同：KRC 的字词起始时间为**相对行起始的偏移毫秒**，即 `absStart = lineStartMs + wordRelOffsetMs`）。

use std::io::Read;

use base64::Engine;
use flate2::read::ZlibDecoder;
use serde_json::Value;

use crate::lyrics::model::{LyricFormat, LyricLine, LyricWord, Lyrics};
use crate::lyrics::parser::{LyricParseError, LyricParser};

/// 酷狗公开标准 KRC 16 字节 XOR 密钥（`@Gaw^2tGQ61-ÎÒni`）
const KRC_XOR_KEY: [u8; 16] = [
    64, 71, 97, 119, 94, 50, 116, 71, 81, 54, 49, 45, 206, 210, 110, 105,
];

pub struct KrcParser;

impl LyricParser for KrcParser {
    fn name(&self) -> &'static str {
        "krc"
    }

    fn format(&self) -> LyricFormat {
        LyricFormat::Krc
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["krc"]
    }

    fn can_parse(&self, content: &str, ext_hint: Option<&str>) -> bool {
        let trimmed = content.trim_start_matches('\u{FEFF}');
        if ext_hint == Some("krc") {
            return true;
        }
        // 内容嗅探：解密后的 KRC 含 `[数字,数字]<数字,数字` 逐字行
        trimmed.lines().any(|raw| {
            let line = raw.trim();
            parse_krc_line_header(line)
                .map(|(_, _, rest)| rest.contains('<') && rest.contains('>'))
                .unwrap_or(false)
        })
    }

    fn parse(&self, content: &str) -> Result<Lyrics, LyricParseError> {
        let trimmed = content.trim_start_matches('\u{FEFF}');
        if trimmed.trim().is_empty() {
            return Err(LyricParseError::EmptyContent);
        }
        if trimmed.starts_with("krc1") {
            let decoded = decrypt_krc_bytes(trimmed.as_bytes())?;
            return parse_krc_text(&decoded);
        }
        parse_krc_text(trimmed)
    }
}

/// 解密酷狗二进制 KRC（`krc1` 头 + 16 字节循环 XOR + Zlib 解压）为 UTF-8 明文 KRC
pub fn decrypt_krc_bytes(raw: &[u8]) -> Result<String, LyricParseError> {
    if raw.len() <= 4 || &raw[..4] != b"krc1" {
        return Err(LyricParseError::MalformedSyntax(
            "不是有效的酷狗 krc1 二进制歌词头".to_string(),
        ));
    }
    let xored: Vec<u8> = raw[4..]
        .iter()
        .enumerate()
        .map(|(i, b)| b ^ KRC_XOR_KEY[i % KRC_XOR_KEY.len()])
        .collect();
    let mut decoder = ZlibDecoder::new(xored.as_slice());
    let mut plain_bytes = Vec::new();
    decoder.read_to_end(&mut plain_bytes).map_err(|e| {
        LyricParseError::MalformedSyntax(format!("酷狗 KRC Zlib 解压失败：{}", e))
    })?;
    let text = String::from_utf8(plain_bytes).map_err(|e| {
        LyricParseError::MalformedSyntax(format!("酷狗 KRC 解压后不是有效 UTF-8：{}", e))
    })?;
    Ok(text.trim_start_matches('\u{FEFF}').to_string())
}

fn parse_krc_line_header(line: &str) -> Option<(u64, u64, &str)> {
    let after = line.strip_prefix('[')?;
    let close = after.find(']')?;
    let header = &after[..close];
    let (s_str, d_str) = header.split_once(',')?;
    if s_str.contains(':') || d_str.contains(':') {
        return None;
    }
    let start_ms: u64 = s_str.trim().parse().ok()?;
    let dur_ms: u64 = d_str.trim().parse().ok()?;
    Some((start_ms, dur_ms, &after[close + 1..]))
}

fn parse_krc_words(line_start_ms: u64, body: &str) -> (String, Vec<LyricWord>) {
    let mut words: Vec<LyricWord> = Vec::new();
    let mut plain = String::new();
    let bytes = body.as_bytes();
    let mut tags: Vec<(usize, usize, u64, u64)> = Vec::new();

    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            if let Some(rel_close) = body[i + 1..].find('>') {
                let inside = &body[i + 1..i + 1 + rel_close];
                let parts: Vec<&str> = inside.split(',').collect();
                if parts.len() >= 2 {
                    if let (Ok(rel_off), Ok(dur)) = (
                        parts[0].trim().parse::<u64>(),
                        parts[1].trim().parse::<u64>(),
                    ) {
                        tags.push((i, i + 1 + rel_close + 1, rel_off, dur));
                        i += 1 + rel_close + 1;
                        continue;
                    }
                }
            }
        }
        i += 1;
    }

    if tags.is_empty() {
        return (body.trim().to_string(), Vec::new());
    }

    for idx in 0..tags.len() {
        let (_, text_start, rel_off, dur) = tags[idx];
        let text_end = if idx + 1 < tags.len() {
            tags[idx + 1].0
        } else {
            body.len()
        };
        let piece = &body[text_start..text_end];
        if piece.is_empty() {
            continue;
        }
        plain.push_str(piece);
        let abs_start = line_start_ms.saturating_add(rel_off);
        let abs_end = abs_start.saturating_add(dur);
        words.push(LyricWord::new(piece.to_string(), abs_start, abs_end));
    }

    (plain.trim_end_matches('\r').to_string(), words)
}

/// 解析 `[language:<base64 JSON>]` 中的内嵌翻译（type == 1）与音译/罗马音（type == 0）
fn decode_krc_language_tag(b64: &str) -> (Vec<String>, Vec<String>) {
    let mut translations: Vec<String> = Vec::new();
    let mut romaji: Vec<String> = Vec::new();

    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64.trim()) else {
        return (translations, romaji);
    };
    let Ok(json) = serde_json::from_slice::<Value>(&bytes) else {
        return (translations, romaji);
    };
    let Some(content) = json.get("content").and_then(|v| v.as_array()) else {
        return (translations, romaji);
    };

    for item in content {
        let kind = item.get("type").and_then(|v| v.as_i64()).unwrap_or(-1);
        let Some(rows) = item.get("lyricContent").and_then(|v| v.as_array()) else {
            continue;
        };
        let joined: Vec<String> = rows
            .iter()
            .map(|row| match row.as_array() {
                Some(parts) => parts
                    .iter()
                    .filter_map(|p| p.as_str())
                    .collect::<Vec<_>>()
                    .join(""),
                None => row.as_str().unwrap_or("").to_string(),
            })
            .collect();

        if kind == 1 && translations.is_empty() {
            translations = joined;
        } else if kind == 0 && romaji.is_empty() {
            romaji = joined;
        }
    }

    (translations, romaji)
}

/// 解析解密后的明文酷狗 KRC 为统一 [`Lyrics`]
pub fn parse_krc_text(content: &str) -> Result<Lyrics, LyricParseError> {
    let stripped = content.trim_start_matches('\u{FEFF}');
    if stripped.trim().is_empty() {
        return Err(LyricParseError::EmptyContent);
    }

    let mut lyrics = Lyrics::empty();
    lyrics.format = LyricFormat::Krc;

    let mut lines: Vec<LyricLine> = Vec::new();
    let mut embedded_zh: Vec<String> = Vec::new();
    let mut embedded_roma: Vec<String> = Vec::new();

    for raw in stripped.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }

        if let Some((start_ms, dur_ms, rest)) = parse_krc_line_header(line) {
            let end_ms = start_ms.saturating_add(dur_ms);
            let (text, words) = parse_krc_words(start_ms, rest);
            lines.push(LyricLine::with_words(start_ms, Some(end_ms), text, words));
            continue;
        }

        if let Some(after) = line.strip_prefix('[') {
            if let Some(end) = after.find(']') {
                let tag = &after[..end];
                if let Some((raw_k, raw_v)) = tag.split_once(':') {
                    let k = raw_k.trim();
                    let v = raw_v.trim();
                    match k.to_ascii_lowercase().as_str() {
                        "ti" | "title" if !v.is_empty() => {
                            lyrics.title = Some(v.to_string());
                            lyrics.metadata.title = Some(v.to_string());
                        }
                        "ar" | "artist" if !v.is_empty() => {
                            lyrics.artist = Some(v.to_string());
                            lyrics.metadata.artist = Some(v.to_string());
                        }
                        "al" | "album" if !v.is_empty() => {
                            lyrics.metadata.album = Some(v.to_string());
                        }
                        "by" if !v.is_empty() => {
                            lyrics.metadata.by = Some(v.to_string());
                        }
                        "offset" => {
                            if let Ok(off) = v.parse::<i64>() {
                                lyrics.offset_ms = off;
                                lyrics.metadata.offset_ms = off;
                            }
                        }
                        "language" => {
                            let (zh, roma) = decode_krc_language_tag(v);
                            if !zh.is_empty() {
                                embedded_zh = zh;
                            }
                            if !roma.is_empty() {
                                embedded_roma = roma;
                            }
                        }
                        _ if !k.is_empty() => {
                            lyrics
                                .metadata
                                .unknown_tags
                                .push((k.to_string(), v.to_string()));
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    // 酷狗 KRC `[language:]` 数组与 KRC 歌词行按行序一一对应
    if !embedded_zh.is_empty() {
        let mut matched = 0usize;
        for (i, line) in lines.iter_mut().enumerate() {
            if let Some(tr) = embedded_zh.get(i).map(|s| s.trim()).filter(|s| !s.is_empty()) {
                line.translation = Some(tr.to_string());
                line.translations.insert("zh".to_string(), tr.to_string());
                matched += 1;
            }
        }
        if matched > 0 {
            lyrics.translation_source = Some("kugou:krc".to_string());
        }
    }

    if !embedded_roma.is_empty() {
        for (i, line) in lines.iter_mut().enumerate() {
            if let Some(rm) = embedded_roma.get(i).map(|s| s.trim()).filter(|s| !s.is_empty()) {
                line.translations.insert("romaji".to_string(), rm.to_string());
                if line.translation.is_none() {
                    line.translation = Some(rm.to_string());
                }
            }
        }
    }

    if lines.is_empty() {
        return Err(LyricParseError::MalformedSyntax(
            "未解析出任何有效的 KRC 歌词行".to_string(),
        ));
    }

    lines.sort_by_key(|l| l.time_ms);
    lyrics.lines = lines;
    lyrics.finalize();
    Ok(lyrics)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::ZlibEncoder;
    use flate2::Compression;
    use std::io::Write;

    fn encrypt_krc_for_test(plain: &str) -> Vec<u8> {
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(plain.as_bytes()).unwrap();
        let compressed = enc.finish().unwrap();
        let mut out = Vec::with_capacity(4 + compressed.len());
        out.extend_from_slice(b"krc1");
        for (i, b) in compressed.iter().enumerate() {
            out.push(b ^ KRC_XOR_KEY[i % KRC_XOR_KEY.len()]);
        }
        out
    }

    #[test]
    fn decrypt_and_parse_krc_roundtrip_with_translation_and_romaji() {
        let lang_json = serde_json::json!({
            "content": [
                { "type": 1, "language": 0, "lyricContent": [["接通电源线"], ["记得做好防护"]] },
                { "type": 0, "language": 0, "lyricContent": [["su ", "icchi"], ["ri ", "memba"]] }
            ],
            "version": 1
        })
        .to_string();
        let lang_b64 = base64::engine::general_purpose::STANDARD.encode(lang_json.as_bytes());
        let plain = format!(
            "[ti:world.execute(me);]\n[ar:Mili]\n[language:{}]\n[270,1600]<0,400,0>Switch <400,300,0>on <700,900,0>power\n[1930,1900]<0,600,0>Remember <600,1300,0>protection\n",
            lang_b64
        );

        let encrypted = encrypt_krc_for_test(&plain);
        let decoded = decrypt_krc_bytes(&encrypted).unwrap();
        let lyrics = parse_krc_text(&decoded).unwrap();

        assert_eq!(lyrics.format, LyricFormat::Krc);
        assert!(lyrics.has_word_timing);
        assert!(lyrics.has_translation);
        assert_eq!(lyrics.title.as_deref(), Some("world.execute(me);"));
        assert_eq!(lyrics.translation_source.as_deref(), Some("kugou:krc"));
        assert_eq!(lyrics.lines.len(), 2);

        let l0 = &lyrics.lines[0];
        assert_eq!(l0.time_ms, 270);
        assert_eq!(l0.end_ms, Some(1870));
        assert_eq!(l0.text, "Switch on power");
        assert_eq!(l0.words.len(), 3);
        // 相对偏移转绝对时间戳：270 + 400 = 670
        assert_eq!(l0.words[1].start_ms, 670);
        assert_eq!(l0.words[1].end_ms, 970);
        assert_eq!(l0.translation.as_deref(), Some("接通电源线"));
        assert_eq!(l0.translations.get("romaji").map(String::as_str), Some("su icchi"));
    }
}
