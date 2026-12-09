//! 酷狗平台原始数据模型。
//!
//! 注意：由于官方未开放第三方桌面账号数据接口，这里不定义任何
//! 基于逆向 / 抓包的响应结构（那会造成编造接口格式）。
//! 仅定义与平台无关的最小占位，正式字段须在获得官方文档后补全。

/// 平台侧原始歌曲标识的最小抽象（不含任何伪造字段）
#[derive(Debug, Clone)]
pub struct KugouRawTrackId {
    pub remote_id: String,
}

/// 平台侧原始歌单标识的最小抽象
#[derive(Debug, Clone)]
pub struct KugouRawPlaylistId {
    pub remote_id: String,
}
