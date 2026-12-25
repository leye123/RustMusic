//! TTML（Timed Text Markup Language）XML 歌词解析器。
//!
//! 严格基于 W3C TTML 1/2 核心规范实现，并兼容 Apple Music / AMLL 常见的可选扩展属性：
//! - 独立零依赖 XML 词法与树解析器：完整处理 XML 声明、注释、CDATA、命名空间前缀、自闭合标签与实体转义；
//! - 支持 `<head>` 元数据（`<ttm:title>`、`<ttm:agent>`、`<ttm:desc>`、`<amll:meta>` / `<meta>`，未知标签原样保留）；
//! - 支持 `<body>` → `<div>` → `<p>` → 嵌套 `<span>` 层级结构；
//! - 支持标准时间表达式：`hh:mm:ss.fff`、`mm:ss.fff`、`ss.fff`、`12.5s`、`12500ms`、`1.5m`、`0.5h`，
//!   以及 `begin` / `end` / `dur` 与父级容器时间继承；
//! - 明确区分标准 W3C 节点与可选扩展（`ttm:role="x-translation"` / `"x-roman"` / `"x-bg"`），
//!   不将特定扩展假设为全部 TTML 文件必选结构；遇到未声明帧率的 `f`/`t` 帧时间会记录告警而不是硬猜。

use std::collections::HashMap;

use crate::lyrics::model::{LyricFormat, LyricLine, LyricWord, Lyrics};
use crate::lyrics::parser::{LyricParseError, LyricParser};

pub struct TtmlParser;

impl LyricParser for TtmlParser {
    fn name(&self) -> &'static str {
        "ttml"
    }

    fn format(&self) -> LyricFormat {
        LyricFormat::Ttml
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["ttml", "xml"]
    }

    fn can_parse(&self, content: &str, ext_hint: Option<&str>) -> bool {
        let trimmed = content.trim_start_matches('\u{FEFF}').trim_start();
        if ext_hint == Some("ttml") {
            return trimmed.starts_with('<');
        }
        // XML 内容嗅探：必须含 `<tt` 根标签（带或不带命名空间前缀）或 TTML 命名空间 URI
        trimmed.starts_with('<')
            && (trimmed.contains("<tt")
                || trimmed.contains(":tt ")
                || trimmed.contains(":tt>")
                || trimmed.contains("www.w3.org/ns/ttml"))
    }

    fn parse(&self, content: &str) -> Result<Lyrics, LyricParseError> {
        parse_ttml(content)
    }
}

// ===== 轻量级纯 Rust XML DOM 解析器（支持命名空间、注释、CDATA、实体转义） =====

#[derive(Debug, Clone)]
struct XmlElement {
    /// 去掉命名空间前缀后的本地名（小写）
    local_name: String,
    /// 原始标签名（含前缀，用于元数据保留）
    raw_name: String,
    /// 属性表：同时支持按原始名与本地名查询
    attrs: Vec<(String, String)>,
    children: Vec<XmlNode>,
}

#[derive(Debug, Clone)]
enum XmlNode {
    Element(XmlElement),
    Text(String),
}

impl XmlElement {
    fn attr(&self, name: &str) -> Option<&str> {
        // 先精确匹配（如 xml:lang / ttm:role），再退化匹配本地名
        if let Some((_, v)) = self.attrs.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)) {
            return Some(v.as_str());
        }
        let target_local = local_name_of(name);
        self.attrs
            .iter()
            .find(|(k, _)| local_name_of(k).eq_ignore_ascii_case(target_local))
            .map(|(_, v)| v.as_str())
    }

    fn attr_exact(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    fn text_content(&self) -> String {
        let mut out = String::new();
        for child in &self.children {
            match child {
                XmlNode::Text(t) => out.push_str(t),
                XmlNode::Element(el) => out.push_str(&el.text_content()),
            }
        }
        out
    }

    fn child_elements(&self) -> impl Iterator<Item = &XmlElement> {
        self.children.iter().filter_map(|c| match c {
            XmlNode::Element(e) => Some(e),
            XmlNode::Text(_) => None,
        })
    }
}

fn local_name_of(raw: &str) -> &str {
    raw.rsplit_once(':').map(|(_, l)| l).unwrap_or(raw)
}

fn unescape_xml(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        let rest = &input[i..];
        if let Some(after_amp) = rest.strip_prefix('&') {
            if let Some(semi) = after_amp.find(';') {
                let ent = &after_amp[..semi];
                let decoded = match ent {
                    "amp" => Some("&".to_string()),
                    "lt" => Some("<".to_string()),
                    "gt" => Some(">".to_string()),
                    "quot" => Some("\"".to_string()),
                    "apos" => Some("'".to_string()),
                    "nbsp" => Some("\u{00A0}".to_string()),
                    _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                        u32::from_str_radix(&ent[2..], 16)
                            .ok()
                            .and_then(char::from_u32)
                            .map(|c| c.to_string())
                    }
                    _ if ent.starts_with('#') => ent[1..]
                        .parse::<u32>()
                        .ok()
                        .and_then(char::from_u32)
                        .map(|c| c.to_string()),
                    _ => None,
                };
                if let Some(s) = decoded {
                    out.push_str(&s);
                    i += 1 + semi + 1;
                    continue;
                }
            }
        }
        let ch = rest.chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

struct XmlCursor<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> XmlCursor<'a> {
    fn new(src: &'a str) -> Self {
        Self { src, pos: 0 }
    }

    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn skip_ws(&mut self) {
        while let Some(ch) = self.rest().chars().next() {
            if ch.is_whitespace() {
                self.pos += ch.len_utf8();
            } else {
                break;
            }
        }
    }

    fn parse_root(&mut self) -> Result<XmlElement, LyricParseError> {
        loop {
            self.skip_ws();
            let rest = self.rest();
            if rest.is_empty() {
                return Err(LyricParseError::MalformedSyntax("未找到 TTML 根节点".into()));
            }
            if rest.starts_with("<?") {
                if let Some(end) = rest.find("?>") {
                    self.pos += end + 2;
                    continue;
                } else {
                    return Err(LyricParseError::MalformedSyntax("未闭合的 XML 处理指令".into()));
                }
            }
            if rest.starts_with("<!--") {
                if let Some(end) = rest.find("-->") {
                    self.pos += end + 3;
                    continue;
                } else {
                    return Err(LyricParseError::MalformedSyntax("未闭合的 XML 注释".into()));
                }
            }
            if rest.starts_with("<!DOCTYPE") || rest.starts_with("<!doctype") {
                if let Some(end) = rest.find('>') {
                    self.pos += end + 1;
                    continue;
                } else {
                    return Err(LyricParseError::MalformedSyntax("未闭合的 DOCTYPE 声明".into()));
                }
            }
            if rest.starts_with('<') {
                return self.parse_element();
            }
            return Err(LyricParseError::MalformedSyntax("TTML 文档必须以 XML 元素开始".into()));
        }
    }

    fn parse_name(&mut self) -> Result<String, LyricParseError> {
        let start = self.pos;
        while let Some(ch) = self.rest().chars().next() {
            if ch.is_whitespace() || matches!(ch, '=' | '>' | '/' | '<' | '"' | '\'') {
                break;
            }
            self.pos += ch.len_utf8();
        }
        if self.pos == start {
            return Err(LyricParseError::MalformedSyntax("预期 XML 标签或属性名".into()));
        }
        Ok(self.src[start..self.pos].to_string())
    }

    fn parse_attr_value(&mut self) -> Result<String, LyricParseError> {
        self.skip_ws();
        let quote = self
            .rest()
            .chars()
            .next()
            .filter(|c| *c == '"' || *c == '\'')
            .ok_or_else(|| LyricParseError::MalformedSyntax("XML 属性值缺少引号".into()))?;
        self.pos += 1;
        let start = self.pos;
        let rel_end = self
            .rest()
            .find(quote)
            .ok_or_else(|| LyricParseError::MalformedSyntax("XML 属性值引号未闭合".into()))?;
        let raw = &self.src[start..start + rel_end];
        self.pos += rel_end + 1;
        Ok(unescape_xml(raw))
    }

    fn parse_element(&mut self) -> Result<XmlElement, LyricParseError> {
        if !self.rest().starts_with('<') {
            return Err(LyricParseError::MalformedSyntax("预期 '<'".into()));
        }
        self.pos += 1;
        let raw_name = self.parse_name()?;
        let local_name = local_name_of(&raw_name).to_ascii_lowercase();
        let mut attrs = Vec::new();
        let mut self_closing = false;

        loop {
            self.skip_ws();
            let rest = self.rest();
            if rest.is_empty() {
                return Err(LyricParseError::MalformedSyntax(format!(
                    "标签 <{}> 未闭合",
                    raw_name
                )));
            }
            if rest.starts_with("/>") {
                self.pos += 2;
                self_closing = true;
                break;
            }
            if rest.starts_with('>') {
                self.pos += 1;
                break;
            }
            let attr_name = self.parse_name()?;
            self.skip_ws();
            if self.rest().starts_with('=') {
                self.pos += 1;
                let val = self.parse_attr_value()?;
                attrs.push((attr_name, val));
            } else {
                attrs.push((attr_name, String::new()));
            }
        }

        let mut children = Vec::new();
        if !self_closing {
            loop {
                let rest = self.rest();
                if rest.is_empty() {
                    // 容错：未闭合标签不直接崩溃整个文档，结束当前元素
                    break;
                }
                if rest.starts_with("</") {
                    self.pos += 2;
                    let close_name = self.parse_name().unwrap_or_default();
                    self.skip_ws();
                    if self.rest().starts_with('>') {
                        self.pos += 1;
                    }
                    let _ = close_name;
                    break;
                }
                if rest.starts_with("<!--") {
                    if let Some(end) = rest.find("-->") {
                        self.pos += end + 3;
                        continue;
                    } else {
                        break;
                    }
                }
                if rest.starts_with("<![CDATA[") {
                    let after = &rest[9..];
                    if let Some(end) = after.find("]]>") {
                        children.push(XmlNode::Text(after[..end].to_string()));
                        self.pos += 9 + end + 3;
                        continue;
                    } else {
                        children.push(XmlNode::Text(after.to_string()));
                        self.pos = self.src.len();
                        break;
                    }
                }
                if rest.starts_with("<?") {
                    if let Some(end) = rest.find("?>") {
                        self.pos += end + 2;
                        continue;
                    } else {
                        break;
                    }
                }
                if rest.starts_with('<') {
                    let child = self.parse_element()?;
                    children.push(XmlNode::Element(child));
                } else {
                    let next_lt = rest.find('<').unwrap_or(rest.len());
                    let text = unescape_xml(&rest[..next_lt]);
                    self.pos += next_lt;
                    if !text.is_empty() {
                        children.push(XmlNode::Text(text));
                    }
                }
            }
        }

        Ok(XmlElement {
            local_name,
            raw_name,
            attrs,
            children,
        })
    }
}

// ===== TTML 时间表达式解析 =====

/// 解析 W3C TTML 时间表达式，返回毫秒。
///
/// 支持：
/// - 时钟格式：`hh:mm:ss.fff`、`mm:ss.fff`、`ss.fff`（以及无小数部分）
/// - 偏移量格式：`12.5s`、`12500ms`、`1.5m`、`0.5h`
/// - 带帧率 `f` / `t`（仅当显式提供 `frame_rate` / `tick_rate` 时转换，否则返回 None 并由调用方告警）
pub fn parse_ttml_time(raw: &str, frame_rate: Option<f64>, tick_rate: Option<f64>) -> Option<u64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }

    // 偏移时间：ms / s / m / h / f / t
    if let Some(num) = s.strip_suffix("ms") {
        let v: f64 = num.trim().parse().ok()?;
        return if v >= 0.0 && v.is_finite() { Some(v.round() as u64) } else { None };
    }
    if let Some(num) = s.strip_suffix('s') {
        let v: f64 = num.trim().parse().ok()?;
        return if v >= 0.0 && v.is_finite() { Some((v * 1000.0).round() as u64) } else { None };
    }
    if let Some(num) = s.strip_suffix('m') {
        let v: f64 = num.trim().parse().ok()?;
        return if v >= 0.0 && v.is_finite() { Some((v * 60_000.0).round() as u64) } else { None };
    }
    if let Some(num) = s.strip_suffix('h') {
        let v: f64 = num.trim().parse().ok()?;
        return if v >= 0.0 && v.is_finite() { Some((v * 3_600_000.0).round() as u64) } else { None };
    }
    if let Some(num) = s.strip_suffix('f') {
        let fps = frame_rate.filter(|r| *r > 0.0)?;
        let v: f64 = num.trim().parse().ok()?;
        return if v >= 0.0 && v.is_finite() { Some((v * 1000.0 / fps).round() as u64) } else { None };
    }
    if let Some(num) = s.strip_suffix('t') {
        let rate = tick_rate.filter(|r| *r > 0.0)?;
        let v: f64 = num.trim().parse().ok()?;
        return if v >= 0.0 && v.is_finite() { Some((v * 1000.0 / rate).round() as u64) } else { None };
    }

    // 时钟格式：`hh:mm:ss.fff` / `mm:ss.fff` / `ss.fff`
    let parts: Vec<&str> = s.split(':').collect();
    match parts.len() {
        1 => {
            let secs: f64 = parts[0].trim().parse().ok()?;
            if secs >= 0.0 && secs.is_finite() {
                Some((secs * 1000.0).round() as u64)
            } else {
                None
            }
        }
        2 => {
            let mins: u64 = parts[0].trim().parse().ok()?;
            let secs: f64 = parts[1].trim().parse().ok()?;
            if secs >= 0.0 && secs.is_finite() {
                Some(mins * 60_000 + (secs * 1000.0).round() as u64)
            } else {
                None
            }
        }
        3 => {
            let hours: u64 = parts[0].trim().parse().ok()?;
            let mins: u64 = parts[1].trim().parse().ok()?;
            let secs: f64 = parts[2].trim().parse().ok()?;
            if secs >= 0.0 && secs.is_finite() {
                Some(hours * 3_600_000 + mins * 60_000 + (secs * 1000.0).round() as u64)
            } else {
                None
            }
        }
        4 => {
            // hh:mm:ss:ff（SMPTE 帧格式，需要 frame_rate）
            let fps = frame_rate.filter(|r| *r > 0.0)?;
            let hours: u64 = parts[0].trim().parse().ok()?;
            let mins: u64 = parts[1].trim().parse().ok()?;
            let secs: u64 = parts[2].trim().parse().ok()?;
            let frames: f64 = parts[3].trim().parse().ok()?;
            if frames >= 0.0 && frames.is_finite() {
                Some(hours * 3_600_000 + mins * 60_000 + secs * 1000 + (frames * 1000.0 / fps).round() as u64)
            } else {
                None
            }
        }
        _ => None,
    }
}

struct TimeCtx {
    frame_rate: Option<f64>,
    tick_rate: Option<f64>,
    warnings: Vec<String>,
}

impl TimeCtx {
    fn resolve_bounds(
        &mut self,
        el: &XmlElement,
        parent_begin: Option<u64>,
        parent_end: Option<u64>,
    ) -> (Option<u64>, Option<u64>) {
        let begin = match el.attr("begin") {
            Some(raw) => match parse_ttml_time(raw, self.frame_rate, self.tick_rate) {
                Some(ms) => Some(ms),
                None => {
                    self.warnings
                        .push(format!("TTML 无法解析 begin=\"{}\"，已尝试回退", raw));
                    parent_begin
                }
            },
            None => parent_begin,
        };
        let end = match el.attr("end") {
            Some(raw) => match parse_ttml_time(raw, self.frame_rate, self.tick_rate) {
                Some(ms) => Some(ms),
                None => {
                    self.warnings
                        .push(format!("TTML 无法解析 end=\"{}\"，已尝试回退", raw));
                    parent_end
                }
            },
            None => match (begin, el.attr("dur")) {
                (Some(b), Some(dur_raw)) => {
                    match parse_ttml_time(dur_raw, self.frame_rate, self.tick_rate) {
                        Some(d) => Some(b.saturating_add(d)),
                        None => {
                            self.warnings
                                .push(format!("TTML 无法解析 dur=\"{}\"", dur_raw));
                            parent_end
                        }
                    }
                }
                _ => parent_end,
            },
        };
        (begin, end)
    }
}

/// 折叠 XML 内联空白，保留英文单词间单空格
fn normalize_inline_space(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_ws = false;
    for ch in s.chars() {
        if ch == '\r' || ch == '\n' || ch == '\t' || ch == ' ' {
            if !prev_ws {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            out.push(ch);
            prev_ws = false;
        }
    }
    out
}

/// 解析 TTML XML 字符串为统一 [`Lyrics`]
pub fn parse_ttml(content: &str) -> Result<Lyrics, LyricParseError> {
    let stripped = content.trim_start_matches('\u{FEFF}');
    if stripped.trim().is_empty() {
        return Err(LyricParseError::EmptyContent);
    }

    let mut cursor = XmlCursor::new(stripped);
    let root = cursor.parse_root()?;
    if root.local_name != "tt" {
        return Err(LyricParseError::MalformedSyntax(format!(
            "预期根元素 <tt>，实际为 <{}>",
            root.raw_name
        )));
    }

    let mut lyrics = Lyrics::empty();
    lyrics.format = LyricFormat::Ttml;
    if let Some(lang) = root.attr_exact("xml:lang").or_else(|| root.attr("lang")) {
        if !lang.trim().is_empty() {
            lyrics.metadata.language = Some(lang.trim().to_string());
        }
    }

    let mut time_ctx = TimeCtx {
        frame_rate: root.attr("frameRate").and_then(|v| v.trim().parse::<f64>().ok()),
        tick_rate: root.attr("tickRate").and_then(|v| v.trim().parse::<f64>().ok()),
        warnings: Vec::new(),
    };

    // 解析 <head> 元数据（含标准 ttm:* 及可选 amll:meta / meta）
    let mut agents: HashMap<String, String> = HashMap::new();
    for head in root.child_elements().filter(|e| e.local_name == "head") {
        parse_head_metadata(head, &mut lyrics, &mut agents);
    }

    // 解析 <body> 歌词结构（支持多层嵌套 <div> 与 <p>）
    let mut lines: Vec<LyricLine> = Vec::new();
    for body in root.child_elements().filter(|e| e.local_name == "body") {
        let (body_begin, body_end) = time_ctx.resolve_bounds(body, None, None);
        let body_lang = body
            .attr_exact("xml:lang")
            .or_else(|| body.attr("lang"))
            .map(str::to_string)
            .or_else(|| lyrics.metadata.language.clone());
        collect_body_nodes(
            body,
            body_begin,
            body_end,
            body_lang.as_deref(),
            &agents,
            &mut time_ctx,
            &mut lines,
            &mut lyrics,
        );
    }

    lines.sort_by_key(|l| l.time_ms);
    lyrics.lines = lines;
    lyrics.warnings.extend(time_ctx.warnings);
    lyrics.finalize();
    Ok(lyrics)
}

fn parse_head_metadata(
    el: &XmlElement,
    lyrics: &mut Lyrics,
    agents: &mut HashMap<String, String>,
) {
    for child in el.child_elements() {
        match child.local_name.as_str() {
            "metadata" => parse_head_metadata(child, lyrics, agents),
            "title" => {
                let t = child.text_content().trim().to_string();
                if !t.is_empty() {
                    lyrics.title = Some(t.clone());
                    lyrics.metadata.title = Some(t);
                }
            }
            "desc" => {
                let d = child.text_content().trim().to_string();
                if !d.is_empty() {
                    lyrics.metadata.source_label = Some(d);
                }
            }
            "agent" => {
                let id = child
                    .attr_exact("xml:id")
                    .or_else(|| child.attr("id"))
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let name = child
                    .child_elements()
                    .find(|c| c.local_name == "name")
                    .map(|c| c.text_content().trim().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| id.clone());
                if !id.is_empty() {
                    agents.insert(id, name);
                }
            }
            "meta" => {
                // 兼容 AMLL / 常见 TTML `<meta key="..." value="..."/>`
                let key = child.attr("key").unwrap_or("").trim();
                let val = child
                    .attr("value")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| child.text_content().trim().to_string());
                if key.is_empty() || val.is_empty() {
                    continue;
                }
                match key.to_ascii_lowercase().as_str() {
                    "musicname" | "title" => {
                        lyrics.title = Some(val.clone());
                        lyrics.metadata.title = Some(val);
                    }
                    "artists" | "artist" => {
                        if let Some(existing) = &mut lyrics.artist {
                            existing.push_str(" / ");
                            existing.push_str(&val);
                            lyrics.metadata.artist = Some(existing.clone());
                        } else {
                            lyrics.artist = Some(val.clone());
                            lyrics.metadata.artist = Some(val);
                        }
                    }
                    "album" => lyrics.metadata.album = Some(val),
                    "lyricist" | "author" => lyrics.metadata.lyricist = Some(val),
                    "ttmlauthorgithublogin" | "by" => lyrics.metadata.by = Some(val),
                    "offset" => {
                        if let Ok(off) = val.parse::<i64>() {
                            lyrics.offset_ms = off;
                            lyrics.metadata.offset_ms = off;
                        }
                    }
                    _ => lyrics.metadata.unknown_tags.push((key.to_string(), val)),
                }
            }
            _ => {
                // 保留未知元数据节点文本，避免信息丢失
                let txt = child.text_content().trim().to_string();
                if !txt.is_empty() && child.local_name != "styling" && child.local_name != "layout" {
                    lyrics
                        .metadata
                        .unknown_tags
                        .push((child.raw_name.clone(), txt));
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_body_nodes(
    container: &XmlElement,
    parent_begin: Option<u64>,
    parent_end: Option<u64>,
    parent_lang: Option<&str>,
    agents: &HashMap<String, String>,
    time_ctx: &mut TimeCtx,
    lines: &mut Vec<LyricLine>,
    lyrics: &mut Lyrics,
) {
    for child in container.child_elements() {
        let lang = child
            .attr_exact("xml:lang")
            .or_else(|| child.attr("lang"))
            .or(parent_lang);
        match child.local_name.as_str() {
            "div" => {
                let (b, e) = time_ctx.resolve_bounds(child, parent_begin, parent_end);
                collect_body_nodes(child, b, e, lang, agents, time_ctx, lines, lyrics);
            }
            "p" => {
                if let Some((main_line, bg_lines)) =
                    parse_paragraph(child, parent_begin, parent_end, lang, agents, time_ctx, lyrics)
                {
                    lines.push(main_line);
                    lines.extend(bg_lines);
                }
            }
            _ => {}
        }
    }
}

fn parse_paragraph(
    p: &XmlElement,
    parent_begin: Option<u64>,
    parent_end: Option<u64>,
    lang: Option<&str>,
    agents: &HashMap<String, String>,
    time_ctx: &mut TimeCtx,
    lyrics: &mut Lyrics,
) -> Option<(LyricLine, Vec<LyricLine>)> {
    let (p_begin, p_end) = time_ctx.resolve_bounds(p, parent_begin, parent_end);
    let agent = p
        .attr("agent")
        .map(|id| agents.get(id).cloned().unwrap_or_else(|| id.to_string()));

    let mut words: Vec<LyricWord> = Vec::new();
    let mut main_text = String::new();
    let mut translations: HashMap<String, String> = HashMap::new();
    let mut primary_translation: Option<String> = None;
    let mut bg_lines: Vec<LyricLine> = Vec::new();

    extract_spans_from_p(
        p,
        p_begin,
        p_end,
        lang,
        &agent,
        time_ctx,
        &mut main_text,
        &mut words,
        &mut primary_translation,
        &mut translations,
        &mut bg_lines,
        lyrics,
    );

    let text_trimmed = main_text.trim().to_string();
    // 去掉最后一个字词因 XML 缩进换行带入的尾部空白（单词间的空格保留）
    if let Some(last) = words.last_mut() {
        let trimmed_end = last.text.trim_end();
        if trimmed_end.len() != last.text.len() {
            last.text = trimmed_end.to_string();
        }
    }
    if text_trimmed.is_empty() && words.is_empty() && primary_translation.is_none() {
        return None;
    }

    // 确定行开始时间：优先 <p begin>，其次第一个字词 start_ms，最后回退 0 并记录告警
    let start_ms = p_begin
        .or_else(|| words.first().map(|w| w.start_ms))
        .unwrap_or_else(|| {
            time_ctx
                .warnings
                .push(format!("TTML 段落缺少时间属性，已回退为 0ms：「{}」", text_trimmed));
            0
        });
    let end_ms = p_end.or_else(|| words.last().map(|w| w.end_ms));

    let is_word_timed = !words.is_empty();
    let line = LyricLine {
        time_ms: start_ms,
        end_ms,
        text: text_trimmed,
        language: lang.map(str::to_string),
        words,
        is_word_timed,
        translation: primary_translation,
        translations,
        agent,
        is_background: false,
    };

    Some((line, bg_lines))
}

#[allow(clippy::too_many_arguments)]
fn extract_spans_from_p(
    node: &XmlElement,
    p_begin: Option<u64>,
    p_end: Option<u64>,
    parent_lang: Option<&str>,
    agent: &Option<String>,
    time_ctx: &mut TimeCtx,
    main_text: &mut String,
    words: &mut Vec<LyricWord>,
    primary_translation: &mut Option<String>,
    translations: &mut HashMap<String, String>,
    bg_lines: &mut Vec<LyricLine>,
    lyrics: &mut Lyrics,
) {
    for child in &node.children {
        match child {
            XmlNode::Text(t) => {
                let norm = normalize_inline_space(t);
                if !norm.is_empty() {
                    // 保留单词之间的空格（尤其 Apple Music TTML 在两个 <span> 之间用文本空格分隔）
                    if norm == " " {
                        if let Some(last) = words.last_mut() {
                            if !last.text.ends_with(' ') {
                                last.text.push(' ');
                            }
                        }
                        if !main_text.is_empty() && !main_text.ends_with(' ') {
                            main_text.push(' ');
                        }
                    } else {
                        main_text.push_str(&norm);
                    }
                }
            }
            XmlNode::Element(el) => {
                if el.local_name == "br" {
                    main_text.push(' ');
                    continue;
                }
                if el.local_name != "span" {
                    continue;
                }

                let role = el.attr("role").unwrap_or("").trim().to_ascii_lowercase();
                let span_lang = el
                    .attr_exact("xml:lang")
                    .or_else(|| el.attr("lang"))
                    .or(parent_lang);

                // 可选扩展：翻译行 <span ttm:role="x-translation" xml:lang="zh-CN">
                if role == "x-translation" || role == "translation" {
                    let tr = normalize_inline_space(&el.text_content()).trim().to_string();
                    if !tr.is_empty() {
                        let key = span_lang
                            .map(|l| l.to_ascii_lowercase())
                            .unwrap_or_else(|| "zh".to_string());
                        if primary_translation.is_none() || key.starts_with("zh") {
                            *primary_translation = Some(tr.clone());
                        }
                        translations.insert(key, tr);
                        if lyrics.translation_source.is_none() {
                            lyrics.translation_source = Some("ttml:inline".to_string());
                        }
                    }
                    continue;
                }

                // 可选扩展：罗马音 <span ttm:role="x-roman">
                if role == "x-roman" || role == "x-romaji" {
                    let rm = normalize_inline_space(&el.text_content()).trim().to_string();
                    if !rm.is_empty() {
                        translations.insert("romaji".to_string(), rm);
                    }
                    continue;
                }

                // 可选扩展：背景和声 <span ttm:role="x-bg">
                if role == "x-bg" {
                    if let Some((mut bg, nested_bg)) =
                        parse_paragraph(el, p_begin, p_end, span_lang, &HashMap::new(), time_ctx, lyrics)
                    {
                        bg.is_background = true;
                        bg.agent = agent.clone();
                        bg_lines.push(bg);
                        bg_lines.extend(nested_bg);
                    }
                    continue;
                }

                // 检查子 span 是否自带逐字时间轴，还是普通嵌套容器
                let has_own_time =
                    el.attr("begin").is_some() || el.attr("end").is_some() || el.attr("dur").is_some();
                let has_child_span = el.child_elements().any(|c| c.local_name == "span");

                if has_child_span {
                    let (sb, se) = time_ctx.resolve_bounds(el, p_begin, p_end);
                    extract_spans_from_p(
                        el,
                        sb,
                        se,
                        span_lang,
                        agent,
                        time_ctx,
                        main_text,
                        words,
                        primary_translation,
                        translations,
                        bg_lines,
                        lyrics,
                    );
                } else if has_own_time {
                    let (sb, se) = time_ctx.resolve_bounds(el, p_begin, p_end);
                    let piece = normalize_inline_space(&el.text_content());
                    if !piece.is_empty() {
                        main_text.push_str(&piece);
                        if let Some(start) = sb {
                            let end = se.unwrap_or(start + 300).max(start);
                            words.push(LyricWord::new(piece, start, end));
                        }
                    }
                } else {
                    let piece = normalize_inline_space(&el.text_content());
                    main_text.push_str(&piece);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 来源于 W3C TTML + Apple Music / AMLL 逐字双语规范的实测样本
    const SAMPLE_WORD_BILINGUAL_TTML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<tt xmlns="http://www.w3.org/ns/ttml"
    xmlns:ttm="http://www.w3.org/ns/ttml#metadata"
    xmlns:amll="http://www.example.com/ns/amll"
    xml:lang="en">
  <head>
    <metadata>
      <ttm:title>world.execute(me);</ttm:title>
      <ttm:agent type="person" xml:id="v1"><ttm:name type="full">Mili</ttm:name></ttm:agent>
      <amll:meta key="artists" value="Mili"/>
      <amll:meta key="album" value="Miracle Milk"/>
      <amll:meta key="customFlag" value="v2"/>
    </metadata>
  </head>
  <body dur="00:03:30.000">
    <div begin="00:00.270" end="00:15.000">
      <p begin="00:00.270" end="00:01.900" ttm:agent="v1">
        <span begin="00:00.270" end="00:00.700">Switch</span> <span begin="00:00.700" end="00:01.000">on</span> <span begin="00:01.000" end="00:01.900">the &amp; power</span>
        <span ttm:role="x-translation" xml:lang="zh-CN">接通电源线</span>
        <span ttm:role="x-roman">suicchi on</span>
      </p>
      <p begin="1.93s" dur="2000ms">Remember to put on protection</p>
    </div>
  </body>
</tt>"#;

    #[test]
    fn parse_word_timed_and_bilingual_ttml() {
        let lyrics = parse_ttml(SAMPLE_WORD_BILINGUAL_TTML).unwrap();
        assert_eq!(lyrics.format, LyricFormat::Ttml);
        assert!(lyrics.has_word_timing);
        assert!(lyrics.has_translation);
        assert_eq!(lyrics.title.as_deref(), Some("world.execute(me);"));
        assert_eq!(lyrics.artist.as_deref(), Some("Mili"));
        assert_eq!(lyrics.metadata.album.as_deref(), Some("Miracle Milk"));
        assert_eq!(lyrics.metadata.language.as_deref(), Some("en"));
        assert!(lyrics
            .metadata
            .unknown_tags
            .contains(&("customFlag".to_string(), "v2".to_string())));

        assert_eq!(lyrics.lines.len(), 2);
        let l0 = &lyrics.lines[0];
        assert_eq!(l0.time_ms, 270);
        assert_eq!(l0.end_ms, Some(1900));
        assert_eq!(l0.text, "Switch on the & power");
        assert_eq!(l0.agent.as_deref(), Some("Mili"));
        assert_eq!(l0.words.len(), 3);
        assert_eq!(l0.words[0].text, "Switch ");
        assert_eq!(l0.words[0].start_ms, 270);
        assert_eq!(l0.words[0].end_ms, 700);
        assert_eq!(l0.words[2].text, "the & power");
        assert_eq!(l0.translation.as_deref(), Some("接通电源线"));
        assert_eq!(l0.translations.get("romaji").map(String::as_str), Some("suicchi on"));

        let l1 = &lyrics.lines[1];
        assert_eq!(l1.time_ms, 1930);
        assert_eq!(l1.end_ms, Some(3930));
        assert!(!l1.is_word_timed);
        assert_eq!(l1.text, "Remember to put on protection");
    }

    #[test]
    fn parse_standard_w3c_ttml_without_extensions_and_missing_times() {
        let xml = r#"<tt:tt xmlns:tt="http://www.w3.org/ns/ttml">
          <tt:body>
            <tt:div begin="00:00:10.000">
              <!-- 注释应被安全忽略 -->
              <tt:p><![CDATA[Special <chars> & "quotes"]]></tt:p>
              <tt:p begin="bad_time">Fault tolerant line</tt:p>
            </tt:div>
          </tt:body>
        </tt:tt>"#;
        let lyrics = parse_ttml(xml).unwrap();
        assert_eq!(lyrics.lines.len(), 2);
        assert_eq!(lyrics.lines[0].time_ms, 10_000);
        assert_eq!(lyrics.lines[0].text, "Special <chars> & \"quotes\"");
        assert_eq!(lyrics.lines[1].text, "Fault tolerant line");
        assert!(!lyrics.warnings.is_empty());
    }

    #[test]
    fn ttml_time_expression_variants() {
        assert_eq!(parse_ttml_time("01:02:03.450", None, None), Some(3_723_450));
        assert_eq!(parse_ttml_time("02:15.5", None, None), Some(135_500));
        assert_eq!(parse_ttml_time("12.5s", None, None), Some(12_500));
        assert_eq!(parse_ttml_time("500ms", None, None), Some(500));
        assert_eq!(parse_ttml_time("1.5m", None, None), Some(90_000));
        assert_eq!(parse_ttml_time("30f", Some(30.0), None), Some(1_000));
        // 未提供帧率时不硬猜
        assert_eq!(parse_ttml_time("30f", None, None), None);
    }
}
