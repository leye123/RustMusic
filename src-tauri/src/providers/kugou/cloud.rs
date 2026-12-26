//! 酷狗云歌单 / 收藏歌曲读取（社区接口，需登录）。
//!
//! 端点对齐开源实现（KuGouMusicApi / kugou_sdk）：
//! - 用户歌单列表：POST /cloudlist.service/v8/get_all_list（或 /v7/get_all_list）
//!   header: x-router: cloudlist.service.kugou.com
//! - 歌单歌曲：POST /v4/get_list_all_file_v3（App 云歌单当前端点）
//!   失败时回退 GET /pubsongs/v2/get_other_list_file_nofilt（按 global_collection_id）
//!
//! 「我的收藏」在酷狗侧并不是独立实体：`is_def=2` 的「我喜欢」云歌单才是红心列表，
//! `is_def=1` 是历史默认收藏。两者都会归入本项目的远程收藏集合。
//!
//! 这里只做**读取**：不写歌单、不红心、不上传，避免触发账号风控。

use serde_json::Value;
use tokio::time::{sleep, Duration};

use crate::domain::song::now_secs;
use crate::domain::{RemotePlaylist, RemoteTrack};

use super::community_auth::CommunityAuth;
use super::super::errors::{ProviderError, Result};

pub(crate) const GATEWAY_HOST: &str = "https://gateway.kugou.com";
/// 批量封面接口（一次最多 50 个 hash）
pub(crate) const IMAGE_HOST: &str = "https://expendablekmr.kugou.com";
const COVER_BATCH: usize = 50;
const CLOUD_ROUTER: &str = "cloudlist.service.kugou.com";
/// 歌单列表单页条数：酷狗实测支持到 100，用满可减少请求次数
const PLAYLIST_PAGE_SIZE: u32 = 100;
/// 翻页安全上限（100 × 50 = 5000 个歌单），用于防御服务端异常返回
const MAX_PLAYLIST_PAGES: u32 = 50;
/// 单个歌单最多同步的歌曲数。
/// 注意：这是"防护上限"，不是业务上限——酷狗「我喜欢」常见 1000+ 首，
/// 之前设成 500 会把大歌单截断（用户只看到 500 多首）。
const MAX_TRACKS_PER_LIST: usize = 5000;
/// 歌单歌曲每页条数
const TRACKS_PAGE_SIZE: u32 = 100;
/// 单次同步处理的歌单安全上限。
/// 这不是业务上限：实测账号已有 60 个歌单，旧值 20 会静默丢掉 40 个，
/// 所以这里只作为防御性上限，正常账号远达不到。
const MAX_PLAYLISTS: usize = 1000;

/// 整次同步取数的硬性时间上限：超过就中止。
///
/// 取数阶段只读（`services::sync::sync_snapshot` 先 `fetch()?` 再写库），
/// 所以中止不会留下"同步了一半"的状态，也不会触发失效标记。
/// 实测 60 个歌单全量同步约 20–40 秒；10 分钟只作为卡死兜底。
const SYNC_FETCH_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// 云歌单条目
#[derive(Debug, Clone)]
pub struct CloudPlaylist {
    pub list_id: u64,
    pub gid: String,
    pub name: String,
    pub cover: Option<String>,
    pub count: u32,
    /// 0=普通歌单，1=默认收藏，2=我喜欢（红心）
    pub is_def: u32,
}

impl CloudPlaylist {
    /// 是否属于"我的收藏"（红心 / 历史默认收藏）
    pub fn is_favorite_bucket(&self) -> bool {
        self.is_def == 1 || self.is_def == 2
    }
}

/// 一页歌单列表 + 云端声明的总数
#[derive(Debug, Clone, Default)]
pub struct CloudPlaylistPage {
    pub items: Vec<CloudPlaylist>,
    /// 接口 `data.list_count`：云端声明的歌单总数（用于校验是否拉全）
    pub total: Option<u32>,
}

/// 单个云歌单的同步数据。
///
/// `tracks = None` 表示歌曲拉取失败：歌单元数据照常入库，
/// 但不覆盖本地已有歌曲，避免一次网络抖动把歌单清空、甚至被误判为"云端已删除"。
#[derive(Debug, Clone)]
pub struct CloudListBundle {
    pub playlist: RemotePlaylist,
    pub tracks: Option<Vec<RemoteTrack>>,
}

/// 一次云同步快照
#[derive(Debug, Default)]
pub struct CloudSnapshot {
    /// 红心歌单里的歌曲（远程收藏）
    pub favorites: Vec<RemoteTrack>,
    /// 所有普通歌单及其歌曲
    pub playlists: Vec<CloudListBundle>,
    /// 云端声明的歌单总数（含收藏桶），用于完整性校验
    pub cloud_total: Option<u32>,
}

fn pick_str(v: &Value, keys: &[&str]) -> Option<String> {
    for k in keys {
        match v.get(*k) {
            Some(Value::String(s)) if !s.trim().is_empty() => return Some(s.clone()),
            Some(Value::Number(n)) => return Some(n.to_string()),
            _ => {}
        }
    }
    None
}

/// 归一化后的"同一首歌"标识：忽略大小写、空白与括号差异
fn same_song_key(title: &str, artist: &str) -> String {
    fn norm(raw: &str) -> String {
        raw.chars()
            .filter(|c| !c.is_whitespace() && !matches!(c, '(' | ')' | '（' | '）' | '[' | ']'))
            .flat_map(|c| c.to_lowercase())
            .collect()
    }
    format!("{}\u{1}{}", norm(title), norm(artist))
}

/// 歌曲信息的完整度：专辑/封面/id 越全越优先。
///
/// `album_audio_id` 的权重远高于其余字段：它决定这首歌能不能解析出播放地址。
/// 旧实现三项等权，可能把用户已拥有（带 id）的版本替换成只有封面/专辑的版本，
/// 替换之后这首歌就播不出来了。
fn metadata_score(t: &RemoteTrack) -> u8 {
    let mut score = 0;
    if !t.album.trim().is_empty() {
        score += 1;
    }
    if t.cover_url.as_deref().map(|u| !u.trim().is_empty()).unwrap_or(false) {
        score += 1;
    }
    if t.fee_type.is_some() {
        score += 1;
    }
    if t.album_audio_id.is_some() {
        score += 8;
    }
    score
}

/// 去掉"同一首歌"的重复条目。
///
/// 酷狗同一首歌可能以不同 hash 出现（不同音质/来源/合辑），只按 hash 去重会留下
/// 两行同名同歌手的记录。这里按「标题+歌手+duration 相差 ≤3 秒」判重，
/// 保留先出现的位置，但用信息更全的那条（带专辑/封面/id）替换。
fn dedupe_tracks(tracks: Vec<RemoteTrack>) -> Vec<RemoteTrack> {
    let mut out: Vec<RemoteTrack> = Vec::new();
    let mut index: std::collections::HashMap<String, Vec<usize>> = std::collections::HashMap::new();
    for track in tracks {
        let key = same_song_key(&track.title, &track.artist);
        let found = index
            .get(&key)
            .and_then(|idxs| {
                idxs.iter().copied().find(|&i| {
                    let diff = out[i].duration as i64 - track.duration as i64;
                    diff.abs() <= 3
                })
            });
        match found {
            Some(i) => {
                // 同一首歌：保留原位置，用信息更全的版本覆盖
                if metadata_score(&track) > metadata_score(&out[i]) {
                    out[i] = track;
                }
            }
            None => {
                index.entry(key).or_default().push(out.len());
                out.push(track);
            }
        }
    }
    out
}

/// 把接口返回的数组映射成 (sort, 歌曲)；sort 用于还原歌单顺序
fn map_tracks_with_sort(data: &Value) -> Vec<(Option<i64>, RemoteTrack)> {
    find_array(data)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| map_track(v, "kugou").map(|t| (sort_key(v), t)))
                .collect()
        })
        .unwrap_or_default()
}

/// 是否结束歌单列表的翻页（纯逻辑，便于单测）。
///
/// - 本页为空 / 没有新增：说明已经到底，或服务端忽略了 page 参数（继续翻会死循环）；
/// - 已知云端总数：凑够就停；本页条数少于 pagesize 但总数未凑够时继续；
/// - 未知总数：退回"本页不满就结束"的保守判断。
fn page_done(received: usize, added: usize, collected: usize, total: Option<u32>) -> bool {
    if received == 0 || added == 0 {
        return true;
    }
    match total {
        Some(total) => collected >= total as usize,
        // 云端没给总数（如 v7 回退）时不能凭"本页不满"结束：
        // 服务端可能把单页压得比请求值小，宁可多请求一页空页再收工。
        None => false,
    }
}

/// 把一批歌曲追加到结果里（按 hash 去重），返回**新增**条数。
///
/// 返回值用于判断"这一页有没有带来新数据"：如果服务端忽略 page 参数，
/// 每页都返回同一批，新增数为 0，翻页循环必须停下来，否则会一直请求。
fn push_new(
    out: &mut Vec<(Option<i64>, RemoteTrack)>,
    seen: &mut std::collections::HashSet<String>,
    batch: Vec<(Option<i64>, RemoteTrack)>,
) -> usize {
    let mut added = 0;
    for item in batch {
        if seen.insert(item.1.remote_id.clone()) {
            out.push(item);
            added += 1;
        }
    }
    added
}

/// 按平台 sort 还原歌单顺序（接口返回的是轮转顺序，不能直接当顺序用）。
/// 没有 sort 的条目保持相对顺序排在后面。
fn sort_by_platform_order(out: &mut [(Option<i64>, RemoteTrack)]) {
    let with_sort = out.iter().filter(|(s, _)| s.is_some()).count();
    if with_sort * 2 < out.len() {
        return; // sort 字段基本缺失：保持接口顺序
    }
    out.sort_by(|a, b| match (a.0, b.0) {
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    });
}

/// 去掉媒体文件扩展名（云歌单接口的 name 常是「歌手 - 歌名.mp3」）
fn strip_media_ext(name: &str) -> String {
    let trimmed = name.trim();
    let lower = trimmed.to_lowercase();
    for ext in [".mp3", ".flac", ".m4a", ".aac", ".ogg", ".wav", ".ape", ".wma"] {
        if lower.ends_with(ext) {
            return trimmed[..trimmed.len() - ext.len()].trim_end().to_string();
        }
    }
    trimmed.to_string()
}

/// 取数组首项里的字符串字段（如 singerinfo[0].singername、albuminfo[0].albumname）
fn first_array_str(v: &Value, field: &str, key: &str) -> Option<String> {
    v.get(field)?
        .as_array()?
        .iter()
        .filter_map(|item| item.get(key).and_then(|x| x.as_str()))
        .map(|s| s.trim().to_string())
        .find(|s| !s.is_empty())
}

/// 平台侧的排序键（sort 是歌单内的位置，0 在最前）
fn sort_key(v: &Value) -> Option<i64> {
    pick_i64(v, &["sort", "seq", "list_sort", "position"]).filter(|v| *v >= 0)
}

/// 取嵌套字段（如 album_info.image）
fn nested_str(v: &Value, path: &[&str]) -> Option<String> {
    let mut cur = v;
    for key in path {
        cur = cur.get(*key)?;
    }
    match cur {
        Value::String(s) if !s.trim().is_empty() => Some(s.clone()),
        _ => None,
    }
}

/// 查询串编码（只保留 URL 安全字符）
fn url_encode(raw: &str) -> String {
    let mut out = String::new();
    for b in raw.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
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

/// 在响应里找到歌曲数组：不同端点分别用 files / songs / info / list
fn find_array(data: &Value) -> Option<&Vec<Value>> {
    if let Some(arr) = data.as_array() {
        return Some(arr);
    }
    for key in ["files", "songs", "info", "list", "lists", "data"] {
        if let Some(arr) = data.get(key).and_then(|v| v.as_array()) {
            return Some(arr);
        }
    }
    None
}

/// 从 `歌手 - 歌名` 形式的 filename 里拆分（酷狗大部分歌曲字段如此）
fn split_filename(filename: &str) -> (String, String) {
    let cleaned = filename
        .trim_end_matches(".mp3")
        .trim_end_matches(".flac")
        .trim_end_matches(".m4a")
        .trim_end_matches(".ogg");
    if let Some((artist, title)) = cleaned.split_once(" - ") {
        let artist = artist.trim();
        let title = title.trim();
        if !artist.is_empty() && !title.is_empty() {
            return (artist.to_string(), title.to_string());
        }
    }
    (String::new(), cleaned.trim().to_string())
}

/// 把酷狗歌曲 JSON 映射为 RemoteTrack（字段名做多重兼容）
fn map_track(v: &Value, provider_id: &str) -> Option<RemoteTrack> {
    // hash 必须是歌曲文件哈希（32 位十六进制）；audio_id 只能作为最后的兜底标识，
    // 否则会被播放地址接口当成非法 hash 拒绝。
    // 搜索接口返回 PascalCase（FileHash / HQFileHash ...），列表接口返回小写。
    let hash = pick_str(
        v,
        &[
            "hash", "320hash", "sqhash", "filehash",
            "FileHash", "HQFileHash", "SQFileHash", "ResFileHash", "SuperFileHash",
        ],
    )
    .or_else(|| pick_str(v, &["audio_id", "album_audio_id", "mixsongid", "Audioid", "MixSongID"]))?;
    // 云歌单接口把「艺术家 - 歌名.mp3」放在 `name` 里（不是 filename），
    // 搜索接口则给干净的 SongName + SingerName。两种都兼容。
    let filename = pick_str(
        v,
        &["filename", "Filename", "file_name", "FileName", "name"],
    )
    .unwrap_or_default();
    let (file_artist, file_title) = split_filename(&filename);

    let title = pick_str(
        v,
        &["songname", "audio_name", "song_name", "title", "SongName", "OriSongName"],
    )
    .map(|t| strip_media_ext(&t))
    .filter(|t| !t.trim().is_empty())
    .unwrap_or_else(|| strip_media_ext(&file_title));
    if title.trim().is_empty() {
        return None;
    }
    let artist = pick_str(
        v,
        &["singername", "author_name", "singer_name", "artist", "SingerName"],
    )
    .or_else(|| first_array_str(v, "singerinfo", "singername"))
    .unwrap_or(file_artist);
    let album = pick_str(v, &["album_name", "remark", "albumname", "AlbumName"])
        .or_else(|| first_array_str(v, "albuminfo", "albumname"))
        .unwrap_or_default();
    // 酷狗不同接口的时长单位不一致：`duration` 有时是毫秒（如 189000），
    // `timelength` 固定毫秒。统一归一化成秒，避免界面显示成 3000 多分钟。
    let duration = pick_i64(
        v,
        &["duration", "timelen", "time_length", "Duration", "HQDuration", "ResDuration"],
    )
        .or_else(|| pick_i64(v, &["timelength", "Timelength"]).map(|ms| ms / 1000))
        .unwrap_or(0)
        .max(0);
    let duration = crate::domain::song::normalize_duration_secs(duration as u64) as u32;
    // 封面：云端列表用小写字段，搜索接口用 PascalCase（Image/AlbumImage），
    // 且 URL 里带 {size} 占位符需要替换成具体尺寸。
    let cover = pick_str(
        v,
        &[
            "album_image",
            "img",
            "cover",
            "image",
            "album_img",
            "Image",
            "AlbumImage",
        ],
    )
    .or_else(|| nested_str(v, &["album_info", "image"]))
    .or_else(|| nested_str(v, &["album_info", "img"]))
    .or_else(|| nested_str(v, &["trans_param", "union_cover"]))
    .or_else(|| nested_str(v, &["audio_info", "image"]))
    .map(|u| u.replace("{size}", "240"));
    // 云歌单接口的字段是全小写 `collecttime`，搜索接口是 `collect_time`
    let added_at = pick_i64(
        v,
        &["collect_time", "collecttime", "add_time", "addtime", "create_time"],
    );
    let album_id = pick_str(v, &["album_id", "AlbumID"]);
    let external_url = Some(match album_id {
        Some(aid) => format!("https://www.kugou.com/song/#hash={}&album_id={}", hash, aid),
        None => format!("https://www.kugou.com/song/#hash={}", hash),
    });

    // 播放地址接口必填的 MixSongID（列表里通常是 album_audio_id / audio_id）
    let album_audio_id = pick_i64(v, &["album_audio_id", "mixsongid", "audio_id", "MixSongID", "Audioid"])
        .filter(|id| *id > 0);
    let fee_type = parse_fee_type(v, &hash);

    Some(RemoteTrack {
        id: 0,
        provider_id: provider_id.to_string(),
        remote_id: hash,
        album_audio_id,
        title,
        artist,
        album,
        duration,
        cover_url: cover,
        external_url,
        fee_type,
        added_at,
        synced_at: now_secs(),
    })
}

/// 在 `relate_goods` 数组中查找对应标准音质（匹配主 hash 或 level==2）的权限码。
/// 禁止取 320k / SQ 的权限，否则会把「标准免费、高品 VIP」误标成 VIP。
fn relate_goods_standard_privilege(v: &Value, track_hash: &str) -> Option<i64> {
    let goods = v.get("relate_goods")?.as_array()?;
    let matched = goods
        .iter()
        .find(|item| {
            pick_str(item, &["hash", "Hash"])
                .map(|h| h.eq_ignore_ascii_case(track_hash))
                .unwrap_or(false)
        })
        .or_else(|| {
            goods
                .iter()
                .find(|item| pick_i64(item, &["level", "Level"]) == Some(2))
        })?;
    pick_i64(matched, &["privilege", "Privilege"])
}

/// 从酷狗曲目 JSON 解析权益类别（免费 / VIP / 付费专辑 / 无版权）。
///
/// 酷狗实测字段语义（跨搜索接口 `v2/search/song`、榜单/歌单接口校验）：
/// - `privilege` 为按位/枚举权限码（针对标准 128k 音质）：
///   - `5`：无版权 / 已下架（`"unavailable"`）
///   - `0`：完全免费（免费播放 + 免费下载 → `"free"`）
///   - `8`（`0b1000`）：标准音质免费完整在线播放，仅下载或高音质需 VIP，
///     且 `trans_param.musicpack_advance == 0`（实测匿名可播完整 MP3 → `"free"`）
///   - `10`（`0b1010`，含第 1 位 `0x2` 在线播限制）：需 VIP 或单独付费购买：
///     - `pay_type == 2` 或 `pkg_price == 0 && price > 0 && musicpack_advance != 1`：
///       数字专辑 / 单曲单独付费（不包含在 VIP 音乐包内 → `"paid"`）
///     - 其余（常见 `pay_type == 3, pkg_price == 1, musicpack_advance == 1`）：`"vip"`
/// - ⚠️ 绝不使用 `trans_param.pay_block_tpl` 判断 VIP：酷狗对 `privilege == 0` 的完全免费
///   歌曲也会固定下发 `pay_block_tpl: 1`；同样绝不回退读取 `pay_type_320`。
fn parse_fee_type(v: &Value, track_hash: &str) -> Option<String> {
    let privilege = pick_i64(v, &["privilege", "Privilege"])
        .or_else(|| relate_goods_standard_privilege(v, track_hash));
    let pay_type = pick_i64(v, &["pay_type", "PayType"]);
    let pkg_price = pick_i64(v, &["pkg_price", "PkgPrice"]);
    let price = pick_i64(v, &["price", "Price"]);
    let musicpack_advance = v
        .get("trans_param")
        .and_then(|tp| pick_i64(tp, &["musicpack_advance"]));

    if privilege == Some(5) {
        return Some("unavailable".to_string());
    }
    if privilege == Some(0) {
        return Some("free".to_string());
    }
    if privilege == Some(8) && musicpack_advance != Some(1) {
        return Some("free".to_string());
    }
    if let Some(p) = privilege {
        // 第 1 位（0x2）代表在线播放受限（如 10 = 8 | 2）；不含 5（已在上方处理）
        if p > 0 && (p & 2) != 0 {
            let is_standalone_paid = pay_type == Some(2)
                || (pkg_price == Some(0)
                    && price.unwrap_or(0) > 0
                    && musicpack_advance != Some(1));
            return Some(if is_standalone_paid { "paid" } else { "vip" }.to_string());
        }
        // 其他明确的未受限权限码（如 8 且带 musicpack_advance == 1）
        if musicpack_advance == Some(1) {
            return Some("vip".to_string());
        }
        return None;
    }

    // 接口未返回 privilege 时的保守回退（绝不依据 pay_block_tpl 猜测）
    if musicpack_advance == Some(1) {
        return Some("vip".to_string());
    }
    if pay_type == Some(2) && pkg_price == Some(0) {
        return Some("paid".to_string());
    }
    if pay_type == Some(0) && musicpack_advance == Some(0) {
        return Some("free".to_string());
    }
    None
}

/// 解析云歌单条目
fn map_playlist(v: &Value) -> Option<CloudPlaylist> {
    let list_id = pick_i64(v, &["listid", "list_id", "specialid"]).unwrap_or(0);
    let gid = pick_str(v, &["global_collection_id", "gid", "collection_id"]).unwrap_or_default();
    if list_id == 0 && gid.is_empty() {
        return None;
    }
    let name = pick_str(v, &["listname", "list_name", "name", "title"])
        .unwrap_or_else(|| "未命名歌单".to_string());
    let cover = pick_str(v, &["list_pic", "pic", "cover", "img", "list_image"]);
    let count = pick_i64(v, &["songcount", "song_count", "count", "total"]).unwrap_or(0).max(0) as u32;
    let is_def = pick_i64(v, &["is_def", "isdefault", "is_default"]).unwrap_or(0).max(0) as u32;
    Some(CloudPlaylist {
        list_id: list_id.max(0) as u64,
        gid,
        name,
        cover,
        count,
        is_def,
    })
}

fn check_status(json: &Value) -> Result<()> {
    // 错误码优先：酷狗失败响应常见 { status: 0, error_code: 20010 }
    let err_code = pick_i64(json, &["error_code", "errcode"]).unwrap_or(0);
    let status = pick_i64(json, &["status"]).unwrap_or(1);
    let has_data = json.get("data").map(|d| !d.is_null()).unwrap_or(false);
    let code = if err_code != 0 {
        err_code
    } else if status == 1 || (status == 0 && has_data) {
        return Ok(());
    } else {
        status
    };
    let msg = pick_str(json, &["error_msg", "msg", "message"]);
    let hint = match code {
        20017 | 20018 => "登录凭据与当前设备不匹配，请退出后重新扫码登录",
        20010 => "请求签名校验未通过",
        30020 | 30010 => "登录态已失效，请重新登录",
        _ => "酷狗接口返回错误",
    };
    Err(ProviderError::Other(format!(
        "{}（错误码 {}）{}",
        hint,
        code,
        msg.map(|m| format!("：{}", m)).unwrap_or_default()
    )))
}

impl CommunityAuth {
    /// 拉取用户云歌单列表（自建 + 收藏，包含系统内置的「我喜欢」）
    ///
    /// 分页策略（旧实现的坑都在这）：
    /// - 不再用"本页条数 < pagesize 就收工"作为唯一终止条件：服务端单页可能被压到
    ///   比请求值更小（实测请求 100 能拿全，但历史上 50 曾被压），那样会只拿到第一页；
    /// - 以 `data.list_count`（云端声明总数）为目标，凑够才停；
    /// - 每页按 (list_id, gid) 去重累加：若服务端忽略 page 参数一直返回同一页，
    ///   新增数为 0 立即停止，避免死循环；
    /// - 单页 100 条、最多 50 页，纯粹是防御性上限。
    pub async fn fetch_cloud_playlists(&self) -> Result<CloudPlaylistPage> {
        let (token, uid) = self
            .auth_pair()
            .ok_or_else(|| ProviderError::AuthRequired("请先登录酷狗账号".into()))?;

        let mut items: Vec<CloudPlaylist> = Vec::new();
        let mut seen: std::collections::HashSet<(u64, String)> = std::collections::HashSet::new();
        let mut total: Option<u32> = None;
        let mut path = "/v8/get_all_list";

        for page in 1..=MAX_PLAYLIST_PAGES {
            let json = match self.get_all_list_page(path, page, uid, &token).await {
                Ok(j) => j,
                Err(e) if page == 1 && path == "/v8/get_all_list" => {
                    let _ = e;
                    path = "/v7/get_all_list";
                    self.get_all_list_page(path, page, uid, &token).await?
                }
                Err(e) => return Err(e),
            };
            check_status(&json)?;

            let data = json.get("data").cloned().unwrap_or(Value::Null);
            if total.is_none() {
                total = pick_i64(&data, &["list_count", "listCount", "total", "count"])
                    .filter(|v| *v >= 0)
                    .map(|v| v as u32);
            }
            let arr = match find_array(&data) {
                Some(a) => a,
                None => break,
            };
            let received = arr.len();
            let mut added = 0usize;
            for playlist in arr.iter().filter_map(map_playlist) {
                if seen.insert((playlist.list_id, playlist.gid.clone())) {
                    items.push(playlist);
                    added += 1;
                }
            }

            if page_done(received, added, items.len(), total) {
                break;
            }
            sleep(Duration::from_millis(150)).await;
        }

        if let Some(total) = total {
            if items.len() < total as usize {
                eprintln!(
                    "[kugou] 歌单列表可能不完整：云端声明 {} 个，实际拿到 {} 个",
                    total,
                    items.len()
                );
            }
        }
        Ok(CloudPlaylistPage { items, total })
    }

    async fn get_all_list_page(
        &self,
        path: &str,
        page: u32,
        uid: i64,
        token: &str,
    ) -> Result<Value> {
        let body = super::community_auth::ordered_json(&[
            ("userid", serde_json::json!(uid)),
            ("token", serde_json::json!(token)),
            ("total_ver", serde_json::json!(979)),
            ("type", serde_json::json!(2)),
            ("page", serde_json::json!(page)),
            ("pagesize", serde_json::json!(PLAYLIST_PAGE_SIZE)),
        ]);
        let signed = self.build_signed_request(
            GATEWAY_HOST,
            path,
            &body,
            &[
                ("plat", "1".to_string()),
                ("userid", uid.to_string()),
                ("token", token.to_string()),
            ],
            &[],
            Some(CLOUD_ROUTER),
        );
        self.post_json(&signed, &body).await
    }

    /// 拉取单个歌单的歌曲（分页）
    pub async fn fetch_playlist_tracks(&self, pl: &CloudPlaylist) -> Result<Vec<RemoteTrack>> {
        let mut out: Vec<(Option<i64>, RemoteTrack)> = Vec::new();
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut v3_error: Option<ProviderError> = None;
        let expected = pl.count as usize;

        // ---- 1) 主路径：/v4/get_list_all_file_v3，按 page 逐页拉 ----
        if pl.list_id > 0 {
            let mut page = 1u32;
            loop {
                match self.fetch_tracks_v3(pl, page, TRACKS_PAGE_SIZE).await {
                    Ok(batch) => {
                        if batch.is_empty() {
                            break;
                        }
                        let received = batch.len();
                        let added = push_new(&mut out, &mut seen, batch);
                        // 服务端没按 page 翻页（返回同一页）→ 停止，交给下面的 gid 补齐
                        if added == 0 {
                            break;
                        }
                        if out.len() >= MAX_TRACKS_PER_LIST {
                            break;
                        }
                        if received < TRACKS_PAGE_SIZE as usize {
                            break;
                        }
                        page += 1;
                        sleep(Duration::from_millis(120)).await;
                    }
                    Err(e) => {
                        v3_error = Some(e);
                        break;
                    }
                }
            }
        }

        // ---- 2) 数量不足时用 global_collection_id 端点补齐 ----
        // v3 端点在部分账号/歌单上会提前结束（只返回前若干页）；
        // 只有拿到 gid 才有别的入口，所以这里做"按 begin_idx 全量扫描 + 去重"。
        let need_topup = !pl.gid.is_empty()
            && (out.is_empty() || (expected > 0 && out.len() < expected));
        if need_topup {
            let mut begin = 0u32;
            let mut scanned = 0usize;
            loop {
                match self.fetch_tracks_by_gid(&pl.gid, begin, TRACKS_PAGE_SIZE).await {
                    Ok(batch) => {
                        let received = batch.len();
                        if received == 0 {
                            break;
                        }
                        scanned += received;
                        push_new(&mut out, &mut seen, batch);
                        if out.len() >= MAX_TRACKS_PER_LIST {
                            break;
                        }
                        // 已拿够（或已扫过全部）就收工
                        if expected > 0 && (out.len() >= expected || scanned >= expected) {
                            break;
                        }
                        if received < TRACKS_PAGE_SIZE as usize {
                            break;
                        }
                        begin += TRACKS_PAGE_SIZE;
                        sleep(Duration::from_millis(120)).await;
                    }
                    Err(e) => {
                        // 主路径一条都没拿到时才把错误抛出去
                        if out.is_empty() {
                            return Err(e);
                        }
                        break;
                    }
                }
            }
        }

        if out.is_empty() {
            if let Some(e) = v3_error {
                return Err(e);
            }
        }
        // 酷狗歌单接口的分页是"轮转"返回的（第 1 页可能从 sort=555 开始），
        // 必须按 sort 字段重排，否则界面上就是一堆看似随机的顺序。
        sort_by_platform_order(&mut out);
        out.truncate(MAX_TRACKS_PER_LIST);
        let tracks: Vec<RemoteTrack> = out.into_iter().map(|(_, t)| t).collect();
        let mut tracks = dedupe_tracks(tracks);
        // 歌单歌曲接口不返回封面：补一次批量封面接口（每 50 首一次请求）
        self.fill_covers(&mut tracks).await;
        Ok(tracks)
    }

    /// 给缺少封面的歌曲补齐封面（批量接口，失败静默）
    async fn fill_covers(&self, tracks: &mut [RemoteTrack]) {
        let missing: Vec<String> = tracks
            .iter()
            .filter(|t| t.cover_url.as_deref().map(|u| u.trim().is_empty()).unwrap_or(true))
            .map(|t| t.remote_id.clone())
            .collect();
        if missing.is_empty() {
            return;
        }
        let covers = match self.fetch_covers(&missing).await {
            Ok(m) => m,
            Err(_) => return,
        };
        if covers.is_empty() {
            return;
        }
        for t in tracks.iter_mut() {
            if t.cover_url.as_deref().map(|u| u.trim().is_empty()).unwrap_or(true) {
                if let Some(url) = covers.get(&t.remote_id) {
                    t.cover_url = Some(url.clone());
                }
            }
        }
    }

    /// 批量获取封面：GET https://expendablekmr.kugou.com/container/v2/image
    ///
    /// 请求体（query 里的 data）是 `[{album_id,hash,album_audio_id}]` 的 JSON，
    /// 签名 = md5(salt + 排序后的 "k=v" 拼接 + salt)（对齐 signatureAndroidParams）。
    pub async fn fetch_covers(
        &self,
        hashes: &[String],
    ) -> Result<std::collections::HashMap<String, String>> {
        use std::collections::{BTreeMap, HashMap};
        let mut out: HashMap<String, String> = HashMap::new();
        if hashes.is_empty() {
            return Ok(out);
        }

        for chunk in hashes.chunks(COVER_BATCH) {
            let data: Vec<Value> = chunk
                .iter()
                .map(|h| serde_json::json!({"album_id": 0, "hash": h, "album_audio_id": 0}))
                .collect();
            let data_str = serde_json::to_string(&data)
                .map_err(|e| ProviderError::Parse(format!("封面请求体序列化失败: {}", e)))?;

            let mut params: BTreeMap<String, String> = BTreeMap::new();
            params.insert("album_image_type".into(), "-3".into());
            params.insert("appid".into(), crate::providers::kugou::crypto::STANDARD_APPID.to_string());
            params.insert("author_image_type".into(), "3,4,5".into());
            params.insert(
                "clientver".into(),
                crate::providers::kugou::crypto::STANDARD_CLIENTVER.to_string(),
            );
            params.insert("count".into(), "5".into());
            params.insert("data".into(), data_str);
            params.insert("isCdn".into(), "1".into());
            params.insert("publish_time".into(), "1".into());

            let signature =
                crate::providers::kugou::crypto::signature_android_params(&params, "");
            let query = params
                .iter()
                .map(|(k, v)| format!("{}={}", k, url_encode(v)))
                .collect::<Vec<_>>()
                .join("&");
            let url = format!("{}/container/v2/image?{}&signature={}", IMAGE_HOST, query, signature);

            let resp = self
                .http()
                .get(&url)
                .send()
                .await
                .map_err(|e| ProviderError::Network(format!("获取封面失败: {}", e)))?;
            let text = resp
                .text()
                .await
                .map_err(|e| ProviderError::Parse(format!("读取封面响应失败: {}", e)))?;
            let json: Value = match serde_json::from_str(&text) {
                Ok(v) => v,
                Err(_) => continue,
            };
            let arr = match json.get("data").and_then(|v| v.as_array()) {
                Some(a) => a,
                None => continue,
            };
            // 响应按请求顺序对齐；长度不一致时按 album_id 兜底匹配会引入歧义，
            // 这里只在长度一致时按下标映射（缺项就跳过，不影响其它歌曲）。
            if arr.len() != chunk.len() {
                continue;
            }
            for (i, item) in arr.iter().enumerate() {
                let cover = item
                    .pointer("/album/0/sizable_cover")
                    .or_else(|| item.pointer("/album/0/cover"))
                    .or_else(|| item.pointer("/album/0/imgs/0/sizable_cover"))
                    .and_then(|v| v.as_str())
                    .map(|u| u.replace("{size}", "240"))
                    .filter(|u| !u.trim().is_empty());
                if let Some(c) = cover {
                    out.insert(chunk[i].clone(), c);
                }
            }
            sleep(Duration::from_millis(80)).await;
        }
        Ok(out)
    }


    /// POST /v4/get_list_all_file_v3
    async fn fetch_tracks_v3(
        &self,
        pl: &CloudPlaylist,
        page: u32,
        pagesize: u32,
    ) -> Result<Vec<(Option<i64>, RemoteTrack)>> {
        let (token, uid) = self
            .auth_pair()
            .ok_or_else(|| ProviderError::AuthRequired("请先登录酷狗账号".into()))?;
        let body = super::community_auth::ordered_json(&[
            ("listid", serde_json::json!(pl.list_id)),
            ("userid", serde_json::json!(uid)),
            ("type", serde_json::json!(0)),
            ("page", serde_json::json!(page)),
            ("pagesize", serde_json::json!(pagesize)),
            ("area_code", serde_json::json!(1)),
            ("allplatform", serde_json::json!(1)),
            ("show_cover", serde_json::json!(1)),
            ("token", serde_json::json!(token)),
        ]);
        let signed = self.build_signed_request(
            GATEWAY_HOST,
            "/v4/get_list_all_file_v3",
            &body,
            &[("plat", "1".to_string())],
            &[],
            Some(CLOUD_ROUTER),
        );
        let json = self.post_json(&signed, &body).await?;
        check_status(&json)?;
        let data = json.get("data").unwrap_or(&json);
        Ok(map_tracks_with_sort(data))
    }

    /// GET /pubsongs/v2/get_other_list_file_nofilt
    async fn fetch_tracks_by_gid(
        &self,
        gid: &str,
        begin_idx: u32,
        pagesize: u32,
    ) -> Result<Vec<(Option<i64>, RemoteTrack)>> {
        let signed = self.build_signed_request(
            GATEWAY_HOST,
            "/pubsongs/v2/get_other_list_file_nofilt",
            "",
            &[
                ("area_code", "1".to_string()),
                ("begin_idx", begin_idx.to_string()),
                ("plat", "1".to_string()),
                ("type", "1".to_string()),
                ("mode", "1".to_string()),
                ("personal_switch", "1".to_string()),
                ("extend_fields", "abtags,hot_cmt,popularization".to_string()),
                ("pagesize", pagesize.to_string()),
                ("global_collection_id", gid.to_string()),
            ],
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
            .map_err(|e| ProviderError::Network(format!("获取歌单歌曲失败: {}", e)))?;
        let text = resp
            .text()
            .await
            .map_err(|e| ProviderError::Parse(format!("读取歌单歌曲响应失败: {}", e)))?;
        let json: Value = serde_json::from_str(&text)
            .map_err(|e| ProviderError::Parse(format!("歌单歌曲响应解析失败: {}", e)))?;
        check_status(&json)?;
        let data = json.get("data").unwrap_or(&json);
        Ok(map_tracks_with_sort(data))
    }

    /// 拉取一次完整快照：收藏 + 所有普通歌单及其歌曲。
    ///
    /// `on_progress(歌单名, 已完成, 总数)` 用于把进度推给界面：
    /// 歌单数量可能上百，全量拉取需要一段时间，不能只显示"同步中"。
    pub async fn fetch_cloud_snapshot(
        &self,
        mut on_progress: impl FnMut(&str, usize, usize),
    ) -> Result<CloudSnapshot> {
        let page = self.fetch_cloud_playlists().await?;
        if page.items.is_empty() {
            return Err(ProviderError::Other(
                "酷狗返回的歌单列表为空，可能登录态已失效".into(),
            ));
        }

        let mut snapshot = CloudSnapshot {
            cloud_total: page.total,
            ..Default::default()
        };

        // 收藏桶先处理，且「我喜欢」(is_def=2) 排在「默认收藏」(is_def=1) 之前；
        // 普通歌单保持云端返回顺序（stable sort 不会打乱它们之间的相对次序）。
        let mut ordered: Vec<&CloudPlaylist> = page.items.iter().collect();
        ordered.sort_by_key(|p| match p.is_def {
            2 => 0,
            1 => 1,
            _ => 2,
        });

        let total_lists = ordered.len();
        let mut normal_seen = 0usize;
        let started = std::time::Instant::now();

        for (idx, pl) in ordered.iter().enumerate() {
            // 整体超时兜底：避免接口半死不活时同步挂几十分钟、界面一直显示「同步中」
            if started.elapsed() > SYNC_FETCH_TIMEOUT {
                return Err(ProviderError::Sync(format!(
                    "同步超过 {} 分钟仍未完成，已中止（本次不写入任何数据，可稍后重试）",
                    SYNC_FETCH_TIMEOUT.as_secs() / 60
                )));
            }
            on_progress(&pl.name, idx, total_lists);

            if pl.is_favorite_bucket() {
                let tracks = self.fetch_playlist_tracks(pl).await.map_err(|e| {
                    ProviderError::Sync(format!("读取「{}」失败：{}", pl.name, e))
                })?;
                // 歌单显示有歌却解析不到：给出明确原因，避免用户以为"收藏被清空"
                if tracks.is_empty() && pl.count > 0 {
                    return Err(ProviderError::Parse(format!(
                        "「{}」显示有 {} 首，但接口未返回可解析的歌曲（酷狗接口结构可能已调整）",
                        pl.name, pl.count
                    )));
                }
                snapshot.favorites.extend(tracks);
                continue;
            }

            if normal_seen >= MAX_PLAYLISTS {
                eprintln!(
                    "[kugou] 歌单数量超过安全上限 {}，本次只同步前 {} 个",
                    MAX_PLAYLISTS, MAX_PLAYLISTS
                );
                break;
            }
            normal_seen += 1;

            let remote = RemotePlaylist {
                id: 0,
                provider_id: "kugou".to_string(),
                remote_id: if pl.gid.is_empty() {
                    pl.list_id.to_string()
                } else {
                    pl.gid.clone()
                },
                name: pl.name.clone(),
                description: String::new(),
                cover_url: pl.cover.clone(),
                track_count: if pl.count > 0 { pl.count } else { 0 },
                synced_at: now_secs(),
            };

            // 单个歌单读取失败不再整条丢弃：保留元数据（避免被判定为"云端已删除"），
            // 只是这次不覆盖它已有的歌曲。
            let tracks = match self.fetch_playlist_tracks(pl).await {
                Ok(tracks) => Some(tracks),
                Err(e) => {
                    eprintln!("[kugou] 歌单《{}》歌曲拉取失败，保留原有歌曲：{}", pl.name, e);
                    None
                }
            };
            // 云端 songcount 会过期（实测有 70↔207、3228↔600 的偏差），
            // 以实际取到的曲目数为准展示，避免"显示 3228 首点开只有 600 首"。
            let mut remote = remote;
            if let Some(list) = tracks.as_ref() {
                if !list.is_empty() {
                    remote.track_count = list.len() as u32;
                }
            }
            snapshot.playlists.push(CloudListBundle { playlist: remote, tracks });
            sleep(Duration::from_millis(120)).await;
        }
        on_progress("", total_lists, total_lists);

        // 收藏去重：先按 hash，再按「同一首歌」合并不同来源的条目
        let mut seen = std::collections::HashSet::new();
        snapshot.favorites.retain(|t| seen.insert(t.remote_id.clone()));
        snapshot.favorites = dedupe_tracks(snapshot.favorites);

        if let Some(total) = snapshot.cloud_total {
            let synced = snapshot.playlists.len()
                + page.items.iter().filter(|p| p.is_favorite_bucket()).count();
            if synced < total as usize {
                eprintln!(
                    "[kugou] 歌单同步不完整：云端 {} 个，已处理 {} 个",
                    total, synced
                );
            }
        }

        Ok(snapshot)
    }

    /// 搜索歌曲：GET /v2/search/song（x-router: complexsearch.kugou.com）
    ///
    /// 搜索接口返回 PascalCase 字段（FileHash / MixSongID / SongName ...），
    /// 复用 map_track 的兼容逻辑统一映射。
    pub async fn search_songs(&self, keyword: &str, limit: u32) -> Result<Vec<RemoteTrack>> {
        let keyword = keyword.trim();
        if keyword.is_empty() {
            return Ok(Vec::new());
        }
        let pagesize = limit.clamp(1, 100).to_string();
        let signed = self.build_signed_request(
            GATEWAY_HOST,
            "/v2/search/song",
            "",
            &[
                ("keyword", keyword.to_string()),
                ("page", "1".to_string()),
                ("pagesize", pagesize),
                ("platform", "AndroidFilter".to_string()),
                ("iscorrection", "1".to_string()),
                ("privilegefilter", "0".to_string()),
                ("area_code", "1".to_string()),
                ("dopicfull", "1".to_string()),
            ],
            &[],
            Some("complexsearch.kugou.com"),
        );
        let mut req = self.http().get(&signed.url);
        for (k, v) in &signed.headers {
            req = req.header(k, v);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| ProviderError::Network(format!("搜索请求失败: {}", e)))?;
        let text = resp
            .text()
            .await
            .map_err(|e| ProviderError::Parse(format!("读取搜索结果失败: {}", e)))?;
        let json: Value = serde_json::from_str(&text)
            .map_err(|e| ProviderError::Parse(format!("搜索结果解析失败: {}", e)))?;
        check_status(&json)?;

        let data = json.get("data").unwrap_or(&json);
        let arr = data
            .get("lists")
            .or_else(|| data.get("info"))
            .or_else(|| data.get("songs"))
            .and_then(|v| v.as_array());
        let mut out: Vec<RemoteTrack> = arr
            .map(|a| a.iter().filter_map(|v| map_track(v, "kugou")).collect())
            .unwrap_or_default();
        // 同一首歌可能重复出现（不同音质条目），按 hash 去重
        let mut seen = std::collections::HashSet::new();
        out.retain(|t| seen.insert(t.remote_id.clone()));
        Ok(out)
    }

    async fn post_json(
        &self,
        signed: &super::community_auth::SignedRequest,
        body: &str,
    ) -> Result<Value> {
        let mut req = self
            .http()
            .post(&signed.url)
            .header("Content-Type", "application/json")
            .body(body.to_string());
        for (k, v) in &signed.headers {
            req = req.header(k, v);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| ProviderError::Network(format!("请求酷狗接口失败: {}", e)))?;
        let status = resp.status().as_u16();
        let text = resp
            .text()
            .await
            .map_err(|e| ProviderError::Parse(format!("读取响应失败: {}", e)))?;
        serde_json::from_str(&text).map_err(|e| {
            ProviderError::Parse(format!("响应解析失败（HTTP {}）: {}", status, e))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn split_filename_handles_artist_prefix() {
        let (a, t) = split_filename("周杰伦 - 晴天.mp3");
        assert_eq!(a, "周杰伦");
        assert_eq!(t, "晴天");
        let (a2, t2) = split_filename("只有歌名.flac");
        assert_eq!(a2, "");
        assert_eq!(t2, "只有歌名");
    }

    #[test]
    fn map_track_falls_back_to_filename() {
        let v = json!({
            "hash": "abc123",
            "filename": "陈奕迅 - 富士山下.mp3",
            "duration": 260,
            "album_id": "12345",
            "singername": "陈奕迅"
        });
        let t = map_track(&v, "kugou").unwrap();
        assert_eq!(t.remote_id, "abc123");
        assert_eq!(t.title, "富士山下");
        assert_eq!(t.artist, "陈奕迅");
        assert_eq!(t.duration, 260);
        assert!(t.external_url.unwrap().contains("album_id=12345"));
    }

    #[test]
    fn map_track_reads_cover_from_multiple_shapes() {
        // 搜索接口：Image 带 {size} 占位符
        let v = json!({"hash": "a", "songname": "x", "Image": "http://imge.kugou.com/stdmusic/{size}/a.jpg"});
        assert_eq!(
            map_track(&v, "kugou").unwrap().cover_url.as_deref(),
            Some("http://imge.kugou.com/stdmusic/240/a.jpg")
        );
        // 歌单接口可能嵌在 album_info 里
        let v2 = json!({"hash": "b", "songname": "y", "album_info": {"image": "http://imge.kugou.com/stdmusic/{size}/b.jpg"}});
        assert_eq!(
            map_track(&v2, "kugou").unwrap().cover_url.as_deref(),
            Some("http://imge.kugou.com/stdmusic/240/b.jpg")
        );
        // 完全没有封面字段时保持 None
        assert!(map_track(&json!({"hash": "c", "songname": "z"}), "kugou")
            .unwrap()
            .cover_url
            .is_none());
    }

    #[test]
    fn map_track_reads_album_audio_id() {
        let v = json!({"hash": "abc", "songname": "x", "album_audio_id": 986124019i64});
        let t = map_track(&v, "kugou").unwrap();
        assert_eq!(t.album_audio_id, Some(986124019));
        // 没有 MixSongID 时保持 None，播放时会提示重新同步
        let v2 = json!({"hash": "def", "songname": "y"});
        assert_eq!(map_track(&v2, "kugou").unwrap().album_audio_id, None);
    }

    #[test]
    fn map_track_accepts_timelength_ms_and_string_fields() {
        let v = json!({
            "hash": 998877,
            "songname": "测试歌曲",
            "singername": "歌手",
            "timelength": "180500",
            "userid": "123"
        });
        let t = map_track(&v, "kugou").unwrap();
        assert_eq!(t.remote_id, "998877");
        assert_eq!(t.duration, 180);
    }

    #[test]
    fn map_playlist_reads_is_def_and_gid() {
        let v = json!({
            "listid": 2,
            "listname": "我喜欢",
            "songcount": 12,
            "global_collection_id": "collection_3_1_2_0",
            "is_def": 2
        });
        let p = map_playlist(&v).unwrap();
        assert_eq!(p.list_id, 2);
        assert_eq!(p.name, "我喜欢");
        assert!(p.is_favorite_bucket());
        assert_eq!(p.count, 12);
    }

    #[test]
    fn push_new_dedupes_and_detects_no_progress() {
        let mk = |hash: &str| RemoteTrack {
            id: 0,
            provider_id: "kugou".into(),
            remote_id: hash.into(),
            album_audio_id: None,
            title: hash.into(),
            artist: String::new(),
            album: String::new(),
            duration: 0,
            cover_url: None,
            external_url: None,
            fee_type: None,
            added_at: None,
            synced_at: 0,
        };
        let mut out: Vec<(Option<i64>, RemoteTrack)> = Vec::new();
        let mut seen = std::collections::HashSet::new();

        assert_eq!(
            push_new(&mut out, &mut seen, vec![(Some(0), mk("a")), (Some(1), mk("b"))]),
            2
        );
        // 服务端"无视 page"重复返回同一批：新增为 0 → 调用方据此停止翻页
        assert_eq!(
            push_new(&mut out, &mut seen, vec![(Some(0), mk("a")), (Some(1), mk("b"))]),
            0
        );
        // 大歌单能继续累加（回归：以前超过 500 首会被截断）
        let big: Vec<(Option<i64>, RemoteTrack)> =
            (0..600).map(|i| (Some(i as i64), mk(&format!("h{}", i)))).collect();
        push_new(&mut out, &mut seen, big);
        assert_eq!(out.len(), 602);
    }

    #[test]
    fn sort_by_platform_order_restores_playlist_order() {
        let mk = |hash: &str| RemoteTrack {
            id: 0,
            provider_id: "kugou".into(),
            remote_id: hash.into(),
            album_audio_id: None,
            title: hash.into(),
            artist: String::new(),
            album: String::new(),
            duration: 0,
            cover_url: None,
            external_url: None,
            fee_type: None,
            added_at: None,
            synced_at: 0,
        };
        // 酷狗分页是轮转返回的：第 1 页从 sort=5 开始，之后回到 0..4
        let mut list = vec![
            (Some(5), mk("f")),
            (Some(6), mk("g")),
            (Some(0), mk("a")),
            (Some(1), mk("b")),
        ];
        sort_by_platform_order(&mut list);
        let ids: Vec<&str> = list.iter().map(|(_, t)| t.remote_id.as_str()).collect();
        assert_eq!(ids, vec!["a", "b", "f", "g"]);

        // 没有 sort 字段时保持接口原顺序（不能瞎排）
        let mut plain = vec![(None, mk("x")), (None, mk("y"))];
        sort_by_platform_order(&mut plain);
        let ids2: Vec<&str> = plain.iter().map(|(_, t)| t.remote_id.as_str()).collect();
        assert_eq!(ids2, vec!["x", "y"]);
    }

    #[test]
    fn dedupe_merges_same_song_with_different_hash() {
        let mk = |hash: &str, title: &str, artist: &str, dur: u32, album: &str| RemoteTrack {
            id: 0,
            provider_id: "kugou".into(),
            remote_id: hash.into(),
            album_audio_id: None,
            title: title.into(),
            artist: artist.into(),
            album: album.into(),
            duration: dur,
            cover_url: None,
            external_url: None,
            fee_type: None,
            added_at: None,
            synced_at: 0,
        };
        let list = vec![
            mk("h1", "Promise (Pragma Version)", "山岡晃", 290, ""),
            mk("h2", "来不及", "刘瑞琦", 258, ""),
            // 同一首：时长差 1 秒、另一个 hash、但带专辑信息 → 合并成一条
            mk("h3", "Promise (Pragma Version)", "山岡晃", 289, "SILENT HILL 2 OST"),
            mk("h4", "来不及", "刘瑞琦", 258, "《合伙人》电视剧插曲"),
            // 不同歌：保留
            mk("h5", "Promise", "山岡晃", 260, ""),
        ];
        let out = dedupe_tracks(list);
        assert_eq!(out.len(), 3, "两首重复应合并");
        assert_eq!(out[0].remote_id, "h3", "合并后使用信息更全的那条");
        assert_eq!(out[1].album, "《合伙人》电视剧插曲");
        assert_eq!(out[1].duration, 258);
        assert_eq!(out[2].title, "Promise");
    }

    #[test]
    fn dedupe_keeps_playable_version_over_richer_metadata() {
        // 回归：合并同一首歌时，带 album_audio_id（可解析播放地址）的版本必须保留。
        // 旧实现三项等权，会把用户已拥有的版本替换成只有封面/专辑的版本，替换后播不出来。
        let mk = |hash: &str, id: Option<i64>, album: &str, cover: Option<&str>| RemoteTrack {
            id: 0,
            provider_id: "kugou".into(),
            remote_id: hash.into(),
            album_audio_id: id,
            title: "晴天".into(),
            artist: "周杰伦".into(),
            album: album.into(),
            duration: 269,
            cover_url: cover.map(String::from),
            external_url: None,
            fee_type: None,
            added_at: None,
            synced_at: 0,
        };

        // 可播放版本先出现，"信息更全但没有 id"的版本后出现
        let out = dedupe_tracks(vec![
            mk("owned", Some(123456), "", None),
            mk("unowned", None, "叶惠美", Some("https://img/1.jpg")),
        ]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].remote_id, "owned", "必须保留带 album_audio_id 的版本");
        assert_eq!(out[0].album_audio_id, Some(123456));

        // 顺序反过来也一样
        let out = dedupe_tracks(vec![
            mk("unowned", None, "叶惠美", Some("https://img/1.jpg")),
            mk("owned", Some(123456), "", None),
        ]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].remote_id, "owned");

        // 两条都有 id：仍按信息完整度取更全的
        let out = dedupe_tracks(vec![
            mk("a", Some(1), "", None),
            mk("b", Some(2), "叶惠美", Some("https://img/1.jpg")),
        ]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].remote_id, "b");
    }

    #[test]
    fn map_track_strips_extension_from_name() {
        // 云歌单接口：name 是「艺术家 - 歌名.mp3」，singerinfo 里歌手名为空
        let v = json!({
            "hash": "abc",
            "name": "周杰伦 - 晴天.mp3",
            "singerinfo": [{"singername": ""}],
            "albuminfo": [{"albumname": "叶惠美"}],
            "sort": 12
        });
        let t = map_track(&v, "kugou").unwrap();
        assert_eq!(t.title, "晴天");
        assert_eq!(t.artist, "周杰伦");
        assert_eq!(t.album, "叶惠美");
        assert_eq!(sort_key(&v), Some(12));
    }

    #[test]
    fn playlist_paging_uses_cloud_total() {
        // 云端声明 60 个，第一页拿到 50：还要继续翻
        assert!(!page_done(50, 50, 50, Some(60)));
        // 第二页补到 60：结束
        assert!(page_done(10, 10, 60, Some(60)));
        // 服务端把单页压到 30（< pagesize）但总数没凑够：继续，别提前收工
        assert!(!page_done(30, 30, 30, Some(60)));
        // 服务端忽略 page 参数、整页都是重复：立即停止，避免死循环
        assert!(page_done(100, 0, 100, Some(60)));
        assert!(page_done(0, 0, 0, Some(60)));
        // 云端没给总数（v7 回退）：本页不满也继续，靠"空页/无新增"收工
        assert!(!page_done(30, 30, 30, None));
        assert!(page_done(0, 0, 30, None));
        assert!(page_done(30, 0, 30, None));
    }

    #[test]
    fn playlist_cap_is_only_a_safety_net() {
        // 实测账号已有 60 个歌单：上限必须远高于真实规模，不能再出现静默截断
        const _: () = {
            assert!(MAX_PLAYLISTS >= 100, "歌单安全上限过低，会遗漏歌单");
            assert!(MAX_PLAYLIST_PAGES * PLAYLIST_PAGE_SIZE >= 1000);
        };
    }

    #[test]
    fn find_array_supports_multiple_shapes() {
        let v = json!({"files": [{"hash": "a"}]});
        assert_eq!(find_array(&v).unwrap().len(), 1);
        let v2 = json!({"info": [1, 2, 3]});
        assert_eq!(find_array(&v2).unwrap().len(), 3);
    }

    #[test]
    fn parse_fee_type_distinguishes_free_vip_paid_and_unavailable() {
        // 1) 完全免费曲目：酷狗仍会下发 trans_param.pay_block_tpl=1，不能误判为 VIP
        assert_eq!(
            map_track(
                &json!({
                    "hash": "a",
                    "SongName": "水中花",
                    "Privilege": 0,
                    "PayType": 0,
                    "Price": 0,
                    "PkgPrice": 0,
                    "trans_param": {"pay_block_tpl": 1, "musicpack_advance": 0}
                }),
                "kugou"
            )
            .unwrap()
            .fee_type
            .as_deref(),
            Some("free")
        );
        // 2) privilege=8：标准音质免费完整播（仅下载/高音质需 VIP），不能误标 VIP 或付费
        assert_eq!(
            map_track(
                &json!({
                    "hash": "b",
                    "SongName": "白日梦醒",
                    "Privilege": 8,
                    "HQPrivilege": 10,
                    "PayType": 3,
                    "FailProcess": 4,
                    "Price": 200,
                    "PkgPrice": 1,
                    "trans_param": {"pay_block_tpl": 1, "musicpack_advance": 0}
                }),
                "kugou"
            )
            .unwrap()
            .fee_type
            .as_deref(),
            Some("free")
        );
        // 3) 标准 VIP 曲目（含音乐包 pkg_price=1、musicpack_advance=1）：应标为 vip 而非 paid
        assert_eq!(
            map_track(
                &json!({
                    "hash": "c",
                    "SongName": "晴天",
                    "Privilege": 10,
                    "PayType": 3,
                    "FailProcess": 4,
                    "Price": 200,
                    "PkgPrice": 1,
                    "trans_param": {"pay_block_tpl": 1, "musicpack_advance": 1}
                }),
                "kugou"
            )
            .unwrap()
            .fee_type
            .as_deref(),
            Some("vip")
        );
        // 4) 数字专辑 / 单独付费单曲（pay_type=2、pkg_price=0、price>0、musicpack_advance=0）
        assert_eq!(
            map_track(
                &json!({
                    "hash": "d",
                    "SongName": "光点",
                    "Privilege": 10,
                    "PayType": 2,
                    "FailProcess": 4,
                    "Price": 300,
                    "PkgPrice": 0,
                    "trans_param": {"pay_block_tpl": 1, "musicpack_advance": 0}
                }),
                "kugou"
            )
            .unwrap()
            .fee_type
            .as_deref(),
            Some("paid")
        );
        // 5) 无版权 / 下架
        assert_eq!(
            map_track(&json!({"hash": "e", "SongName": "好想爱这个世界啊", "Privilege": 5}), "kugou")
                .unwrap()
                .fee_type
                .as_deref(),
            Some("unavailable")
        );
        // 6) 云歌单 relate_goods 中按主 hash 匹配标准音质，不被 320k 的 privilege=10 污染
        assert_eq!(
            map_track(
                &json!({
                    "hash": "stdhash",
                    "songname": "云歌单免费曲",
                    "relate_goods": [
                        {"hash": "stdhash", "level": 2, "privilege": 8},
                        {"hash": "hqhash", "level": 4, "privilege": 10}
                    ],
                    "trans_param": {"pay_block_tpl": 1, "musicpack_advance": 0}
                }),
                "kugou"
            )
            .unwrap()
            .fee_type
            .as_deref(),
            Some("free")
        );
        // 7) 仅有 pay_block_tpl=1 而无真实权限字段时返回 None，绝不猜测成 VIP
        assert_eq!(
            map_track(
                &json!({"hash": "f", "songname": "未知权益", "trans_param": {"pay_block_tpl": 1}}),
                "kugou"
            )
            .unwrap()
            .fee_type,
            None
        );
    }
}

/// 真实账号诊断（默认忽略，手动运行）：
/// `cargo test --lib diag_kugou_lists -- --ignored --nocapture`
///
/// 需要本机已登录酷狗（读取 `%APPDATA%/com.rustmusic.app/kugou_session.json`）。
#[cfg(test)]
mod live_diag {
    use super::*;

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
    async fn diag_kugou_lists() {
        let auth = live_auth();
        assert!(auth.auth_pair().is_some(), "本地没有登录会话");

        let page = auth.fetch_cloud_playlists().await.unwrap();
        println!(
            "=== 歌单列表：{} 项（云端 list_count={:?}） ===",
            page.items.len(),
            page.total
        );
        for p in &page.items {
            println!("  {} | id={} gid={} count={} def={}", p.name, p.list_id, p.gid, p.count, p.is_def);
        }
        if let Some(total) = page.total {
            assert_eq!(page.items.len(), total as usize, "歌单列表没有拉全");
        }

        // 最大歌单逐页探测：区分"服务端只给这么多"与"我们提前停了"
        if let Some(big) = page.items.iter().max_by_key(|p| p.count) {
            println!("=== 最大歌单《{}》声明 {} 首，逐页探测 ===", big.name, big.count);
            let mut got = 0usize;
            let mut sorts: Vec<i64> = Vec::new();
            for page_no in 1..=12u32 {
                match auth.fetch_tracks_v3(big, page_no, TRACKS_PAGE_SIZE).await {
                    Ok(batch) => {
                        println!("  v3 page {} -> {} 首", page_no, batch.len());
                        got += batch.len();
                        for (k, _) in &batch {
                            if let Some(k) = k { sorts.push(*k); }
                        }
                        if batch.is_empty() { break; }
                    }
                    Err(e) => {
                        println!("  v3 page {} -> ERR {}", page_no, e);
                        break;
                    }
                }
            }
            println!(
                "  v3 共 {} 首，sort 范围 {:?}..{:?}（用于判断是否被服务端截断）",
                got,
                sorts.iter().min(),
                sorts.iter().max()
            );
        }

        let snap = auth
            .fetch_cloud_snapshot(|name, done, total| {
                if done % 10 == 0 {
                    println!("  progress {}/{} {}", done, total, name);
                }
            })
            .await
            .unwrap();
        println!(
            "=== 快照：普通歌单 {} 个（云端 {}），收藏 {} 首 ===",
            snap.playlists.len(),
            snap.cloud_total.unwrap_or(0),
            snap.favorites.len()
        );
        for b in &snap.playlists {
            println!(
                "  {} | 取到 {:?} 首 | 入库 {} 首",
                b.playlist.name,
                b.tracks.as_ref().map(|t| t.len()),
                b.playlist.track_count
            );
        }

        // 端到端：复制真实数据库到临时目录跑一次完整同步，验证落库数量
        let app_dir = std::env::var("APPDATA")
            .map(|p| std::path::PathBuf::from(p).join("com.rustmusic.app"))
            .expect("需要 APPDATA");
        let tmp = std::env::temp_dir().join("rustmusic_sync_diag");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::copy(app_dir.join("rustmusic.db"), tmp.join("rustmusic.db")).unwrap();
        for suffix in ["-wal", "-shm"] {
            let from = app_dir.join(format!("rustmusic.db{}", suffix));
            if from.exists() {
                let _ = std::fs::copy(&from, tmp.join(format!("rustmusic.db{}", suffix)));
            }
        }
        let db = crate::database::connection::Db::open(tmp.join("rustmusic.db")).unwrap();
        let report = crate::services::sync::sync_kugou_cloud(&db, &auth, "kugou", |_, _, _| {})
            .await
            .unwrap();
        let stored: i64 = {
            let conn = db.conn.lock().unwrap();
            conn.query_row(
                "SELECT COUNT(*) FROM remote_playlists WHERE provider_id='kugou' AND is_deleted=0",
                [],
                |r| r.get(0),
            )
            .unwrap()
        };
        println!(
            "=== 落库歌单 {} 个（快照 {} 个）；报告 added={} updated={} removed={} ===",
            stored,
            snap.playlists.len(),
            report.added,
            report.updated,
            report.removed
        );
        assert_eq!(stored as usize, snap.playlists.len(), "落库歌单数与快照不一致");
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
