//! 统一音乐平台 Provider Trait。
//! 所有平台实现同一接口；不支持的能力返回 UnsupportedCapability，
//! 未实现的接口返回 NotImplemented；绝不使用空数据或伪造数据冒充。

use async_trait::async_trait;

use crate::domain::{AuthorizationStatus, RemotePlaylist, RemoteTrack, SyncReport, UserProfile};

use super::capabilities::{CapabilityInfo, CapabilityStatus};
use super::errors::{ProviderError, Result};

#[async_trait]
pub trait MusicProvider: Send + Sync {
    /// 平台唯一标识，如 "kugou"
    fn provider_id(&self) -> &'static str;

    /// 平台显示名称
    fn provider_name(&self) -> &'static str;

    /// 平台能力清单（含状态与原因）
    fn capabilities(&self) -> Vec<CapabilityInfo>;

    /// 查询某能力状态
    fn capability_status(&self, cap: super::capabilities::Capability) -> CapabilityStatus {
        self.capabilities()
            .into_iter()
            .find(|c| c.capability == cap)
            .map(|c| c.status)
            .unwrap_or(CapabilityStatus::Unverified)
    }

    /// 当前授权状态
    async fn authorization_status(&self) -> AuthorizationStatus;

    /// 登录授权
    async fn login(&self) -> Result<UserProfile> {
        Err(ProviderError::UnsupportedCapability(format!(
            "{} 平台未开放第三方桌面授权登录",
            self.provider_name()
        )))
    }

    /// 退出登录
    async fn logout(&self) -> Result<()> {
        Err(ProviderError::NotImplemented("logout".into()))
    }

    /// 刷新 Token
    async fn refresh_token(&self) -> Result<()> {
        Err(ProviderError::NotImplemented("refresh_token".into()))
    }

    /// 获取账号基本信息
    async fn get_user_profile(&self) -> Result<UserProfile> {
        Err(ProviderError::UnsupportedCapability("user_profile".into()))
    }

    /// 获取收藏歌曲
    async fn get_favorite_tracks(&self) -> Result<Vec<RemoteTrack>> {
        Err(ProviderError::UnsupportedCapability("favorite_tracks".into()))
    }

    /// 获取收藏专辑（预留：返回空需明确 Unsupported，故默认报错）
    async fn get_favorite_albums(&self) -> Result<Vec<RemotePlaylist>> {
        Err(ProviderError::UnsupportedCapability("favorite_albums".into()))
    }

    /// 获取用户歌单
    async fn get_playlists(&self) -> Result<Vec<RemotePlaylist>> {
        Err(ProviderError::UnsupportedCapability("playlists".into()))
    }

    /// 获取歌单内歌曲
    async fn get_playlist_tracks(&self, _playlist_remote_id: &str) -> Result<Vec<RemoteTrack>> {
        Err(ProviderError::UnsupportedCapability("playlist_tracks".into()))
    }

    /// 同步整个音乐库到本地数据库
    async fn sync_library(&self) -> Result<SyncReport> {
        Err(ProviderError::UnsupportedCapability("sync_library".into()))
    }
}
