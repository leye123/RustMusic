//! 酷狗歌曲播放地址解析与音频缓存。
//!
//! 命名与字段对齐 kugou_api Dart 包的 `SongApi.url` / `SongApi.privUrl`：
//! - `url()`      → `SongUrl`（GET /v5/url，x-router: trackercdn.kugou.com）
//! - `privUrl()`  → 新版私有地址（POST /v6/priv_url，x-router: tracker.kugou.com）
//!
//! 取到的是带时效签名的 CDN 直链，不能直接交给本地文件解码器；因此这里
//! 负责把音频下载到本地缓存（`<app_data>/remote_audio`），再交给现有
//! 播放引擎当作普通本地文件播放（seek / 进度条 / 音量全部复用）。
//!
//! ⚠️ 直链有时效性，缓存按 hash 命名；同一首歌重复播放不再重复下载。

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;
use serde_json::{json, Value};

use super::community_auth::CommunityAuth;
use super::crypto;
use super::super::errors::{ProviderError, Result};
use crate::domain::playback::looks_like_vip;
use crate::domain::{BlockReason, PlaybackBlock};

pub(crate) const GATEWAY_HOST: &str = "https://gateway.kugou.com";
/// 标准音质优先（体积小、加载快），失败再尝试更高音质
const URL_ROUTER: &str = "trackercdn.kugou.com";
const PRIV_URL_ROUTER: &str = "tracker.kugou.com";
const DOWNLOAD_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/122.0 Safari/537.36";

/// 音频缓存文件的最小有效体积：小于它的文件一定是下载中断或错误页
const MIN_AUDIO_BYTES: u64 = 1024;
/// 单首曲目下载上限：防止异常地址（或被劫持的响应）把内存与磁盘撑爆
const MAX_AUDIO_BYTES: u64 = 200 * 1024 * 1024;
/// 音频缓存总容量上限：超出后按最近访问/修改时间从旧到新淘汰（2 GiB）
pub(crate) const MAX_AUDIO_CACHE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// 云端封面缓存总容量上限：超出后自动按修改时间淘汰最旧封面（512 MiB）
const MAX_COVER_CACHE_BYTES: u64 = 512 * 1024 * 1024;
/// `.part` 残留超过这个时间就视为死文件（正在下载的 `.part` 不会被误删）
const STALE_PART_SECS: u64 = 24 * 60 * 60;

/// 下载用的共享 HTTP 客户端：连接池与 TLS 会话可以复用。
///
/// 配置短连接超时 + 单块读取超时（防止死连接假死）+ 短空闲连接回收（避免 CDN 陈旧连接重置），
/// 同时保留足够的总下载窗口以完整下载 320k / FLAC / Hi-Res 大文件。
fn download_client() -> &'static reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(15))
            .pool_idle_timeout(Duration::from_secs(20))
            .tcp_keepalive(Duration::from_secs(15))
            .timeout(Duration::from_secs(180))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

/// 封面下载用的共享客户端（超时更短）
fn cover_client() -> &'static reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

/// 缓存文件是否是有效音频：体积够大，且开头不是 HTML / JSON 错误页。
///
/// 旧实现只判断 `len() == 0`：一个 1 字节、被截断或被错误页覆盖的文件会被永久
/// 当成有效缓存，这首歌再也播不出来、也不会重新下载。
fn audio_file_is_valid(path: &Path) -> bool {
    use std::io::Read;
    let Ok(mut f) = std::fs::File::open(path) else {
        return false;
    };
    let Ok(meta) = f.metadata() else {
        return false;
    };
    if meta.len() < MIN_AUDIO_BYTES {
        return false;
    }
    let mut buf = [0u8; 512];
    let n = match f.read(&mut buf) {
        Ok(n) => n,
        Err(_) => return false,
    };
    !looks_like_error_page(&buf[..n])
}

/// 缓存文件是否能真的解码出声音。
///
/// 浅校验（体积 + 开头）挡不住半截下载、以空白开头的错误页、以及当前解码器不支持的编码。
/// 这类文件如果留在缓存里，这首歌会**永久**「损坏」：每次开曲都失败、每次都被自动跳过，
/// 而且不会触发重新下载。命中缓存后真解一次，几十毫秒的成本换来自愈。
pub(crate) fn cached_audio_is_decodable(path: &Path) -> bool {
    crate::audio::decoder::StreamDecoder::open(path).is_ok()
}

/// 响应体开头是否是错误页（HTML / JSON），而不是音频数据
fn looks_like_error_page(head: &[u8]) -> bool {
    head.starts_with(b"<") || head.starts_with(b"<!DOCTYPE") || head.starts_with(b"{")
}

/// 命中缓存时刷新文件修改时间，使 `enforce_audio_cache_limit` 按真实最近播放（真 LRU）淘汰，
/// 避免高频常听的老缓存因最初下载时间早而被优先误删。
pub(crate) fn touch_cached_file(path: &Path) {
    if let Ok(f) = std::fs::OpenOptions::new().write(true).open(path) {
        let _ = f.set_modified(std::time::SystemTime::now());
    }
}

/// 取出某个 hash 已缓存的有效音频；顺带删除同名但无效的文件。
///
/// 返回 `None` 表示没有可用缓存，需要重新下载。扩展名由接口决定
/// （mp3 / flac / m4a…），所以按文件名主干匹配而不是拼死扩展名。
pub(crate) fn take_valid_cached_audio(cache_root: &Path, stem: &str) -> Option<PathBuf> {
    let entries = std::fs::read_dir(cache_root).ok()?;
    let mut hit: Option<PathBuf> = None;
    for entry in entries.flatten() {
        let p = entry.path();
        if !entry.metadata().map(|m| m.is_file()).unwrap_or(false) {
            continue;
        }
        if p.extension().and_then(|e| e.to_str()) == Some("part") {
            continue;
        }
        let same = p
            .file_stem()
            .and_then(|s| s.to_str())
            .map(|s| s.eq_ignore_ascii_case(stem))
            .unwrap_or(false);
        if !same {
            continue;
        }
        if audio_file_is_valid(&p) {
            if hit.is_none() {
                hit = Some(p);
            }
        } else {
            // 无效缓存必须删掉：否则它会一直被当成"已缓存"，这首歌永远播不出来
            let _ = std::fs::remove_file(&p);
        }
    }
    hit
}

/// 清理超出容量上限的音频缓存：按修改时间从旧到新删，直到总大小回到上限以内。
///
/// `keep` 是刚下载的文件，永远不删。Windows 上正在播放的文件句柄被占用，
/// `remove_file` 会失败并被跳过，因此不需要额外判断"是否正在使用"。
pub(crate) fn enforce_audio_cache_limit(cache_root: &Path, keep: &Path, max_bytes: u64) {
    let Ok(entries) = std::fs::read_dir(cache_root) else {
        return;
    };
    let now = std::time::SystemTime::now();
    let mut files: Vec<(PathBuf, u64, std::time::SystemTime)> = Vec::new();
    let mut total: u64 = 0;
    for entry in entries.flatten() {
        let p = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let modified = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
        if p.extension().and_then(|e| e.to_str()) == Some("part") {
            let age = now
                .duration_since(modified)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            if age > STALE_PART_SECS {
                let _ = std::fs::remove_file(&p);
            }
            continue;
        }
        total += meta.len();
        files.push((p, meta.len(), modified));
    }
    if total <= max_bytes {
        return;
    }
    files.sort_by_key(|(_, _, t)| *t);
    for (p, size, _) in files {
        if total <= max_bytes {
            break;
        }
        if p == keep {
            continue;
        }
        if std::fs::remove_file(&p).is_ok() {
            total = total.saturating_sub(size);
        }
    }
}

/// 播放地址信息（字段对齐 Dart SongUrl）
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SongUrl {
    pub url: Option<String>,
    pub backup_urls: Vec<String>,
    pub file_size: Option<i64>,
    pub ext_name: Option<String>,
    pub bit_rate: Option<i64>,
    pub time_length: Option<i64>,
    pub quality: Option<String>,
    /// 是否为试听片段（未购买/非会员时上游可能只给片段）
    pub free_part: bool,
    pub status: Option<i64>,
    pub priv_status: Option<i64>,
}

impl SongUrl {
    pub fn has_url(&self) -> bool {
        self.url.as_deref().map(|u| !u.is_empty()).unwrap_or(false)
    }

    /// 首选地址 + 备用地址（下载失败时逐个重试）
    pub fn candidates(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(u) = &self.url {
            if !u.is_empty() {
                out.push(u.clone());
            }
        }
        for u in &self.backup_urls {
            if !u.is_empty() && !out.contains(u) {
                out.push(u.clone());
            }
        }
        out
    }
}

/// hash 统一小写：酷狗的 `key` 校验要求与请求参数里的 hash **大小写完全一致**，
/// 混用大小写会直接返回 31833 illegal key（已实测）。
fn norm_hash(raw: &str) -> String {
    raw.trim().to_lowercase()
}

/// 把上游错误整理成可读信息（20028 是风控验证族，需要专门提示）
fn describe(json: &Value, fallback: &str) -> String {
    let code = json
        .get("error_code")
        .or_else(|| json.get("errcode"))
        .and_then(|v| v.as_i64());
    let msg = pick_str(json, &["error_msg", "error", "message", "msg"])
        .unwrap_or_else(|| fallback.to_string());
    match code {
        Some(20028) => format!(
            "{}（错误码 20028：酷狗风控要求二次验证，请稍后重试，或先在手机酷狗播放一次该歌曲）",
            msg
        ),
        Some(20010) => format!("{}（错误码 20010：参数结构不被接受）", msg),
        Some(c) => format!("{}（错误码 {}）", msg, c),
        None => msg,
    }
}

/// 把 ProviderError 归一成结构化原因
fn block_of(e: ProviderError) -> PlaybackBlock {
    match e {
        ProviderError::Playback(b) => b,
        ProviderError::Network(detail) => PlaybackBlock::network(detail),
        ProviderError::AuthRequired(detail) | ProviderError::Unauthorized(detail) => {
            PlaybackBlock::new(BlockReason::AuthRequired, detail)
        }
        other => PlaybackBlock::unknown(other.to_string()),
    }
}

/// HTTP 层失败分类：网关 502 / 429 实测是高频请求触发，应提示"稍后重试"，
/// 而不是告诉用户"版权缺失"。
fn classify_http(status: u16, body: &str) -> PlaybackBlock {
    let html_gateway = body.contains("Bad Gateway") || body.contains("<html");
    if status == 429 || status == 502 || status == 503 || html_gateway {
        PlaybackBlock::rate_limited(format!("HTTP {}", status))
    } else if (500..600).contains(&status) {
        PlaybackBlock::network(format!("服务端错误 HTTP {}", status))
    } else {
        PlaybackBlock::network(format!("HTTP {}", status))
    }
}

fn classify_non_json(body: &str) -> PlaybackBlock {
    if body.contains("Bad Gateway") || body.contains("<html") {
        // 网关返回 HTML：几乎都是频控/暂时不可用
        PlaybackBlock::rate_limited("网关返回非 JSON（HTTP 502）")
    } else {
        PlaybackBlock::unknown("播放地址响应不是有效 JSON")
    }
}

/// 没有 URL 时判断原因：
/// - 错误码 20028/20016 → 风控频控
/// - 错误码 30010/30020/20017/20018 → 登录态失效
/// - 文案里明确出现"会员/购买/付费/试听" → 会员权益
/// - 其余（含 status=0、无错误码）→ 平台未提供可播地址（版权/下架），与会员无关
fn classify_no_url(json: &Value, message: &str) -> PlaybackBlock {
    let code = json
        .get("error_code")
        .or_else(|| json.get("errcode"))
        .and_then(|v| v.as_i64());
    let free_part = json
        .get("free_part")
        .or_else(|| json.get("is_free_part"))
        .and_then(|v| v.as_i64())
        .unwrap_or(0)
        != 0;

    if matches!(code, Some(20028) | Some(20016)) {
        return PlaybackBlock::rate_limited(message.to_string());
    }
    if matches!(code, Some(30010) | Some(30020) | Some(20017) | Some(20018)) {
        return PlaybackBlock::new(BlockReason::AuthRequired, message.to_string());
    }
    if free_part || looks_like_vip(message) {
        return PlaybackBlock::vip(message.to_string());
    }
    PlaybackBlock::copyright(match code {
        Some(c) => format!("{}，错误码 {}", message, c),
        None => message.to_string(),
    })
}

/// 从 "url" 字段（字符串或字符串数组）收集地址
fn collect_urls(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::String(s)) if !s.is_empty() => vec![s.clone()],
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|x| x.as_str())
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect(),
        _ => Vec::new(),
    }
}

fn pick_i64(v: &Value, keys: &[&str]) -> Option<i64> {
    for k in keys {
        match v.get(*k) {
            Some(Value::Number(n)) => {
                if let Some(i) = n.as_i64() {
                    return Some(i);
                }
                if let Some(f) = n.as_f64() {
                    return Some(f as i64);
                }
            }
            Some(Value::String(s)) => {
                if let Ok(i) = s.trim().parse::<i64>() {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

fn pick_str(v: &Value, keys: &[&str]) -> Option<String> {
    for k in keys {
        if let Some(Value::String(s)) = v.get(*k) {
            if !s.is_empty() {
                return Some(s.clone());
            }
        }
    }
    None
}

/// 规整用户选择的云端音质档位（仅允许酷狗支持的四档，默认 128 标准音质）
pub fn normalize_audio_quality(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "320" | "hq" => "320",
        "flac" | "sq" => "flac",
        "high" | "hires" | "hi-res" => "high",
        _ => "128",
    }
}

/// 从目标音质向低音质依次回退的尝试顺序（确保高音质不可用时仍能正常播放）
pub fn quality_fallback_chain(preferred: &str) -> &'static [&'static str] {
    match normalize_audio_quality(preferred) {
        "high" => &["high", "flac", "320", "128"],
        "flac" => &["flac", "320", "128"],
        "320" => &["320", "128"],
        _ => &["128"],
    }
}

/// 按音质生成音频缓存文件主干名：128 保持旧命名兼容已有缓存，更高音质带后缀隔离，
/// 避免用户切到 320/FLAC 后仍命中旧的 128k 缓存文件。
pub fn cache_stem_for_quality(stem: &str, quality: &str) -> String {
    let q = normalize_audio_quality(quality);
    if q == "128" {
        stem.to_string()
    } else {
        format!("{}_{}", stem, q)
    }
}

/// 匹配 priv_url 返回条目所属音质档位（用于按用户偏好排序选取）
fn quality_rank(item_quality: Option<&str>, chain: &[&str]) -> usize {
    let Some(raw) = item_quality else {
        return chain.len();
    };
    let norm = raw.trim().to_ascii_lowercase();
    chain
        .iter()
        .position(|&q| q == norm || (q == "flac" && norm == "sq") || (q == "320" && norm == "hq"))
        .unwrap_or(chain.len())
}

impl CommunityAuth {
    /// 解析播放地址（默认标准 128 音质）
    pub async fn resolve_song_url(
        &self,
        hash: &str,
        album_id: i64,
        album_audio_id: i64,
        free_part: bool,
    ) -> Result<SongUrl> {
        self.resolve_song_url_with_quality(hash, album_id, album_audio_id, free_part, "128")
            .await
    }

    /// 按用户首选音质解析播放地址：优先目标音质，拿不到或无权限时自动逐档降级到 128
    pub async fn resolve_song_url_with_quality(
        &self,
        hash: &str,
        album_id: i64,
        album_audio_id: i64,
        free_part: bool,
        preferred_quality: &str,
    ) -> Result<SongUrl> {
        let hash = norm_hash(hash);
        let chain = quality_fallback_chain(preferred_quality);
        let mut blocks: Vec<PlaybackBlock> = Vec::new();

        // 1) 首选音质先走标准 /v5/url
        match self
            .fetch_url_v5(&hash, album_id, album_audio_id, free_part, chain[0])
            .await
        {
            Ok(song_url) if song_url.has_url() => return Ok(song_url),
            Ok(_) => blocks.push(PlaybackBlock::copyright("标准接口未返回可用地址")),
            Err(e) => {
                let b = block_of(e);
                let stop_early = matches!(b.reason, BlockReason::AuthRequired | BlockReason::RateLimited);
                blocks.push(b);
                if stop_early {
                    return Err(ProviderError::Playback(blocks.pop().unwrap()));
                }
            }
        }

        // 2) 新版 /v6/priv_url 一次返回多档音质，按用户偏好档位从高到低挑选首个非加密可播地址
        match self
            .fetch_priv_url_v6(&hash, album_audio_id, free_part, chain)
            .await
        {
            Ok(song_url) if song_url.has_url() => return Ok(song_url),
            Ok(_) => blocks.push(PlaybackBlock::copyright("新版接口未返回可用地址")),
            Err(e) => {
                let b = block_of(e);
                let stop_early = matches!(b.reason, BlockReason::AuthRequired | BlockReason::RateLimited);
                blocks.push(b);
                if stop_early {
                    return Err(ProviderError::Playback(blocks.pop().unwrap()));
                }
            }
        }

        // 3) 若用户选了高音质且前两路都未拿到，再用 /v5/url 依次降级尝试低档音质
        for &fallback_q in chain.iter().skip(1) {
            match self
                .fetch_url_v5(&hash, album_id, album_audio_id, free_part, fallback_q)
                .await
            {
                Ok(song_url) if song_url.has_url() => return Ok(song_url),
                Ok(_) => {}
                Err(e) => {
                    let b = block_of(e);
                    let stop_early = matches!(b.reason, BlockReason::AuthRequired | BlockReason::RateLimited);
                    blocks.push(b);
                    if stop_early {
                        break;
                    }
                }
            }
        }

        // 全部失败时取"最需要用户处理"的原因，避免把频控/会员问题误报成版权缺失
        let block = PlaybackBlock::dominant(&blocks).unwrap_or_else(|| {
            PlaybackBlock::unknown("两个地址接口均未返回可播地址")
        });
        Err(ProviderError::Playback(block))
    }

    /// 按 hash 解析歌曲 id（MixSongID / audio_id）。
    ///
    /// 用途：老版本同步的数据没有保存 album_audio_id，播放地址接口又必填该参数。
    /// 端点：POST http://kmr.service.kugou.com/v1/audio/audio（x-router: kmr.service.kugou.com）
    pub async fn resolve_audio_id(&self, hash: &str) -> Result<i64> {
        let hash = norm_hash(hash);
        let clienttime = now_ms();
        let (token, uid) = self.auth_pair().unwrap_or((String::new(), 0));
        let mut fields: Vec<(&str, Value)> = vec![
            ("appid", json!(crypto::STANDARD_APPID)),
            ("clienttime", json!(clienttime)),
            ("clientver", json!(crypto::STANDARD_CLIENTVER)),
            ("data", json!([{ "hash": hash, "audio_id": 0 }])),
            ("dfid", json!(self.dfid())),
            ("key", json!(crypto::sign_params_key(clienttime))),
            ("mid", json!(self.mid())),
        ];
        if !token.is_empty() {
            fields.push(("token", json!(token)));
            fields.push(("userid", json!(uid)));
        }
        let body = super::community_auth::ordered_json(&fields);
        let signed = self.build_signed_request(
            "http://kmr.service.kugou.com",
            "/v1/audio/audio",
            &body,
            &[],
            &[("Content-Type", "application/json".to_string())],
            Some("kmr.service.kugou.com"),
        );
        let mut req = self
            .http()
            .post(&signed.url)
            .header("Content-Type", "application/json")
            .body(body);
        for (k, v) in &signed.headers {
            req = req.header(k, v);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| ProviderError::Network(format!("查询歌曲信息失败: {}", e)))?;
        let text = resp
            .text()
            .await
            .map_err(|e| ProviderError::Parse(format!("读取歌曲信息失败: {}", e)))?;
        let json: Value = serde_json::from_str(&text)
            .map_err(|e| ProviderError::Parse(format!("歌曲信息响应解析失败: {}", e)))?;
        let item = json
            .get("data")
            .and_then(|d| d.get(0))
            .ok_or_else(|| ProviderError::Other("歌曲信息为空".into()))?;
        pick_i64(item, &["album_audio_id", "audio_id", "mixsongid"])
            .filter(|id| *id > 0)
            .ok_or_else(|| ProviderError::Other("未返回歌曲 id".into()))
    }

    /// 向酷狗歌词接口搜索最佳候选，返回 `(id, accesskey)`。
    /// `duration` 兼容秒和毫秒（小于 10_000 自动转为毫秒）。
    async fn search_lyric_candidate(
        &self,
        hash: &str,
        album_audio_id: i64,
        duration: u32,
        keyword: &str,
    ) -> Result<(String, String)> {
        let hash = norm_hash(hash);
        let dur_ms = if duration > 0 && duration < 10_000 {
            duration.saturating_mul(1000)
        } else {
            duration
        };
        let mut params: Vec<(&str, String)> = vec![
            ("duration", dur_ms.to_string()),
            ("keyword", keyword.to_string()),
            ("lrctxt", "1".to_string()),
            ("man", "yes".to_string()),
        ];
        if album_audio_id > 0 {
            params.push(("album_audio_id", album_audio_id.to_string()));
        }
        if !hash.is_empty() {
            params.push(("hash", hash));
        }
        let signed = self.build_signed_request(
            "https://lyrics.kugou.com",
            "/v1/search",
            "",
            &params,
            &[],
            None,
        );
        let mut req = self.http().get(&signed.url);
        for (k, v) in &signed.headers {
            req = req.header(k, v);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| ProviderError::Network(format!("搜索歌词失败: {}", e)))?;
        let text = resp
            .text()
            .await
            .map_err(|e| ProviderError::Parse(format!("读取歌词搜索结果失败: {}", e)))?;
        let json: Value = serde_json::from_str(&text)
            .map_err(|e| ProviderError::Parse(format!("歌词搜索结果解析失败: {}", e)))?;

        let cands = json
            .get("candidates")
            .and_then(|v| v.as_array())
            .ok_or_else(|| ProviderError::Other("未找到匹配歌词".into()))?;
        if cands.is_empty() {
            return Err(ProviderError::Other("未找到匹配歌词".into()));
        }
        // 优先选择带 KRC 逐字（krctype == 2 或 score 最高）的有效候选
        let cand = cands
            .iter()
            .max_by_key(|c| {
                let krctype = c.get("krctype").and_then(|v| v.as_i64()).unwrap_or(0);
                let score = c.get("score").and_then(|v| v.as_i64()).unwrap_or(0);
                let has_key = c
                    .get("accesskey")
                    .and_then(|v| v.as_str())
                    .map(|s| !s.is_empty())
                    .unwrap_or(false);
                (has_key as i64, (krctype == 2) as i64, score)
            })
            .ok_or_else(|| ProviderError::Other("未找到匹配歌词".into()))?;

        let id = cand
            .get("id")
            .and_then(|v| v.as_str().map(String::from).or_else(|| v.as_i64().map(|n| n.to_string())))
            .ok_or_else(|| ProviderError::Other("歌词候选缺少 id".into()))?;
        let accesskey = cand
            .get("accesskey")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        Ok((id, accesskey))
    }

    /// 获取酷狗 KRC 逐字与内嵌双语翻译歌词（自动解密为明文 UTF-8 KRC）。
    pub async fn fetch_krc_lyrics(
        &self,
        hash: &str,
        album_audio_id: i64,
        duration: u32,
        keyword: &str,
    ) -> Result<String> {
        use base64::Engine;
        let (id, accesskey) = self
            .search_lyric_candidate(hash, album_audio_id, duration, keyword)
            .await?;
        let dl_url = format!(
            "https://lyrics.kugou.com/download?ver=1&client=android&id={}&accesskey={}&fmt=krc&charset=utf8",
            urlencode(&id),
            urlencode(&accesskey)
        );
        let dl = self
            .http()
            .get(&dl_url)
            .header("User-Agent", DOWNLOAD_UA)
            .send()
            .await
            .map_err(|e| ProviderError::Network(format!("下载 KRC 歌词失败: {}", e)))?;
        let dl_text = dl
            .text()
            .await
            .map_err(|e| ProviderError::Parse(format!("读取 KRC 歌词失败: {}", e)))?;
        let dl_json: Value = serde_json::from_str(&dl_text)
            .map_err(|e| ProviderError::Parse(format!("KRC 歌词响应解析失败: {}", e)))?;
        let encoded = dl_json
            .get("content")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| ProviderError::Other("KRC 歌词内容为空".into()))?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded.trim())
            .map_err(|e| ProviderError::Parse(format!("KRC Base64 解码失败: {}", e)))?;
        crate::lyrics::krc::decrypt_krc_bytes(&bytes)
            .map_err(|e| ProviderError::Parse(e.to_string()))
    }

    /// 按歌名/歌手/时长直接从酷狗搜索并下载 KRC 逐字双语歌词（供本地歌曲平台优先匹配）
    pub async fn search_krc_by_keyword(
        &self,
        title: &str,
        artist: &str,
        duration_secs: u32,
    ) -> Result<String> {
        let keyword = if artist.trim().is_empty() {
            title.trim().to_string()
        } else {
            format!("{} - {}", artist.trim(), title.trim())
        };
        if keyword.is_empty() {
            return Err(ProviderError::Other("缺少搜索关键词".into()));
        }
        self.fetch_krc_lyrics("", 0, duration_secs, &keyword).await
    }

    /// 获取云端歌词（LRC 文本）。
    ///
    /// 1. `GET https://lyrics.kugou.com/v1/search`（hash + keyword + duration）→ candidates
    /// 2. `GET https://lyrics.kugou.com/download`（fmt=lrc）→ base64 的 LRC
    ///
    /// 任一环节失败都返回 Err，由调用方决定是否显示空歌词。
    pub async fn fetch_lyrics(
        &self,
        hash: &str,
        album_audio_id: i64,
        duration: u32,
        keyword: &str,
    ) -> Result<String> {
        use base64::Engine;
        let (id, accesskey) = self
            .search_lyric_candidate(hash, album_audio_id, duration, keyword)
            .await?;

        let dl_url = format!(
            "https://lyrics.kugou.com/download?ver=1&client=android&id={}&accesskey={}&fmt=lrc&charset=utf8",
            urlencode(&id),
            urlencode(&accesskey)
        );
        let dl = self
            .http()
            .get(&dl_url)
            .header("User-Agent", DOWNLOAD_UA)
            .send()
            .await
            .map_err(|e| ProviderError::Network(format!("下载歌词失败: {}", e)))?;
        let dl_text = dl
            .text()
            .await
            .map_err(|e| ProviderError::Parse(format!("读取歌词失败: {}", e)))?;
        let dl_json: Value = serde_json::from_str(&dl_text)
            .map_err(|e| ProviderError::Parse(format!("歌词响应解析失败: {}", e)))?;
        let encoded = dl_json
            .get("content")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ProviderError::Other("歌词内容为空".into()))?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(|e| ProviderError::Parse(format!("歌词解码失败: {}", e)))?;
        String::from_utf8(bytes).map_err(|e| ProviderError::Parse(format!("歌词不是有效文本: {}", e)))
    }

    /// GET /v5/url（对齐 SongApi.url）
    async fn fetch_url_v5(
        &self,
        hash: &str,
        album_id: i64,
        album_audio_id: i64,
        free_part: bool,
        quality: &str,
    ) -> Result<SongUrl> {
        let hash = norm_hash(hash);
        let quality = normalize_audio_quality(quality);
        let uid = self.auth_pair().map(|(_, id)| id).unwrap_or(0);
        // key 必须用与请求参数完全相同的 hash（含大小写）
        let key = crypto::sign_key(&hash, &self.mid(), uid, crypto::STANDARD_APPID);
        let params: Vec<(&str, String)> = vec![
            ("album_id", album_id.to_string()),
            ("area_code", "1".into()),
            ("hash", hash.clone()),
            ("ssa_flag", "is_fromtrack".into()),
            ("version", "11430".into()),
            ("page_id", "151369488".into()),
            ("quality", quality.into()),
            ("album_audio_id", album_audio_id.to_string()),
            ("behavior", "play".into()),
            ("pid", "2".into()),
            ("cmd", "26".into()),
            ("pidversion", "3001".into()),
            ("IsFreePart", if free_part { "1".into() } else { "0".into() }),
            ("ppage_id", "463467626,350369493,788954147".into()),
            ("cdnBackup", "1".into()),
            ("module", "".into()),
            ("clientver", "11430".into()),
            ("key", key),
        ];
        let signed = self.build_signed_request(
            GATEWAY_HOST,
            "/v5/url",
            "",
            &params,
            &[],
            Some(URL_ROUTER),
        );
        let mut req = self.http().get(&signed.url);
        for (k, v) in &signed.headers {
            req = req.header(k, v);
        }
        let resp = req.send().await.map_err(|e| {
            ProviderError::Playback(PlaybackBlock::network(format!("获取播放地址失败: {}", e)))
        })?;
        let http_status = resp.status().as_u16();
        let text = resp.text().await.map_err(|e| {
            ProviderError::Playback(PlaybackBlock::network(format!("读取播放地址响应失败: {}", e)))
        })?;
        if !(200..300).contains(&http_status) {
            return Err(ProviderError::Playback(classify_http(http_status, &text)));
        }
        let json: Value = serde_json::from_str(&text)
            .map_err(|_| ProviderError::Playback(classify_non_json(&text)))?;

        let status = json.get("status").and_then(|v| v.as_i64());
        let mut urls = collect_urls(json.get("url"));
        let mut backup = collect_urls(
            json.get("backupUrl")
                .or_else(|| json.get("backup_url"))
                .or_else(|| json.get("backup_urls")),
        );
        // 兼容 { data: { url } } 与 { data: [ { url } ] } 两种结构
        match json.get("data") {
            Some(Value::Array(items)) => {
                for item in items {
                    urls.extend(collect_urls(item.get("url")));
                    backup.extend(collect_urls(
                        item.get("backup_url").or_else(|| item.get("backup_urls")),
                    ));
                }
            }
            Some(d) => {
                urls.extend(collect_urls(d.get("url")));
                backup.extend(collect_urls(
                    d.get("backupUrl")
                        .or_else(|| d.get("backup_url"))
                        .or_else(|| d.get("backup_urls")),
                ));
            }
            None => {}
        }

        if urls.is_empty() {
            let msg = describe(
                &json,
                if status == Some(0) {
                    "接口返回无可用地址"
                } else {
                    "未返回播放地址"
                },
            );
            return Err(ProviderError::Playback(classify_no_url(&json, &msg)));
        }

        // 元数据可能在顶层，也可能在 data 对象里
        let meta = json
            .get("data")
            .filter(|d| d.is_object())
            .unwrap_or(&json);
        let meta_i64 = |keys: &[&str]| {
            pick_i64(meta, keys).or_else(|| pick_i64(&json, keys))
        };
        let meta_str = |keys: &[&str]| {
            pick_str(meta, keys).or_else(|| pick_str(&json, keys))
        };

        Ok(SongUrl {
            url: urls.first().cloned(),
            backup_urls: {
                let mut b = urls.into_iter().skip(1).collect::<Vec<_>>();
                b.append(&mut backup);
                b
            },
            file_size: meta_i64(&["fileSize", "file_size"]),
            ext_name: meta_str(&["extName", "ext_name"]),
            bit_rate: meta_i64(&["bitRate", "bit_rate", "bitrate"]),
            time_length: meta_i64(&["timeLength", "time_length", "timelength"]),
            quality: meta_str(&["quality"]).or_else(|| Some(quality.into())),
            free_part,
            status,
            priv_status: meta_i64(&["priv_status", "privStatus"]),
        })
    }

    /// POST /v6/priv_url（对齐 SongApi.privUrl，新版私有地址）
    async fn fetch_priv_url_v6(
        &self,
        hash: &str,
        album_audio_id: i64,
        free_part: bool,
        quality_chain: &[&str],
    ) -> Result<SongUrl> {
        let hash = norm_hash(hash);
        let (token, uid) = self.auth_pair().unwrap_or((String::new(), 0));
        let mid = self.mid();
        let tracker_key = crypto::sign_key_priv(&hash, &mid, uid, crypto::STANDARD_APPID);
        let clienttime_ms = now_ms();

        let body = super::community_auth::ordered_json(&[
            ("area_code", json!("1")),
            ("behavior", json!("play")),
            (
                "qualities",
                json!(quality_chain),
            ),
            (
                "resource",
                json!({
                    "album_audio_id": album_audio_id.to_string(),
                    "collect_list_id": "3",
                    "collect_time": clienttime_ms,
                    "hash": hash,
                    "id": 0,
                    "page_id": 1,
                    "type": "audio"
                }),
            ),
            ("token", json!(token)),
            (
                "tracker_param",
                json!({
                    "all_m": 1,
                    "auth": "",
                    "is_free_part": if free_part { 1 } else { 0 },
                    "key": tracker_key,
                    "module_id": 0,
                    "need_climax": 1,
                    "need_xcdn": 1,
                    "open_time": "",
                    "pid": "411",
                    "pidversion": "3001",
                    "priv_vip_type": "6",
                    "viptoken": ""
                }),
            ),
            ("userid", json!(uid.to_string())),
            ("vip", json!(0)),
        ]);

        let signed = self.build_signed_request(
            GATEWAY_HOST,
            "/v6/priv_url",
            &body,
            &[("plat", "1".to_string())],
            &[],
            Some(PRIV_URL_ROUTER),
        );
        let mut req = self
            .http()
            .post(&signed.url)
            .header("Content-Type", "application/json")
            .body(body);
        for (k, v) in &signed.headers {
            req = req.header(k, v);
        }
        let resp = req.send().await.map_err(|e| {
            ProviderError::Playback(PlaybackBlock::network(format!("获取私有播放地址失败: {}", e)))
        })?;
        let http_status = resp.status().as_u16();
        let text = resp.text().await.map_err(|e| {
            ProviderError::Playback(PlaybackBlock::network(format!("读取私有播放地址响应失败: {}", e)))
        })?;
        if !(200..300).contains(&http_status) {
            return Err(ProviderError::Playback(classify_http(http_status, &text)));
        }
        let json: Value = serde_json::from_str(&text)
            .map_err(|_| ProviderError::Playback(classify_non_json(&text)))?;

        let data = json.get("data").unwrap_or(&json);
        // data 既可能是数组（多音质条目），也可能是单个对象
        let items: Vec<&Value> = match data {
            Value::Array(arr) => arr.iter().collect(),
            Value::Object(_) => vec![data],
            _ => Vec::new(),
        };
        // 加密容器候选：接口只给 .mgg 时单独归类，不要伪装成"版权缺失"
        let mut encrypted: Option<(String, &Value)> = None;
        let mut best: Option<(usize, SongUrl)> = None;
        for item in items {
            let mut urls = collect_urls(item.get("url"));
            if urls.is_empty() {
                urls = collect_urls(item.get("play_url"));
            }
            // 新版接口把真实地址放在 info.en_tracker_url（mnemonic/加密 ogg，.mgg）
            let info = item.get("info");
            if urls.is_empty() {
                if let Some(info) = info {
                    urls = collect_urls(
                        info.get("en_tracker_url").or_else(|| info.get("tracker_url")),
                    );
                }
            }
            if urls.is_empty() {
                continue;
            }
            // 优先非 .mgg 的地址（mgg 是酷狗加密容器，本地解码器无法识别）
            let playable: Vec<String> = urls
                .iter()
                .filter(|u| !u.to_lowercase().contains(".mgg"))
                .cloned()
                .collect();
            if playable.is_empty() {
                if encrypted.is_none() {
                    encrypted = Some((urls[0].clone(), item));
                }
                continue;
            }
            let mut urls = playable;
            let q = pick_str(item, &["quality", "quality_name"]);
            let rank = quality_rank(q.as_deref(), quality_chain);
            let candidate = SongUrl {
                url: urls.first().cloned(),
                backup_urls: {
                    let mut b = urls.drain(1..).collect::<Vec<_>>();
                    b.extend(collect_urls(
                        item.get("backup_url").or_else(|| item.get("backup_urls")),
                    ));
                    b
                },
                file_size: info
                    .and_then(|i| pick_i64(i, &["filesize", "file_size"]))
                    .or_else(|| pick_i64(item, &["file_size", "fileSize", "size"])),
                ext_name: info
                    .and_then(|i| pick_str(i, &["extname", "ext_name"]))
                    .or_else(|| pick_str(item, &["ext_name", "extName"])),
                bit_rate: info
                    .and_then(|i| pick_i64(i, &["bitrate", "bit_rate"]))
                    .or_else(|| pick_i64(item, &["bitrate", "bit_rate", "bitRate"])),
                time_length: info
                    .and_then(|i| pick_i64(i, &["duration", "time_length"]))
                    .or_else(|| pick_i64(item, &["time_length", "timeLength"])),
                quality: q,
                free_part,
                status: pick_i64(item, &["status"]),
                priv_status: pick_i64(item, &["priv_status", "privStatus"]),
            };
            if best.as_ref().map(|(r, _)| rank < *r).unwrap_or(true) {
                best = Some((rank, candidate));
                if rank == 0 {
                    break;
                }
            }
        }
        if let Some((_, song_url)) = best {
            return Ok(song_url);
        }

        if encrypted.is_some() {
            // 通常意味着曲目需要会员/付费，接口只下发加密容器
            return Err(ProviderError::Playback(PlaybackBlock::new(
                BlockReason::UnsupportedFormat,
                "接口仅返回 .mgg 加密容器（常见于会员/付费曲目）",
            )));
        }

        let msg = describe(&json, "私有地址接口未返回 url");
        Err(ProviderError::Playback(classify_no_url(&json, &msg)))
    }
}

/// 当前毫秒时间戳（酷狗 tracker 参数需要）
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 缓存文件名只保留安全字符（hash 通常是十六进制，这里做防御性过滤）
pub fn sanitize_cache_name(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    if cleaned.is_empty() {
        "remote".to_string()
    } else {
        cleaned
    }
}

/// 同步版：确保某首云端歌曲已解析并缓存到本地，返回可直接解码的文件路径。
///
/// 供音频引擎的解析回调使用（引擎线程里通过 block_on 调用异步解析/下载）。
pub fn ensure_cached_audio(
    auth: &CommunityAuth,
    db: &crate::database::Db,
    cache_root: &Path,
    remote_id: &str,
) -> Result<PathBuf> {
    tauri::async_runtime::block_on(ensure_cached_audio_async(auth, db, cache_root, remote_id))
}

/// 异步版：命令层直接 await，避免在 tokio 运行时里嵌套 block_on
pub async fn ensure_cached_audio_async(
    auth: &CommunityAuth,
    db: &crate::database::Db,
    cache_root: &Path,
    remote_id: &str,
) -> Result<PathBuf> {
    ensure_cached_audio_with_quality_async(auth, db, cache_root, remote_id, None).await
}

/// 支持显式指定目标音质档位（例如导出 MP3 时可指定 `"320"`，复用/下载原生 320k/128k MP3）
pub async fn ensure_cached_audio_with_quality_async(
    auth: &CommunityAuth,
    db: &crate::database::Db,
    cache_root: &Path,
    remote_id: &str,
    quality_override: Option<&str>,
) -> Result<PathBuf> {
    let hash = norm_hash(remote_id);
    let base_stem = sanitize_cache_name(&hash);
    let (album_audio_id, preferred_quality) = {
        let conn = db
            .conn
            .lock()
            .map_err(|e| ProviderError::Other(e.to_string()))?;
        let quality = match quality_override {
            Some(q) => normalize_audio_quality(q).to_string(),
            None => crate::database::repositories::settings_repo::get_or(&conn, "audio_quality", "128")
                .unwrap_or_else(|_| "128".to_string()),
        };
        // 老数据可能存的是原始大小写，两个都查一下
        let found = crate::database::repositories::sync_repo::find_remote_track(&conn, "kugou", remote_id)
            .ok()
            .flatten()
            .or_else(|| {
                crate::database::repositories::sync_repo::find_remote_track(&conn, "kugou", &hash)
                    .ok()
                    .flatten()
            });
        (found.and_then(|t| t.album_audio_id).unwrap_or(0), quality)
    };
    let stem = cache_stem_for_quality(&base_stem, &preferred_quality);
    // 先查本地缓存（按目标音质隔离）：命中就不发任何网络请求。
    if let Some(hit) = take_valid_cached_audio(cache_root, &stem) {
        if cached_audio_is_decodable(&hit) {
            touch_cached_file(&hit);
            return Ok(hit);
        }
        eprintln!(
            "[cache] 缓存文件无法解码，删除后重新下载：{}",
            hit.display()
        );
        let _ = std::fs::remove_file(&hit);
    }

    let mut id = album_audio_id;
    if id <= 0 {
        id = auth.resolve_audio_id(&hash).await?;
    }
    let song_url = auth
        .resolve_song_url_with_quality(&hash, 0, id, false, &preferred_quality)
        .await?;
    let url = song_url
        .candidates()
        .into_iter()
        .next()
        .ok_or_else(|| ProviderError::Other("未返回可用的播放地址".into()))?;
    let ext = song_url
        .ext_name
        .clone()
        .filter(|e| !e.is_empty())
        .unwrap_or_else(|| "mp3".to_string());

    let file = cache_root.join(format!("{}.{}", stem, ext));
    download_audio(&url, &file).await?;
    // 下载成功不等于能播：服务端偶尔会用 200 返回一段不可解码的内容。
    // 这里真解一次，坏文件直接丢弃并报错，避免把坏缓存留给下一次开曲。
    if !cached_audio_is_decodable(&file) {
        let _ = std::fs::remove_file(&file);
        return Err(ProviderError::Other(
            "下载到的音频无法解码，已丢弃".to_string(),
        ));
    }
    // 下载成功后做一次容量淘汰，避免缓存目录只增不减
    enforce_audio_cache_limit(cache_root, &file, MAX_AUDIO_CACHE_BYTES);
    Ok(file)
}

/// 极简 URL 编码（accesskey/id 只包含安全字符，这里做防御）
fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

/// 云端歌曲封面缓存：按 URL 哈希落盘，避免每次播放都重新下载
pub async fn cached_cover(cache_root: &Path, url: &str) -> Result<PathBuf> {
    let file = cover_cache_path(cache_root, url);
    if std::fs::metadata(&file).map(|m| m.len() > 0).unwrap_or(false) {
        return Ok(file);
    }
    download_cover(url, &file).await?;
    Ok(file)
}

/// 封面缓存文件路径（同一 URL 只缓存一份；用于"是否已缓存"的判断）
pub fn cover_cache_path(cache_root: &Path, url: &str) -> PathBuf {
    cache_root.join(format!("{}.jpg", crypto::md5_hex(url)))
}

/// 下载封面到指定文件（先写 .part 再改名，避免半截文件被当成有效缓存）
pub async fn download_cover(url: &str, file: &Path) -> Result<()> {
    if let Some(parent) = file.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| ProviderError::Other(format!("创建封面缓存目录失败: {}", e)))?;
    }
    // 兼容历史已入库的无 param 网易云原图链接：下载时按 400x400 裁切，
    // 但仍落盘在原 url 对应的 md5 路径下，不破坏缓存键查找。
    let fetch_url = crate::providers::netease::cloud::append_netease_cover_param(url, 400);
    let resp = cover_client()
        .get(&fetch_url)
        .header("User-Agent", DOWNLOAD_UA)
        .send()
        .await
        .map_err(|e| ProviderError::Network(format!("下载封面失败: {}", e)))?;
    if !resp.status().is_success() {
        return Err(ProviderError::Network(format!(
            "下载封面失败：HTTP {}",
            resp.status()
        )));
    }
    // CDN 出错时可能返回 HTML/JSON，别把错误页当图片缓存下来
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    if !content_type.is_empty() && !content_type.to_ascii_lowercase().starts_with("image") {
        return Err(ProviderError::Other(format!(
            "封面地址返回的不是图片（{}）",
            content_type
        )));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| ProviderError::Network(format!("读取封面数据失败: {}", e)))?;
    if bytes.len() < 256 {
        return Err(ProviderError::Other("封面数据为空".into()));
    }
    use std::sync::atomic::{AtomicU64, Ordering};
    static COVER_SEQ: AtomicU64 = AtomicU64::new(1);

    let seq = COVER_SEQ.fetch_add(1, Ordering::Relaxed);
    let stem = file.file_stem().and_then(|s| s.to_str()).unwrap_or("cover");
    let part = file.with_file_name(format!("{}.{}.part", stem, seq));
    tokio::fs::write(&part, &bytes)
        .await
        .map_err(|e| ProviderError::Other(format!("写入封面缓存失败: {}", e)))?;
    if let Err(e) = tokio::fs::rename(&part, file).await {
        let _ = tokio::fs::remove_file(&part).await;
        if !std::fs::metadata(file).map(|m| m.len() > 0).unwrap_or(false) {
            return Err(ProviderError::Other(format!("保存封面缓存失败: {}", e)));
        }
    }
    // 每新下载 32 张封面触发一次容量巡检，避免封面目录无限膨胀且保持日常零开销
    if seq % 32 == 0 {
        if let Some(parent) = file.parent() {
            enforce_audio_cache_limit(parent, file, MAX_COVER_CACHE_BYTES);
        }
    }
    Ok(())
}

/// 远程音频缓存目录
pub fn audio_cache_dir(app_data_dir: &Path) -> PathBuf {
    let dir = app_data_dir.join("remote_audio");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// 下载音频到本地缓存（唯一 `.part` 临时文件 + 原子改名 + 瞬时网络异常自动重试一次）。
///
/// 流式写入磁盘，强制单文件体积上限；使用唯一临时文件名彻底避免并发预取与播放
/// 同时下载同一曲目时在 Windows 上触发文件占用冲突。
pub async fn download_audio(url: &str, dest: &Path) -> Result<()> {
    let mut last_err: Option<ProviderError> = None;
    for attempt in 0..2 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        match download_audio_once(url, dest).await {
            Ok(()) => return Ok(()),
            Err(ProviderError::Network(msg)) => {
                eprintln!("[audio-dl] 第 {} 次下载网络异常: {}", attempt + 1, msg);
                last_err = Some(ProviderError::Network(msg));
            }
            Err(other) => return Err(other),
        }
    }
    Err(last_err.unwrap_or_else(|| ProviderError::Network("下载音频失败".into())))
}

async fn download_audio_once(url: &str, dest: &Path) -> Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static PART_SEQ: AtomicU64 = AtomicU64::new(1);

    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| ProviderError::Other(format!("创建音频缓存目录失败: {}", e)))?;
    }
    let mut resp = download_client()
        .get(url)
        .header("User-Agent", DOWNLOAD_UA)
        .header("Accept", "*/*")
        .send()
        .await
        .map_err(|e| ProviderError::Network(format!("下载音频失败: {}", e)))?;
    if !resp.status().is_success() {
        return Err(ProviderError::Network(format!(
            "下载音频失败：HTTP {}",
            resp.status()
        )));
    }
    if let Some(len) = resp.content_length() {
        if len > MAX_AUDIO_BYTES {
            return Err(ProviderError::Other(format!(
                "音频体积 {} MB 超过单曲上限 {} MB",
                len / 1024 / 1024,
                MAX_AUDIO_BYTES / 1024 / 1024
            )));
        }
    }

    let seq = PART_SEQ.fetch_add(1, Ordering::Relaxed);
    let stem = dest
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("audio");
    let tmp = dest.with_file_name(format!("{}.{}.part", stem, seq));
    let mut file = tokio::fs::File::create(&tmp)
        .await
        .map_err(|e| ProviderError::Other(format!("写入音频缓存失败: {}", e)))?;
    let mut total: u64 = 0;
    let mut head: Vec<u8> = Vec::with_capacity(512);
    while let Some(chunk) = match resp.chunk().await {
        Ok(c) => c,
        Err(e) => {
            drop(file);
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(ProviderError::Network(format!("读取音频数据失败: {}", e)));
        }
    } {
        total += chunk.len() as u64;
        if total > MAX_AUDIO_BYTES {
            drop(file);
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(ProviderError::Other(format!(
                "音频体积超过单曲上限 {} MB，已中止下载",
                MAX_AUDIO_BYTES / 1024 / 1024
            )));
        }
        if head.len() < 512 {
            let take = (512 - head.len()).min(chunk.len());
            head.extend_from_slice(&chunk[..take]);
        }
        if let Err(e) = tokio::io::AsyncWriteExt::write_all(&mut file, &chunk).await {
            drop(file);
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(ProviderError::Other(format!("写入音频缓存失败: {}", e)));
        }
    }
    tokio::io::AsyncWriteExt::flush(&mut file)
        .await
        .map_err(|e| ProviderError::Other(format!("写入音频缓存失败: {}", e)))?;
    drop(file);

    // 空文件或 HTML / JSON 错误页都不是有效音频：删掉 .part，避免残留被当成缓存
    if total < MIN_AUDIO_BYTES {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(ProviderError::Other("下载到的音频数据为空或过小".into()));
    }
    if looks_like_error_page(&head) {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(ProviderError::Other("下载到的内容不是音频（可能是版权提示页）".into()));
    }

    if let Err(e) = tokio::fs::rename(&tmp, dest).await {
        // 若另一条并发任务已经成功写入有效缓存文件，直接复用并清理自己的临时文件
        if audio_file_is_valid(dest) {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Ok(());
        }
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(ProviderError::Other(format!("保存音频缓存失败: {}", e)));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quality_normalization_and_fallback_chain() {
        assert_eq!(normalize_audio_quality("128"), "128");
        assert_eq!(normalize_audio_quality("320"), "320");
        assert_eq!(normalize_audio_quality("FLAC"), "flac");
        assert_eq!(normalize_audio_quality("high"), "high");
        assert_eq!(normalize_audio_quality("unknown"), "128");

        assert_eq!(quality_fallback_chain("high"), &["high", "flac", "320", "128"]);
        assert_eq!(quality_fallback_chain("flac"), &["flac", "320", "128"]);
        assert_eq!(quality_fallback_chain("320"), &["320", "128"]);
        assert_eq!(quality_fallback_chain("128"), &["128"]);

        assert_eq!(cache_stem_for_quality("abc", "128"), "abc");
        assert_eq!(cache_stem_for_quality("abc", "320"), "abc_320");
        assert_eq!(cache_stem_for_quality("abc", "flac"), "abc_flac");
    }

    #[test]
    fn collect_urls_handles_string_and_array() {
        assert_eq!(collect_urls(Some(&json!("http://a"))), vec!["http://a".to_string()]);
        assert_eq!(
            collect_urls(Some(&json!(["http://a", "", "http://b"]))),
            vec!["http://a".to_string(), "http://b".to_string()]
        );
        assert!(collect_urls(Some(&json!(null))).is_empty());
    }

    #[test]
    fn song_url_candidates_dedupes() {
        let s = SongUrl {
            url: Some("http://a".into()),
            backup_urls: vec!["http://b".into(), "http://a".into()],
            ..Default::default()
        };
        assert_eq!(s.candidates(), vec!["http://a".to_string(), "http://b".to_string()]);
        assert!(s.has_url());
    }

    #[test]
    fn norm_hash_lowercases_and_trims() {
        assert_eq!(norm_hash("  C7B1D05DE4585E4E4B76832B7DA8D3E3 "), "c7b1d05de4585e4e4b76832b7da8d3e3");
        // key 必须基于规范化后的 hash，混用大小写会 31833 illegal key
        let a = crypto::sign_key(&norm_hash("ABCDEF"), "1", 0, 1005);
        let b = crypto::sign_key("abcdef", "1", 0, 1005);
        assert_eq!(a, b);
    }

    #[test]
    fn sign_key_is_md5_of_hash_salt_appid_mid_userid() {
        let got = crypto::sign_key("abc", "12345", 42, 1005);
        let expect = crypto::md5_hex(&format!(
            "abc{}10051234542",
            crypto::SONG_URL_SIGN_SALT
        ));
        assert_eq!(got, expect);
    }

    #[test]
    fn audio_file_is_valid_rejects_empty_truncated_and_error_pages() {
        // 回归：旧实现只判断 len() == 0，1 字节 / 被截断 / 错误页都会被永久当成有效缓存，
        // 这首歌再也播不出来、也不会重新下载。
        let dir = std::env::temp_dir().join("rm_audio_valid_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let empty = dir.join("empty.mp3");
        std::fs::write(&empty, b"").unwrap();
        assert!(!audio_file_is_valid(&empty), "空文件必须判为无效");

        let tiny = dir.join("tiny.mp3");
        std::fs::write(&tiny, vec![0u8; 512]).unwrap();
        assert!(!audio_file_is_valid(&tiny), "小于最小体积的文件必须判为无效");

        let html = dir.join("html.mp3");
        std::fs::write(&html, format!("<!DOCTYPE html>{}", "x".repeat(2048))).unwrap();
        assert!(!audio_file_is_valid(&html), "HTML 错误页必须判为无效");

        let json = dir.join("json.mp3");
        std::fs::write(&json, format!("{{\"err\":1}}{}", "x".repeat(2048))).unwrap();
        assert!(!audio_file_is_valid(&json), "JSON 错误页必须判为无效");

        let ok = dir.join("ok.mp3");
        std::fs::write(&ok, vec![0xFFu8; 4096]).unwrap();
        assert!(audio_file_is_valid(&ok), "正常体积的二进制内容应判为有效");

        assert!(!audio_file_is_valid(&dir.join("missing.mp3")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn take_valid_cached_audio_removes_broken_files_and_ignores_part() {
        let dir = std::env::temp_dir().join("rm_audio_take_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // 只有损坏文件：必须返回 None 并把它删掉
        let bad = dir.join("abc123.mp3");
        std::fs::write(&bad, b"tiny").unwrap();
        assert!(take_valid_cached_audio(&dir, "abc123").is_none());
        assert!(!bad.exists(), "无效缓存必须删除，否则会一直播不出来");

        // 有效文件：命中（扩展名由接口决定，按主干匹配；hash 大小写不敏感）
        let good = dir.join("abc123.flac");
        std::fs::write(&good, vec![0xFFu8; 4096]).unwrap();
        let hit = take_valid_cached_audio(&dir, "ABC123").expect("应命中有效缓存");
        assert_eq!(hit, good);

        // .part 是下载中的临时文件，不能当成缓存命中
        let part = dir.join("zzz.part");
        std::fs::write(&part, vec![0xFFu8; 4096]).unwrap();
        assert!(take_valid_cached_audio(&dir, "zzz").is_none());
        assert!(part.exists(), ".part 不应被当成缓存删除");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn enforce_audio_cache_limit_evicts_oldest_and_keeps_current() {
        let dir = std::env::temp_dir().join("rm_audio_limit_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let base = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        let mut paths = Vec::new();
        for (n, name) in ["a.mp3", "b.mp3", "c.mp3", "d.mp3"].iter().enumerate() {
            let p = dir.join(name);
            std::fs::write(&p, vec![0u8; 1000]).unwrap();
            let f = std::fs::File::options().write(true).open(&p).unwrap();
            f.set_modified(base + Duration::from_secs(n as u64 * 60)).unwrap();
            paths.push(p);
        }

        // 总 4000、上限 2500：删掉最旧的 a、b，保留 keep（d）与较新的 c
        enforce_audio_cache_limit(&dir, &paths[3], 2500);
        assert!(!paths[0].exists(), "最旧的文件应被淘汰");
        assert!(!paths[1].exists(), "次旧的文件应被淘汰");
        assert!(paths[2].exists(), "较新的文件应保留");
        assert!(paths[3].exists(), "keep 指定的文件必须保留");

        // 残留超过 24 小时的 .part 会被清理
        let part = dir.join("stale.part");
        std::fs::write(&part, vec![0u8; 10]).unwrap();
        let f = std::fs::File::options().write(true).open(&part).unwrap();
        f.set_modified(base - Duration::from_secs(48 * 3600)).unwrap();
        enforce_audio_cache_limit(&dir, &paths[3], 2500);
        assert!(!part.exists(), "超过 24 小时的 .part 残留应被清理");

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod block_classify_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn gateway_errors_are_rate_limited_not_copyright() {
        assert_eq!(
            classify_http(502, "<html>502 Bad Gateway</html>").reason,
            BlockReason::RateLimited
        );
        assert_eq!(classify_http(429, "too many").reason, BlockReason::RateLimited);
        assert_eq!(classify_http(500, "boom").reason, BlockReason::Network);
        assert_eq!(
            classify_non_json("<html>502 Bad Gateway</html>").reason,
            BlockReason::RateLimited
        );
    }

    #[test]
    fn error_codes_win_over_heuristics() {
        assert_eq!(
            classify_no_url(&json!({"status": 0, "error_code": 20028}), "风控").reason,
            BlockReason::RateLimited
        );
        assert_eq!(
            classify_no_url(&json!({"status": 0, "error_code": 30020}), "token 失效").reason,
            BlockReason::AuthRequired
        );
    }

    #[test]
    fn explicit_vip_signal_becomes_vip_required() {
        let by_text = classify_no_url(&json!({"status": 0}), "该歌曲需要购买专辑后播放");
        assert_eq!(by_text.reason, BlockReason::VipRequired);

        let by_flag = classify_no_url(&json!({"status": 0, "free_part": 1}), "仅返回片段");
        assert_eq!(by_flag.reason, BlockReason::VipRequired);
    }

    #[test]
    fn plain_no_url_is_copyright_and_says_membership_is_irrelevant() {
        let block = classify_no_url(&json!({"status": 0}), "未返回播放地址");
        assert_eq!(block.reason, BlockReason::Copyright);
        let msg = block.user_message("某歌");
        assert!(msg.contains("暂无可播版权"), "{}", msg);
        assert!(msg.contains("与你的会员身份无关"), "{}", msg);
    }
}

/// 会员播放诊断（默认忽略）：
/// `cargo test --lib diag_vip_playback -- --ignored --nocapture`
#[cfg(test)]
mod live_diag {
    use crate::providers::kugou::community_auth::CommunityAuth;
    use serde_json::json;

    fn live_auth() -> CommunityAuth {
        let dir = std::env::var("APPDATA")
            .map(|p| std::path::PathBuf::from(p).join("com.rustmusic.app"))
            .expect("需要 APPDATA");
        let auth = CommunityAuth::new();
        auth.init_data_dir(dir);
        auth
    }

    #[tokio::test]
    #[ignore]
    async fn diag_vip_playback() {
        let auth = live_auth();
        let (token, uid) = auth.auth_pair().expect("本地没有登录会话");

        let st = auth.session_status().await;
        println!(
            "=== 会话：昵称={:?} userid={:?} vip_type={:?} valid={} msg={:?}",
            st.user_name, st.user_id, st.vip_type, st.valid, st.message
        );

        // ---- 1) 直接看 /v3/get_my_info 的原始响应 ----
        let clienttime = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        for (label, with_p) in [("rsa_p", true), ("no_p", false)] {
            let mut fields = vec![
                ("visit_time", json!(clienttime)),
                ("usertype", json!(1)),
                ("userid", json!(uid)),
            ];
            if with_p {
                let p = super::super::crypto::rsa_encrypt(
                    &json!({"token": token, "clienttime": clienttime}).to_string(),
                    super::super::crypto::STANDARD_RSA_PUBLIC_KEY_B64,
                )
                .unwrap()
                .to_uppercase();
                fields.push(("p", json!(p)));
            }
            let body = super::super::community_auth::ordered_json(&fields);
            let signed = auth.build_signed_request(
                super::GATEWAY_HOST,
                "/v3/get_my_info",
                &body,
                &[("plat", "1".to_string())],
                &[],
                Some("usercenter.kugou.com"),
            );
            if let Ok(resp) = auth
                .http()
                .post(&signed.url)
                .header("Content-Type", "application/json")
                .body(body)
                .send()
                .await
            {
                let status = resp.status().as_u16();
                let text = resp.text().await.unwrap_or_default();
                println!(
                    "--- get_my_info {} HTTP {} -> {}",
                    label,
                    status,
                    &text[..text.len().min(600)]
                );
            }
        }

        // ---- 2) 抽样扫描：找出真正失败的曲目类型 ----
        let app_dir =
            std::path::PathBuf::from(std::env::var("APPDATA").unwrap()).join("com.rustmusic.app");
        let tmp = std::env::temp_dir().join("rustmusic_vip_diag.db");
        let _ = std::fs::remove_file(&tmp);
        std::fs::copy(app_dir.join("rustmusic.db"), &tmp).unwrap();
        let db = crate::database::connection::Db::open(tmp.clone()).unwrap();
        let rows: Vec<(String, String, String, Option<i64>)> = {
            let conn = db.conn.lock().unwrap();
            let mut stmt = conn
                .prepare(
                    "SELECT remote_id, title, artist, album_audio_id FROM remote_tracks
                     WHERE provider_id='kugou' AND is_deleted=0
                     ORDER BY id DESC LIMIT 60",
                )
                .unwrap();
            let it = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                .unwrap();
            it.filter_map(|r| r.ok()).collect()
        };

        let mut ok = 0usize;
        let mut failed: Vec<(String, i64, String, String, String)> = Vec::new();
        for (hash, title, artist, aid) in &rows {
            let id = match aid {
                Some(id) if *id > 0 => *id,
                _ => auth.resolve_audio_id(hash).await.unwrap_or(0),
            };
            match auth.resolve_song_url(hash, 0, id, false).await {
                Ok(u) => {
                    ok += 1;
                    let ext = u.ext_name.clone().unwrap_or_default();
                    if ext.eq_ignore_ascii_case("mgg") || ext.eq_ignore_ascii_case("kgm") {
                        println!("  ⚠ 加密容器《{} - {}》ext={:?} url={:?}", artist, title, ext, u.url);
                    }
                }
                Err(e) => failed.push((hash.clone(), id, title.clone(), artist.clone(), e.to_string())),
            }
        }
        println!("=== 抽样 {} 首：成功 {}，失败 {} ===", rows.len(), ok, failed.len());
        for (_, _, title, artist, err) in failed.iter().take(10) {
            println!("  ERR 《{} - {}》 {}", artist, title, err);
        }

        // ---- 3a) 搜索接口的会员/付费标记，并与实际解析结果对照 ----
        let signed = auth.build_signed_request(
            super::GATEWAY_HOST,
            "/v2/search/song",
            "",
            &[
                ("keyword", "周深".to_string()),
                ("page", "1".to_string()),
                ("pagesize", "10".to_string()),
                ("platform", "AndroidFilter".to_string()),
                ("iscorrection", "1".to_string()),
                ("privilegefilter", "0".to_string()),
                ("area_code", "1".to_string()),
                ("dopicfull", "1".to_string()),
            ],
            &[],
            Some("complexsearch.kugou.com"),
        );
        if let Ok(r) = auth.http().get(&signed.url).send().await {
            let text = r.text().await.unwrap_or_default();
            let v: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
            if let Some(lists) = v.get("data").and_then(|d| d.get("lists")).and_then(|l| l.as_array()) {
                println!("=== 搜索结果里的付费/会员标记 ===");
                for item in lists.iter().take(6) {
                    let name = item.get("SongName").and_then(|x| x.as_str()).unwrap_or("-");
                    let hash = item.get("FileHash").and_then(|x| x.as_str()).unwrap_or("-");
                    let aid = item
                        .get("MixSongID")
                        .or_else(|| item.get("EMixSongID"))
                        .and_then(|x| x.as_i64())
                        .unwrap_or(0);
                    println!(
                        "  {} | hash={} id={} privilege={:?} pay_type={:?} pkg_price={:?}",
                        name,
                        &hash[..hash.len().min(12)],
                        aid,
                        item.get("Privilege"),
                        item.get("PayType"),
                        item.get("PkgPrice")
                    );
                    if aid > 0 {
                        match auth.resolve_song_url(hash, 0, aid, false).await {
                            Ok(u) => println!(
                                "      -> OK quality={:?} ext={:?} size={:?} status={:?} priv={:?}",
                                u.quality, u.ext_name, u.file_size, u.status, u.priv_status
                            ),
                            Err(e) => println!("      -> ERR {}", e),
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
                    }
                }
            } else {
                println!("=== 搜索无 lists：{}", &text[..text.len().min(200)]);
            }
        }

        // ---- 3) 首个失败曲目：对比 v5（匿名 / 带会员参数）与 v6 ----
        if let Some((hash, id, title, artist, _)) = failed.first() {
            println!("=== 失败样本《{} - {}》hash={} id={} ===", artist, title, hash, id);
            for (label, extra) in [
                ("v5-匿名", vec![]),
                (
                    "v5-token+vip",
                    vec![
                        ("token", token.clone()),
                        ("userid", uid.to_string()),
                        ("vip", "1".to_string()),
                    ],
                ),
            ] {
                let mut params: Vec<(&str, String)> = vec![
                    ("album_id", "0".to_string()),
                    ("area_code", "1".into()),
                    ("hash", hash.clone()),
                    ("ssa_flag", "is_fromtrack".into()),
                    ("version", "11430".into()),
                    ("page_id", "151369488".into()),
                    ("quality", "128".into()),
                    ("album_audio_id", id.to_string()),
                    ("behavior", "play".into()),
                    ("pid", "2".into()),
                    ("cmd", "26".into()),
                    ("pidversion", "3001".into()),
                    ("IsFreePart", "0".into()),
                    ("cdnBackup", "1".into()),
                    ("clientver", "11430".into()),
                ];
                params.extend(extra);
                let signed = auth.build_signed_request(
                    super::GATEWAY_HOST,
                    "/v5/url",
                    "",
                    &params,
                    &[],
                    Some(super::URL_ROUTER),
                );
                if let Ok(r) = auth.http().get(&signed.url).send().await {
                    let text = r.text().await.unwrap_or_default();
                    let v: serde_json::Value =
                        serde_json::from_str(&text).unwrap_or(serde_json::Value::Null);
                    println!(
                        "  [{}] status={:?} err={:?} url={:?} body={}",
                        label,
                        v.get("status"),
                        v.get("error_code"),
                        v.get("url").map(|u| u.as_str().unwrap_or("<非字符串>").to_string()),
                        &text[..text.len().min(220)]
                    );
                }
            }
            match auth.fetch_priv_url_v6(hash, *id, false, &["128", "320", "flac", "high"]).await {
                Ok(u) => println!(
                    "  [v6] quality={:?} ext={:?} size={:?} priv={:?} url={:?}",
                    u.quality, u.ext_name, u.file_size, u.priv_status, u.url
                ),
                Err(e) => println!("  [v6] ERR {}", e),
            }
        }
        let _ = std::fs::remove_file(&tmp);
    }

    /// 小样本、慢速：查一首明确的付费/数字专辑曲目，对比匿名与会员参数
    #[tokio::test]
    #[ignore]
    async fn diag_vip_gate() {
        let auth = live_auth();
        let (token, uid) = auth.auth_pair().expect("本地没有登录会话");
        let signed = auth.build_signed_request(
            super::GATEWAY_HOST,
            "/v2/search/song",
            "",
            &[
                ("keyword", "最伟大的作品 周杰伦".to_string()),
                ("page", "1".to_string()),
                ("pagesize", "10".to_string()),
                ("platform", "AndroidFilter".to_string()),
                ("iscorrection", "1".to_string()),
                ("privilegefilter", "0".to_string()),
                ("area_code", "1".to_string()),
                ("dopicfull", "1".to_string()),
            ],
            &[],
            Some("complexsearch.kugou.com"),
        );
        let text = auth
            .http()
            .get(&signed.url)
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
        let Some(lists) = v.get("data").and_then(|d| d.get("lists")).and_then(|l| l.as_array()) else {
            println!("搜索失败：{}", &text[..text.len().min(200)]);
            return;
        };
        println!("=== 搜索结果付费标记 ===");
        for item in lists.iter().take(4) {
            let name = item.get("SongName").and_then(|x| x.as_str()).unwrap_or("-");
            let hash = item.get("FileHash").and_then(|x| x.as_str()).unwrap_or("");
            let aid = item
                .get("MixSongID")
                .or_else(|| item.get("EMixSongID"))
                .and_then(|x| x.as_i64())
                .unwrap_or(0);
            println!(
                "  {} | id={} privilege={:?} pay_type={:?} price={:?}",
                name,
                aid,
                item.get("Privilege"),
                item.get("PayType"),
                item.get("PkgPrice")
            );
            if aid <= 0 || hash.is_empty() {
                continue;
            }
            for (label, extra) in [
                ("匿名 128", vec![]),
                (
                    "token+vip1 128",
                    vec![
                        ("token", token.clone()),
                        ("userid", uid.to_string()),
                        ("vip", "1".to_string()),
                    ],
                ),
            ] {
                let mut params: Vec<(&str, String)> = vec![
                    ("album_id", "0".to_string()),
                    ("area_code", "1".into()),
                    ("hash", hash.to_lowercase()),
                    ("ssa_flag", "is_fromtrack".into()),
                    ("version", "11430".into()),
                    ("page_id", "151369488".into()),
                    ("quality", "128".into()),
                    ("album_audio_id", aid.to_string()),
                    ("behavior", "play".into()),
                    ("pid", "2".into()),
                    ("cmd", "26".into()),
                    ("pidversion", "3001".into()),
                    ("IsFreePart", "0".into()),
                    ("cdnBackup", "1".into()),
                    ("clientver", "11430".into()),
                ];
                params.extend(extra);
                let signed = auth.build_signed_request(
                    super::GATEWAY_HOST,
                    "/v5/url",
                    "",
                    &params,
                    &[],
                    Some(super::URL_ROUTER),
                );
                tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
                match auth.http().get(&signed.url).send().await {
                    Ok(r) => {
                        let t = r.text().await.unwrap_or_default();
                        let j: serde_json::Value = serde_json::from_str(&t).unwrap_or_default();
                        println!(
                            "    [{}] status={:?} err={:?} url={:?}",
                            label,
                            j.get("status"),
                            j.get("error_code"),
                            j.get("url").map(|u| u.as_str().map(|s| &s[..s.len().min(50)]))
                        );
                    }
                    Err(e) => println!("    [{}] 请求失败 {}", label, e),
                }
            }
            break;
        }
    }
}

#[cfg(test)]
mod decodable_probe_tests {
    use super::cached_audio_is_decodable;

    /// 8000 Hz / 8-bit / 单声道的最小可解码 WAV
    fn tiny_wav() -> Vec<u8> {
        let samples: Vec<u8> = (0..800).map(|i| (i % 64) as u8).collect();
        let data_len = samples.len() as u32;
        let mut v = Vec::new();
        v.extend_from_slice(b"RIFF");
        v.extend_from_slice(&(36 + data_len).to_le_bytes());
        v.extend_from_slice(b"WAVEfmt ");
        v.extend_from_slice(&16u32.to_le_bytes());
        v.extend_from_slice(&1u16.to_le_bytes()); // PCM
        v.extend_from_slice(&1u16.to_le_bytes()); // 单声道
        v.extend_from_slice(&8000u32.to_le_bytes());
        v.extend_from_slice(&8000u32.to_le_bytes());
        v.extend_from_slice(&1u16.to_le_bytes());
        v.extend_from_slice(&8u16.to_le_bytes());
        v.extend_from_slice(b"data");
        v.extend_from_slice(&data_len.to_le_bytes());
        v.extend_from_slice(&samples);
        v
    }

    #[test]
    fn probe_rejects_garbage_and_accepts_wav() {
        let dir = std::env::temp_dir().join(format!("rm-probe-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);

        // 体积够大、开头也不是 HTML/JSON —— 浅校验会放行，但它根本解不出声
        let bad = dir.join("bad.mp3");
        std::fs::write(&bad, vec![b'A'; 8192]).unwrap();
        assert!(!cached_audio_is_decodable(&bad), "垃圾文件必须探测失败");

        let good = dir.join("good.wav");
        std::fs::write(&good, tiny_wav()).unwrap();
        assert!(cached_audio_is_decodable(&good), "正常 WAV 必须探测通过");

        // 不存在的文件同样算不可用
        assert!(!cached_audio_is_decodable(&dir.join("missing.mp3")));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
