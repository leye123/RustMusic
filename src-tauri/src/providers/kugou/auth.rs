//! Kugou 授权状态与凭据管理。
//!
//! 安全要求（对应指令第九章）：
//! - SQLite 不存明文密码 / 长期 Token
//! - Token 不返回前端、不输出日志
//! - 退出登录清理凭据
//! - 当前官方未开放桌面授权，故不产生任何真实 Token

use std::sync::atomic::{AtomicBool, Ordering};

use crate::domain::AuthorizationStatus;

use super::super::errors::{ProviderError, Result};

/// 凭据存储抽象层。
///
/// 正式实现应接入操作系统安全凭据管理器：
/// - Windows Credential Manager / DPAPI
/// - macOS Keychain
/// - Linux Secret Service
///
/// 当前官方接口不可用，这里是明确的占位实现：任何读写都返回
/// UnsupportedCapability / NotImplemented，绝不落地明文凭据到数据库。
pub trait SecureTokenStore: Send + Sync {
    fn get(&self, key: &str) -> Result<Option<String>>;
    fn set(&self, key: &str, value: &str) -> Result<()>;
    fn delete(&self, key: &str) -> Result<()>;
}

/// 空凭据存储：不存储任何数据（当前授权不可用时的安全默认实现）
pub struct NoopTokenStore;

impl SecureTokenStore for NoopTokenStore {
    fn get(&self, _key: &str) -> Result<Option<String>> {
        Ok(None)
    }
    fn set(&self, _key: &str, _value: &str) -> Result<()> {
        Err(ProviderError::UnsupportedCapability(
            "当前无官方授权流程，不存储任何凭据".into(),
        ))
    }
    fn delete(&self, _key: &str) -> Result<()> {
        Ok(())
    }
}

pub struct KugouAuth {
    connected: AtomicBool,
    store: Box<dyn SecureTokenStore>,
}

impl KugouAuth {
    pub fn new() -> Self {
        Self {
            connected: AtomicBool::new(false),
            store: Box::new(NoopTokenStore),
        }
    }

    pub fn status(&self) -> AuthorizationStatus {
        if self.connected.load(Ordering::Relaxed) {
            AuthorizationStatus::Connected
        } else {
            AuthorizationStatus::Disconnected
        }
    }

    /// 当前官方未开放第三方桌面授权，登录明确返回 UnsupportedCapability
    pub async fn login(&self) -> Result<()> {
        Err(ProviderError::UnsupportedCapability(
            "酷狗官方未开放第三方桌面应用账号授权，无法登录（见可行性调查报告）".into(),
        ))
    }

    pub async fn logout(&self) -> Result<()> {
        self.connected.store(false, Ordering::Relaxed);
        // 退出时清理凭据（当前无凭据，仍执行清理接口）
        let _ = self.store.delete("kugou_access_token");
        let _ = self.store.delete("kugou_refresh_token");
        Ok(())
    }

    pub fn token_store(&self) -> &dyn SecureTokenStore {
        self.store.as_ref()
    }
}

impl Default for KugouAuth {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn initial_status_is_disconnected() {
        let auth = KugouAuth::new();
        assert_eq!(auth.status(), AuthorizationStatus::Disconnected);
    }

    #[tokio::test]
    async fn login_returns_unsupported() {
        let auth = KugouAuth::new();
        let err = auth.login().await.unwrap_err();
        assert_eq!(err.code(), "UNSUPPORTED_CAPABILITY");
    }

    #[tokio::test]
    async fn logout_clears_state() {
        let auth = KugouAuth::new();
        auth.logout().await.unwrap();
        assert_eq!(auth.status(), AuthorizationStatus::Disconnected);
    }
}
