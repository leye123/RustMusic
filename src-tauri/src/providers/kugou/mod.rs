pub mod auth;
pub mod client;
pub mod account;
pub mod favorites;
pub mod playlists;
pub mod models;
pub mod mapper;
pub mod crypto;
pub mod community_auth;
pub mod cloud;
pub mod playback;

use async_trait::async_trait;

use crate::domain::{AuthorizationStatus, RemotePlaylist, RemoteTrack, SyncReport, UserProfile};

use super::capabilities::{Capability, CapabilityInfo, CapabilityStatus};
use super::errors::{ProviderError, Result};
use super::traits::MusicProvider;

use auth::KugouAuth;
use community_auth::CommunityAuth;

pub struct KugouProvider {
    auth: KugouAuth,
    client: client::KugouClient,
    /// opt-in 的社区接口登录（非官方授权）
    community_auth: CommunityAuth,
}

impl KugouProvider {
    pub fn new() -> Self {
        Self {
            auth: KugouAuth::new(),
            client: client::KugouClient::new(client::ClientConfig::default()),
            community_auth: CommunityAuth::new(),
        }
    }

    pub fn auth(&self) -> &KugouAuth {
        &self.auth
    }

    pub fn community_auth(&self) -> &CommunityAuth {
        &self.community_auth
    }

    /// HTTP 客户端配置（供未来官方授权接口实现使用）
    pub fn client_config(&self) -> &client::ClientConfig {
        self.client.config()
    }
}

#[async_trait]
impl MusicProvider for KugouProvider {
    fn provider_id(&self) -> &'static str {
        "kugou"
    }

    fn provider_name(&self) -> &'static str {
        "酷狗音乐"
    }

    fn capabilities(&self) -> Vec<CapabilityInfo> {
        use Capability::*;
        use CapabilityStatus::*;
        vec![
            CapabilityInfo { capability: AccountLogin, status: Unsupported,
                reason: "官方开放平台无第三方桌面应用 OAuth 授权（见可行性调查）" },
            CapabilityInfo { capability: UserProfile, status: Unsupported,
                reason: "官方未开放用户资料接口" },
            CapabilityInfo { capability: FavoriteTracks, status: Unsupported,
                reason: "官方未开放用户收藏歌曲接口" },
            CapabilityInfo { capability: FavoriteAlbums, status: Unsupported,
                reason: "官方未开放用户收藏专辑接口" },
            CapabilityInfo { capability: Playlists, status: Unsupported,
                reason: "官方未开放用户歌单接口" },
            CapabilityInfo { capability: PlaylistTracks, status: Unsupported,
                reason: "官方未开放歌单歌曲接口" },
            CapabilityInfo { capability: OnlinePlayback, status: Restricted,
                reason: "曲库开放组件提供在线播放但需审核+按量付费，且仅 Android/iOS" },
        ]
    }

    async fn authorization_status(&self) -> AuthorizationStatus {
        self.auth.status()
    }

    async fn login(&self) -> Result<UserProfile> {
        // 明确返回不支持，绝不伪造登录成功或假数据
        Err(ProviderError::UnsupportedCapability(
            "酷狗官方未开放第三方桌面授权，无法登录（见可行性调查）".into(),
        ))
    }

    async fn logout(&self) -> Result<()> {
        self.auth.logout().await
    }

    async fn get_user_profile(&self) -> Result<UserProfile> {
        account::get_user_profile().await
    }

    async fn get_favorite_tracks(&self) -> Result<Vec<RemoteTrack>> {
        favorites::get_favorite_tracks().await
    }

    async fn get_favorite_albums(&self) -> Result<Vec<RemotePlaylist>> {
        favorites::get_favorite_albums().await
    }

    async fn get_playlists(&self) -> Result<Vec<RemotePlaylist>> {
        playlists::get_playlists().await
    }

    async fn get_playlist_tracks(&self, remote_id: &str) -> Result<Vec<RemoteTrack>> {
        playlists::get_playlist_tracks(remote_id).await
    }

    async fn sync_library(&self) -> Result<SyncReport> {
        Err(ProviderError::UnsupportedCapability(
            "酷狗数据同步需要官方授权接口，当前不可用".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn kugou_declares_capabilities() {
        let p = KugouProvider::new();
        assert_eq!(p.provider_id(), "kugou");
        assert_eq!(p.capabilities().len(), 7);
        assert_eq!(p.capability_status(Capability::AccountLogin), CapabilityStatus::Unsupported);
        assert_eq!(p.capability_status(Capability::OnlinePlayback), CapabilityStatus::Restricted);
    }

    #[tokio::test]
    async fn login_does_not_fabricate_success() {
        let p = KugouProvider::new();
        let err = p.login().await.unwrap_err();
        assert_eq!(err.code(), "UNSUPPORTED_CAPABILITY");
        assert_eq!(p.authorization_status().await, AuthorizationStatus::Disconnected);
    }

    #[tokio::test]
    async fn all_data_methods_return_unsupported() {
        let p = KugouProvider::new();
        assert_eq!(p.get_favorite_tracks().await.unwrap_err().code(), "UNSUPPORTED_CAPABILITY");
        assert_eq!(p.get_playlists().await.unwrap_err().code(), "UNSUPPORTED_CAPABILITY");
        assert_eq!(p.get_user_profile().await.unwrap_err().code(), "UNSUPPORTED_CAPABILITY");
        assert_eq!(p.sync_library().await.unwrap_err().code(), "UNSUPPORTED_CAPABILITY");
    }
}
