pub mod auth;
pub mod cloud;
pub mod crypto;
pub mod playback;

use async_trait::async_trait;

use crate::domain::{AuthorizationStatus, RemotePlaylist, RemoteTrack, SyncReport, UserProfile};

use super::capabilities::{Capability, CapabilityInfo, CapabilityStatus};
use super::errors::{ProviderError, Result};
use super::traits::MusicProvider;

pub struct NeteaseProvider;

impl NeteaseProvider {
    pub fn new() -> Self {
        Self
    }
}

impl Default for NeteaseProvider {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl MusicProvider for NeteaseProvider {
    fn provider_id(&self) -> &'static str {
        "netease"
    }

    fn provider_name(&self) -> &'static str {
        "网易云音乐"
    }

    fn capabilities(&self) -> Vec<CapabilityInfo> {
        use Capability::*;
        use CapabilityStatus::*;
        vec![
            CapabilityInfo {
                capability: AccountLogin,
                status: Supported,
                reason: "支持网易云手机 App 二维码扫码登录（原生直连）",
            },
            CapabilityInfo {
                capability: UserProfile,
                status: Supported,
                reason: "自动同步账号昵称与黑胶 VIP 状态",
            },
            CapabilityInfo {
                capability: FavoriteTracks,
                status: Supported,
                reason: "支持同步「我喜欢的音乐」歌单",
            },
            CapabilityInfo {
                capability: FavoriteAlbums,
                status: Unsupported,
                reason: "暂未接入收藏专辑",
            },
            CapabilityInfo {
                capability: Playlists,
                status: Supported,
                reason: "支持同步自建与收藏歌单",
            },
            CapabilityInfo {
                capability: PlaylistTracks,
                status: Supported,
                reason: "支持同步歌单完整曲目与 VIP 标识",
            },
            CapabilityInfo {
                capability: OnlinePlayback,
                status: Supported,
                reason: "支持在线缓存播放与多档音质，非 VIP 遇到 VIP 歌曲自动跳过",
            },
        ]
    }

    async fn authorization_status(&self) -> AuthorizationStatus {
        AuthorizationStatus::Disconnected
    }

    async fn login(&self) -> Result<UserProfile> {
        Err(ProviderError::UnsupportedCapability(
            "请使用网易云音乐页的二维码扫码登录".into(),
        ))
    }

    async fn logout(&self) -> Result<()> {
        Ok(())
    }

    async fn get_user_profile(&self) -> Result<UserProfile> {
        Err(ProviderError::UnsupportedCapability("请先扫码登录网易云账号".into()))
    }

    async fn get_favorite_tracks(&self) -> Result<Vec<RemoteTrack>> {
        Err(ProviderError::UnsupportedCapability("请使用同步功能拉取网易云收藏".into()))
    }

    async fn get_favorite_albums(&self) -> Result<Vec<RemotePlaylist>> {
        Err(ProviderError::UnsupportedCapability("暂未接入网易云收藏专辑".into()))
    }

    async fn get_playlists(&self) -> Result<Vec<RemotePlaylist>> {
        Err(ProviderError::UnsupportedCapability("请使用同步功能拉取网易云歌单".into()))
    }

    async fn get_playlist_tracks(&self, _remote_id: &str) -> Result<Vec<RemoteTrack>> {
        Err(ProviderError::UnsupportedCapability("请使用同步功能拉取网易云歌单曲目".into()))
    }

    async fn sync_library(&self) -> Result<SyncReport> {
        Err(ProviderError::UnsupportedCapability("请先扫码登录网易云账号后再同步".into()))
    }
}
