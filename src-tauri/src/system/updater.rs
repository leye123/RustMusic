//! 在线更新核心引擎：智能测速选路（国内加速代理 vs GitHub 直连）+ Minisign 签名校验 + 优雅安装。
//!
//! 设计原则：
//! - **零自建服务器**：直接复用 GitHub Releases 的 `latest.json` 与 `.exe`；
//! - **智能双轮测速选路**：并发探测国内加速节点与 GitHub 官方直连，综合「成功率、平均延迟、抖动稳定性」打分，
//!   既快又稳才当选，同时支持用户手动切换策略或填写自定义镜像前缀；
//! - **强安全校验**：无论走哪个镜像节点，安装包下载后一律由 `tauri-plugin-updater` 用内置 Ed25519 公钥
//!   做 Minisign 验签，任何被篡改/劫持的字节都会被直接拒绝并自动切换下一线路；
//! - **零打扰安装**：下载阶段不中断听歌；安装前优雅释放音频句柄、保存播放进度、刷盘 SQLite WAL 后再由 NSIS 覆盖重启。

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tauri_plugin_updater::{Update, UpdaterExt};
use tokio::task::JoinSet;
use url::Url;

use crate::database::repositories::settings_repo;
use crate::state::AppState;

/// GitHub Releases 官方 `latest.json` 固定直链
pub const GITHUB_LATEST_JSON: &str =
    "https://github.com/leye123/RustMusic/releases/latest/download/latest.json";

/// 测速结果缓存有效期（10 分钟）
const PROBE_CACHE_TTL: Duration = Duration::from_secs(10 * 60);
/// 单轮测速请求超时
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const PROBE_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

/// 设置表持久化键名
const KEY_AUTO_CHECK: &str = "auto_check_update";
const KEY_ROUTE_MODE: &str = "update_route_mode";
const KEY_CUSTOM_MIRROR: &str = "update_mirror";
const KEY_IGNORED_VERSION: &str = "ignored_update_version";

/// 单条分发线路定义
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteSpec {
    pub id: String,
    pub label: String,
    /// `"custom"` | `"proxy"` | `"direct"`
    pub kind: String,
    /// URL 加速前缀；为空表示 GitHub 官方直连
    pub prefix: String,
}

/// 单条线路的测速与稳定性结果（返回给前端展示）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteProbeItem {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub reachable: bool,
    /// 是否确认拿到合法的 `latest.json` 清单（区分"连通但尚未发布清单"与"完全可用"）
    pub manifest_ready: bool,
    pub success_count: u8,
    pub total_probes: u8,
    pub avg_ms: Option<u64>,
    pub jitter_ms: Option<u64>,
    /// 0~100 稳定性评分（综合双轮成功率与延迟抖动）
    pub stability: u8,
    pub score: u64,
    pub error: Option<String>,
}

/// 一次完整多线路探测报告
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteProbeReport {
    pub mode: String,
    pub selected_id: String,
    pub selected_label: String,
    pub probed_at: i64,
    pub routes: Vec<RouteProbeItem>,
}

/// 更新偏好设置
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateSettings {
    pub auto_check: bool,
    /// `"auto"`（智能测速择优）| `"proxy"`（国内代理优先）| `"direct"`（GitHub 直连优先）
    pub route_mode: String,
    pub custom_mirror: String,
    pub ignored_version: String,
}

/// 检查更新返回结果
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheckResult {
    pub has_update: bool,
    pub current_version: String,
    pub version: Option<String>,
    pub body: Option<String>,
    pub pub_date: Option<String>,
    pub ignored: bool,
    pub selected_route_id: String,
    pub selected_route_label: String,
    pub selected_route_ms: Option<u64>,
    pub manifest_missing: bool,
    pub probe_report: RouteProbeReport,
}

/// 实时下载进度事件载荷（事件名：`update-progress`）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProgressEvent {
    /// `"downloading"` | `"verifying"` | `"ready"` | `"error"`
    pub stage: String,
    pub downloaded: u64,
    pub total: Option<u64>,
    pub percent: f64,
    pub speed_bps: u64,
    pub route_id: String,
    pub route_label: String,
    pub message: Option<String>,
}

/// 下载完成后的摘要信息
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateDownloadResult {
    pub version: String,
    pub bytes_len: usize,
    pub route_id: String,
    pub route_label: String,
}

struct PendingUpdate {
    update: Update,
    base_download_url: Url,
    ranked_routes: Vec<RouteSpec>,
}

struct CachedProbe {
    at: Instant,
    mode: String,
    custom_mirror: String,
    report: RouteProbeReport,
    ranked_specs: Vec<RouteSpec>,
}

/// Tauri 托管的在线更新状态
#[derive(Default)]
pub struct UpdaterState {
    probe_cache: Mutex<Option<CachedProbe>>,
    pending: Mutex<Option<PendingUpdate>>,
    ready_package: Mutex<Option<(Update, Vec<u8>)>>,
    downloading: Arc<AtomicBool>,
}

impl UpdaterState {
    pub fn invalidate_probe(&self) {
        if let Ok(mut g) = self.probe_cache.lock() {
            *g = None;
        }
    }
}

/// 进程内复用的轻量测速 HTTP 客户端
fn probe_client() -> &'static reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .user_agent(format!("RustMusic/{}", env!("CARGO_PKG_VERSION")))
            .connect_timeout(PROBE_CONNECT_TIMEOUT)
            .timeout(PROBE_TIMEOUT)
            .pool_max_idle_per_host(4)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

/// 归一化路由策略模式
pub fn normalize_route_mode(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "proxy" => "proxy",
        "direct" => "direct",
        _ => "auto",
    }
}

/// 归一化用户自定义镜像前缀：必须为 https://（空串表示关闭），统一补尾斜杠
pub fn normalize_mirror_prefix(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let parsed = Url::parse(trimmed).map_err(|_| "自定义镜像地址格式无效，请输入完整 https:// 链接".to_string())?;
    if parsed.scheme() != "https" {
        return Err("出于安全考虑，自定义镜像地址仅支持 https:// 协议".to_string());
    }
    if parsed.host_str().is_none() {
        return Err("自定义镜像地址缺少主机名".to_string());
    }
    let mut s = trimmed.trim_end_matches('/').to_string();
    s.push('/');
    Ok(s)
}

/// 给 GitHub 直链拼接加速前缀（直连时原样返回；避免重复拼接）
pub fn apply_mirror_prefix(original_url: &str, prefix: &str) -> Result<Url, String> {
    let prefix = prefix.trim();
    if prefix.is_empty() {
        return Url::parse(original_url).map_err(|e| format!("无效下载地址：{}", e));
    }
    let clean_prefix = format!("{}/", prefix.trim_end_matches('/'));
    if original_url.starts_with(&clean_prefix) {
        return Url::parse(original_url).map_err(|e| format!("无效镜像地址：{}", e));
    }
    let combined = format!("{}{}", clean_prefix, original_url);
    Url::parse(&combined).map_err(|e| format!("拼接镜像地址失败：{}", e))
}

/// 构造全部候选分发线路（自定义镜像 + 内置国内加速节点 + GitHub 官方直连）
pub fn candidate_routes(custom_mirror: &str) -> Vec<RouteSpec> {
    let mut out = Vec::with_capacity(5);
    if let Ok(prefix) = normalize_mirror_prefix(custom_mirror) {
        if !prefix.is_empty() {
            out.push(RouteSpec {
                id: "custom".into(),
                label: "自定义加速源".into(),
                kind: "custom".into(),
                prefix,
            });
        }
    }
    out.push(RouteSpec {
        id: "proxy-edgeone".into(),
        label: "国内加速 · EdgeOne".into(),
        kind: "proxy".into(),
        prefix: "https://edgeone.gh-proxy.com/".into(),
    });
    out.push(RouteSpec {
        id: "proxy-hk".into(),
        label: "国内加速 · 香港节点".into(),
        kind: "proxy".into(),
        prefix: "https://hk.gh-proxy.com/".into(),
    });
    out.push(RouteSpec {
        id: "proxy-main".into(),
        label: "国内加速 · 备用节点".into(),
        kind: "proxy".into(),
        prefix: "https://gh-proxy.com/".into(),
    });
    out.push(RouteSpec {
        id: "direct".into(),
        label: "GitHub 官方直连".into(),
        kind: "direct".into(),
        prefix: String::new(),
    });
    out
}

/// 读取更新设置
pub fn read_settings(state: &AppState) -> UpdateSettings {
    let Ok(conn) = state.db.conn.lock() else {
        return UpdateSettings {
            auto_check: true,
            route_mode: "auto".into(),
            custom_mirror: String::new(),
            ignored_version: String::new(),
        };
    };
    let auto_check = settings_repo::get_or(&conn, KEY_AUTO_CHECK, "true")
        .map(|v| v != "false")
        .unwrap_or(true);
    let route_mode = settings_repo::get_or(&conn, KEY_ROUTE_MODE, "auto")
        .map(|v| normalize_route_mode(&v).to_string())
        .unwrap_or_else(|_| "auto".into());
    let custom_mirror = settings_repo::get_or(&conn, KEY_CUSTOM_MIRROR, "").unwrap_or_default();
    let ignored_version =
        settings_repo::get_or(&conn, KEY_IGNORED_VERSION, "").unwrap_or_default();
    UpdateSettings {
        auto_check,
        route_mode,
        custom_mirror,
        ignored_version,
    }
}

/// 保存更新设置
pub fn save_settings(
    state: &AppState,
    auto_check: Option<bool>,
    route_mode: Option<String>,
    custom_mirror: Option<String>,
    ignored_version: Option<String>,
) -> Result<UpdateSettings, String> {
    let normalized_mirror = match custom_mirror {
        Some(raw) => Some(normalize_mirror_prefix(&raw)?),
        None => None,
    };
    let conn = state.db.conn.lock().map_err(|e| e.to_string())?;
    if let Some(on) = auto_check {
        settings_repo::set(&conn, KEY_AUTO_CHECK, if on { "true" } else { "false" })
            .map_err(|e| e.to_string())?;
    }
    if let Some(mode) = route_mode {
        settings_repo::set(&conn, KEY_ROUTE_MODE, normalize_route_mode(&mode))
            .map_err(|e| e.to_string())?;
    }
    if let Some(mirror) = normalized_mirror {
        settings_repo::set(&conn, KEY_CUSTOM_MIRROR, &mirror).map_err(|e| e.to_string())?;
    }
    if let Some(ver) = ignored_version {
        settings_repo::set(&conn, KEY_IGNORED_VERSION, ver.trim()).map_err(|e| e.to_string())?;
    }
    drop(conn);
    Ok(read_settings(state))
}

/// 根据双轮探测耗时计算稳定性（0..=100）与综合得分（越低越优）
pub fn compute_route_metrics(
    samples_ms: &[u64],
    total_probes: u8,
) -> (Option<u64>, Option<u64>, u8, u64) {
    if samples_ms.is_empty() {
        return (None, None, 0, u64::MAX);
    }
    let sum: u64 = samples_ms.iter().sum();
    let avg = sum / samples_ms.len() as u64;
    if samples_ms.len() < total_probes as usize {
        // 仅成功 1 轮：连接不稳定，惩罚排到所有双轮稳定节点之后
        return (Some(avg), Some(avg), 45, 50_000 + avg);
    }
    let min_ms = *samples_ms.iter().min().unwrap_or(&avg);
    let max_ms = *samples_ms.iter().max().unwrap_or(&avg);
    let jitter = max_ms.saturating_sub(min_ms);
    let ratio = jitter as f64 / avg.max(1) as f64;
    let penalty = (ratio * 35.0).min(35.0);
    let stability = (100.0 - penalty).round().clamp(65.0, 100.0) as u8;
    // 综合得分 = 平均延迟 + 0.5 × 抖动：兼顾连接速率与稳定性
    let score = avg.saturating_add(jitter / 2);
    (Some(avg), Some(jitter), stability, score)
}

/// 按策略模式对已测速的线路进行排序，返回最优优先队列（前端展示与失败回退共用）
pub fn rank_routes(mut items: Vec<RouteProbeItem>, mode: &str) -> Vec<RouteProbeItem> {
    let mode = normalize_route_mode(mode);

    // 自动模式下，若 GitHub 官方直连同样双轮稳定且与最快代理差距在 120ms 内，轻微偏向官方直连
    let best_proxy_score = items
        .iter()
        .filter(|r| r.kind != "direct" && r.reachable && r.success_count >= 2)
        .map(|r| r.score)
        .min();

    let effective_key = |r: &RouteProbeItem| -> (u8, u8, u64) {
        // tier 0: 可用且具备完整清单；tier 1: 可达但清单 404；tier 2: 不可达
        let health_tier = if r.reachable && r.manifest_ready {
            0
        } else if r.reachable {
            1
        } else {
            2
        };
        let mode_tier = match mode {
            "proxy" => {
                if r.kind == "direct" {
                    1
                } else {
                    0
                }
            }
            "direct" => {
                if r.kind == "direct" {
                    0
                } else {
                    1
                }
            }
            _ => 0,
        };
        let adjusted_score = if mode == "auto"
            && r.kind == "direct"
            && r.reachable
            && r.success_count >= 2
            && best_proxy_score
                .map(|bp| r.score <= bp.saturating_add(120))
                .unwrap_or(false)
        {
            r.score.saturating_sub(120)
        } else {
            r.score
        };
        (health_tier, mode_tier, adjusted_score)
    };

    items.sort_by_key(effective_key);
    items
}

/// 校验响应文本是否为合法 Tauri updater `latest.json`（拦截代理站点返回 HTML 错误页）
fn is_valid_manifest_json(text: &str) -> bool {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(text) else {
        return false;
    };
    val.get("version").and_then(|v| v.as_str()).is_some()
        && val.get("platforms").and_then(|v| v.as_object()).is_some()
}

/// 对单条线路执行双轮测速（第 1 轮冷连 + 第 2 轮复用连接检验稳定性与抖动）
async fn probe_one(spec: RouteSpec) -> RouteProbeItem {
    let client = probe_client();
    let url = match apply_mirror_prefix(GITHUB_LATEST_JSON, &spec.prefix) {
        Ok(u) => u,
        Err(e) => {
            return RouteProbeItem {
                id: spec.id,
                label: spec.label,
                kind: spec.kind,
                reachable: false,
                manifest_ready: false,
                success_count: 0,
                total_probes: 2,
                avg_ms: None,
                jitter_ms: None,
                stability: 0,
                score: u64::MAX,
                error: Some(e),
            };
        }
    };

    let mut samples: Vec<u64> = Vec::with_capacity(2);
    let mut manifest_ready = false;
    let mut last_err: Option<String> = None;

    for round in 0..2u8 {
        let start = Instant::now();
        let res = client
            .get(url.clone())
            .header("Cache-Control", "no-cache")
            .header("Accept", "application/json")
            .send()
            .await;
        match res {
            Ok(resp) => {
                let status = resp.status();
                let elapsed = start.elapsed().as_millis().max(1) as u64;
                if status.is_success() {
                    match resp.text().await {
                        Ok(body) if is_valid_manifest_json(&body) => {
                            samples.push(elapsed);
                            manifest_ready = true;
                        }
                        Ok(_) => {
                            last_err = Some("节点返回了非预期内容（可能被劫持或维护中）".into());
                            break;
                        }
                        Err(e) => {
                            last_err = Some(format!("读取响应失败：{}", e));
                            if round == 0 {
                                break;
                            }
                        }
                    }
                } else if status.as_u16() == 404 {
                    // 仓库尚未发布含 latest.json 的版本时，404 依然说明连通正常
                    samples.push(elapsed);
                    last_err = Some("仓库尚未发布更新清单（HTTP 404）".into());
                } else {
                    last_err = Some(format!("HTTP {}", status.as_u16()));
                    if round == 0 {
                        break;
                    }
                }
            }
            Err(e) => {
                last_err = Some(if e.is_timeout() {
                    "连接超时".into()
                } else if e.is_connect() {
                    "无法建立连接".into()
                } else {
                    format!("请求失败：{}", e)
                });
                if round == 0 {
                    break;
                }
            }
        }
    }

    let reachable = !samples.is_empty();
    let success_count = samples.len() as u8;
    let (avg_ms, jitter_ms, stability, score) = compute_route_metrics(&samples, 2);
    RouteProbeItem {
        id: spec.id,
        label: spec.label,
        kind: spec.kind,
        reachable,
        manifest_ready,
        success_count,
        total_probes: 2,
        avg_ms,
        jitter_ms,
        stability,
        score,
        error: if manifest_ready { None } else { last_err },
    }
}

/// 并发探测所有分发线路，按速率与稳定性选出最佳排序
pub async fn probe_routes(
    state: &AppState,
    updater_state: &UpdaterState,
    force: bool,
) -> (RouteProbeReport, Vec<RouteSpec>) {
    let settings = read_settings(state);
    if !force {
        if let Ok(guard) = updater_state.probe_cache.lock() {
            if let Some(cached) = guard.as_ref() {
                if cached.at.elapsed() < PROBE_CACHE_TTL
                    && cached.mode == settings.route_mode
                    && cached.custom_mirror == settings.custom_mirror
                {
                    return (cached.report.clone(), cached.ranked_specs.clone());
                }
            }
        }
    }

    let specs = candidate_routes(&settings.custom_mirror);
    let mut set = JoinSet::new();
    for spec in specs.iter().cloned() {
        set.spawn(async move { probe_one(spec).await });
    }
    let mut results = Vec::with_capacity(specs.len());
    while let Some(res) = set.join_next().await {
        if let Ok(item) = res {
            results.push(item);
        }
    }

    let ranked = rank_routes(results, &settings.route_mode);
    let ranked_specs: Vec<RouteSpec> = ranked
        .iter()
        .filter_map(|item| specs.iter().find(|s| s.id == item.id).cloned())
        .collect();

    let (selected_id, selected_label) = ranked
        .first()
        .map(|r| (r.id.clone(), r.label.clone()))
        .unwrap_or_else(|| ("direct".into(), "GitHub 官方直连".into()));

    let report = RouteProbeReport {
        mode: settings.route_mode.clone(),
        selected_id,
        selected_label,
        probed_at: crate::domain::song::now_secs(),
        routes: ranked,
    };

    if let Ok(mut guard) = updater_state.probe_cache.lock() {
        *guard = Some(CachedProbe {
            at: Instant::now(),
            mode: settings.route_mode,
            custom_mirror: settings.custom_mirror,
            report: report.clone(),
            ranked_specs: ranked_specs.clone(),
        });
    }

    (report, ranked_specs)
}

/// 使用最优线路检查更新（内部调用官方 `tauri-plugin-updater` 校验并解析版本）
pub async fn check_for_update(
    app: &AppHandle,
    state: &AppState,
    updater_state: &UpdaterState,
    force_probe: bool,
) -> Result<UpdateCheckResult, String> {
    let settings = read_settings(state);
    let (report, ranked_specs) = probe_routes(state, updater_state, force_probe).await;
    let current_version = env!("CARGO_PKG_VERSION").to_string();

    // 所有可达线路都只返回 404（尚未发布带 latest.json 的版本）
    let any_manifest = report.routes.iter().any(|r| r.manifest_ready);
    let any_reachable = report.routes.iter().any(|r| r.reachable);
    let selected = report.routes.first();
    let selected_id = selected
        .map(|r| r.id.clone())
        .unwrap_or_else(|| report.selected_id.clone());
    let selected_label = selected
        .map(|r| r.label.clone())
        .unwrap_or_else(|| report.selected_label.clone());
    let selected_ms = selected.and_then(|r| r.avg_ms);

    if !any_reachable {
        return Err("国内加速源与 GitHub 直连均暂时无法连通，请检查网络或稍后重试".into());
    }
    if !any_manifest {
        return Ok(UpdateCheckResult {
            has_update: false,
            current_version,
            version: None,
            body: None,
            pub_date: None,
            ignored: false,
            selected_route_id: selected_id,
            selected_route_label: selected_label,
            selected_route_ms: selected_ms,
            manifest_missing: true,
            probe_report: report,
        });
    }

    // 仅把确认可拉到合法清单的线路按最优顺序交给 tauri-plugin-updater
    let endpoints: Vec<Url> = report
        .routes
        .iter()
        .filter(|r| r.manifest_ready)
        .filter_map(|r| ranked_specs.iter().find(|s| s.id == r.id))
        .filter_map(|spec| apply_mirror_prefix(GITHUB_LATEST_JSON, &spec.prefix).ok())
        .collect();

    let updater = app
        .updater_builder()
        .endpoints(endpoints)
        .map_err(|e| format!("构造更新端点失败：{}", e))?
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| format!("初始化更新器失败：{}", e))?;

    let maybe_update = updater
        .check()
        .await
        .map_err(|e| format!("检查更新失败：{}", e))?;

    let Some(update) = maybe_update else {
        return Ok(UpdateCheckResult {
            has_update: false,
            current_version,
            version: None,
            body: None,
            pub_date: None,
            ignored: false,
            selected_route_id: selected_id,
            selected_route_label: selected_label,
            selected_route_ms: selected_ms,
            manifest_missing: false,
            probe_report: report,
        });
    };

    let version = update.version.clone();
    let body = update.body.clone();
    let pub_date = update.date.map(|d| d.to_string());
    let ignored = !settings.ignored_version.is_empty() && settings.ignored_version == version;
    let base_download_url = update.download_url.clone();

    // 缓存待下载更新；若版本号变化则清除旧的待安装缓存
    if let Ok(mut ready) = updater_state.ready_package.lock() {
        if ready.as_ref().map(|(u, _)| u.version.as_str()) != Some(version.as_str()) {
            *ready = None;
        }
    }
    if let Ok(mut pending) = updater_state.pending.lock() {
        *pending = Some(PendingUpdate {
            update,
            base_download_url,
            ranked_routes: ranked_specs,
        });
    }

    Ok(UpdateCheckResult {
        has_update: true,
        current_version,
        version: Some(version),
        body,
        pub_date,
        ignored,
        selected_route_id: selected_id,
        selected_route_label: selected_label,
        selected_route_ms: selected_ms,
        manifest_missing: false,
        probe_report: report,
    })
}

struct DownloadFlagGuard(Arc<AtomicBool>);
impl Drop for DownloadFlagGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// 按最优测速线路下载安装包并做 Minisign 签名校验；若首选节点中途失败自动平滑回退到下一健康线路
pub async fn download_update(
    app: &AppHandle,
    updater_state: &UpdaterState,
) -> Result<UpdateDownloadResult, String> {
    if updater_state.downloading.swap(true, Ordering::SeqCst) {
        return Err("正在下载更新，请勿重复操作".into());
    }
    let _guard = DownloadFlagGuard(updater_state.downloading.clone());

    let (base_update, base_url, routes) = {
        let guard = updater_state.pending.lock().map_err(|e| e.to_string())?;
        let Some(p) = guard.as_ref() else {
            return Err("当前没有可下载的更新，请先检查更新".into());
        };
        (
            p.update.clone(),
            p.base_download_url.clone(),
            p.ranked_routes.clone(),
        )
    };

    // 若已下载并校验过同一版本，直接复用
    if let Ok(ready) = updater_state.ready_package.lock() {
        if let Some((u, bytes)) = ready.as_ref() {
            if u.version == base_update.version {
                let first_route = routes.first();
                let rid = first_route.map(|r| r.id.clone()).unwrap_or_else(|| "direct".into());
                let rlabel = first_route
                    .map(|r| r.label.clone())
                    .unwrap_or_else(|| "GitHub 官方直连".into());
                let _ = app.emit_to(
                    crate::system::lifecycle::MAIN,
                    "update-progress",
                    UpdateProgressEvent {
                        stage: "ready".into(),
                        downloaded: bytes.len() as u64,
                        total: Some(bytes.len() as u64),
                        percent: 100.0,
                        speed_bps: 0,
                        route_id: rid.clone(),
                        route_label: rlabel.clone(),
                        message: None,
                    },
                );
                return Ok(UpdateDownloadResult {
                    version: u.version.clone(),
                    bytes_len: bytes.len(),
                    route_id: rid,
                    route_label: rlabel,
                });
            }
        }
    }

    let mut last_errors: Vec<String> = Vec::new();
    for route in &routes {
        let Ok(target_url) = apply_mirror_prefix(base_url.as_str(), &route.prefix) else {
            continue;
        };
        let mut candidate = base_update.clone();
        candidate.download_url = target_url;
        candidate.timeout = Some(Duration::from_secs(180));

        let app_ev = app.clone();
        let rid = route.id.clone();
        let rlabel = route.label.clone();
        let rid_done = rid.clone();
        let rlabel_done = rlabel.clone();
        let app_done = app.clone();

        let started = Instant::now();
        let downloaded = Arc::new(AtomicU64::new(0));
        let downloaded_chunk = downloaded.clone();
        let downloaded_done = downloaded.clone();
        let mut last_emit = Instant::now() - Duration::from_secs(1);

        let _ = app.emit_to(
            crate::system::lifecycle::MAIN,
            "update-progress",
            UpdateProgressEvent {
                stage: "downloading".into(),
                downloaded: 0,
                total: None,
                percent: 0.0,
                speed_bps: 0,
                route_id: rid.clone(),
                route_label: rlabel.clone(),
                message: None,
            },
        );

        let res = candidate
            .download(
                |chunk_len, total| {
                    let cur = downloaded_chunk
                        .fetch_add(chunk_len as u64, Ordering::Relaxed)
                        .saturating_add(chunk_len as u64);
                    let now = Instant::now();
                    let finished = total.map(|t| cur >= t).unwrap_or(false);
                    if finished || now.duration_since(last_emit) >= Duration::from_millis(80) {
                        last_emit = now;
                        let secs = started.elapsed().as_secs_f64().max(0.05);
                        let speed_bps = (cur as f64 / secs) as u64;
                        let percent = total
                            .filter(|t| *t > 0)
                            .map(|t| ((cur as f64 / t as f64) * 100.0).min(100.0))
                            .unwrap_or(0.0);
                        let _ = app_ev.emit_to(
                            crate::system::lifecycle::MAIN,
                            "update-progress",
                            UpdateProgressEvent {
                                stage: "downloading".into(),
                                downloaded: cur,
                                total,
                                percent,
                                speed_bps,
                                route_id: rid.clone(),
                                route_label: rlabel.clone(),
                                message: None,
                            },
                        );
                    }
                },
                || {
                    let cur = downloaded_done.load(Ordering::Relaxed);
                    let _ = app_done.emit_to(
                        crate::system::lifecycle::MAIN,
                        "update-progress",
                        UpdateProgressEvent {
                            stage: "verifying".into(),
                            downloaded: cur,
                            total: Some(cur),
                            percent: 100.0,
                            speed_bps: 0,
                            route_id: rid_done,
                            route_label: rlabel_done,
                            message: Some("正在校验 Ed25519 数字签名…".into()),
                        },
                    );
                },
            )
            .await;

        match res {
            Ok(bytes) => {
                let bytes_len = bytes.len();
                let version = candidate.version.clone();
                if let Ok(mut ready) = updater_state.ready_package.lock() {
                    *ready = Some((candidate, bytes));
                }
                let _ = app.emit_to(
                    crate::system::lifecycle::MAIN,
                    "update-progress",
                    UpdateProgressEvent {
                        stage: "ready".into(),
                        downloaded: bytes_len as u64,
                        total: Some(bytes_len as u64),
                        percent: 100.0,
                        speed_bps: 0,
                        route_id: route.id.clone(),
                        route_label: route.label.clone(),
                        message: Some("签名校验通过，已准备就绪".into()),
                    },
                );
                return Ok(UpdateDownloadResult {
                    version,
                    bytes_len,
                    route_id: route.id.clone(),
                    route_label: route.label.clone(),
                });
            }
            Err(e) => {
                eprintln!("[updater] 线路 {} 下载或验签失败：{}，尝试下一线路", route.label, e);
                last_errors.push(format!("{}：{}", route.label, e));
            }
        }
    }

    let summary = format!("所有更新线路均下载失败（{}）", last_errors.join("；"));
    let _ = app.emit_to(
        crate::system::lifecycle::MAIN,
        "update-progress",
        UpdateProgressEvent {
            stage: "error".into(),
            downloaded: 0,
            total: None,
            percent: 0.0,
            speed_bps: 0,
            route_id: String::new(),
            route_label: String::new(),
            message: Some(summary.clone()),
        },
    );
    Err(summary)
}

/// 优雅关闭音频、保存播放进度与窗口、刷盘 SQLite WAL，然后启动 NSIS 覆盖安装并自动重启
pub fn install_ready_update(
    app: &AppHandle,
    state: &AppState,
    updater_state: &UpdaterState,
) -> Result<(), String> {
    let (update, bytes) = {
        let mut guard = updater_state
            .ready_package
            .lock()
            .map_err(|e| e.to_string())?;
        guard
            .take()
            .ok_or_else(|| "尚未完成更新包下载，请先下载更新".to_string())?
    };

    // 先做一次签名确认：若失败放回并直接报错，不中断当前播放
    if let Err(e) = update.verify(&bytes) {
        return Err(format!("安装包数字签名校验未通过，已中止安装：{}", e));
    }

    // ---- 优雅清理，防止文件句柄占用或数据库未刷盘 ----
    crate::visualizer::analyzer::set_enabled(false);
    let ps = state.player_state();
    let _ = state.send_audio_sync(crate::audio::PlayerCommand::Stop);
    if let (Some(id), pos) = (ps.current_song_id, ps.position_ms) {
        if pos > 3_000 {
            if let Ok(conn) = state.db.conn.lock() {
                let _ = crate::database::repositories::track_position_repo::save(&conn, id, pos);
            }
        }
    }
    crate::system::window::save_main_window(app, state);
    if let Ok(conn) = state.db.conn.lock() {
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    }
    crate::system::mini::hide(app);
    crate::system::shutdown();

    // Windows 上 update.install 会拉起 NSIS passive 安装器并在安装完成后自动重启应用
    if let Err(e) = update.install(&bytes) {
        return Err(format!("启动更新安装程序失败：{}", e));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_mirror_prefix_enforces_https_and_trailing_slash() {
        assert_eq!(normalize_mirror_prefix("").unwrap(), "");
        assert_eq!(normalize_mirror_prefix("   ").unwrap(), "");
        assert_eq!(
            normalize_mirror_prefix("https://gh-proxy.com").unwrap(),
            "https://gh-proxy.com/"
        );
        assert_eq!(
            normalize_mirror_prefix("https://gh-proxy.com///").unwrap(),
            "https://gh-proxy.com/"
        );
        assert!(normalize_mirror_prefix("http://insecure.example.com").is_err());
        assert!(normalize_mirror_prefix("not-a-url").is_err());
    }

    #[test]
    fn apply_mirror_prefix_rewrites_without_double_prefix() {
        let raw = "https://github.com/leye123/RustMusic/releases/download/v0.7.0/RustMusic_0.7.0_x64-setup.exe";
        assert_eq!(apply_mirror_prefix(raw, "").unwrap().as_str(), raw);
        let proxied = apply_mirror_prefix(raw, "https://edgeone.gh-proxy.com/").unwrap();
        assert_eq!(
            proxied.as_str(),
            "https://edgeone.gh-proxy.com/https://github.com/leye123/RustMusic/releases/download/v0.7.0/RustMusic_0.7.0_x64-setup.exe"
        );
        // 避免重复拼接前缀
        let again = apply_mirror_prefix(proxied.as_str(), "https://edgeone.gh-proxy.com").unwrap();
        assert_eq!(again.as_str(), proxied.as_str());
    }

    #[test]
    fn compute_route_metrics_prefers_stable_two_round_over_flaky_one_round() {
        let (avg_ok, jitter_ok, stab_ok, score_ok) = compute_route_metrics(&[320, 340], 2);
        let (avg_flaky, _, stab_flaky, score_flaky) = compute_route_metrics(&[180], 2);
        assert_eq!(avg_ok, Some(330));
        assert_eq!(jitter_ok, Some(20));
        assert!(stab_ok >= 95);
        assert_eq!(avg_flaky, Some(180));
        assert_eq!(stab_flaky, 45);
        assert!(score_ok < score_flaky, "双轮稳定节点必须优于单轮丢包节点");

        let (_, _, stab_dead, score_dead) = compute_route_metrics(&[], 2);
        assert_eq!(stab_dead, 0);
        assert_eq!(score_dead, u64::MAX);
    }

    #[test]
    fn rank_routes_selects_fastest_stable_in_auto_and_respects_manual_modes() {
        let mk = |id: &str, kind: &str, samples: &[u64]| {
            let (avg_ms, jitter_ms, stability, score) = compute_route_metrics(samples, 2);
            RouteProbeItem {
                id: id.into(),
                label: id.into(),
                kind: kind.into(),
                reachable: !samples.is_empty(),
                manifest_ready: !samples.is_empty(),
                success_count: samples.len() as u8,
                total_probes: 2,
                avg_ms,
                jitter_ms,
                stability,
                score,
                error: None,
            }
        };

        // 场景 1：国内代理显著更快（300ms vs 1000ms）→ auto 选国内代理
        let list = vec![
            mk("direct", "direct", &[1020, 980]),
            mk("proxy-edgeone", "proxy", &[300, 310]),
            mk("proxy-hk", "proxy", &[700, 720]),
        ];
        let auto = rank_routes(list.clone(), "auto");
        assert_eq!(auto[0].id, "proxy-edgeone");
        // 手动 direct 模式 → 即使慢也排第一，代理作为回退
        let direct = rank_routes(list.clone(), "direct");
        assert_eq!(direct[0].id, "direct");
        assert_eq!(direct[1].id, "proxy-edgeone");

        // 场景 2：GitHub 直连同样很快且稳定（与代理差距 <= 120ms）→ auto 优先官方直连
        let close = vec![
            mk("proxy-edgeone", "proxy", &[260, 270]),
            mk("direct", "direct", &[320, 330]),
        ];
        let auto_close = rank_routes(close.clone(), "auto");
        assert_eq!(auto_close[0].id, "direct");
        // 手动 proxy 模式仍优先代理
        let proxy_only = rank_routes(close, "proxy");
        assert_eq!(proxy_only[0].id, "proxy-edgeone");
    }

    #[test]
    fn is_valid_manifest_json_rejects_html_error_pages() {
        assert!(!is_valid_manifest_json("<html><body>502 Bad Gateway</body></html>"));
        assert!(!is_valid_manifest_json("{}"));
        assert!(is_valid_manifest_json(
            r#"{"version":"0.7.0","platforms":{"windows-x86_64":{"url":"https://example.com/a.exe","signature":"sig"}}}"#
        ));
    }
}
