//! 平台账号与远程数据统一领域模型。
//! 严格遵守：本地歌曲与远程歌曲区分；远程歌曲不伪装成本地歌曲。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AuthorizationStatus {
    Disconnected,
    Pending,
    Connected,
    Expired,
}

impl AuthorizationStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            AuthorizationStatus::Disconnected => "disconnected",
            AuthorizationStatus::Pending => "pending",
            AuthorizationStatus::Connected => "connected",
            AuthorizationStatus::Expired => "expired",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformAccount {
    pub id: i64,
    pub provider_id: String,
    pub account_id: String,
    pub account_name: String,
    pub authorization_status: AuthorizationStatus,
    pub last_sync_at: Option<i64>,
    pub created_at: i64,
}

/// 平台用户资料（不含任何 Token）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserProfile {
    pub account_id: String,
    pub nickname: String,
    pub avatar_url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteTrack {
    pub id: i64,
    pub provider_id: String,
    pub remote_id: String,
    /// 平台侧 MixSongID（酷狗播放地址接口必填，缺失时传 None）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album_audio_id: Option<i64>,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration: u32,
    pub cover_url: Option<String>,
    /// 平台跳转链接，不是可直接播放的本地文件
    pub external_url: Option<String>,
    /// 平台权益标识："free"（免费）/ "vip"（VIP 专享）/ "paid"（付费单曲或专辑）/ "unavailable"（无版权）；未知时为 None
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fee_type: Option<String>,
    pub added_at: Option<i64>,
    pub synced_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemotePlaylist {
    pub id: i64,
    pub provider_id: String,
    pub remote_id: String,
    pub name: String,
    pub description: String,
    pub cover_url: Option<String>,
    pub track_count: u32,
    pub synced_at: i64,
}

/// 同步结果记录
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncReport {
    pub provider_id: String,
    pub started_at: i64,
    pub finished_at: Option<i64>,
    pub status: String,
    pub added: u32,
    pub updated: u32,
    pub removed: u32,
    pub error: Option<String>,
}
