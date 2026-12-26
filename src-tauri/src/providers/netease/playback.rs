//! 网易云音乐播放地址解析与本地缓存。
//!
//! - 通过 `/api/song/enhance/player/url/v1` 按设置页选中的 4 档云端音质由高到低回退取链；
//! - **严格识别非 VIP 的 30 秒试听片段 (`freeTrialInfo != null`)**：
//!   绝不把试听音频缓存为完整歌曲，直接返回 `BlockReason::VipRequired`，
//!   由 `AudioEngine::open_with_skip` 自动顺延跳过至下一首可播歌曲，直到歌单结束；
//! - 复用酷狗侧经充分验证的流式原子下载（`.part` 改名）、Symphonia 真解码校验与 2 GiB LRU 淘汰。

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::auth::NeteaseAuth;
use crate::domain::PlaybackBlock;
use crate::providers::errors::{ProviderError, Result};
use crate::providers::kugou::playback as shared_cache;

/// 把全局 4 档音质设置映射到网易云 `song/url/v1` 的 `level` 回退链
pub fn netease_level_chain(preferred_quality: &str) -> &'static [&'static str] {
    match shared_cache::normalize_audio_quality(preferred_quality) {
        "high" => &["hires", "lossless", "exhigh", "standard"],
        "flac" => &["lossless", "exhigh", "standard"],
        "320" => &["exhigh", "standard"],
        _ => &["standard"],
    }
}

/// 单次 `/api/song/enhance/player/url/v1` 解析结果
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum UrlResolveOutcome {
    /// 拿到完整可播直链 `(url, ext)`
    Playable { url: String, ext: String },
    /// 仅提供 30 秒试听或需黑胶 VIP / 付费专辑（应跳过至下一首）
    VipTrialOrRequired { detail: String },
    /// 无版权 / 已下架 / 服务端未给地址
    Unavailable { detail: String },
}

/// 纯函数解析 `song/url/v1` 的 `data[0]` 条目（便于单元测试）
pub(crate) fn classify_url_item(item: &Value) -> UrlResolveOutcome {
    let url = item
        .get("url")
        .and_then(|v| v.as_str())
        .map(|s| s.trim())
        .unwrap_or("");
    let fee = item.get("fee").and_then(|v| v.as_i64()).unwrap_or(0);
    let payed = item.get("payed").and_then(|v| v.as_i64()).unwrap_or(0);
    let has_free_trial = item
        .get("freeTrialInfo")
        .map(|v| !v.is_null())
        .unwrap_or(false);

    // 非 VIP 账号请求 VIP 歌曲时，网易云会返回 200 + 30 秒试听 URL 并附带 freeTrialInfo 对象
    if has_free_trial && payed == 0 {
        return UrlResolveOutcome::VipTrialOrRequired {
            detail: "该曲目为网易云黑胶 VIP 专享（当前账号仅可试听 30 秒）".into(),
        };
    }

    if !url.is_empty() {
        let ext = item
            .get("type")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "mp3".to_string());
        return UrlResolveOutcome::Playable {
            url: url.to_string(),
            ext,
        };
    }

    let code = item.get("code").and_then(|v| v.as_i64()).unwrap_or(0);
    if ((fee == 1 || fee == 4) || code == -110) && payed == 0 {
        let msg = if fee == 4 {
            "该曲目属于网易云付费数字专辑，需购买后播放"
        } else {
            "该曲目需要网易云黑胶 VIP"
        };
        return UrlResolveOutcome::VipTrialOrRequired {
            detail: msg.into(),
        };
    }

    UrlResolveOutcome::Unavailable {
        detail: format!("网易云未返回可播直链（code={}，fee={}）", code, fee),
    }
}

impl NeteaseAuth {
    /// 按音质回退链解析网易云完整可播音频直链
    pub async fn resolve_playable_url(
        &self,
        remote_id: &str,
        preferred_quality: &str,
    ) -> Result<(String, String)> {
        let song_id = remote_id
            .trim()
            .parse::<i64>()
            .map_err(|_| ProviderError::Other(format!("无效网易云歌曲 ID: {}", remote_id)))?;

        let levels = netease_level_chain(preferred_quality);
        let mut saw_vip = false;
        let mut last_vip_detail = String::new();
        let mut last_unavail_detail = String::new();

        for &level in levels {
            let mut data = serde_json::Map::new();
            data.insert("ids".into(), json!(format!("[{}]", song_id)));
            data.insert("level".into(), json!(level));
            data.insert("encodeType".into(), json!("flac"));

            let (body, _) = self
                .eapi_post("/api/song/enhance/player/url/v1", data)
                .await?;
            let top_code = body.get("code").and_then(|v| v.as_i64()).unwrap_or(-1);
            if top_code == 301 {
                return Err(ProviderError::AuthRequired(
                    "网易云登录态已失效，请重新扫码登录".into(),
                ));
            }
            if matches!(top_code, -460 | -462 | 405 | 509) {
                return Err(ProviderError::Playback(PlaybackBlock::rate_limited(
                    format!("网易云触发频控（code={}）", top_code),
                )));
            }
            if top_code != 200 {
                last_unavail_detail = format!("网易云取链返回 code={}", top_code);
                continue;
            }
            let Some(item) = body
                .get("data")
                .and_then(|v| v.as_array())
                .and_then(|arr| arr.first())
            else {
                last_unavail_detail = "网易云未返回音频数据".into();
                continue;
            };

            match classify_url_item(item) {
                UrlResolveOutcome::Playable { url, ext } => return Ok((url, ext)),
                UrlResolveOutcome::VipTrialOrRequired { detail } => {
                    // 可能是 fee=8 歌曲请求无损时仅限 VIP，继续向下尝试 standard 音质
                    saw_vip = true;
                    last_vip_detail = detail;
                }
                UrlResolveOutcome::Unavailable { detail } => {
                    last_unavail_detail = detail;
                }
            }
        }

        if saw_vip {
            return Err(ProviderError::Playback(PlaybackBlock::vip(last_vip_detail)));
        }
        Err(ProviderError::Playback(PlaybackBlock::copyright(
            if last_unavail_detail.is_empty() {
                "网易云暂无可播音源".to_string()
            } else {
                last_unavail_detail
            },
        )))
    }
}

/// 读取网易云专属云端音质；未单独配置时兼容继承通用 `audio_quality`（默认 `128`）
pub fn preferred_netease_quality(conn: &rusqlite::Connection) -> String {
    if let Ok(Some(val)) =
        crate::database::repositories::settings_repo::get(conn, "netease_audio_quality")
    {
        if !val.trim().is_empty() {
            return shared_cache::normalize_audio_quality(&val).to_string();
        }
    }
    let fallback = crate::database::repositories::settings_repo::get_or(conn, "audio_quality", "128")
        .unwrap_or_else(|_| "128".to_string());
    shared_cache::normalize_audio_quality(&fallback).to_string()
}

/// 确保某首网易云歌曲已解析并缓存到本地（按音质隔离，含自愈解码校验与 2 GiB 容量控制）
pub async fn ensure_cached_audio_async(
    auth: &NeteaseAuth,
    db: &crate::database::Db,
    cache_root: &Path,
    remote_id: &str,
) -> Result<PathBuf> {
    ensure_cached_audio_with_quality_async(auth, db, cache_root, remote_id, None).await
}

/// 支持显式指定目标音质档位（如导出 MP3 时指定 `"320"` → exhigh/standard 原生 MP3）
pub async fn ensure_cached_audio_with_quality_async(
    auth: &NeteaseAuth,
    db: &crate::database::Db,
    cache_root: &Path,
    remote_id: &str,
    quality_override: Option<&str>,
) -> Result<PathBuf> {
    let preferred_quality = match quality_override {
        Some(q) => shared_cache::normalize_audio_quality(q).to_string(),
        None => {
            let conn = db
                .conn
                .lock()
                .map_err(|e| ProviderError::Other(e.to_string()))?;
            preferred_netease_quality(&conn)
        }
    };

    let base_stem = format!("ne_{}", shared_cache::sanitize_cache_name(remote_id));
    let stem = shared_cache::cache_stem_for_quality(&base_stem, &preferred_quality);

    if let Some(hit) = shared_cache::take_valid_cached_audio(cache_root, &stem) {
        if shared_cache::cached_audio_is_decodable(&hit) {
            shared_cache::touch_cached_file(&hit);
            return Ok(hit);
        }
        let _ = std::fs::remove_file(&hit);
    }

    let (url, ext) = auth
        .resolve_playable_url(remote_id, &preferred_quality)
        .await?;

    let file = cache_root.join(format!("{}.{}", stem, ext));
    shared_cache::download_audio(&url, &file).await?;
    if !shared_cache::cached_audio_is_decodable(&file) {
        let _ = std::fs::remove_file(&file);
        return Err(ProviderError::Other(
            "下载到的网易云音频无法解码，已丢弃".to_string(),
        ));
    }
    shared_cache::enforce_audio_cache_limit(cache_root, &file, shared_cache::MAX_AUDIO_CACHE_BYTES);
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_url_item_rejects_30s_vip_trial_even_when_url_present() {
        let item = json!({
            "id": 2119812072,
            "url": "http://m702.music.126.net/trial.mp3",
            "fee": 1,
            "payed": 0,
            "type": "mp3",
            "freeTrialInfo": { "start": 0, "end": 30 }
        });
        assert!(matches!(
            classify_url_item(&item),
            UrlResolveOutcome::VipTrialOrRequired { .. }
        ));
    }

    #[test]
    fn classify_url_item_accepts_full_playable_track() {
        let item = json!({
            "id": 1330348068,
            "url": "http://m801.music.126.net/full.flac",
            "fee": 8,
            "payed": 0,
            "type": "FLAC",
            "freeTrialInfo": null
        });
        assert_eq!(
            classify_url_item(&item),
            UrlResolveOutcome::Playable {
                url: "http://m801.music.126.net/full.flac".into(),
                ext: "flac".into(),
            }
        );
    }

    #[test]
    fn classify_url_item_distinguishes_vip_vs_copyright_when_url_missing() {
        let vip_missing = json!({ "id": 1, "url": null, "fee": 1, "payed": 0, "code": 404 });
        assert!(matches!(
            classify_url_item(&vip_missing),
            UrlResolveOutcome::VipTrialOrRequired { .. }
        ));

        let vip_code_110 = json!({ "id": 3, "url": null, "fee": 8, "payed": 0, "code": -110 });
        assert!(matches!(
            classify_url_item(&vip_code_110),
            UrlResolveOutcome::VipTrialOrRequired { .. }
        ));

        let no_copyright = json!({ "id": 2, "url": null, "fee": 0, "payed": 0, "code": 404 });
        assert!(matches!(
            classify_url_item(&no_copyright),
            UrlResolveOutcome::Unavailable { .. }
        ));
    }

    #[test]
    fn level_chain_falls_back_gracefully_to_standard() {
        assert_eq!(
            netease_level_chain("high"),
            &["hires", "lossless", "exhigh", "standard"]
        );
        assert_eq!(
            netease_level_chain("flac"),
            &["lossless", "exhigh", "standard"]
        );
        assert_eq!(netease_level_chain("320"), &["exhigh", "standard"]);
        assert_eq!(netease_level_chain("128"), &["standard"]);
    }

    #[test]
    fn preferred_netease_quality_is_independent_with_fallback() {
        let db = crate::database::Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        assert_eq!(preferred_netease_quality(&conn), "128");

        crate::database::repositories::settings_repo::set(&conn, "audio_quality", "320").unwrap();
        assert_eq!(preferred_netease_quality(&conn), "320");

        crate::database::repositories::settings_repo::set(&conn, "netease_audio_quality", "flac")
            .unwrap();
        assert_eq!(preferred_netease_quality(&conn), "flac");

        // 酷狗音质改动不影响已独立配置的网易云音质
        crate::database::repositories::settings_repo::set(&conn, "audio_quality", "128").unwrap();
        assert_eq!(preferred_netease_quality(&conn), "flac");
    }
}
