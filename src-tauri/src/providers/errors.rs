//! Provider 层错误类型。

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ProviderError {
    /// 平台不支持该能力（官方无接口或无授权）
    #[error("平台不支持该能力: {0}")]
    UnsupportedCapability(String),

    /// 接口已规划但尚未实现
    #[error("功能尚未实现: {0}")]
    NotImplemented(String),

    /// 需要用户授权登录
    #[error("需要用户授权: {0}")]
    AuthRequired(String),

    /// 凭据或 Token 无效 / 过期
    #[error("凭据无效或过期: {0}")]
    Unauthorized(String),

    /// HTTP / 网络错误
    #[error("网络请求失败: {0}")]
    Network(String),

    /// 数据解析错误
    #[error("数据解析失败: {0}")]
    Parse(String),

    /// 同步相关错误
    #[error("同步失败: {0}")]
    Sync(String),

    /// 云端曲目不可播（区分版权 / 会员权益 / 频控 / 登录失效 / 加密格式）
    #[error("{0}")]
    Playback(crate::domain::PlaybackBlock),

    /// 其他
    #[error("{0}")]
    Other(String),
}

impl ProviderError {
    /// 取出结构化的不可播原因（非播放类错误返回 None）
    pub fn playback_block(&self) -> Option<&crate::domain::PlaybackBlock> {
        match self {
            ProviderError::Playback(b) => Some(b),
            _ => None,
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            ProviderError::UnsupportedCapability(_) => "UNSUPPORTED_CAPABILITY",
            ProviderError::NotImplemented(_) => "NOT_IMPLEMENTED",
            ProviderError::AuthRequired(_) => "AUTH_REQUIRED",
            ProviderError::Unauthorized(_) => "UNAUTHORIZED",
            ProviderError::Network(_) => "NETWORK_ERROR",
            ProviderError::Parse(_) => "PARSE_ERROR",
            ProviderError::Sync(_) => "SYNC_ERROR",
            ProviderError::Playback(b) => match b.reason {
                crate::domain::BlockReason::Copyright => "PLAYBACK_COPYRIGHT",
                crate::domain::BlockReason::VipRequired => "PLAYBACK_VIP_REQUIRED",
                crate::domain::BlockReason::RateLimited => "PLAYBACK_RATE_LIMITED",
                crate::domain::BlockReason::AuthRequired => "PLAYBACK_AUTH_REQUIRED",
                crate::domain::BlockReason::UnsupportedFormat => "PLAYBACK_UNSUPPORTED_FORMAT",
                crate::domain::BlockReason::Network => "PLAYBACK_NETWORK",
                crate::domain::BlockReason::Cancelled => "PLAYBACK_CANCELLED",
                crate::domain::BlockReason::Unknown => "PLAYBACK_UNKNOWN",
            },
            ProviderError::Other(_) => "PROVIDER_ERROR",
        }
    }

    /// 转换为可序列化的错误（供 Tauri 命令返回）
    pub fn to_app_error(&self) -> crate::error::AppError {
        crate::error::AppError::new(self.code(), self.to_string())
    }
}

pub type Result<T> = std::result::Result<T, ProviderError>;
