//! Kugou API HTTP 客户端基础框架。
//!
//! 重要：由于官方未开放第三方桌面应用的账号数据接口（见调查报告），
//! 本客户端只提供通用能力（超时、响应体限额、HTTPS），
//! 不内置任何未经官方授权的接口地址、参数或流程。
//! 未来获得官方授权后，可在此文件中按官方文档填入真实端点。

use std::time::Duration;

use super::super::errors::{ProviderError, Result};

/// HTTP 客户端配置（不绑定任何具体接口）
#[derive(Debug, Clone)]
pub struct ClientConfig {
    pub timeout: Duration,
    /// 最大响应体字节数，防止无限制缓存
    pub max_response_bytes: u64,
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(15),
            max_response_bytes: 2 * 1024 * 1024,
        }
    }
}

pub struct KugouClient {
    config: ClientConfig,
}

impl KugouClient {
    pub fn new(config: ClientConfig) -> Self {
        Self { config }
    }

    pub fn config(&self) -> &ClientConfig {
        &self.config
    }

    /// 校验 URL 必须为 HTTPS（凭据与数据安全要求）
    pub fn validate_secure_url(url: &str) -> Result<()> {
        if !url.starts_with("https://") {
            return Err(ProviderError::Other(
                "出于安全要求，仅允许 HTTPS 请求".into(),
            ));
        }
        Ok(())
    }

    /// 检查响应体大小是否超过限额
    pub fn check_response_size(&self, len: u64) -> Result<()> {
        if len > self.config.max_response_bytes {
            return Err(ProviderError::Network(format!(
                "响应体超过限额: {} > {} 字节",
                len, self.config.max_response_bytes
            )));
        }
        Ok(())
    }

    /// 预留：正式授权接口的请求方法将在获得官方接口后实现。
    /// 当前明确返回 UnsupportedCapability，绝不伪装请求成功。
    pub async fn request_authorized(&self, _path: &str) -> Result<Vec<u8>> {
        Err(ProviderError::UnsupportedCapability(
            "官方未开放第三方桌面授权接口，无法发起已授权请求".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn https_validation() {
        assert!(KugouClient::validate_secure_url("https://api.example.com").is_ok());
        assert!(KugouClient::validate_secure_url("http://api.example.com").is_err());
    }

    #[test]
    fn response_size_limit() {
        let c = KugouClient::new(ClientConfig::default());
        assert!(c.check_response_size(1024).is_ok());
        assert!(c.check_response_size(3 * 1024 * 1024).is_err());
    }
}
