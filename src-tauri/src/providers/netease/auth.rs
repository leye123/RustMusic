//! 网易云音乐原生社区协议客户端与二维码扫码登录会话管理。
//!
//! - 仅采用**二维码扫码登录**（`/api/login/qrcode/unikey` → 本地渲染二维码 → 轮询
//!   `/api/login/qrcode/client/login` 获取 `MUSIC_U` Cookie → `/api/nuser/account/get` 拉取账号与 VIP）；
//! - 所有通信 100% 走 HTTPS (`https://interfacepc.music.163.com/eapi/...`)；
//! - `MUSIC_U` 等凭据仅存后端内存与 Windows DPAPI 加密文件 (`netease_session.json`)，
//!   绝不返回前端、绝不明文落盘 SQLite。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::RwLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use rand::Rng;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::crypto;
use crate::providers::errors::{ProviderError, Result};
use crate::providers::kugou::community_auth::{
    LoginResult, QrCheckResult, QrCodeInfo, QrCodeState, SessionStatus,
};

pub(crate) const EAPI_HOST: &str = "https://interfacepc.music.163.com";
const DESKTOP_UA: &str = "Mozilla/5.0 (Windows NT 10.0; WOW64) AppleWebKit/537.36 (KHTML, like Gecko) Safari/537.36 Chrome/91.0.4472.164 NeteaseMusicDesktop/3.1.29.205117";
const APP_VER: &str = "3.1.17.204416";
const OS_VER: &str = "Microsoft-Windows-10-Professional-build-19045-64bit";
/// 后台静默续期周期（3 天）：定期刷新服务端会话并接住轮换的 MUSIC_U Cookie
const AUTO_REFRESH_INTERVAL_SECS: u64 = 3 * 24 * 3600;

#[derive(Debug, Clone, Default)]
struct NeteaseCredentials {
    music_u: Option<String>,
    csrf: Option<String>,
    nmtid: Option<String>,
    device_id: String,
    user_id: Option<i64>,
    user_name: Option<String>,
    vip_type: Option<i64>,
    token_refreshed_at: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredSession {
    music_u: String,
    #[serde(default)]
    csrf: Option<String>,
    #[serde(default)]
    nmtid: Option<String>,
    #[serde(default)]
    device_id: Option<String>,
    user_id: Option<i64>,
    user_name: Option<String>,
    vip_type: Option<i64>,
    #[serde(default)]
    token_refreshed_at: Option<u64>,
}

/// 磁盘会话包装：DPAPI 加密 `MUSIC_U` 等凭据
#[derive(Debug, Serialize, Deserialize)]
struct ProtectedSessionFile {
    v: u8,
    encrypted: String,
}

fn generate_device_id() -> String {
    let mut rng = rand::thread_rng();
    let mut bytes = [0u8; 16];
    rng.fill(&mut bytes);
    hex::encode_upper(bytes)
}

fn now_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 从 `Set-Cookie` 响应头中安全提取有效 Cookie 值：
/// - 仅解析首个分号前的 `name=value`，忽略后续属性段
/// - 拒绝空值、`deleted`、`null`、短于 `min_len` 的值
/// - 拒绝服务端用于删除 Cookie 的 `Max-Age=0` / `Expires=...1970...` 头
fn extract_valid_set_cookie(set_cookies: &[String], name: &str, min_len: usize) -> Option<String> {
    let prefix = format!("{}=", name);
    for raw in set_cookies {
        let mut parts = raw.split(';');
        let Some(first) = parts.next() else {
            continue;
        };
        let Some(val_raw) = first.trim().strip_prefix(&prefix) else {
            continue;
        };
        let val = val_raw.trim().trim_matches('"');
        if val.len() < min_len
            || val.eq_ignore_ascii_case("deleted")
            || val.eq_ignore_ascii_case("null")
        {
            continue;
        }
        let mut clearing = false;
        for attr in parts {
            let trimmed = attr.trim();
            if let Some((k, v)) = trimmed.split_once('=') {
                if k.trim().eq_ignore_ascii_case("max-age") {
                    if v.trim().parse::<i64>().map(|n| n <= 0).unwrap_or(false) {
                        clearing = true;
                        break;
                    }
                } else if k.trim().eq_ignore_ascii_case("expires") && v.contains("1970") {
                    clearing = true;
                    break;
                }
            }
        }
        if !clearing {
            return Some(val.to_string());
        }
    }
    None
}

/// 网易云社区协议认证与请求客户端
pub struct NeteaseAuth {
    enabled: AtomicBool,
    creds: RwLock<NeteaseCredentials>,
    data_dir: RwLock<Option<PathBuf>>,
    client: reqwest::Client,
}

impl NeteaseAuth {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(18))
            .connect_timeout(Duration::from_secs(8))
            // 收紧空闲连接回收时间，早于网易云网关 30–60s 的单方面断连窗口，
            // 避免同步后静置片刻再点播放时复用半死 Keep-Alive 连接触发重置。
            .pool_idle_timeout(Duration::from_secs(20))
            .tcp_keepalive(Duration::from_secs(15))
            .user_agent(DESKTOP_UA)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            enabled: AtomicBool::new(true),
            creds: RwLock::new(NeteaseCredentials {
                device_id: generate_device_id(),
                ..Default::default()
            }),
            data_dir: RwLock::new(None),
            client,
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::SeqCst)
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::SeqCst);
        if !enabled {
            self.logout();
        }
    }

    fn ensure_enabled(&self) -> Result<()> {
        if !self.is_enabled() {
            return Err(ProviderError::AuthRequired(
                "网易云社区接口登录未启用，请先在网易云音乐页开启".into(),
            ));
        }
        Ok(())
    }

    fn session_file(&self) -> Option<PathBuf> {
        self.data_dir
            .read()
            .ok()
            .and_then(|g| g.as_ref().map(|d| d.join("netease_session.json")))
    }

    /// 绑定数据目录并尝试恢复上次加密保存的登录会话
    pub fn init_data_dir(&self, dir: PathBuf) {
        if let Ok(mut slot) = self.data_dir.write() {
            *slot = Some(dir);
        }
        self.load_session();
    }

    fn load_session(&self) {
        let Some(path) = self.session_file() else {
            return;
        };
        let Ok(raw) = std::fs::read_to_string(&path) else {
            return;
        };
        let parsed: Option<StoredSession> =
            if let Ok(wrapped) = serde_json::from_str::<ProtectedSessionFile>(&raw) {
                base64::engine::general_purpose::STANDARD
                    .decode(wrapped.encrypted.trim())
                    .ok()
                    .and_then(|cipher| crate::system::secure::unprotect(&cipher))
                    .and_then(|plain| serde_json::from_slice(&plain).ok())
            } else {
                serde_json::from_str(&raw).ok()
            };

        let Some(s) = parsed else {
            return;
        };
        if s.music_u.trim().is_empty() {
            return;
        }
        if let Ok(mut c) = self.creds.write() {
            c.music_u = Some(s.music_u);
            c.csrf = s.csrf;
            c.nmtid = s.nmtid;
            if let Some(dev) = s.device_id.filter(|d| !d.is_empty()) {
                c.device_id = dev;
            }
            c.user_id = s.user_id;
            c.user_name = s.user_name;
            c.vip_type = s.vip_type;
            c.token_refreshed_at = s.token_refreshed_at;
        }
    }

    fn save_session(&self) {
        let Some(path) = self.session_file() else {
            return;
        };
        let snapshot = {
            let Ok(c) = self.creds.read() else { return };
            let Some(music_u) = c.music_u.clone() else {
                return;
            };
            StoredSession {
                music_u,
                csrf: c.csrf.clone(),
                nmtid: c.nmtid.clone(),
                device_id: Some(c.device_id.clone()),
                user_id: c.user_id,
                user_name: c.user_name.clone(),
                vip_type: c.vip_type,
                token_refreshed_at: c.token_refreshed_at,
            }
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let Ok(plain) = serde_json::to_vec(&snapshot) else {
            return;
        };
        let Some(cipher) = crate::system::secure::protect(&plain) else {
            return;
        };
        let encrypted = base64::engine::general_purpose::STANDARD.encode(&cipher);
        let wrapped = ProtectedSessionFile { v: 1, encrypted };
        if let Ok(text) = serde_json::to_string_pretty(&wrapped) {
            let _ = std::fs::write(&path, text);
        }
    }

    pub fn has_session(&self) -> bool {
        self.creds
            .read()
            .map(|c| c.music_u.as_deref().map(|s| !s.is_empty()).unwrap_or(false))
            .unwrap_or(false)
    }

    pub fn session_info(&self) -> Option<(i64, String)> {
        let c = self.creds.read().ok()?;
        c.music_u.as_ref()?;
        Some((
            c.user_id.unwrap_or(0),
            c.user_name.clone().unwrap_or_default(),
        ))
    }

    pub fn user_id(&self) -> Option<i64> {
        self.creds.read().ok().and_then(|c| c.user_id).filter(|id| *id > 0)
    }

    pub fn vip_type(&self) -> Option<i64> {
        self.creds.read().ok().and_then(|c| c.vip_type)
    }

    pub fn is_vip(&self) -> bool {
        self.vip_type().unwrap_or(0) > 0
    }

    pub fn logout(&self) {
        if let Ok(mut c) = self.creds.write() {
            let dev = if c.device_id.is_empty() {
                generate_device_id()
            } else {
                c.device_id.clone()
            };
            *c = NeteaseCredentials {
                device_id: dev,
                ..Default::default()
            };
        }
        if let Some(path) = self.session_file() {
            let _ = std::fs::remove_file(path);
        }
    }

    /// 吸收响应头中的 `Set-Cookie`：
    /// - 始终补录 `NMTID` 降低风控概率；
    /// - 已登录且接口返回业务 `code=200`（`rotate_session == true`）时，自动接住服务端轮换下发的新
    ///   `MUSIC_U` 与 `__csrf` 并立即 DPAPI 加密落盘，避免老 Cookie 过期却未同步到本地。
    fn absorb_response_cookies(&self, set_cookies: &[String], rotate_session: bool) -> bool {
        if set_cookies.is_empty() {
            return false;
        }
        let new_nmtid = extract_valid_set_cookie(set_cookies, "NMTID", 1);
        let new_music_u = if rotate_session {
            extract_valid_set_cookie(set_cookies, "MUSIC_U", 16)
        } else {
            None
        };
        let new_csrf = if rotate_session {
            extract_valid_set_cookie(set_cookies, "__csrf", 1)
        } else {
            None
        };

        let mut should_persist = false;
        if let Ok(mut c) = self.creds.write() {
            let logged_in = c.music_u.as_deref().map(|s| !s.is_empty()).unwrap_or(false);
            if let Some(nm) = new_nmtid {
                if c.nmtid.as_deref() != Some(nm.as_str()) {
                    c.nmtid = Some(nm);
                    if logged_in {
                        should_persist = true;
                    }
                }
            }
            if logged_in && rotate_session {
                if let Some(mu) = new_music_u {
                    if c.music_u.as_deref() != Some(mu.as_str()) {
                        c.music_u = Some(mu);
                        c.token_refreshed_at = Some(now_secs());
                        should_persist = true;
                    }
                }
                if let Some(cs) = new_csrf {
                    if c.csrf.as_deref() != Some(cs.as_str()) {
                        c.csrf = Some(cs);
                        should_persist = true;
                    }
                }
            }
        }
        if should_persist {
            self.save_session();
        }
        should_persist
    }

    /// 发送网易云标准 `eapi` POST 请求（全程 HTTPS），返回 `(JSON 响应体, Set-Cookie 列表)`
    pub(crate) async fn eapi_post(
        &self,
        api_path: &str,
        mut data: serde_json::Map<String, Value>,
    ) -> Result<(Value, Vec<String>)> {
        let (music_u, csrf, nmtid, device_id) = {
            let c = self
                .creds
                .read()
                .map_err(|e| ProviderError::Other(e.to_string()))?;
            (
                c.music_u.clone(),
                c.csrf.clone().unwrap_or_default(),
                c.nmtid.clone(),
                c.device_id.clone(),
            )
        };

        let seq: u16 = rand::thread_rng().gen_range(0..1000);
        let request_id = format!("{}_{:04}", now_millis(), seq);
        let build_ver = now_secs().to_string();

        let mut header_obj = serde_json::Map::new();
        header_obj.insert("osver".into(), json!(OS_VER));
        header_obj.insert("deviceId".into(), json!(device_id));
        header_obj.insert("os".into(), json!("pc"));
        header_obj.insert("appver".into(), json!(APP_VER));
        header_obj.insert("versioncode".into(), json!("140"));
        header_obj.insert("mobilename".into(), json!(""));
        header_obj.insert("buildver".into(), json!(build_ver));
        header_obj.insert("resolution".into(), json!("1920x1080"));
        header_obj.insert("__csrf".into(), json!(csrf));
        header_obj.insert("channel".into(), json!("netease"));
        header_obj.insert("requestId".into(), json!(request_id));
        if let Some(ref mu) = music_u {
            header_obj.insert("MUSIC_U".into(), json!(mu));
        }
        if let Some(ref nm) = nmtid {
            header_obj.insert("NMTID".into(), json!(nm));
        }

        let cookie_header: String = header_obj
            .iter()
            .filter_map(|(k, v)| v.as_str().map(|s| format!("{}={}", k, s)))
            .collect::<Vec<_>>()
            .join("; ");

        let header_json_str = serde_json::to_string(&header_obj)
            .map_err(|e| ProviderError::Other(format!("序列化请求头失败: {}", e)))?;
        data.insert("e_r".into(), json!(false));
        data.insert("header".into(), json!(header_json_str));

        let body_json = serde_json::to_string(&data)
            .map_err(|e| ProviderError::Other(format!("序列化请求体失败: {}", e)))?;
        let encrypted_params = crypto::eapi_encrypt(api_path, &body_json);

        let sub_path = api_path.strip_prefix("/api/").unwrap_or(api_path);
        let url = format!("{}/eapi/{}", EAPI_HOST, sub_path);

        // 网易云网关常单方面关闭空闲 Keep-Alive 连接，而 HTTP 客户端不会自动重试 POST。
        // 这里对传输层异常（连接重置 / 读取中断 / 临时 5xx）自动退避重试一次，
        // 彻底避免同步后首次播放命中陈旧连接而报网络异常。
        let mut last_err: Option<ProviderError> = None;
        for attempt in 0..2 {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_millis(120)).await;
            }
            let resp = match self
                .client
                .post(&url)
                .header("Cookie", &cookie_header)
                .header("Referer", "https://music.163.com")
                .form(&[("params", encrypted_params.as_str())])
                .send()
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("[netease] 请求 {} 第 {} 次连接异常: {}", api_path, attempt + 1, e);
                    last_err = Some(ProviderError::Network(format!("请求网易云接口失败: {}", e)));
                    continue;
                }
            };

            let status = resp.status();
            let set_cookies: Vec<String> = resp
                .headers()
                .get_all(reqwest::header::SET_COOKIE)
                .iter()
                .filter_map(|v| v.to_str().ok().map(|s| s.to_string()))
                .collect();

            let text = match resp.text().await {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("[netease] 读取 {} 第 {} 次响应异常: {}", api_path, attempt + 1, e);
                    last_err = Some(ProviderError::Network(format!("读取网易云响应失败: {}", e)));
                    continue;
                }
            };

            if status.is_server_error() {
                last_err = Some(ProviderError::Network(format!(
                    "网易云服务端临时异常 HTTP {}",
                    status.as_u16()
                )));
                continue;
            }
            if !status.is_success() {
                return Err(ProviderError::Network(format!(
                    "网易云接口返回 HTTP {}",
                    status.as_u16()
                )));
            }

            let json_val: Value = serde_json::from_str(&text)
                .map_err(|_| ProviderError::Other("网易云返回了非 JSON 响应".into()))?;
            let ok_200 = json_val.get("code").and_then(|v| v.as_i64()) == Some(200);
            self.absorb_response_cookies(&set_cookies, ok_200);
            return Ok((json_val, set_cookies));
        }

        Err(last_err.unwrap_or_else(|| ProviderError::Network("请求网易云接口失败".into())))
    }

    /// 申请网易云登录二维码（生成本地高清矢量 SVG 二维码）
    pub async fn get_qr_code(&self) -> Result<QrCodeInfo> {
        self.ensure_enabled()?;
        let mut data = serde_json::Map::new();
        data.insert("type".into(), json!(3));

        let (body, _) = self.eapi_post("/api/login/qrcode/unikey", data).await?;
        let code = body.get("code").and_then(|v| v.as_i64()).unwrap_or(-1);
        let unikey = body
            .get("unikey")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let Some(key) = unikey else {
            return Err(ProviderError::Other(format!(
                "申请网易云二维码失败（code={}）",
                code
            )));
        };

        let qr_url = format!("https://music.163.com/login?codekey={}", key);
        let qr_img = crypto::render_qr_svg_data_url(&qr_url).map_err(ProviderError::Other)?;

        Ok(QrCodeInfo {
            qr_code: key,
            qr_url: Some(qr_url),
            qr_img: Some(qr_img),
            expire_secs: Some(180),
        })
    }

    /// 轮询网易云二维码扫码状态；确认后保存 `MUSIC_U` 并拉取账号与黑胶 VIP 信息
    pub async fn check_qr_code(&self, info: &QrCodeInfo) -> Result<QrCheckResult> {
        self.ensure_enabled()?;
        let mut data = serde_json::Map::new();
        data.insert("key".into(), json!(info.qr_code));
        data.insert("type".into(), json!(3));

        let (body, set_cookies) = self
            .eapi_post("/api/login/qrcode/client/login", data)
            .await?;
        let code = body.get("code").and_then(|v| v.as_i64()).unwrap_or(-1);
        let msg = body
            .get("message")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());

        match code {
            800 => Ok(QrCheckResult {
                state: QrCodeState::Expired,
                login_result: None,
                message: Some(msg.unwrap_or_else(|| "二维码已过期，请刷新重试".into())),
            }),
            801 => Ok(QrCheckResult {
                state: QrCodeState::Waiting,
                login_result: None,
                message: Some(msg.unwrap_or_else(|| "等待扫码".into())),
            }),
            802 => {
                let nick = body
                    .get("nickname")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty());
                Ok(QrCheckResult {
                    state: QrCodeState::Scanned,
                    login_result: None,
                    message: Some(match nick {
                        Some(n) => format!("已扫码（{}），请在手机网易云 App 上确认登录", n),
                        None => "已扫码，请在手机网易云 App 上确认登录".into(),
                    }),
                })
            }
            803 => {
                let music_u = extract_valid_set_cookie(&set_cookies, "MUSIC_U", 1);
                let csrf = extract_valid_set_cookie(&set_cookies, "__csrf", 1);
                let Some(mu) = music_u else {
                    return Ok(QrCheckResult {
                        state: QrCodeState::Error,
                        login_result: None,
                        message: Some("登录已确认但未收到有效 Cookie（MUSIC_U），请刷新二维码重试".into()),
                    });
                };
                if let Ok(mut c) = self.creds.write() {
                    c.music_u = Some(mu);
                    if csrf.is_some() {
                        c.csrf = csrf;
                    }
                    c.token_refreshed_at = Some(now_secs());
                }
                // 拉取完整账号资料与黑胶 VIP 状态
                let _ = self.refresh_account_profile().await;
                self.save_session();

                let (uid, uname, vip) = self
                    .creds
                    .read()
                    .map(|c| (c.user_id, c.user_name.clone(), c.vip_type))
                    .unwrap_or((None, None, None));

                Ok(QrCheckResult {
                    state: QrCodeState::Confirmed,
                    login_result: Some(LoginResult {
                        success: true,
                        token: None, // 绝不返回前端
                        user_id: uid,
                        user_name: uname,
                        vip_type: vip,
                        message: Some("网易云扫码登录成功".into()),
                    }),
                    message: Some("扫码登录成功".into()),
                })
            }
            _ => Ok(QrCheckResult {
                state: QrCodeState::Error,
                login_result: None,
                message: Some(
                    msg.unwrap_or_else(|| format!("二维码状态异常（code={}）", code)),
                ),
            }),
        }
    }

    /// 调 `/api/nuser/account/get` 拉取并刷新当前登录账号的 `userId` / 昵称 / `vipType`
    pub async fn refresh_account_profile(&self) -> Result<(i64, String, i64)> {
        if !self.has_session() {
            return Err(ProviderError::AuthRequired("尚未登录网易云账号".into()));
        }
        let (body, _) = self
            .eapi_post("/api/nuser/account/get", serde_json::Map::new())
            .await?;
        let code = body.get("code").and_then(|v| v.as_i64()).unwrap_or(-1);
        if code != 200 {
            return Err(ProviderError::Unauthorized(format!(
                "获取网易云账号信息失败（code={}）",
                code
            )));
        }
        let account = body.get("account").filter(|v| !v.is_null());
        let profile = body.get("profile").filter(|v| !v.is_null());
        let Some(uid) = account
            .and_then(|a| a.get("id"))
            .and_then(|v| v.as_i64())
            .filter(|id| *id > 0)
        else {
            return Err(ProviderError::Unauthorized(
                "网易云登录已过期，请重新扫码登录".into(),
            ));
        };
        let nickname = profile
            .and_then(|p| p.get("nickname"))
            .and_then(|v| v.as_str())
            .unwrap_or("网易云用户")
            .to_string();
        let vip_type = profile
            .and_then(|p| p.get("vipType"))
            .and_then(|v| v.as_i64())
            .or_else(|| account.and_then(|a| a.get("vipType")).and_then(|v| v.as_i64()))
            .unwrap_or(0);

        if let Ok(mut c) = self.creds.write() {
            c.user_id = Some(uid);
            c.user_name = Some(nickname.clone());
            c.vip_type = Some(vip_type);
        }
        self.save_session();
        Ok((uid, nickname, vip_type))
    }

    /// 主动调用 `/api/login/token/refresh` 续期网易云会话（服务端若下发新 `MUSIC_U` / `__csrf`
    /// 会由 `eapi_post` 自动吸收并 DPAPI 加密落盘；失败绝不清空本地凭据）
    pub async fn refresh_token(&self) -> Result<bool> {
        self.ensure_enabled()?;
        if !self.has_session() {
            return Err(ProviderError::AuthRequired("尚未登录网易云账号".into()));
        }
        let (body, _) = self
            .eapi_post("/api/login/token/refresh", serde_json::Map::new())
            .await?;
        let code = body.get("code").and_then(|v| v.as_i64()).unwrap_or(-1);
        if code == 200 {
            if let Ok(mut c) = self.creds.write() {
                c.token_refreshed_at = Some(now_secs());
            }
            self.save_session();
            return Ok(true);
        }
        if code == 301 {
            return Err(ProviderError::Unauthorized(
                "网易云登录已过期，请重新扫码登录".into(),
            ));
        }
        Err(ProviderError::Other(format!(
            "网易云刷新登录态失败（code={}）",
            code
        )))
    }

    /// 判断当前已保存的网易云会话是否到达定期静默续期窗口
    pub(crate) fn needs_auto_refresh(&self, now: u64) -> bool {
        if !self.is_enabled() {
            return false;
        }
        let Ok(c) = self.creds.read() else {
            return false;
        };
        if c.music_u.as_deref().map(|s| s.is_empty()).unwrap_or(true) {
            return false;
        }
        match c.token_refreshed_at {
            Some(ts) => now.saturating_sub(ts) >= AUTO_REFRESH_INTERVAL_SECS,
            // 升级前遗留会话没有记录刷新时间，首次联网静默续期一次以建立时间基线
            None => true,
        }
    }

    /// 若达到静默续期窗口则后台刷新一次登录态；失败绝不清空本地凭据
    pub async fn auto_refresh_if_due(&self) -> bool {
        if !self.needs_auto_refresh(now_secs()) {
            return false;
        }
        match self.refresh_token().await {
            Ok(_) => {
                eprintln!("[netease] 后台静默续期成功");
                true
            }
            Err(e) => {
                eprintln!("[netease] 后台静默续期未成功（本地会话已保留）：{}", e);
                false
            }
        }
    }

    /// 校验当前网易云会话有效性（不会在网络抖动时清空本地会话）
    pub async fn session_status(&self) -> SessionStatus {
        if !self.has_session() {
            return SessionStatus {
                logged_in: false,
                valid: false,
                user_id: None,
                user_name: None,
                vip_type: None,
                message: Some("尚未登录网易云账号".into()),
            };
        }
        match self.refresh_account_profile().await {
            Ok((uid, name, vip)) => {
                // 手动校验有效且已到续期周期时，顺带静默续期一次（失败不影响当前校验结果）
                if self.needs_auto_refresh(now_secs()) {
                    let _ = self.refresh_token().await;
                }
                SessionStatus {
                    logged_in: true,
                    valid: true,
                    user_id: Some(uid),
                    user_name: Some(name),
                    vip_type: Some(vip),
                    message: None,
                }
            }
            Err(ProviderError::Unauthorized(msg)) => {
                let (uid, name, vip) = self
                    .creds
                    .read()
                    .map(|c| (c.user_id, c.user_name.clone(), c.vip_type))
                    .unwrap_or((None, None, None));
                SessionStatus {
                    logged_in: true,
                    valid: false,
                    user_id: uid,
                    user_name: name,
                    vip_type: vip,
                    message: Some(msg),
                }
            }
            Err(e) => {
                let (uid, name, vip) = self
                    .creds
                    .read()
                    .map(|c| (c.user_id, c.user_name.clone(), c.vip_type))
                    .unwrap_or((None, None, None));
                SessionStatus {
                    logged_in: true,
                    valid: false,
                    user_id: uid,
                    user_name: name,
                    vip_type: vip,
                    message: Some(format!("校验失败（本地凭据已保留）：{}", e)),
                }
            }
        }
    }
}

impl Default for NeteaseAuth {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_valid_set_cookie_handles_rotation_and_rejects_deletions() {
        let valid_token = "00AABBCCDDEEFF112233445566778899";
        let headers = vec![
            format!(
                "MUSIC_U={}; Max-Age=1296000; Path=/; HttpOnly",
                valid_token
            ),
            "__csrf=abc123def; Path=/".to_string(),
        ];
        assert_eq!(
            extract_valid_set_cookie(&headers, "MUSIC_U", 16).as_deref(),
            Some(valid_token)
        );
        assert_eq!(
            extract_valid_set_cookie(&headers, "__csrf", 1).as_deref(),
            Some("abc123def")
        );

        // 服务端清空 Cookie 的各类形式均应被拒绝
        let clearing = vec![
            "MUSIC_U=; Max-Age=0; Path=/".to_string(),
            "MUSIC_U=deleted; Path=/".to_string(),
            "MUSIC_U=00AABBCCDDEEFF112233445566778899; Max-Age=0; Path=/".to_string(),
            "MUSIC_U=00AABBCCDDEEFF112233445566778899; Expires=Thu, 01 Jan 1970 00:00:00 GMT; Path=/".to_string(),
            "MUSIC_U=short; Path=/".to_string(),
        ];
        assert_eq!(extract_valid_set_cookie(&clearing, "MUSIC_U", 16), None);
    }

    #[test]
    fn absorb_response_cookies_rotates_and_persists_only_when_logged_in() {
        let dir = std::env::temp_dir().join(format!(
            "rustmusic_netease_cookie_rot_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);

        let auth = NeteaseAuth::new();
        auth.init_data_dir(dir.clone());

        // 未登录时不得误把普通接口下发的 MUSIC_U 写为登录态
        let rot_headers = vec![
            "MUSIC_U=11223344556677889900aabbccddeeff; Max-Age=1296000; Path=/".to_string(),
            "__csrf=csrf_new; Path=/".to_string(),
            "NMTID=nmt_1; Path=/".to_string(),
        ];
        assert!(!auth.absorb_response_cookies(&rot_headers, true));
        assert!(!auth.has_session());

        // 模拟已登录旧会话
        if let Ok(mut c) = auth.creds.write() {
            c.music_u = Some("old_music_u_00000000000000000000".to_string());
            c.csrf = Some("csrf_old".to_string());
            c.user_id = Some(42);
            c.user_name = Some("tester".to_string());
        }
        auth.save_session();

        // 非 code=200 响应不应轮换 MUSIC_U
        assert!(!auth.absorb_response_cookies(&rot_headers, false));

        // 业务 code=200 响应应轮换 MUSIC_U / __csrf 并写回加密文件 + 更新时间戳
        assert!(auth.absorb_response_cookies(&rot_headers, true));
        let auth2 = NeteaseAuth::new();
        auth2.init_data_dir(dir.clone());
        let (mu, cs, ts) = {
            let c = auth2.creds.read().unwrap();
            (c.music_u.clone(), c.csrf.clone(), c.token_refreshed_at)
        };
        assert_eq!(mu.as_deref(), Some("11223344556677889900aabbccddeeff"));
        assert_eq!(cs.as_deref(), Some("csrf_new"));
        assert!(ts.is_some());

        // 收到 Max-Age=0 清空头不得抹掉现有 MUSIC_U
        let wipe_headers = vec!["MUSIC_U=; Max-Age=0; Path=/".to_string()];
        assert!(!auth2.absorb_response_cookies(&wipe_headers, true));
        assert_eq!(
            auth2.creds.read().unwrap().music_u.as_deref(),
            Some("11223344556677889900aabbccddeeff")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn needs_auto_refresh_respects_interval_and_legacy_sessions() {
        let auth = NeteaseAuth::new();
        let now = now_secs();
        // 未登录不续期
        assert!(!auth.needs_auto_refresh(now));

        // 遗留会话无时间戳 → 触发一次
        if let Ok(mut c) = auth.creds.write() {
            c.music_u = Some("legacy_music_u_0000000000000000".to_string());
            c.token_refreshed_at = None;
        }
        assert!(auth.needs_auto_refresh(now));

        // 刚刷新后 1 小时内不续期，满 3 天后触发
        if let Ok(mut c) = auth.creds.write() {
            c.token_refreshed_at = Some(now);
        }
        assert!(!auth.needs_auto_refresh(now + 3600));
        assert!(auth.needs_auto_refresh(now + AUTO_REFRESH_INTERVAL_SECS + 1));

        // 关闭开关不续期
        auth.set_enabled(false);
        assert!(!auth.needs_auto_refresh(now + AUTO_REFRESH_INTERVAL_SECS + 1));
    }
}
