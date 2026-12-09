use serde::{Deserialize, Serialize};

/// 歌曲来源类型：本地歌曲与远程平台歌曲必须清晰区分。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceType {
    /// 本地文件，一定具有真实 local_path
    Local,
    /// 第三方平台远程歌曲，不一定有可播放的本地文件
    Remote,
}

impl std::fmt::Display for SourceType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SourceType::Local => write!(f, "local"),
            SourceType::Remote => write!(f, "remote"),
        }
    }
}

/// 把「可能是毫秒也可能是秒」的时长归一化成秒。
///
/// 历史数据与不同接口里两种口径混存（云端接口给毫秒、本地扫描给秒），
/// 统一用启发式：大于 10 000 视为毫秒。这个判断原先在 4 处重复实现。
pub fn normalize_duration_secs(raw: u64) -> u64 {
    if raw > 10_000 {
        raw / 1000
    } else {
        raw
    }
}

/// 统一歌曲领域模型。
/// 注意：provider_id / remote_id 仅对远程歌曲有意义；
/// 本地歌曲的 local_path 一定存在（真实文件路径）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Song {
    pub id: i64,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// 时长（秒）
    pub duration: u32,
    /// 封面缓存文件路径（可选）
    pub cover_path: Option<String>,
    pub source_type: SourceType,
    /// 平台唯一标识（如 "kugou"），本地歌曲为 None
    pub provider_id: Option<String>,
    /// 平台侧歌曲 ID，本地歌曲为 None
    pub remote_id: Option<String>,
    /// 本地真实文件路径；远程歌曲为 None（禁止伪装成本地歌曲）
    pub local_path: Option<String>,
    /// 文件修改时间（Unix 秒），用于增量扫描
    pub file_mtime: Option<i64>,
    /// 文件大小（字节），用于增量扫描辅助判断
    pub file_size: Option<i64>,
    pub created_at: i64,
}

impl Song {
    /// 设置 id（主要用于测试与加载）
    pub fn with_id(mut self, id: i64) -> Self {
        self.id = id;
        self
    }

    /// 构造一首本地歌曲
    #[allow(clippy::too_many_arguments)]
    pub fn new_local(
        title: String,
        artist: String,
        album: String,
        duration: u32,
        local_path: String,
        file_mtime: i64,
        file_size: i64,
    ) -> Self {
        Self {
            id: 0,
            title,
            artist,
            album,
            duration,
            cover_path: None,
            source_type: SourceType::Local,
            provider_id: None,
            remote_id: None,
            local_path: Some(local_path),
            file_mtime: Some(file_mtime),
            file_size: Some(file_size),
            created_at: now_secs(),
        }
    }
}

pub fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn duration_normalization_handles_seconds_and_milliseconds() {
        use super::normalize_duration_secs;
        assert_eq!(normalize_duration_secs(0), 0);
        assert_eq!(normalize_duration_secs(269), 269, "秒保持不变");
        assert_eq!(normalize_duration_secs(10_000), 10_000, "边界值视为秒");
        assert_eq!(normalize_duration_secs(10_001), 10, "大于 10 000 视为毫秒");
        assert_eq!(normalize_duration_secs(269_000), 269);
    }
    use super::*;

    #[test]
    fn local_song_has_real_path_and_no_remote_ids() {
        let s = Song::new_local(
            "t".into(), "a".into(), "al".into(), 100,
            "C:/music/t.mp3".into(), 12345, 6789,
        );
        assert_eq!(s.source_type, SourceType::Local);
        assert_eq!(s.local_path.as_deref(), Some("C:/music/t.mp3"));
        assert!(s.provider_id.is_none());
        assert!(s.remote_id.is_none());
        assert_eq!(s.file_mtime, Some(12345));
    }

    #[test]
    fn source_type_serialization_is_lowercase() {
        assert_eq!(serde_json::to_string(&SourceType::Local).unwrap(), "\"local\"");
        assert_eq!(serde_json::to_string(&SourceType::Remote).unwrap(), "\"remote\"");
    }
}
