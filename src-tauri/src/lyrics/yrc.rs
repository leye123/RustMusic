//! YRC 逐字歌词解析器（网易云音乐官方 YRC 规范 + 变体适配器接口）。
//!
//! 明确支持的规范（网易云音乐 `/api/song/lyric` `yrc.lyric` 实际返回格式）：
//! 1. 可选 JSON 元数据行：`{"t":0,"c":[{"tx":"作词: "},{"tx":"某人"}]}`
//!    —— 解析为制作人员/元数据记录，未知字段原样保留到 `metadata.unknown_tags`。
//! 2. 逐字歌词行：`[lineStartMs,lineDurationMs](wordStartMs,wordDurationMs,flag)wordText(wordStartMs,wordDurationMs,flag)wordText...`
//!    - `lineStartMs`、`lineDurationMs` 单位为毫秒（非负整数）；
//!    - 每个字词前缀 `(wordStartMs,wordDurationMs,0)` 中 `wordStartMs` 为绝对毫秒时间戳，
//!      `wordDurationMs` 为该字词持续毫秒数，第三项为保留标志（通常为 `0`）。
//!
//! 变体边界：
//! - 对于其它未知来源/私有方言（例如非标准括号格式、缺字段元组或非网易云 JSON 歌词对象），
//!   不凭空猜测时间戳规则，而是先交由已注册的 [`YrcVariantAdapter`]，若无适配器接管则返回明确的
//!   [`LyricParseError::UnsupportedVariant`] 或记录告警，避免把错误解析结果当成正确歌词。

use std::sync::Arc;

use serde_json::Value;

use crate::lyrics::model::{LyricFormat, LyricLine, LyricWord, Lyrics};
use crate::lyrics::parser::{LyricParseError, LyricParser};

/// 未知或第三方 YRC 变体的扩展适配器接口
pub trait YrcVariantAdapter: Send + Sync {
    fn variant_name(&self) -> &'static str;
    fn matches(&self, content: &str) -> bool;
    fn parse(&self, content: &str) -> Result<Lyrics, LyricParseError>;
}

pub struct YrcParser {
    adapters: Vec<Arc<dyn YrcVariantAdapter>>,
}

impl Default for YrcParser {
    fn default() -> Self {
        Self {
            adapters: Vec::new(),
        }
    }
}

impl YrcParser {
    pub fn with_adapter(mut self, adapter: Arc<dyn YrcVariantAdapter>) -> Self {
        self.adapters.push(adapter);
        self
    }
}

impl LyricParser for YrcParser {
    fn name(&self) -> &'static str {
        "yrc"
    }

    fn format(&self) -> LyricFormat {
        LyricFormat::Yrc
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["yrc"]
    }

    fn can_parse(&self, content: &str, ext_hint: Option<&str>) -> bool {
        if ext_hint == Some("yrc") {
            return true;
        }
        if self.adapters.iter().any(|a| a.matches(content)) {
            return true;
        }
        // 内容嗅探：至少存在一行标准的 `[数字,数字](数字,数字` 网易云 YRC 逐字结构
        content.lines().any(|raw| {
            let line = raw.trim().trim_start_matches('\u{FEFF}');
            parse_yrc_line_header(line)
                .map(|(_, _, rest)| rest.starts_with('('))
                .unwrap_or(false)
        })
    }

    fn parse(&self, content: &str) -> Result<Lyrics, LyricParseError> {
        let stripped = content.trim_start_matches('\u{FEFF}');
        if stripped.trim().is_empty() {
            return Err(LyricParseError::EmptyContent);
        }

        // 先检查是否命中第三方变体适配器
        for adapter in &self.adapters {
            if adapter.matches(stripped) {
                return adapter.parse(stripped);
            }
        }

        parse_netease_yrc(stripped)
    }
}

/// 解析行首 `[lineStartMs,lineDurationMs]`，返回 `(start_ms, duration_ms, remaining)`
fn parse_yrc_line_header(line: &str) -> Option<(u64, u64, &str)> {
    let after = line.strip_prefix('[')?;
    let close = after.find(']')?;
    let header = &after[..close];
    let (s_str, d_str) = header.split_once(',')?;
    if s_str.contains(':') || d_str.contains(':') {
        return None;
    }
    let start_ms: u64 = s_str.trim().parse().ok()?;
    let duration_ms: u64 = d_str.trim().parse().ok()?;
    Some((start_ms, duration_ms, &after[close + 1..]))
}

/// 解析网易云 YRC 元数据 JSON 行：`{"t":0,"c":[{"tx":"作词: "},{"tx":"某人"}]}`
fn parse_yrc_json_meta_line(line: &str, lyrics: &mut Lyrics) -> Result<bool, LyricParseError> {
    let Ok(val) = serde_json::from_str::<Value>(line) else {
        return Ok(false);
    };
    let Some(obj) = val.as_object() else {
        return Ok(false);
    };

    // 网易云标准元数据行含 `"t"` 与 `"c"` 数组
    if let (Some(t), Some(c_arr)) = (obj.get("t").and_then(|v| v.as_u64()), obj.get("c").and_then(|v| v.as_array())) {
        let combined: String = c_arr
            .iter()
            .filter_map(|item| item.get("tx").and_then(|v| v.as_str()))
            .collect();
        let trimmed = combined.trim();
        if !trimmed.is_empty() {
            if let Some(rest) = trimmed
                .strip_prefix("作词:")
                .or_else(|| trimmed.strip_prefix("作词："))
                .or_else(|| trimmed.strip_prefix("Lyrics by:"))
                .or_else(|| trimmed.strip_prefix("Lyrics by："))
            {
                let v = rest.trim();
                if !v.is_empty() && lyrics.metadata.lyricist.is_none() {
                    lyrics.metadata.lyricist = Some(v.to_string());
                }
            }
            lyrics
                .metadata
                .unknown_tags
                .push((format!("yrc_meta@{}", t), trimmed.to_string()));
        }
        return Ok(true);
    }

    // 非标准 JSON 歌词变体：明确拒绝猜测，交给上层诊断
    Err(LyricParseError::UnsupportedVariant {
        format: "YRC".to_string(),
        detail: "检测到非网易云规范的 JSON 歌词结构，当前尚未注册对应变体适配器".to_string(),
    })
}

/// 解析网易云 YRC 行内逐字列表：`(start,dur,flag)text(start,dur,flag)text...`
fn parse_yrc_words(
    line_start_ms: u64,
    line_end_ms: u64,
    body: &str,
) -> Result<(String, Vec<LyricWord>), String> {
    let mut words: Vec<LyricWord> = Vec::new();
    let mut plain = String::new();

    // 扫描所有形如 `(digits,digits,digits)` 的元组边界
    let bytes = body.as_bytes();
    let mut tuples: Vec<(usize, usize, u64, u64)> = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'(' {
            if let Some(rel_close) = body[i + 1..].find(')') {
                let inside = &body[i + 1..i + 1 + rel_close];
                let parts: Vec<&str> = inside.split(',').collect();
                if parts.len() == 3 {
                    if let (Ok(ws), Ok(wd), Ok(_flag)) = (
                        parts[0].trim().parse::<u64>(),
                        parts[1].trim().parse::<u64>(),
                        parts[2].trim().parse::<i64>(),
                    ) {
                        tuples.push((i, i + 1 + rel_close + 1, ws, wd));
                        i += 1 + rel_close + 1;
                        continue;
                    }
                }
            }
        }
        i += 1;
    }

    if tuples.is_empty() {
        // 没有标准 3 元组但存在括号：很可能是未知变体（如 2 元组或相对偏移格式）
        if body.contains('(') && body.contains(')') {
            return Err("行内字词括号不是网易云标准 3 元组 (startMs,durMs,flag)".to_string());
        }
        // 纯行文本（退化兼容）
        return Ok((body.trim().to_string(), Vec::new()));
    }

    for idx in 0..tuples.len() {
        let (_, text_start, w_start, w_dur) = tuples[idx];
        let text_end = if idx + 1 < tuples.len() {
            tuples[idx + 1].0
        } else {
            body.len()
        };
        let piece = &body[text_start..text_end];
        if piece.is_empty() {
            continue;
        }
        plain.push_str(piece);
        // 防御性校正：若某字词起始早于行起始，保留绝对值但保证 end >= start
        let start = if w_start == 0 && line_start_ms > 0 {
            line_start_ms
        } else {
            w_start
        };
        let end = start.saturating_add(w_dur).max(start);
        // 避免单字越过整行太远（仅当 line_end_ms 合法且超过 10s 异常值时记录）
        let clamped_end = if line_end_ms > start && end > line_end_ms.saturating_add(5_000) {
            line_end_ms
        } else {
            end
        };
        words.push(LyricWord::new(piece.to_string(), start, clamped_end));
    }

    Ok((plain.trim_end_matches('\r').to_string(), words))
}

/// 解析网易云标准 YRC 文本为统一 [`Lyrics`]
pub fn parse_netease_yrc(content: &str) -> Result<Lyrics, LyricParseError> {
    let mut lyrics = Lyrics::empty();
    lyrics.format = LyricFormat::Yrc;

    let mut lines: Vec<LyricLine> = Vec::new();
    let mut unsupported_rows = 0usize;
    let mut total_non_empty = 0usize;

    for raw in content.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        total_non_empty += 1;

        if line.starts_with('{') && line.ends_with('}') {
            if parse_yrc_json_meta_line(line, &mut lyrics)? {
                continue;
            }
        }

        if let Some((start_ms, dur_ms, rest)) = parse_yrc_line_header(line) {
            let end_ms = start_ms.saturating_add(dur_ms);
            match parse_yrc_words(start_ms, end_ms, rest) {
                Ok((text, words)) => {
                    lines.push(LyricLine::with_words(start_ms, Some(end_ms), text, words));
                }
                Err(reason) => {
                    unsupported_rows += 1;
                    lyrics.warnings.push(format!("YRC 行解析跳过：{}", reason));
                }
            }
            continue;
        }

        // 兼容偶尔夹杂的普通元数据标签如 [offset:0]
        if let Some(after) = line.strip_prefix('[') {
            if let Some(end) = after.find(']') {
                let tag = &after[..end];
                if let Some((k, v)) = tag.split_once(':') {
                    let key = k.trim();
                    let val = v.trim();
                    if key.eq_ignore_ascii_case("offset") {
                        if let Ok(off) = val.parse::<i64>() {
                            lyrics.offset_ms = off;
                            lyrics.metadata.offset_ms = off;
                            continue;
                        }
                    } else if !key.is_empty() && !key.bytes().all(|b| b.is_ascii_digit()) {
                        lyrics
                            .metadata
                            .unknown_tags
                            .push((key.to_string(), val.to_string()));
                        continue;
                    }
                }
            }
        }

        unsupported_rows += 1;
    }

    if lines.is_empty() && total_non_empty > 0 && unsupported_rows > 0 {
        return Err(LyricParseError::UnsupportedVariant {
            format: "YRC".to_string(),
            detail: "未识别到有效的网易云 YRC `[startMs,durMs](wStart,wDur,flag)词` 结构，可能是尚未支持的变体格式".to_string(),
        });
    }

    lines.sort_by_key(|l| l.time_ms);
    lyrics.lines = lines;
    lyrics.finalize();
    Ok(lyrics)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 来源于网易云音乐 `/api/song/lyric` `yrc.lyric` 实际线上的真实语法样本
    const SAMPLE_NETEASE_YRC: &str = r#"{"t":0,"c":[{"tx":"作词: "},{"tx":"申名利"}]}
{"t":1000,"c":[{"tx":"作曲: "},{"tx":"印子月"}]}
[22755,3240](22755,420,0)我(23175,380,0)们(23555,510,0)几(24065,430,0)亿(24495,600,0)分(25095,900,0)之一
[26100,2800](26100,400,0)Hello (26500,900,0)world(27400,1500,0)!"#;

    #[test]
    fn parse_netease_yrc_extracts_meta_lines_and_words() {
        let lyrics = parse_netease_yrc(SAMPLE_NETEASE_YRC).unwrap();
        assert_eq!(lyrics.format, LyricFormat::Yrc);
        assert!(lyrics.has_word_timing);
        assert_eq!(lyrics.metadata.lyricist.as_deref(), Some("申名利"));
        assert_eq!(lyrics.lines.len(), 2);

        let l0 = &lyrics.lines[0];
        assert_eq!(l0.time_ms, 22_755);
        assert_eq!(l0.end_ms, Some(25_995));
        assert_eq!(l0.text, "我们几亿分之一");
        assert_eq!(l0.words.len(), 6);
        assert_eq!(l0.words[0].text, "我");
        assert_eq!(l0.words[0].start_ms, 22_755);
        assert_eq!(l0.words[0].end_ms, 23_175);
        assert_eq!(l0.words[0].duration_ms, 420);
        assert_eq!(l0.words[5].text, "之一");
        assert_eq!(l0.words[5].end_ms, 25_995);

        let l1 = &lyrics.lines[1];
        assert_eq!(l1.text, "Hello world!");
        assert_eq!(l1.words.len(), 3);
        assert_eq!(l1.words[0].text, "Hello ");
    }

    #[test]
    fn unknown_yrc_variant_fails_explicitly_instead_of_guessing() {
        // 2 元组方言不是网易云 YRC 3 元组，应明确返回 UnsupportedVariant
        let weird = "[1000,2000](100,200)Foo(300,400)Bar";
        let err = parse_netease_yrc(weird).unwrap_err();
        assert!(matches!(err, LyricParseError::UnsupportedVariant { .. }));

        // 非网易云 JSON 对象
        let weird_json = r#"{"format":"custom_yrc_v9","lines":[]}"#;
        let err2 = parse_netease_yrc(weird_json).unwrap_err();
        assert!(matches!(err2, LyricParseError::UnsupportedVariant { .. }));
    }

    #[test]
    fn custom_yrc_variant_adapter_hook_works() {
        struct SimpleAdapter;
        impl YrcVariantAdapter for SimpleAdapter {
            fn variant_name(&self) -> &'static str {
                "test-v2"
            }
            fn matches(&self, content: &str) -> bool {
                content.starts_with("#YRC-TEST-V2")
            }
            fn parse(&self, _content: &str) -> Result<Lyrics, LyricParseError> {
                let mut l = Lyrics::empty();
                l.format = LyricFormat::Yrc;
                l.lines.push(LyricLine::simple(500, "Adapted".into()));
                l.finalize();
                Ok(l)
            }
        }
        let parser = YrcParser::default().with_adapter(Arc::new(SimpleAdapter));
        let res = parser.parse("#YRC-TEST-V2\n...").unwrap();
        assert_eq!(res.lines[0].text, "Adapted");
    }
}
