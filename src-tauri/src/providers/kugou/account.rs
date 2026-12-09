//! Kugou 账号信息能力（当前官方未开放，明确返回 UnsupportedCapability）。

use crate::domain::UserProfile;

use super::super::errors::{ProviderError, Result};

pub async fn get_user_profile() -> Result<UserProfile> {
    Err(ProviderError::UnsupportedCapability(
        "酷狗官方未开放第三方桌面应用获取账号信息的授权接口".into(),
    ))
}
