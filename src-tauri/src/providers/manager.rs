//! Provider 管理器：统一注册与调度所有音乐平台。
//! 新增平台只需在此注册独立 Provider，无需改动播放器核心。

use std::collections::HashMap;
use std::sync::Arc;

use crate::domain::UserProfile;

use super::capabilities::CapabilityInfo;
use super::errors::{ProviderError, Result};
use super::kugou::{community_auth::CommunityAuth, KugouProvider};
use super::netease::{auth::NeteaseAuth, NeteaseProvider};
use super::traits::MusicProvider;

pub struct ProviderManager {
    providers: HashMap<String, Arc<dyn MusicProvider>>,
    /// 酷狗社区接口登录（opt-in，非官方授权），单独持有以便命令层访问
    kugou_community_auth: Arc<CommunityAuth>,
    /// 网易云社区协议登录（纯 Rust 原生直连，仅二维码扫码），单独持有以便命令层访问
    netease_auth: Arc<NeteaseAuth>,
}

impl ProviderManager {
    pub fn new() -> Self {
        let mut manager = Self {
            providers: HashMap::new(),
            kugou_community_auth: Arc::new(CommunityAuth::new()),
            netease_auth: Arc::new(NeteaseAuth::new()),
        };
        manager.register(Arc::new(KugouProvider::new()));
        manager.register(Arc::new(NeteaseProvider::new()));
        manager
    }

    /// 酷狗社区接口登录实例（opt-in）
    pub fn kugou_community_auth(&self) -> &Arc<CommunityAuth> {
        &self.kugou_community_auth
    }

    /// 网易云音乐原生直连认证实例
    pub fn netease_auth(&self) -> &Arc<NeteaseAuth> {
        &self.netease_auth
    }

    /// 注册一个 Provider（新增平台时在此机制下扩展）
    pub fn register(&mut self, provider: Arc<dyn MusicProvider>) {
        self.providers
            .insert(provider.provider_id().to_string(), provider);
    }

    pub fn get(&self, provider_id: &str) -> Option<Arc<dyn MusicProvider>> {
        self.providers.get(provider_id).cloned()
    }

    /// 列出所有已注册平台及其能力
    pub fn list_providers(&self) -> Vec<ProviderSummary> {
        let mut out: Vec<ProviderSummary> = self
            .providers
            .values()
            .map(|p| ProviderSummary {
                provider_id: p.provider_id().to_string(),
                provider_name: p.provider_name().to_string(),
                capabilities: p.capabilities(),
            })
            .collect();
        out.sort_by(|a, b| a.provider_id.cmp(&b.provider_id));
        out
    }

    /// 登录指定平台
    pub async fn login(&self, provider_id: &str) -> Result<UserProfile> {
        self.get(provider_id)
            .ok_or_else(|| ProviderError::Other(format!("未注册的平台: {}", provider_id)))?
            .login()
            .await
    }

    /// 退出指定平台
    pub async fn logout(&self, provider_id: &str) -> Result<()> {
        self.get(provider_id)
            .ok_or_else(|| ProviderError::Other(format!("未注册的平台: {}", provider_id)))?
            .logout()
            .await
    }
}

impl Default for ProviderManager {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSummary {
    pub provider_id: String,
    pub provider_name: String,
    pub capabilities: Vec<CapabilityInfo>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manager_registers_kugou() {
        let m = ProviderManager::new();
        assert!(m.get("kugou").is_some());
        assert!(m.get("netease").is_some());
        assert_eq!(m.list_providers().len(), 2);
    }

    #[tokio::test]
    async fn unknown_provider_returns_error() {
        let m = ProviderManager::new();
        assert!(m.login("unknown").await.is_err());
    }
}
