//! Kugou 收藏歌曲 / 收藏专辑能力（当前官方未开放，明确返回 UnsupportedCapability）。

use crate::domain::RemotePlaylist;
use crate::domain::RemoteTrack;

use super::super::errors::{ProviderError, Result};

pub async fn get_favorite_tracks() -> Result<Vec<RemoteTrack>> {
    Err(ProviderError::UnsupportedCapability(
        "酷狗官方未开放第三方桌面应用读取用户收藏歌曲的授权接口".into(),
    ))
}

pub async fn get_favorite_albums() -> Result<Vec<RemotePlaylist>> {
    Err(ProviderError::UnsupportedCapability(
        "酷狗官方未开放第三方桌面应用读取用户收藏专辑的授权接口".into(),
    ))
}
