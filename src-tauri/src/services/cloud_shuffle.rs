//! 跨平台云歌曲随机抽选服务（酷狗音乐 / 网易云音乐等）。
//!
//! 职责：
//! - 汇总各已同步云平台的可用曲库统计（总曲目、免费/未标记曲目、我喜欢曲目）；
//! - 根据用户选择的平台集合、目标数量、来源范围（全部云库 / 我喜欢）、
//!   配比策略（各平台均衡 / 按曲库比例）、是否跳过 VIP、是否跨平台同名去重，
//!   在本地 SQLite 已同步数据上离线毫秒级随机抽选曲目。
//!
//! 纯抽选逻辑拆分为可注入 `Rng` 的 `sample_tracks_with_rng`，确保单测可确定性覆盖所有边界。

use std::collections::{HashMap, HashSet};

use rand::seq::SliceRandom;
use rand::Rng;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

use crate::database::repositories::sync_repo;
use crate::domain::RemoteTrack;

/// 支持参与跨平台随机抽选的云平台列表（按展示顺序）
pub const SUPPORTED_CLOUD_PROVIDERS: &[(&str, &str)] = &[
    ("kugou", "酷狗音乐"),
    ("netease", "网易云音乐"),
];

/// 单次随机抽选数量上限（防止异常大数拖慢入队/物化）
pub const MAX_SHUFFLE_COUNT: usize = 500;

/// 单个云平台的可用曲库统计
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderPoolStats {
    pub provider_id: String,
    pub display_name: String,
    pub logged_in: bool,
    pub is_vip: bool,
    /// 全部已同步云曲目中非下架/非单独付费的总数
    pub total_tracks: usize,
    /// 全部已同步云曲目中的非 VIP 曲目数（free 或未标记）
    pub playable_free_tracks: usize,
    /// 云端「我喜欢」中非下架/非单独付费的总数
    pub favorite_tracks: usize,
    /// 云端「我喜欢」中的非 VIP 曲目数
    pub favorite_free_tracks: usize,
}

/// 随机抽选来源范围
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CloudShuffleScope {
    /// 全部已同步云曲目（歌单 + 我喜欢）
    #[default]
    All,
    /// 仅云端「我喜欢」收藏
    Favorites,
}

/// 跨平台抽选配比策略
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CloudShuffleStrategy {
    /// 各选中平台尽量均衡分配名额，曲目不足的平台自动由其他平台补齐，最后整体洗牌
    #[default]
    Balanced,
    /// 合并所有选中平台候选池后完全按曲库规模等概率抽选
    Uniform,
}

fn default_true() -> bool {
    true
}

/// 跨平台云端随机抽选参数
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudShuffleRequest {
    /// 目标抽选曲目数（1..=500）
    pub count: usize,
    /// 选中的云平台 id 列表（如 ["kugou", "netease"]）；为空时默认全选已支持平台
    #[serde(default)]
    pub providers: Vec<String>,
    /// 来源范围：all / favorites
    #[serde(default)]
    pub scope: CloudShuffleScope,
    /// 跨平台配比：balanced / uniform
    #[serde(default)]
    pub strategy: CloudShuffleStrategy,
    /// 是否跳过 VIP 曲目（仅保留 free 或未标记曲目）
    #[serde(default)]
    pub exclude_vip: bool,
    /// 是否按标准化「歌名 + 歌手」跨平台去重（避免酷狗与网易云抽到同一首歌）
    #[serde(default = "default_true")]
    pub dedupe_by_title: bool,
}

/// 随机抽选预览结果
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudShufflePreview {
    /// 抽选出的跨平台曲目（已洗牌）
    pub tracks: Vec<RemoteTrack>,
    /// 本次抽选各平台命中的数量
    pub provider_counts: HashMap<String, usize>,
    /// 当前筛选条件下选中平台的候选池总曲目数（去重前）
    pub pool_total: usize,
}

/// 曲目是否应进入随机候选池（始终排除已知下架与付费数字专辑；按开关决定是否排除 VIP）
pub fn track_eligible(track: &RemoteTrack, exclude_vip: bool) -> bool {
    match track.fee_type.as_deref() {
        Some("unavailable") | Some("paid") => false,
        Some("vip") => !exclude_vip,
        _ => true,
    }
}

/// 生成跨平台同名去重键：忽略首尾空白与 ASCII 大小写，去掉常见括号修饰（如 "(Live)" 保留区分）
fn dedupe_key(track: &RemoteTrack) -> (String, String) {
    let normalize = |s: &str| {
        s.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    };
    (normalize(&track.title), normalize(&track.artist))
}

/// 统计单个平台在本地 SQLite 中的可抽选曲库规模（轻量 SQL 聚合，亚毫秒级）
pub fn query_provider_pool_stats(
    conn: &Connection,
    provider_id: &str,
    display_name: &str,
    logged_in: bool,
    is_vip: bool,
) -> rusqlite::Result<ProviderPoolStats> {
    let (total_tracks, playable_free_tracks): (i64, i64) = conn.query_row(
        "SELECT
            COALESCE(SUM(CASE WHEN fee_type IS NULL OR fee_type NOT IN ('unavailable', 'paid') THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN fee_type IS NULL OR fee_type = 'free' THEN 1 ELSE 0 END), 0)
         FROM remote_tracks
         WHERE provider_id = ?1 AND is_deleted = 0",
        params![provider_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;

    let (favorite_tracks, favorite_free_tracks): (i64, i64) = conn.query_row(
        "SELECT
            COALESCE(SUM(CASE WHEN t.fee_type IS NULL OR t.fee_type NOT IN ('unavailable', 'paid') THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN t.fee_type IS NULL OR t.fee_type = 'free' THEN 1 ELSE 0 END), 0)
         FROM remote_tracks t
         INNER JOIN remote_favorites f ON f.track_id = t.id
         WHERE f.provider_id = ?1 AND t.is_deleted = 0",
        params![provider_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;

    Ok(ProviderPoolStats {
        provider_id: provider_id.to_string(),
        display_name: display_name.to_string(),
        logged_in,
        is_vip,
        total_tracks: total_tracks.max(0) as usize,
        playable_free_tracks: playable_free_tracks.max(0) as usize,
        favorite_tracks: favorite_tracks.max(0) as usize,
        favorite_free_tracks: favorite_free_tracks.max(0) as usize,
    })
}

/// 按请求从数据库读取候选池并随机抽选曲目
pub fn draw_preview(
    conn: &Connection,
    req: &CloudShuffleRequest,
) -> rusqlite::Result<CloudShufflePreview> {
    let target_count = req.count.clamp(1, MAX_SHUFFLE_COUNT);

    // 规范化选中的平台列表（保持唯一且仅限受支持平台）
    let mut selected_providers: Vec<String> = Vec::new();
    let requested: Vec<&str> = if req.providers.is_empty() {
        SUPPORTED_CLOUD_PROVIDERS.iter().map(|(id, _)| *id).collect()
    } else {
        req.providers.iter().map(|s| s.as_str()).collect()
    };
    for pid in requested {
        if SUPPORTED_CLOUD_PROVIDERS.iter().any(|(id, _)| *id == pid)
            && !selected_providers.iter().any(|p| p == pid)
        {
            selected_providers.push(pid.to_string());
        }
    }

    let mut buckets: Vec<Vec<RemoteTrack>> = Vec::with_capacity(selected_providers.len());
    let mut pool_total = 0usize;
    for pid in &selected_providers {
        let raw = match req.scope {
            CloudShuffleScope::All => sync_repo::list_remote_tracks(conn, pid)?,
            CloudShuffleScope::Favorites => sync_repo::list_remote_favorites(conn, pid)?,
        };
        let eligible: Vec<RemoteTrack> = raw
            .into_iter()
            .filter(|t| track_eligible(t, req.exclude_vip))
            .collect();
        pool_total += eligible.len();
        if !eligible.is_empty() {
            buckets.push(eligible);
        }
    }

    let mut rng = rand::thread_rng();
    let tracks = sample_tracks_with_rng(
        buckets,
        target_count,
        req.strategy,
        req.dedupe_by_title,
        &mut rng,
    );

    let mut provider_counts: HashMap<String, usize> = HashMap::new();
    for t in &tracks {
        *provider_counts.entry(t.provider_id.clone()).or_insert(0) += 1;
    }

    Ok(CloudShufflePreview {
        tracks,
        provider_counts,
        pool_total,
    })
}

/// 纯随机抽选算法（可注入确定性 RNG 单元测试）。
///
/// - `Balanced`：先将每个平台桶独立洗牌，再按随机化的平台轮询顺序轮流抽取，
///   保证各选中平台数量尽量均衡（差值 ≤ 1）；某个平台耗尽时自动由其余平台无缝补足；
///   抽满后对合并结果再洗牌一次，避免呈现固定的「A-B-A-B」机械交替感。
/// - `Uniform`：合并全部桶后整体洗牌，按序选取直到达到目标数量。
pub fn sample_tracks_with_rng<R: Rng + ?Sized>(
    mut buckets: Vec<Vec<RemoteTrack>>,
    target_count: usize,
    strategy: CloudShuffleStrategy,
    dedupe_by_title: bool,
    rng: &mut R,
) -> Vec<RemoteTrack> {
    if target_count == 0 || buckets.is_empty() {
        return Vec::new();
    }

    let mut seen_ids: HashSet<(String, String)> = HashSet::new();
    let mut seen_titles: HashSet<(String, String)> = HashSet::new();

    let mut accept = |track: &RemoteTrack| -> bool {
        let id_key = (track.provider_id.clone(), track.remote_id.clone());
        if !seen_ids.insert(id_key) {
            return false;
        }
        if dedupe_by_title {
            let tk = dedupe_key(track);
            // 仅对标题非空的曲目做跨平台同名去重
            if !tk.0.is_empty() && !seen_titles.insert(tk) {
                return false;
            }
        }
        true
    };

    let mut chosen: Vec<RemoteTrack> = Vec::with_capacity(target_count);

    match strategy {
        CloudShuffleStrategy::Uniform => {
            let mut merged: Vec<RemoteTrack> = buckets.into_iter().flatten().collect();
            merged.shuffle(rng);
            for track in merged {
                if chosen.len() >= target_count {
                    break;
                }
                if accept(&track) {
                    chosen.push(track);
                }
            }
        }
        CloudShuffleStrategy::Balanced => {
            for b in &mut buckets {
                b.shuffle(rng);
            }
            // 随机打乱桶的轮询起点顺序：奇数目标（如 15 首）时不会永远偏向同一个平台多 1 首
            buckets.shuffle(rng);
            let mut cursors = vec![0usize; buckets.len()];

            while chosen.len() < target_count {
                let mut progressed = false;
                for i in 0..buckets.len() {
                    if chosen.len() >= target_count {
                        break;
                    }
                    let bucket = &buckets[i];
                    let cursor = &mut cursors[i];
                    while *cursor < bucket.len() {
                        let candidate = &bucket[*cursor];
                        *cursor += 1;
                        if accept(candidate) {
                            chosen.push(candidate.clone());
                            progressed = true;
                            break;
                        }
                    }
                }
                if !progressed {
                    break;
                }
            }

            // 合并后再次整体洗牌，让不同平台曲目自然混排
            chosen.shuffle(rng);
        }
    }

    chosen
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::connection::Db;
    use rand::rngs::StdRng;
    use rand::SeedableRng;

    fn mk(pid: &str, rid: &str, title: &str, artist: &str, fee: Option<&str>) -> RemoteTrack {
        RemoteTrack {
            id: 0,
            provider_id: pid.into(),
            remote_id: rid.into(),
            album_audio_id: None,
            title: title.into(),
            artist: artist.into(),
            album: String::new(),
            duration: 210,
            cover_url: None,
            external_url: None,
            fee_type: fee.map(String::from),
            added_at: None,
            synced_at: 1,
        }
    }

    #[test]
    fn track_eligible_filters_unavailable_paid_and_optional_vip() {
        let free = mk("netease", "1", "A", "X", Some("free"));
        let unknown = mk("kugou", "2", "B", "X", None);
        let vip = mk("kugou", "3", "C", "X", Some("vip"));
        let paid = mk("netease", "4", "D", "X", Some("paid"));
        let unavail = mk("kugou", "5", "E", "X", Some("unavailable"));

        assert!(track_eligible(&free, false));
        assert!(track_eligible(&free, true));
        assert!(track_eligible(&unknown, true));
        assert!(track_eligible(&vip, false));
        assert!(!track_eligible(&vip, true));
        assert!(!track_eligible(&paid, false));
        assert!(!track_eligible(&unavail, false));
    }

    #[test]
    fn balanced_sampling_splits_evenly_and_spills_shortfall() {
        let mut rng = StdRng::seed_from_u64(42);
        let kugou: Vec<RemoteTrack> = (0..30)
            .map(|i| mk("kugou", &format!("k{}", i), &format!("KG Song {}", i), "A", Some("free")))
            .collect();
        let netease: Vec<RemoteTrack> = (0..10)
            .map(|i| mk("netease", &format!("n{}", i), &format!("NE Song {}", i), "B", Some("free")))
            .collect();

        // 目标 10 首：两平台各足够 → 严格 5 + 5
        let res10 = sample_tracks_with_rng(
            vec![kugou.clone(), netease.clone()],
            10,
            CloudShuffleStrategy::Balanced,
            true,
            &mut rng,
        );
        assert_eq!(res10.len(), 10);
        assert_eq!(res10.iter().filter(|t| t.provider_id == "kugou").count(), 5);
        assert_eq!(res10.iter().filter(|t| t.provider_id == "netease").count(), 5);

        // 目标 24 首：网易云只有 10 首，剩余 14 首自动由酷狗补齐
        let res24 = sample_tracks_with_rng(
            vec![kugou, netease],
            24,
            CloudShuffleStrategy::Balanced,
            true,
            &mut rng,
        );
        assert_eq!(res24.len(), 24);
        assert_eq!(res24.iter().filter(|t| t.provider_id == "netease").count(), 10);
        assert_eq!(res24.iter().filter(|t| t.provider_id == "kugou").count(), 14);
    }

    #[test]
    fn cross_platform_dedupe_prevents_duplicate_title_artist_and_refills() {
        let mut rng = StdRng::seed_from_u64(7);
        let kugou = vec![
            mk("kugou", "k1", "晴天", "周杰伦", Some("free")),
            mk("kugou", "k2", "七里香", "周杰伦", Some("free")),
            mk("kugou", "k3", "稻香", "周杰伦", Some("free")),
        ];
        let netease = vec![
            mk("netease", "n1", "  晴天 ", "周杰伦", Some("free")),
            mk("netease", "n2", "夜曲", "周杰伦", Some("free")),
        ];

        let picked = sample_tracks_with_rng(
            vec![kugou, netease],
            4,
            CloudShuffleStrategy::Balanced,
            true,
            &mut rng,
        );
        assert_eq!(picked.len(), 4);
        let qingtian = picked.iter().filter(|t| t.title.trim() == "晴天").count();
        assert_eq!(qingtian, 1, "跨平台同名同歌手曲目只能抽中一次");
    }

    #[test]
    fn pool_stats_and_draw_preview_work_with_sqlite() {
        let db = Db::open_in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        let tracks = vec![
            mk("kugou", "k1", "歌A", "歌手1", Some("free")),
            mk("kugou", "k2", "歌B", "歌手2", Some("vip")),
            mk("kugou", "k3", "歌C", "歌手3", Some("unavailable")),
            mk("netease", "n1", "歌D", "歌手4", Some("free")),
            mk("netease", "n2", "歌E", "歌手5", Some("paid")),
        ];
        sync_repo::upsert_remote_tracks(&conn, &tracks).unwrap();
        sync_repo::set_remote_favorites(&conn, "kugou", &["k1".into(), "k2".into()]).unwrap();
        sync_repo::set_remote_favorites(&conn, "netease", &["n1".into()]).unwrap();

        let kg_stats = query_provider_pool_stats(&conn, "kugou", "酷狗音乐", true, false).unwrap();
        assert_eq!(kg_stats.total_tracks, 2); // k1 + k2 (k3 unavailable 排除)
        assert_eq!(kg_stats.playable_free_tracks, 1); // 仅 k1
        assert_eq!(kg_stats.favorite_tracks, 2);
        assert_eq!(kg_stats.favorite_free_tracks, 1);

        let ne_stats = query_provider_pool_stats(&conn, "netease", "网易云音乐", true, false).unwrap();
        assert_eq!(ne_stats.total_tracks, 1); // 仅 n1 (n2 paid 排除)
        assert_eq!(ne_stats.playable_free_tracks, 1);

        let preview = draw_preview(
            &conn,
            &CloudShuffleRequest {
                count: 10,
                providers: vec!["kugou".into(), "netease".into()],
                scope: CloudShuffleScope::All,
                strategy: CloudShuffleStrategy::Balanced,
                exclude_vip: true,
                dedupe_by_title: true,
            },
        )
        .unwrap();
        assert_eq!(preview.pool_total, 2);
        assert_eq!(preview.tracks.len(), 2);
        assert_eq!(preview.provider_counts.get("kugou").copied(), Some(1));
        assert_eq!(preview.provider_counts.get("netease").copied(), Some(1));
    }
}
