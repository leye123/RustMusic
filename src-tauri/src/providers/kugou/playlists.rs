//! Kugou 用户歌单 / 歌单歌曲能力（当前官方未开放，明确返回 UnsupportedCapability）。

use crate::domain::{RemotePlaylist, RemoteTrack};

use super::super::errors::{ProviderError, Result};

pub async fn get_playlists() -> Result<Vec<RemotePlaylist>> {
    Err(ProviderError::UnsupportedCapability(
        "酷狗官方未开放第三方桌面应用读取用户歌单的授权接口".into(),
    ))
}

pub async fn get_playlist_tracks(_remote_id: &str) -> Result<Vec<RemoteTrack>> {
    Err(ProviderError::UnsupportedCapability(
        "酷狗官方未开放第三方桌面应用读取歌单歌曲的授权接口".into(),
    ))
}
