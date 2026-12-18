//! 网易云音乐云端数据同步、搜索与歌词获取。
//!
//! 覆盖端点（均经 `eapi_post` HTTPS 直连）：
//! - 用户歌单：`/api/user/playlist`（第一条 `specialType == 5` 或首位即「我喜欢的音乐」）
//! - 歌单详情：`/api/v6/playlist/detail`（取全量 `trackIds`）
//! - 歌曲详情：`/api/v3/song/detail`（按 400 首分批取完整元数据与 `fee`）
//! - 云端搜索：`/api/cloudsearch/pc`
//! - 同步歌词：`/api/song/lyric`

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use serde_json::{json, Value};

use super::auth::NeteaseAuth;
use crate::domain::song::now_secs;
use crate::domain::{RemotePlaylist, RemoteTrack};
use crate::providers::errors::{ProviderError, Result};
use crate::providers::kugou::cloud::{CloudListBundle, CloudSnapshot};

/// 归一化网易云曲目 `fee` 字段：
/// - `1` → `"vip"`（黑胶 VIP 专享）
/// - `4` → `"paid"`（需单独购买数字专辑）
/// - `0` / `8` → `"free"`（免费或非会员可听标准音质）
pub(crate) fn map_netease_fee_type(fee: Option<i64>) -> Option<String> {
    match fee {
        Some(1) => Some("vip".into()),
        Some(4) => Some("paid".into()),
        Some(0) | Some(8) => Some("free".into()),
        _ => None,
    }
}

/// 升级网易云图片链接为 HTTPS，避免混合内容或部分代理阻断
fn normalize_pic_url(raw: Option<&str>) -> Option<String> {
    let s = raw?.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(rest) = s.strip_prefix("http://") {
        Some(format!("https://{}", rest))
    } else {
        Some(s.to_string())
    }
}

/// 把网易云单曲 JSON 对象（`/api/v3/song/detail` 或 `/api/cloudsearch/pc`）映射为 `RemoteTrack`
pub(crate) fn parse_netease_song(item: &Value) -> Option<RemoteTrack> {
    let id = item.get("id").and_then(|v| v.as_i64())?;
    if id <= 0 {
        return None;
    }
    let title = item
        .get("name")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("网易云歌曲 {}", id));

    let artist = item
        .get("ar")
        .or_else(|| item.get("artists"))
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|a| a.get("name").and_then(|n| n.as_str()))
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" / ")
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "未知歌手".into());

    let album_obj = item.get("al").or_else(|| item.get("album"));
    let album = album_obj
        .and_then(|a| a.get("name"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .unwrap_or_default();

    let cover_url = normalize_pic_url(
        album_obj
            .and_then(|a| a.get("picUrl"))
            .and_then(|v| v.as_str()),
    );

    let dt_ms = item
        .get("dt")
        .or_else(|| item.get("duration"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let duration = (dt_ms / 1000) as u32;

    let fee_type = map_netease_fee_type(item.get("fee").and_then(|v| v.as_i64()));

    Some(RemoteTrack {
        id: 0,
        provider_id: "netease".into(),
        remote_id: id.to_string(),
        album_audio_id: None,
        title,
        artist,
        album,
        duration,
        cover_url,
        external_url: Some(format!("https://music.163.com/#/song?id={}", id)),
        fee_type,
        added_at: None,
        synced_at: now_secs(),
    })
}

impl NeteaseAuth {
    /// 拉取用户歌单列表（分页拉全，最多 200 个防止异常账号无限循环）
    async fn fetch_user_playlists(&self, uid: i64) -> Result<Vec<(RemotePlaylist, bool)>> {
        let mut out = Vec::new();
        let mut offset = 0usize;
        let limit = 50usize;

        for _ in 0..4 {
            let mut data = serde_json::Map::new();
            data.insert("uid".into(), json!(uid));
            data.insert("limit".into(), json!(limit));
            data.insert("offset".into(), json!(offset));
            data.insert("includeVideo".into(), json!(false));

            let (body, _) = self.eapi_post("/api/user/playlist", data).await?;
            let code = body.get("code").and_then(|v| v.as_i64()).unwrap_or(-1);
            if code != 200 {
                return Err(ProviderError::Sync(format!(
                    "获取网易云歌单列表失败（code={}）",
                    code
                )));
            }
            let list = body
                .get("playlist")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            if list.is_empty() {
                break;
            }
            for item in &list {
                let Some(pid) = item.get("id").and_then(|v| v.as_i64()) else {
                    continue;
                };
                let name = item
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("未命名歌单")
                    .to_string();
                let desc = item
                    .get("description")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let cover = normalize_pic_url(
                    item.get("coverImgUrl").and_then(|v| v.as_str()),
                );
                let track_count = item
                    .get("trackCount")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as u32;
                let special_type = item
                    .get("specialType")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                let creator_uid = item
                    .get("userId")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                let is_liked_list = special_type == 5 && creator_uid == uid;

                out.push((
                    RemotePlaylist {
                        id: 0,
                        provider_id: "netease".into(),
                        remote_id: pid.to_string(),
                        name,
                        description: desc,
                        cover_url: cover,
                        track_count,
                        synced_at: now_secs(),
                    },
                    is_liked_list,
                ));
            }
            let more = body.get("more").and_then(|v| v.as_bool()).unwrap_or(false);
            if !more || list.len() < limit {
                break;
            }
            offset += list.len();
            tokio::time::sleep(Duration::from_millis(120)).await;
        }
        Ok(out)
    }

    /// 取单个歌单内的全量歌曲 ID（保持云端顺序）
    async fn fetch_playlist_track_ids(&self, playlist_id: &str) -> Result<Vec<i64>> {
        let mut data = serde_json::Map::new();
        data.insert("id".into(), json!(playlist_id));
        data.insert("n".into(), json!(100000));
        data.insert("s".into(), json!(8));

        let (body, _) = self.eapi_post("/api/v6/playlist/detail", data).await?;
        let code = body.get("code").and_then(|v| v.as_i64()).unwrap_or(-1);
        if code != 200 {
            return Err(ProviderError::Sync(format!(
                "读取歌单 {} 失败（code={}）",
                playlist_id, code
            )));
        }
        let ids: Vec<i64> = body
            .get("playlist")
            .and_then(|p| p.get("trackIds"))
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.get("id").and_then(|v| v.as_i64()))
                    .filter(|id| *id > 0)
                    .collect()
            })
            .unwrap_or_default();
        Ok(ids)
    }

    /// 批量查歌曲完整元数据（每批 400 首，按 ID 返回映射）
    async fn fetch_songs_detail_batch(&self, ids: &[i64]) -> Result<HashMap<i64, RemoteTrack>> {
        let mut map = HashMap::with_capacity(ids.len());
        for chunk in ids.chunks(400) {
            let c_str = format!(
                "[{}]",
                chunk
                    .iter()
                    .map(|id| format!(r#"{{"id":{}}}"#, id))
                    .collect::<Vec<_>>()
                    .join(",")
            );
            let mut data = serde_json::Map::new();
            data.insert("c".into(), json!(c_str));

            let (body, _) = self.eapi_post("/api/v3/song/detail", data).await?;
            if let Some(songs) = body.get("songs").and_then(|v| v.as_array()) {
                for item in songs {
                    if let Some(track) = parse_netease_song(item) {
                        if let Ok(num_id) = track.remote_id.parse::<i64>() {
                            map.insert(num_id, track);
                        }
                    }
                }
            }
            if ids.len() > 400 {
                tokio::time::sleep(Duration::from_millis(120)).await;
            }
        }
        Ok(map)
    }

    /// 拉取网易云完整云端快照（「我喜欢的音乐」+ 全部自建/收藏歌单）
    pub async fn fetch_cloud_snapshot(
        &self,
        mut on_progress: impl FnMut(&str, usize, usize),
    ) -> Result<CloudSnapshot> {
        if !self.has_session() {
            return Err(ProviderError::AuthRequired("请先扫码登录网易云账号".into()));
        }
        let uid = match self.user_id() {
            Some(id) => id,
            None => self.refresh_account_profile().await?.0,
        };

        let raw_lists = self.fetch_user_playlists(uid).await?;
        let total = raw_lists.len();

        // 先逐个拉取歌单的 trackIds，收集全量去重曲目 ID 再统一批量查详情，大幅减少请求次数
        let mut per_playlist_ids: Vec<(RemotePlaylist, bool, Option<Vec<i64>>)> =
            Vec::with_capacity(total);
        let mut all_unique_ids: Vec<i64> = Vec::new();
        let mut seen_ids: HashSet<i64> = HashSet::new();

        for (idx, (pl, is_liked)) in raw_lists.into_iter().enumerate() {
            on_progress(&pl.name, idx + 1, total);
            match self.fetch_playlist_track_ids(&pl.remote_id).await {
                Ok(ids) => {
                    for &id in &ids {
                        if seen_ids.insert(id) {
                            all_unique_ids.push(id);
                        }
                    }
                    per_playlist_ids.push((pl, is_liked, Some(ids)));
                }
                Err(e) => {
                    eprintln!("[netease] 读取歌单「{}」曲目失败: {}", pl.name, e);
                    per_playlist_ids.push((pl, is_liked, None));
                }
            }
            if idx + 1 < total {
                tokio::time::sleep(Duration::from_millis(150)).await;
            }
        }

        let detail_map = if all_unique_ids.is_empty() {
            HashMap::new()
        } else {
            self.fetch_songs_detail_batch(&all_unique_ids).await?
        };

        let mut favorites: Vec<RemoteTrack> = Vec::new();
        let mut playlists: Vec<CloudListBundle> = Vec::new();
        let mut liked_claimed = false;

        for (pl, is_liked, maybe_ids) in per_playlist_ids {
            let resolved_tracks = maybe_ids.map(|ids| {
                ids.into_iter()
                    .filter_map(|id| detail_map.get(&id).cloned())
                    .collect::<Vec<_>>()
            });

            if is_liked && !liked_claimed {
                liked_claimed = true;
                if let Some(tracks) = resolved_tracks {
                    favorites = tracks;
                }
                continue;
            }
            playlists.push(CloudListBundle {
                playlist: pl,
                tracks: resolved_tracks,
            });
        }

        Ok(CloudSnapshot {
            favorites,
            playlists,
            cloud_total: Some(total as u32),
        })
    }

    /// 搜索网易云单曲（结果含封面与 VIP/免费标签，可直接入库与播放）
    pub async fn search_songs(&self, keyword: &str, limit: u32) -> Result<Vec<RemoteTrack>> {
        let kw = keyword.trim();
        if kw.is_empty() {
            return Ok(Vec::new());
        }
        let mut data = serde_json::Map::new();
        data.insert("s".into(), json!(kw));
        data.insert("type".into(), json!(1));
        data.insert("limit".into(), json!(limit.clamp(1, 100)));
        data.insert("offset".into(), json!(0));
        data.insert("total".into(), json!(true));

        let (body, _) = self.eapi_post("/api/cloudsearch/pc", data).await?;
        let code = body.get("code").and_then(|v| v.as_i64()).unwrap_or(-1);
        if code != 200 {
            return Err(ProviderError::Other(format!(
                "网易云搜索失败（code={}）",
                code
            )));
        }
        let tracks = body
            .get("result")
            .and_then(|r| r.get("songs"))
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().filter_map(parse_netease_song).collect())
            .unwrap_or_default();
        Ok(tracks)
    }

    /// 获取网易云歌词（标准 LRC 原文）
    pub async fn fetch_lyrics(&self, remote_id: &str) -> Result<String> {
        let song_id = remote_id
            .trim()
            .parse::<i64>()
            .map_err(|_| ProviderError::Other(format!("无效网易云歌曲 ID: {}", remote_id)))?;
        let mut data = serde_json::Map::new();
        data.insert("id".into(), json!(song_id));
        data.insert("tv".into(), json!(-1));
        data.insert("lv".into(), json!(-1));
        data.insert("rv".into(), json!(-1));
        data.insert("kv".into(), json!(-1));

        let (body, _) = self.eapi_post("/api/song/lyric", data).await?;
        let lrc = body
            .get("lrc")
            .and_then(|l| l.get("lyric"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        Ok(lrc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_netease_fee_type_classifies_vip_paid_and_free() {
        assert_eq!(map_netease_fee_type(Some(1)).as_deref(), Some("vip"));
        assert_eq!(map_netease_fee_type(Some(4)).as_deref(), Some("paid"));
        assert_eq!(map_netease_fee_type(Some(0)).as_deref(), Some("free"));
        assert_eq!(map_netease_fee_type(Some(8)).as_deref(), Some("free"));
        assert_eq!(map_netease_fee_type(None), None);
    }

    #[test]
    fn parse_netease_song_extracts_metadata_and_upgrades_cover_to_https() {
        let item = json!({
            "id": 1330348068,
            "name": "起风了",
            "dt": 325868,
            "fee": 8,
            "ar": [{"name": "买辣椒也用券"}],
            "al": {
                "name": "起风了",
                "picUrl": "http://p1.music.126.net/abc/123.jpg"
            }
        });
        let track = parse_netease_song(&item).unwrap();
        assert_eq!(track.provider_id, "netease");
        assert_eq!(track.remote_id, "1330348068");
        assert_eq!(track.title, "起风了");
        assert_eq!(track.artist, "买辣椒也用券");
        assert_eq!(track.album, "起风了");
        assert_eq!(track.duration, 325);
        assert_eq!(track.fee_type.as_deref(), Some("free"));
        assert_eq!(
            track.cover_url.as_deref(),
            Some("https://p1.music.126.net/abc/123.jpg")
        );
    }
}
