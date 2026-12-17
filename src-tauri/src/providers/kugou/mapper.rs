//! 酷狗数据 -> RustMusic 统一模型映射。
//! 映射逻辑与平台 API 解耦；当前无官方数据源，仅保留纯函数骨架。

use crate::domain::RemoteTrack;

use super::models::KugouRawTrackId;

/// 将平台原始歌曲映射为统一 RemoteTrack。
/// 注意：统一模型保留 provider_id + remote_id 作为唯一标识，
/// 绝不只通过歌曲名称判断跨平台歌曲是否相同。
pub fn map_track(raw: &KugouRawTrackId) -> RemoteTrack {
    RemoteTrack {
        id: 0,
        provider_id: "kugou".into(),
        remote_id: raw.remote_id.clone(),
        album_audio_id: None,
        title: String::new(),
        artist: String::new(),
        album: String::new(),
        duration: 0,
        cover_url: None,
        external_url: None,
        fee_type: None,
        added_at: None,
        synced_at: crate::domain::song::now_secs(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mapped_track_keeps_provider_and_remote_id() {
        let t = map_track(&KugouRawTrackId { remote_id: "abc123".into() });
        assert_eq!(t.provider_id, "kugou");
        assert_eq!(t.remote_id, "abc123");
        // 远程歌曲没有也不伪装成本地文件路径
        assert!(t.external_url.is_none());
    }
}
