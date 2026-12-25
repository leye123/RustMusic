//! 统一歌词数据模型（支持 LRC / Enhanced LRC / TTML / YRC / 纯文本与双语多轨道）。
//!
//! 兼容性原则：保留既有 `Lyrics` (`lines`, `title`, `artist`, `offset_ms`) 与
//! `LyricLine` (`time_ms`, `text`) 的所有公开字段和序列化键名，新增字段均带默认值。

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// 歌词文件/源格式
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum LyricFormat {
    #[default]
    Lrc,
    EnhancedLrc,
    Ttml,
    Yrc,
    Krc,
    PlainText,
    Unknown(String),
}

impl LyricFormat {
    pub fn label(&self) -> String {
        match self {
            LyricFormat::Lrc => "LRC".to_string(),
            LyricFormat::EnhancedLrc => "Enhanced LRC".to_string(),
            LyricFormat::Ttml => "TTML".to_string(),
            LyricFormat::Yrc => "YRC".to_string(),
            LyricFormat::Krc => "KRC".to_string(),
            LyricFormat::PlainText => "纯文本".to_string(),
            LyricFormat::Unknown(s) => s.clone(),
        }
    }

    pub fn extension(&self) -> &str {
        match self {
            LyricFormat::Lrc => "lrc",
            LyricFormat::EnhancedLrc => "lrc",
            LyricFormat::Ttml => "ttml",
            LyricFormat::Yrc => "yrc",
            LyricFormat::Krc => "krc",
            LyricFormat::PlainText => "txt",
            LyricFormat::Unknown(_) => "lrc",
        }
    }
}

/// 歌词来源标识
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum LyricSource {
    LocalFile,
    EmbeddedTag,
    RemoteKugou,
    RemoteNetease,
    UserImported,
    UserEdited,
    #[default]
    Unknown,
}

impl LyricSource {
    pub fn as_key(&self) -> &'static str {
        match self {
            LyricSource::LocalFile => "localFile",
            LyricSource::EmbeddedTag => "embeddedTag",
            LyricSource::RemoteKugou => "remoteKugou",
            LyricSource::RemoteNetease => "remoteNetease",
            LyricSource::UserImported => "userImported",
            LyricSource::UserEdited => "userEdited",
            LyricSource::Unknown => "unknown",
        }
    }

    pub fn from_key(s: &str) -> Self {
        match s {
            "localFile" => LyricSource::LocalFile,
            "embeddedTag" => LyricSource::EmbeddedTag,
            "remoteKugou" => LyricSource::RemoteKugou,
            "remoteNetease" => LyricSource::RemoteNetease,
            "userImported" => LyricSource::UserImported,
            "userEdited" => LyricSource::UserEdited,
            _ => LyricSource::Unknown,
        }
    }
}

/// 歌词文档元数据（完整保留标准标签与未知扩展标签，避免导入/保存时丢字段）
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricMetadata {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub lyricist: Option<String>,
    pub by: Option<String>,
    pub version: Option<String>,
    pub language: Option<String>,
    pub source_label: Option<String>,
    pub offset_ms: i64,
    /// 未识别或格式私有标签（例如酷狗 `[hash:]`/`[id:]`、TTML 自定义 meta），按原顺序保留
    #[serde(default)]
    pub unknown_tags: Vec<(String, String)>,
}

/// 逐字/逐词时间轴节点
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricWord {
    pub text: String,
    /// 起始时间（毫秒）
    pub start_ms: u64,
    /// 结束时间（毫秒，>= start_ms）
    pub end_ms: u64,
    /// 持续时间（毫秒）
    pub duration_ms: u64,
}

impl LyricWord {
    pub fn new(text: String, start_ms: u64, end_ms: u64) -> Self {
        let end = end_ms.max(start_ms);
        Self {
            text,
            start_ms,
            end_ms: end,
            duration_ms: end.saturating_sub(start_ms),
        }
    }

    /// 给定当前时间（已含偏移），返回本字词播放进度 `0.0..=1.0`
    pub fn progress_at(&self, time_ms: u64) -> f64 {
        if time_ms <= self.start_ms {
            return 0.0;
        }
        if self.duration_ms == 0 || time_ms >= self.end_ms {
            return 1.0;
        }
        ((time_ms - self.start_ms) as f64 / self.duration_ms as f64).clamp(0.0, 1.0)
    }
}

/// 统一歌词行
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricLine {
    /// 开始时间戳（毫秒）——兼容既有字段名 `timeMs`
    pub time_ms: u64,
    /// 结束时间戳（毫秒；LRC 缺省时由下一行推断或为空）
    #[serde(default)]
    pub end_ms: Option<u64>,
    /// 主文本（原文）
    pub text: String,
    /// 本行语言标签（如 `ja`、`en`、`zh-Hans`）
    #[serde(default)]
    pub language: Option<String>,
    /// 逐字时间轴节点（仅逐字歌词非空）
    #[serde(default)]
    pub words: Vec<LyricWord>,
    /// 是否包含逐字时间轴
    #[serde(default)]
    pub is_word_timed: bool,
    /// 主译文文本（与主显示翻译轨道对齐）
    #[serde(default)]
    pub translation: Option<String>,
    /// 多语言轨道映射（如 `{"zh": "...", "romaji": "..."}`）
    #[serde(default)]
    pub translations: HashMap<String, String>,
    /// 演唱者/声部标识（如 TTML `ttm:agent`）
    #[serde(default)]
    pub agent: Option<String>,
    /// 是否为和声/背景人声行（如 TTML `ttm:role="x-bg"`）
    #[serde(default)]
    pub is_background: bool,
}

impl LyricLine {
    pub fn simple(time_ms: u64, text: String) -> Self {
        Self {
            time_ms,
            end_ms: None,
            text,
            language: None,
            words: Vec::new(),
            is_word_timed: false,
            translation: None,
            translations: HashMap::new(),
            agent: None,
            is_background: false,
        }
    }

    pub fn with_words(time_ms: u64, end_ms: Option<u64>, text: String, words: Vec<LyricWord>) -> Self {
        let is_word_timed = !words.is_empty();
        Self {
            time_ms,
            end_ms,
            text,
            language: None,
            words,
            is_word_timed,
            translation: None,
            translations: HashMap::new(),
            agent: None,
            is_background: false,
        }
    }

    pub fn has_translation(&self) -> bool {
        self.translation
            .as_deref()
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
            || self.translations.values().any(|v| !v.trim().is_empty())
    }
}

/// 统一歌词文档
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Lyrics {
    pub lines: Vec<LyricLine>,
    /// 标题（兼容既有字段，与 `metadata.title` 同步）
    pub title: Option<String>,
    /// 歌手（兼容既有字段，与 `metadata.artist` 同步）
    pub artist: Option<String>,
    /// 歌词文件自带偏移量（毫秒，兼容既有字段，与 `metadata.offset_ms` 同步）
    pub offset_ms: i64,
    /// 文档格式
    #[serde(default)]
    pub format: LyricFormat,
    /// 歌词来源
    #[serde(default)]
    pub source: LyricSource,
    /// 本地歌词文件路径（若有）
    #[serde(default)]
    pub source_path: Option<String>,
    /// 完整元数据标签
    #[serde(default)]
    pub metadata: LyricMetadata,
    /// 是否包含任意逐字时间轴行
    #[serde(default)]
    pub has_word_timing: bool,
    /// 是否包含任意翻译行
    #[serde(default)]
    pub has_translation: bool,
    /// 可用翻译/辅助语言轨道列表（如 `["zh", "romaji"]`）
    #[serde(default)]
    pub available_languages: Vec<String>,
    /// 翻译来源说明（如 `"netease:tlyric"` / `"local:file"` / `"user:manual"`）
    #[serde(default)]
    pub translation_source: Option<String>,
    /// 关联的外部翻译文件路径（若有）
    #[serde(default)]
    pub translation_path: Option<String>,
    /// 解析或对齐过程中产生的非致命告警（不会丢弃整份歌词）
    #[serde(default)]
    pub warnings: Vec<String>,
}

impl Lyrics {
    pub fn empty() -> Self {
        Self {
            lines: Vec::new(),
            title: None,
            artist: None,
            offset_ms: 0,
            format: LyricFormat::Lrc,
            source: LyricSource::Unknown,
            source_path: None,
            metadata: LyricMetadata::default(),
            has_word_timing: false,
            has_translation: false,
            available_languages: Vec::new(),
            translation_source: None,
            translation_path: None,
            warnings: Vec::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// 归一化派生标志位、行结束时间推断及与顶层兼容字段同步
    pub fn finalize(&mut self) {
        if self.title.is_none() {
            self.title = self.metadata.title.clone();
        } else if self.metadata.title.is_none() {
            self.metadata.title = self.title.clone();
        }
        if self.artist.is_none() {
            self.artist = self.metadata.artist.clone();
        } else if self.metadata.artist.is_none() {
            self.metadata.artist = self.artist.clone();
        }
        if self.offset_ms == 0 && self.metadata.offset_ms != 0 {
            self.offset_ms = self.metadata.offset_ms;
        } else {
            self.metadata.offset_ms = self.offset_ms;
        }

        // 推断缺失的行结束时间（用下一行起始时间，但不回退到比自身开始时间更小）
        let len = self.lines.len();
        for i in 0..len {
            if self.lines[i].end_ms.is_none() {
                if let Some(last_word) = self.lines[i].words.last() {
                    self.lines[i].end_ms = Some(last_word.end_ms.max(self.lines[i].time_ms));
                } else if i + 1 < len {
                    let next_start = self.lines[i + 1].time_ms;
                    if next_start >= self.lines[i].time_ms {
                        self.lines[i].end_ms = Some(next_start);
                    }
                }
            }
            if !self.lines[i].words.is_empty() {
                self.lines[i].is_word_timed = true;
            }
        }

        self.has_word_timing = self.lines.iter().any(|l| l.is_word_timed && !l.words.is_empty());
        self.has_translation = self.lines.iter().any(|l| l.has_translation());

        let mut langs: Vec<String> = Vec::new();
        for line in &self.lines {
            for k in line.translations.keys() {
                if !langs.iter().any(|existing| existing == k) {
                    langs.push(k.clone());
                }
            }
        }
        if self.has_translation && langs.is_empty() {
            langs.push("zh".to_string());
        }
        langs.sort();
        self.available_languages = langs;
    }

    /// 返回在当前时间应高亮的行索引（最后一个 time <= current 的行）
    pub fn active_index(&self, time_ms: u64) -> Option<usize> {
        crate::lyrics::sync::evaluate_sync(self, time_ms, 0).line_index
    }

    /// 点击某行后应跳转到的时间（毫秒）
    pub fn seek_time(&self, index: usize) -> Option<u64> {
        self.lines.get(index).map(|l| {
            let t = l.time_ms as i64 - self.offset_ms;
            t.max(0) as u64
        })
    }
}

/// 单帧歌词同步快照（行级 + 逐字级）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricSyncSnapshot {
    pub effective_time_ms: u64,
    pub prev_line_index: Option<usize>,
    pub line_index: Option<usize>,
    pub next_line_index: Option<usize>,
    /// 当前行整体进度 `0.0..=1.0`
    pub line_progress: f64,
    /// 当前正在演唱的字词索引（仅逐字歌词有效）
    pub word_index: Option<usize>,
    /// 当前字词播放进度 `0.0..=1.0`
    pub word_progress: f64,
    /// 是否处于两行之间的间奏/空档（当前时间超过上一行 end_ms 且未到下一行）
    pub in_gap: bool,
}

/// 音频内嵌标签只读摘要（由 Lofty 提取，绝不修改原始音频文件）
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioTagSummary {
    pub path: String,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub lyricist: Option<String>,
    pub language: Option<String>,
    pub year: Option<u32>,
    pub track_number: Option<u32>,
    pub has_embedded_lyrics: bool,
    pub embedded_lyrics_format: Option<LyricFormat>,
    pub embedded_lyrics_preview: Option<String>,
}
