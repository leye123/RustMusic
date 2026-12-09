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

/// 允许使用明文 HTTP 的主机白名单。
///
/// 实测（2026-12-09，curl schannel 与 PowerShell 显式 TLS 1.2 双重确认）：
/// 这两个主机的 HTTPS 证书与主机名不匹配（`SEC_E_WRONG_PRINCIPAL`），无法建立可信连接；
/// 其余酷狗主机的 HTTPS 证书均有效（`ssl_verify_result=0`）。
/// 因此这两个端点只能走 HTTP：
/// - `login.user.kugou.com`：发送验证码、刷新 token
/// - `kmr.service.kugou.com`：解析音频 ID（请求体含 token/userid）
///
/// 相关请求会明文传输凭据。这是无法靠改代码消除的外部限制，
/// 只能通过「社区登录默认关闭 + UI 明确提示」降低暴露面。
pub const PLAINTEXT_ALLOWED_HOSTS: &[&str] = &[
    "login.user.kugou.com",
    "kmr.service.kugou.com",
];

/// 校验酷狗请求 URL 的传输安全。
///
/// 除 `PLAINTEXT_ALLOWED_HOSTS` 外一律要求 HTTPS，防止新增端点时意外引入明文传输。
pub fn ensure_transport_security(url: &str) -> Result<()> {
    if url.starts_with("https://") {
        return Ok(());
    }
    if let Some(rest) = url.strip_prefix("http://") {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        let host = authority.rsplit('@').next().unwrap_or(authority);
        let host = host.split(':').next().unwrap_or(host);
        if PLAINTEXT_ALLOWED_HOSTS.contains(&host) {
            return Ok(());
        }
    }
    Err(ProviderError::Other(format!(
        "拒绝明文 HTTP 请求（仅 {} 例外）: {}",
        PLAINTEXT_ALLOWED_HOSTS.join(", "),
        url
    )))
}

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

impl Default for KugouProvider {
    fn default() -> Self {
        Self::new()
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

    #[test]
    fn https_is_accepted() {
        assert!(ensure_transport_security("https://gateway.kugou.com/v9/login_by_pwd").is_ok());
        assert!(ensure_transport_security("https://lyrics.kugou.com/download").is_ok());
    }

    #[test]
    fn plaintext_is_rejected_except_allowlist() {
        // 白名单内的两个主机：证书与主机名不匹配，只能走 HTTP
        assert!(ensure_transport_security("http://login.user.kugou.com/v5/login_by_token").is_ok());
        assert!(ensure_transport_security("http://kmr.service.kugou.com/v1/audio/audio").is_ok());
        // 其余一律拒绝
        assert!(ensure_transport_security("http://gateway.kugou.com/v9/login_by_pwd").is_err());
        assert!(ensure_transport_security("http://evil.example.com/x").is_err());
        assert!(ensure_transport_security("ftp://gateway.kugou.com/x").is_err());
        // 带端口 / 用户信息也不能绕过
        assert!(ensure_transport_security("http://user@evil.example.com:8080/x").is_err());
        assert!(ensure_transport_security("http://login.user.kugou.com.evil.com/x").is_err());
    }

    #[test]
    fn every_hardcoded_host_constant_is_compliant() {
        // 回归护栏：所有主机常量要么是 HTTPS，要么在实测白名单内。
        // 新增端点时如果写成 http:// 且不在白名单里，这条测试会失败。
        for host in [
            community_auth::LOGIN_HOST,
            community_auth::LOGIN_SERVICE_HOST,
            community_auth::GATEWAY_HOST,
            playback::GATEWAY_HOST,
            cloud::GATEWAY_HOST,
            cloud::IMAGE_HOST,
        ] {
            assert!(
                ensure_transport_security(host).is_ok(),
                "主机常量不合规: {}",
                host
            );
        }
    }

    #[test]
    fn allowlist_matches_measured_certificate_failures() {
        // 白名单必须与实测结果一致，不要在没有重新实测的情况下扩大它。
        assert_eq!(PLAINTEXT_ALLOWED_HOSTS.len(), 2);
        assert!(PLAINTEXT_ALLOWED_HOSTS.contains(&"login.user.kugou.com"));
        assert!(PLAINTEXT_ALLOWED_HOSTS.contains(&"kmr.service.kugou.com"));
    }
}
