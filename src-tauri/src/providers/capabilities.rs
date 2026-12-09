//! Provider 能力声明。能力状态与调查报告一致，用于 UI 与接口返回明确信号。

use serde::Serialize;

/// 能力键
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Capability {
    /// 账号登录授权
    AccountLogin,
    /// 获取账号基本信息
    UserProfile,
    /// 获取收藏歌曲
    FavoriteTracks,
    /// 获取收藏专辑
    FavoriteAlbums,
    /// 获取用户歌单
    Playlists,
    /// 获取歌单内歌曲
    PlaylistTracks,
    /// 在线音频播放地址
    OnlinePlayback,
}

/// 能力状态（与可行性调查结论对应）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CapabilityStatus {
    /// 官方接口明确支持
    Supported,
    /// 接口存在但需特殊权限 / 审核 / 商业授权
    Restricted,
    /// 无可用官方授权接口
    Unsupported,
    /// 目前无法确认
    Unverified,
}

/// 单个能力的描述
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityInfo {
    pub capability: Capability,
    pub status: CapabilityStatus,
    /// 面向用户的说明
    pub reason: &'static str,
}
