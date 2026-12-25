//! 可扩展的歌词解析器抽象与注册表。
//!
//! 新增歌词格式只需实现 [`LyricParser`] 并在 [`ParserRegistry::with_defaults`] 注册，
//! 无需修改播放器核心或前端渲染代码。

use std::fmt;
use std::sync::Arc;

use crate::lyrics::model::{LyricFormat, Lyrics};

/// 歌词解析错误（明确区分空内容、格式不支持、变体未实现与语法错误）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LyricParseError {
    EmptyContent,
    UnsupportedFormat(String),
    UnsupportedVariant { format: String, detail: String },
    MalformedSyntax(String),
}

impl fmt::Display for LyricParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LyricParseError::EmptyContent => write!(f, "歌词内容为空"),
            LyricParseError::UnsupportedFormat(ext) => {
                write!(f, "暂不支持的歌词格式：{}", ext)
            }
            LyricParseError::UnsupportedVariant { format, detail } => {
                write!(f, "{} 格式变体暂未支持：{}", format, detail)
            }
            LyricParseError::MalformedSyntax(msg) => write!(f, "歌词解析失败：{}", msg),
        }
    }
}

impl std::error::Error for LyricParseError {}

/// 歌词格式解析器统一接口
pub trait LyricParser: Send + Sync {
    /// 解析器名称（用于日志与扩展诊断）
    fn name(&self) -> &'static str;

    /// 主目标格式
    fn format(&self) -> LyricFormat;

    /// 支持的文件扩展名（小写、不含点）
    fn extensions(&self) -> &'static [&'static str];

    /// 内容或扩展名嗅探：判断是否可由本解析器处理
    fn can_parse(&self, content: &str, ext_hint: Option<&str>) -> bool;

    /// 执行解析，转换为统一 [`Lyrics`] 数据模型
    fn parse(&self, content: &str) -> Result<Lyrics, LyricParseError>;
}

/// 歌词解析器注册表（按优先级顺序匹配，支持运行时动态注册新格式）
pub struct ParserRegistry {
    parsers: Vec<Arc<dyn LyricParser>>,
}

impl ParserRegistry {
    pub fn empty() -> Self {
        Self { parsers: Vec::new() }
    }

    /// 创建包含全部内置格式（TTML / YRC / KRC / Enhanced LRC / LRC）的默认注册表。
    /// 顺序很关键：更特化的结构化格式（TTML XML、YRC/KRC 逐字）排在通用 LRC 之前。
    pub fn with_defaults() -> Self {
        let mut reg = Self::empty();
        reg.register(Arc::new(crate::lyrics::ttml::TtmlParser));
        reg.register(Arc::new(crate::lyrics::yrc::YrcParser::default()));
        reg.register(Arc::new(crate::lyrics::krc::KrcParser));
        reg.register(Arc::new(crate::lyrics::lrc::LrcParser));
        reg
    }

    /// 注册新格式解析器（插到尾部，不破坏既有格式优先级）
    pub fn register(&mut self, parser: Arc<dyn LyricParser>) {
        self.parsers.push(parser);
    }

    /// 列出已注册的全部扩展名（去重）
    pub fn supported_extensions(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        for p in &self.parsers {
            for ext in p.extensions() {
                if !out.contains(ext) {
                    out.push(*ext);
                }
            }
        }
        out
    }

    /// 自动识别并解析歌词文本。
    ///
    /// 匹配策略：
    /// 1. 若提供了 `ext_hint`（例如 `"ttml"` / `"yrc"` / `"lrc"`），先找声明支持该扩展名且接受内容的解析器；
    /// 2. 否则按注册顺序做内容嗅探（处理后缀误标成 `.txt` 或内嵌标签的场景）；
    /// 3. 若显式指定了无法识别的扩展名且内容也不是已知同步歌词格式，返回 `UnsupportedFormat`；
    /// 4. 若扩展名为 `.txt` 或无后缀且不含时间戳，按 `PlainText` 兜底（保留非空行以便阅读与编辑）。
    pub fn parse_auto(&self, content: &str, ext_hint: Option<&str>) -> Result<Lyrics, LyricParseError> {
        let stripped = content.trim_start_matches('\u{FEFF}');
        if stripped.trim().is_empty() {
            return Err(LyricParseError::EmptyContent);
        }

        let norm_ext = ext_hint
            .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
            .filter(|e| !e.is_empty());

        // 1) 优先按扩展名精确匹配
        if let Some(ref ext) = norm_ext {
            for p in &self.parsers {
                if p.extensions().contains(&ext.as_str()) && p.can_parse(stripped, Some(ext.as_str())) {
                    return p.parse(stripped);
                }
            }
        }

        // 2) 内容嗅探（允许扩展名缺失或 .txt 内含合法 TTML/YRC/LRC）
        for p in &self.parsers {
            if p.can_parse(stripped, norm_ext.as_deref()) {
                return p.parse(stripped);
            }
        }

        // 3) 若用户明确导入了未知扩展名（非 txt），返回明确不支持错误
        if let Some(ref ext) = norm_ext {
            if ext != "txt" && !self.supported_extensions().contains(&ext.as_str()) {
                return Err(LyricParseError::UnsupportedFormat(ext.clone()));
            }
        }

        // 4) 纯文本兜底：保留可读行并标记为 PlainText（带提示告警）
        let mut lyrics = Lyrics::empty();
        lyrics.format = LyricFormat::PlainText;
        for line in stripped.lines() {
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                lyrics.lines.push(crate::lyrics::model::LyricLine::simple(0, trimmed.to_string()));
            }
        }
        lyrics
            .warnings
            .push("未检测到同步时间戳，已按纯文本歌词导入".to_string());
        lyrics.finalize();
        Ok(lyrics)
    }
}

/// 使用默认注册表自动解析歌词的便捷入口
pub fn parse_auto(content: &str, ext_hint: Option<&str>) -> Result<Lyrics, LyricParseError> {
    ParserRegistry::with_defaults().parse_auto(content, ext_hint)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct CustomDummyParser;
    impl LyricParser for CustomDummyParser {
        fn name(&self) -> &'static str {
            "dummy"
        }
        fn format(&self) -> LyricFormat {
            LyricFormat::Unknown("dummy".to_string())
        }
        fn extensions(&self) -> &'static [&'static str] {
            &["dmy"]
        }
        fn can_parse(&self, _content: &str, ext_hint: Option<&str>) -> bool {
            ext_hint == Some("dmy")
        }
        fn parse(&self, content: &str) -> Result<Lyrics, LyricParseError> {
            let mut l = Lyrics::empty();
            l.format = self.format();
            l.lines.push(crate::lyrics::model::LyricLine::simple(
                1000,
                content.trim().to_string(),
            ));
            l.finalize();
            Ok(l)
        }
    }

    #[test]
    fn registry_supports_custom_parser_extension() {
        let mut reg = ParserRegistry::with_defaults();
        reg.register(Arc::new(CustomDummyParser));
        assert!(reg.supported_extensions().contains(&"dmy"));
        let res = reg.parse_auto("hello custom", Some("dmy")).unwrap();
        assert_eq!(res.format, LyricFormat::Unknown("dummy".to_string()));
        assert_eq!(res.lines.len(), 1);
        assert_eq!(res.lines[0].text, "hello custom");
    }

    #[test]
    fn registry_rejects_empty_and_unsupported_ext() {
        let reg = ParserRegistry::with_defaults();
        assert_eq!(reg.parse_auto("   \n\t", Some("lrc")), Err(LyricParseError::EmptyContent));
        assert!(matches!(
            reg.parse_auto("krc1corrupted", Some("krc")),
            Err(LyricParseError::MalformedSyntax(_))
        ));
        assert!(matches!(
            reg.parse_auto("some random content", Some("srt")),
            Err(LyricParseError::UnsupportedFormat(_))
        ));
    }
}
