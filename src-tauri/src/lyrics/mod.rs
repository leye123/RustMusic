//! 统一歌词与标签生态模块。
//!
//! 分层结构：
//! - `model`: 统一歌词文档/行/逐字/元数据/同步快照数据结构
//! - `parser`: 可扩展 `LyricParser` trait 与 `ParserRegistry` 注册表
//! - `lrc`: 标准 LRC 与 Enhanced LRC（逐字扩展）解析器
//! - `ttml`: 零依赖 W3C TTML XML 与 Apple/AMLL 可选扩展解析器
//! - `yrc`: 网易云 YRC 逐字解析器与第三方变体适配器接口
//! - `bilingual`: 时间轴/行序双语对齐与手动译文覆盖引擎
//! - `sync`: 播放器进度同步与逐字时间轴计算
//! - `tags`: Lofty 音频内嵌标签与内嵌歌词只读解析
//! - `finder`: 本地多格式歌词与伴随翻译文件发现 + 稳定歌曲指纹
//! - `manager`: 歌词源编排、绑定、导入、手动翻译与本地检索服务

pub mod bilingual;
pub mod finder;
pub mod krc;
pub mod lrc;
pub mod manager;
pub mod model;
pub mod parser;
pub mod sync;
pub mod tags;
pub mod ttml;
pub mod yrc;

pub use finder::{find_lrc_for, load_lyrics};
pub use model::{
    AudioTagSummary, LyricFormat, LyricLine, LyricMetadata, LyricSource, LyricSyncSnapshot,
    LyricWord, Lyrics,
};
