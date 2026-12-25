//! 酷狗"社区接口"登录实现（opt-in）。
//!
//! 行为严格对齐 kugou_api Dart 包源码：
//! - sendCaptcha:  POST http://login.user.kugou.com/v7/send_mobile_code
//! - byCaptcha:    POST https://loginserviceretry.kugou.com/v7/login_by_verifycode
//! - byPassword:   POST https://gateway.kugou.com/v9/login_by_pwd (x-router: login.user.kugou.com)
//! - refreshToken: POST http://login.user.kugou.com/v5/login_by_token
//!
//! 每个请求都经过通用签名层（build_signed_request）：默认参数 + Android signature + KG headers，
//! 与 Dart ApiClient.post 完全一致。
//!
//! ⚠️ 合规提示：这是逆向/社区接口，非官方授权。默认启用（用户要求），可在 UI 关闭。
//! token 仅存本地用户数据目录与内存，不落 SQLite、不返回前端。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::RwLock;

use serde::{Deserialize, Serialize};

use super::crypto;
use super::super::errors::{ProviderError, Result};

// 与 kugou_api Dart 源码一致：各登录端点使用不同的基础地址（严格对齐源码）。
pub(crate) const LOGIN_HOST: &str = "http://login.user.kugou.com"; // sendCaptcha / refreshToken
pub(crate) const LOGIN_SERVICE_HOST: &str = "https://loginserviceretry.kugou.com"; // byCaptcha (kLoginBaseUrl)
pub(crate) const GATEWAY_HOST: &str = "https://gateway.kugou.com"; // byPassword (x-router 路由)
const DEFAULT_USER_AGENT: &str = "Android15-1070-11083-46-0-DiscoveryDRADProtocol-wifi";

/// 一个已构建好的酷狗签名请求（query + headers），供各登录方法复用。
pub(crate) struct SignedRequest {
    pub(crate) url: String,
    pub(crate) headers: Vec<(String, String)>,
}

/// 宽松解析整数字段：酷狗部分接口会把 userid / duration 之类返回成字符串。
/// 只接受 Number 或纯数字字符串，避免把 "abc" 误解析成 0。
fn loose_i64(v: Option<&serde_json::Value>) -> Option<i64> {
    match v? {
        serde_json::Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64)),
        serde_json::Value::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

/// 宽松解析字符串字段（兼容服务端返回数字的情况）
fn loose_str(v: Option<&serde_json::Value>) -> Option<String> {
    match v? {
        serde_json::Value::String(s) if !s.trim().is_empty() => Some(s.clone()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// 简单的 URL 编码（对齐 Dart Uri.encodeComponent 对签名值的处理）。
/// 签名值为十六进制/十进制/短横线，通常无需转义；对少数特殊字符做百分号编码。
fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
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

/// 按给定顺序构造 JSON 对象字符串（对齐 Dart `jsonEncode(Map)` 的插入顺序语义）。
/// 关键点：酷狗服务端用 body 原文参与签名校验，因此 body 字节必须既用于签名、也用于发送，
/// 且顺序要与参考实现一致——`serde_json::Value` 默认按字母序排序，会导致签名与服务端不一致。
pub(crate) fn ordered_json(fields: &[(&str, serde_json::Value)]) -> String {
    let mut out = String::from("{");
    for (i, (k, v)) in fields.iter().enumerate() {
        if i > 0 { out.push(','); }
        out.push_str(&serde_json::to_string(k).unwrap_or_else(|_| "\"\"".to_string()));
        out.push(':');
        out.push_str(&serde_json::to_string(v).unwrap_or_else(|_| "null".to_string()));
    }
    out.push('}');
    out
}

/// 登录结果（字段与 kugou_api LoginResult 对齐）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginResult {
    pub success: bool,
    pub token: Option<String>,
    pub user_id: Option<i64>,
    pub user_name: Option<String>,
    pub vip_type: Option<i64>,
    pub message: Option<String>,
}

impl LoginResult {
    fn failed(msg: impl Into<String>) -> Self {
        Self {
            success: false,
            token: None,
            user_id: None,
            user_name: None,
            vip_type: None,
            message: Some(msg.into()),
        }
    }
}

/// 验证码发送结果（对齐 CaptchaResult）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptchaResult {
    pub success: bool,
    pub error_code: Option<i64>,
    pub message: Option<String>,
}

/// 二维码信息（对齐 QrCodeInfo）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QrCodeInfo {
    pub qr_code: String,
    pub qr_url: Option<String>,
    pub qr_img: Option<String>,
    pub expire_secs: Option<i64>,
}

/// 二维码登录状态（对齐 QrCodeState）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum QrCodeState {
    Waiting,
    Scanned,
    Confirmed,
    Expired,
    Error,
}

/// 二维码状态查询结果
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QrCheckResult {
    pub state: QrCodeState,
    /// 确认登录后的会话信息（不含 token）
    pub login_result: Option<LoginResult>,
    pub message: Option<String>,
}

/// 后台静默续期周期（3 天）：避免启动频繁请求触发风控，同时防止长期不点刷新导致 token 过期
const AUTO_REFRESH_INTERVAL_SECS: u64 = 3 * 24 * 3600;

/// 运行时凭据（仅内存）
#[derive(Debug, Clone, Default)]
struct Credentials {
    token: Option<String>,
    user_id: Option<i64>,
    user_name: Option<String>,
    vip_type: Option<i64>,
    /// 刷新登录时服务端下发的 t1（用于后续 login_by_token）
    t1: Option<String>,
    /// 最近一次登录或成功换发 token 的 Unix 时间戳（秒）
    token_refreshed_at: Option<u64>,
}

/// 会话校验结果（返回前端，不含 token）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionStatus {
    /// 本地是否存在 token
    pub logged_in: bool,
    /// 服务端是否确认该 token 有效
    pub valid: bool,
    pub user_id: Option<i64>,
    pub user_name: Option<String>,
    pub vip_type: Option<i64>,
    pub message: Option<String>,
}

/// 用户资料（由 /v3/get_my_info 返回，仅内存使用）
#[derive(Debug, Clone)]
struct UserInfo {
    user_id: Option<i64>,
    nickname: Option<String>,
    vip_type: Option<i64>,
}

/// 社区登录客户端：持有 token/userid 状态与开关。
///
/// 默认启用：用户本次明确要求"改用逆向得到的登录接口实现账号登录"，
/// 因此登录请求直接可用；UI 仍保留风险提示与可关闭开关。
pub struct CommunityAuth {
    enabled: AtomicBool,
    client: reqwest::Client,
    creds: RwLock<Credentials>,
    /// 持久化目录（app_data_dir），用于保存登录会话摘要
    data_dir: std::sync::OnceLock<std::path::PathBuf>,
    /// 稳定的设备标识：mid 由 GUID 派生并持久化，跨启动复用，
    /// 避免每次启动换设备指纹导致服务端风控（token 与设备绑定）。
    mid: RwLock<String>,
    /// 设备指纹 dfid（默认 "-"，与参考实现一致；设备注册成功后使用服务端下发的值）
    dfid: RwLock<String>,
    /// 设备 GUID（持久化），设备注册时作为 imei/uuid 使用
    guid: RwLock<String>,
}

impl CommunityAuth {
    pub fn new() -> Self {
        let guid = crypto::generate_guid();
        Self {
            enabled: AtomicBool::new(true),
            client: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(15))
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
            creds: RwLock::new(Credentials::default()),
            data_dir: std::sync::OnceLock::new(),
            mid: RwLock::new(crypto::calculate_mid(&guid)),
            dfid: RwLock::new("-".to_string()), // Dart KuGouHttpClient 默认 dfid = '-'
            guid: RwLock::new(guid),
        }
    }

    pub(crate) fn mid(&self) -> String {
        self.mid.read().map(|v| v.clone()).unwrap_or_default()
    }

    pub(crate) fn dfid(&self) -> String {
        self.dfid.read().map(|v| v.clone()).unwrap_or_else(|_| "-".to_string())
    }

    fn guid(&self) -> String {
        self.guid.read().map(|v| v.clone()).unwrap_or_default()
    }

    /// 当前账号的会员类型（None = 未知/未识别）。
    /// 播放失败提示会引用它，用来区分"会员不足"与"平台无版权"。
    pub(crate) fn vip_type(&self) -> Option<i64> {
        self.creds.read().ok().and_then(|c| c.vip_type)
    }

    /// 供云歌单/收藏模块复用的凭据（token, userid）。token 不外泄给前端。
    pub(crate) fn auth_pair(&self) -> Option<(String, i64)> {
        let c = self.creds.read().ok()?;
        Some((c.token.clone()?, c.user_id?))
    }

    /// 已登录时的 token（可能没有 userid，用于资料补全）
    pub(crate) fn token_only(&self) -> Option<String> {
        self.creds.read().ok().and_then(|c| c.token.clone())
    }

    pub(crate) fn http(&self) -> &reqwest::Client {
        &self.client
    }

    /// 按 kugou_api 源码构建带签名的 POST 请求：
    /// - query = 默认参数(appid/clientver/clienttime/mid/dfid/uuid) + 自定义参数 + signature
    /// - signature = md5(salt + 排序后的 key=value 拼接 + body + salt)
    /// - headers = KG 通用头（User-Agent/Accept/dfid/clienttime/mid/kg-*）+ 额外头 + 可选 x-router
    pub(crate) fn build_signed_request(
        &self,
        base_url: &str,
        path: &str,
        body_str: &str,
        extra_params: &[(&str, String)],
        extra_headers: &[(&str, String)],
        router: Option<&str>,
    ) -> SignedRequest {
        let body_str = body_str.to_string();
        let clienttime_secs = Self::clienttime_ms() / 1000;

        // 默认参数（与 Dart buildDefaultParams 一致）
        let mut params: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
        params.insert("appid".into(), crypto::STANDARD_APPID.to_string());
        params.insert("clientver".into(), crypto::STANDARD_CLIENTVER.to_string());
        params.insert("clienttime".into(), clienttime_secs.to_string());
        params.insert("mid".into(), self.mid());
        params.insert("dfid".into(), self.dfid());
        params.insert("uuid".into(), "-".to_string());
        // 已登录时把 token/userid 并入默认参数（对齐参考实现 createRequest 的 defaultParams）：
        // 云歌单等鉴权接口既从 query 读取凭据，也要求签名覆盖 token/userid。
        if let Some((token, uid)) = self.auth_pair() {
            params.insert("token".into(), token);
            params.insert("userid".into(), uid.to_string());
        }
        for (k, v) in extra_params {
            params.insert((*k).to_string(), v.clone());
        }

        // Android 签名（body 作为 data 参与）
        let signature = crypto::signature_android_params(&params, &body_str);
        params.insert("signature".into(), signature);

        // 构造 query string（按 Dart：key=Uri.encodeComponent(value)，此处值均为安全字符）
        let query = params
            .iter()
            .map(|(k, v)| format!("{}={}", k, url_encode(v)))
            .collect::<Vec<_>>()
            .join("&");
        let url = format!("{}{}?{}", base_url, path, query);

        // 通用头（与 Dart buildHeaders 一致）
        let mut headers: Vec<(String, String)> = vec![
            ("User-Agent".into(), DEFAULT_USER_AGENT.into()),
            ("Accept".into(), "application/json, text/plain, */*".into()),
            ("dfid".into(), self.dfid()),
            ("clienttime".into(), clienttime_secs.to_string()),
            ("mid".into(), self.mid()),
            ("kg-rc".into(), "1".into()),
            ("kg-thash".into(), "5d816a0".into()),
            ("kg-rec".into(), "1".into()),
            ("kg-rf".into(), "B9EDA08A64250DEFFBCADDEE00F8F25F".into()),
        ];
        if let Some(r) = router {
            headers.push(("x-router".into(), r.to_string()));
        }
        // Dart 用 Map.addAll：同名头覆盖而非追加。
        // byCaptcha 会传自定义 User-Agent，若追加会产生两个 User-Agent 导致签名/风控校验失败。
        for (k, v) in extra_headers {
            let key = *k;
            if let Some(slot) = headers.iter_mut().find(|(hk, _)| hk == key) {
                slot.1 = v.clone();
            } else {
                headers.push((key.to_string(), v.clone()));
            }
        }

        SignedRequest { url, headers }
    }

    /// 设备注册请求：签名只覆盖参数值（signatureRegisterParams），不参与 body。
    fn build_register_request(
        &self,
        path: &str,
        extra_params: &[(&str, String)],
    ) -> SignedRequest {
        let clienttime_secs = Self::clienttime_ms() / 1000;
        let mut params: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
        params.insert("appid".into(), crypto::STANDARD_APPID.to_string());
        params.insert("clientver".into(), crypto::STANDARD_CLIENTVER.to_string());
        params.insert("clienttime".into(), clienttime_secs.to_string());
        params.insert("mid".into(), self.mid());
        params.insert("dfid".into(), self.dfid());
        params.insert("uuid".into(), "-".to_string());
        if let Some((token, uid)) = self.auth_pair() {
            params.insert("token".into(), token);
            params.insert("userid".into(), uid.to_string());
        }
        for (k, v) in extra_params {
            params.insert((*k).to_string(), v.clone());
        }
        let signature = crypto::signature_register_params(&params);
        params.insert("signature".into(), signature);

        let query = params
            .iter()
            .map(|(k, v)| format!("{}={}", k, url_encode(v)))
            .collect::<Vec<_>>()
            .join("&");
        let url = format!("https://userservice.kugou.com{}?{}", path, query);

        let headers: Vec<(String, String)> = vec![
            ("User-Agent".into(), DEFAULT_USER_AGENT.into()),
            ("Accept".into(), "application/json, text/plain, */*".into()),
            ("dfid".into(), self.dfid()),
            ("clienttime".into(), clienttime_secs.to_string()),
            ("mid".into(), self.mid()),
            ("kg-rc".into(), "1".into()),
            ("kg-thash".into(), "5d816a0".into()),
            ("kg-rec".into(), "1".into()),
            ("kg-rf".into(), "B9EDA08A64250DEFFBCADDEE00F8F25F".into()),
        ];
        SignedRequest { url, headers }
    }

    /// 设备注册（best-effort）：POST /risk/v3/r_register_dev。
    ///
    /// 云歌单 / 收藏接口会校验设备指纹，未注册设备的 token 容易触发
    /// 20017/20018 风控。注册成功后 dfid 会持久化并在后续请求中使用。
    pub async fn register_device(&self) -> Result<String> {
        let key = crypto::random_key6();
        let guid = self.guid();
        let device = serde_json::json!({
            "availableRamSize": 4983533568u64,
            "availableRomSize": 48114719u64,
            "availableSDSize": 48114717u64,
            "basebandVer": "",
            "batteryLevel": 100,
            "batteryStatus": 3,
            "brand": "Redmi",
            "buildSerial": "unknown",
            "device": "marble",
            "imei": guid,
            "imsi": "",
            "manufacturer": "Xiaomi",
            "uuid": guid,
            "accelerometer": false,
            "accelerometerValue": "",
            "gravity": false,
            "gravityValue": "",
            "gyroscope": false,
            "gyroscopeValue": "",
            "light": false,
            "lightValue": "",
            "magnetic": false,
            "magneticValue": "",
            "orientation": false,
            "orientationValue": "",
            "pressure": false,
            "pressureValue": "",
            "step_counter": false,
            "step_counterValue": "",
            "temperature": false,
            "temperatureValue": ""
        });
        let raw = serde_json::to_string(&device)
            .map_err(|e| ProviderError::Parse(e.to_string()))?;
        let body = crypto::aes_128_encrypt_b64(&raw, &key);
        let (uid, token) = self
            .creds
            .read()
            .map(|c| (c.user_id.unwrap_or(0), c.token.clone().unwrap_or_default()))
            .unwrap_or((0, String::new()));
        let p = crypto::rsa_encrypt_pkcs1(
            &serde_json::json!({"aes": key, "uid": uid, "token": token}).to_string(),
            crypto::STANDARD_RSA_PUBLIC_KEY_B64,
        )
        .map_err(ProviderError::Other)?;

        let signed = self.build_register_request(
            "/risk/v3/r_register_dev",
            &[("part", "1".into()), ("platid", "1".into()), ("p", p)],
        );
        let mut req = self
            .client
            .post(&signed.url)
            .header("Content-Type", "application/octet-stream")
            .body(body);
        for (k, v) in &signed.headers {
            req = req.header(k, v);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| ProviderError::Network(format!("设备注册请求失败: {}", e)))?;
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| ProviderError::Parse(format!("读取设备注册响应失败: {}", e)))?;

        use base64::Engine;
        // 失败时服务端会直接返回明文 JSON（如 {"status":0,"error_code":20006}），
        // 成功时才返回 AES-128 密文，因此先按明文尝试解析。
        let json: serde_json::Value = match serde_json::from_slice::<serde_json::Value>(&bytes) {
            Ok(v) => v,
            Err(_) => {
                let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                let text = crypto::aes_128_decrypt_b64(&b64, &key)
                    .ok_or_else(|| ProviderError::Parse("设备注册响应解密失败".into()))?;
                serde_json::from_str(&text)
                    .map_err(|e| ProviderError::Parse(format!("设备注册响应解析失败: {}", e)))?
            }
        };
        let status = json.get("status").and_then(|v| v.as_i64()).unwrap_or(0);
        let dfid = json
            .pointer("/data/dfid")
            .and_then(|v| v.as_str())
            .map(String::from);
        match dfid {
            Some(d) if status == 1 && !d.is_empty() => {
                if let Ok(mut slot) = self.dfid.write() {
                    *slot = d.clone();
                }
                self.persist_session();
                Ok(d)
            }
            _ => {
                let msg = json
                    .get("error_msg")
                    .and_then(|v| v.as_str())
                    .unwrap_or("未返回 dfid");
                Err(ProviderError::Other(format!(
                    "设备注册失败（状态码 {}）：{}",
                    status, msg
                )))
            }
        }
    }

    /// 仅在尚无真实 dfid 时尝试注册一次（失败不阻断任何流程）
    pub(crate) async fn ensure_device_registered(&self) {
        if self.dfid() != "-" {
            return;
        }
        let _ = self.register_device().await;
    }

    /// 注入数据目录，并在启动时恢复上次的登录会话（不含明文密码）
    pub fn init_data_dir(&self, dir: std::path::PathBuf) {
        let _ = self.data_dir.set(dir);
        self.load_session();
    }

    /// 会话文件：DPAPI 加密后落盘（`.bin`），不再是明文 JSON
    fn session_path(&self) -> Option<std::path::PathBuf> {
        self.data_dir.get().map(|d| d.join("kugou_session.bin"))
    }

    /// 旧版本的明文会话文件：只用于一次性迁移
    fn legacy_session_path(&self) -> Option<std::path::PathBuf> {
        self.data_dir.get().map(|d| d.join("kugou_session.json"))
    }

    /// 从本地文件恢复会话（token 保存在用户数据目录，不写入 SQLite）
    ///
    /// 读取顺序：先试 DPAPI 密文；解不开再试旧明文文件，读到就立刻加密迁移。
    fn load_session(&self) {
        let Some(dir) = self.data_dir.get() else { return };
        let mut text: Option<String> = None;
        if let Ok(cipher) = std::fs::read(dir.join("kugou_session.bin")) {
            if let Some(plain) = crate::system::secure::unprotect(&cipher) {
                text = String::from_utf8(plain).ok();
            }
        }
        let legacy = dir.join("kugou_session.json");
        let migrating = text.is_none() && legacy.exists();
        if text.is_none() {
            text = std::fs::read_to_string(&legacy).ok();
        }
        let Some(text) = text else { return };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else { return };
        let token = v.get("token").and_then(|x| x.as_str()).map(String::from);
        if token.is_none() { return; }
        // 恢复设备指纹：mid 必须与上次一致，否则 token 会因设备变更被风控拒绝
        if let Some(saved_mid) = v.get("mid").and_then(|x| x.as_str()) {
            if !saved_mid.is_empty() {
                if let Ok(mut m) = self.mid.write() { *m = saved_mid.to_string(); }
            }
        }
        if let Some(saved_dfid) = v.get("dfid").and_then(|x| x.as_str()) {
            if !saved_dfid.is_empty() {
                if let Ok(mut d) = self.dfid.write() { *d = saved_dfid.to_string(); }
            }
        }
        if let Some(saved_guid) = v.get("guid").and_then(|x| x.as_str()) {
            if !saved_guid.is_empty() {
                if let Ok(mut g) = self.guid.write() { *g = saved_guid.to_string(); }
            }
        }
        let user_id = v.get("user_id").and_then(|x| x.as_i64())
            .or_else(|| v.get("user_id").and_then(|x| x.as_str()).and_then(|s| s.parse().ok()));
        let user_name = v.get("user_name").and_then(|x| x.as_str()).map(String::from);
        let vip_type = v.get("vip_type").and_then(|x| x.as_i64());
        let t1 = v.get("t1").and_then(|x| x.as_str()).map(String::from);
        let token_refreshed_at = v.get("token_refreshed_at").and_then(|x| x.as_u64());
        if let Ok(mut c) = self.creds.write() {
            c.token = token;
            c.user_id = user_id;
            c.user_name = user_name;
            c.vip_type = vip_type;
            c.t1 = t1;
            c.token_refreshed_at = token_refreshed_at;
        }
        // 明文文件迁移：写加密文件，成功后删掉明文
        if migrating {
            self.persist_session();
            let _ = std::fs::remove_file(&legacy);
        }
    }

    /// 保存会话到本地文件。
    ///
    /// 用 DPAPI 加密（只有当前 Windows 用户能解开），失败时退回明文并告警——
    /// 加密不可用不应该让用户直接失去登录态。
    fn persist_session(&self) {
        let path = match self.session_path() { Some(p) => p, None => return };
        let mid = self.mid();
        let dfid = self.dfid();
        let guid = self.guid();
        let snapshot = self.creds.read().map(|c| serde_json::json!({
            "token": c.token,
            "user_id": c.user_id,
            "user_name": c.user_name,
            "vip_type": c.vip_type,
            "t1": c.t1,
            "token_refreshed_at": c.token_refreshed_at,
            "mid": mid,
            "dfid": dfid,
            "guid": guid,
        })).ok();
        let Some(v) = snapshot else { return };
        if let Some(parent) = path.parent() { let _ = std::fs::create_dir_all(parent); }
        let Ok(text) = serde_json::to_string_pretty(&v) else { return };
        match crate::system::secure::protect(text.as_bytes()) {
            Some(cipher) => {
                if std::fs::write(&path, cipher).is_ok() {
                    // 加密文件写成功后，明文不再保留
                    if let Some(legacy) = self.legacy_session_path() {
                        let _ = std::fs::remove_file(legacy);
                    }
                }
            }
            None => {
                eprintln!("[kugou] DPAPI 不可用，登录会话将以明文保存");
                if let Some(legacy) = self.legacy_session_path() {
                    let _ = std::fs::write(legacy, text);
                }
            }
        }
    }

    /// 是否已登录（供界面在启动时恢复登录态）
    pub fn has_session(&self) -> bool {
        self.creds.read().map(|c| c.token.is_some()).unwrap_or(false)
    }

    /// 是否启用社区接口登录（opt-in）
    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Relaxed);
    }

    pub fn current_user_id(&self) -> Option<i64> {
        self.creds.read().ok().and_then(|c| c.user_id)
    }

    /// 仅本地校验，不把 token 暴露给调用方
    pub fn session_info(&self) -> Option<(i64, String)> {
        let c = self.creds.read().ok()?;
        match (c.user_id, c.user_name.clone()) {
            (Some(id), Some(name)) => Some((id, name)),
            (Some(id), None) => Some((id, String::new())),
            _ => None,
        }
    }

    fn require_enabled(&self) -> Result<()> {
        if self.is_enabled() {
            Ok(())
        } else {
            Err(ProviderError::AuthRequired(
                "社区接口登录未启用。该方式基于逆向接口、非官方授权，请在设置中显式启用并自行承担风险。".into(),
            ))
        }
    }

    fn clienttime_ms() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    }

    /// 从登录响应中提取可读错误提示（错误码 + 服务端 error_msg），
    /// 避免登录失败时只显示空白或含糊信息。
    fn login_error_message(json: &serde_json::Value) -> Option<String> {
        let code = json.get("error_code").and_then(|v| v.as_i64())
            .or_else(|| json.get("status").and_then(|v| v.as_i64()))
            .or_else(|| json.get("errcode").and_then(|v| v.as_i64()));
        let msg = json.get("error_msg").and_then(|v| v.as_str())
            .or_else(|| json.get("error_message").and_then(|v| v.as_str()))
            .or_else(|| json.get("message").and_then(|v| v.as_str()))
            .or_else(|| json.get("data").and_then(|d| d.as_str()));
        let known = match code {
            Some(20028) => Some("密码登录触发风控，请改用验证码登录".to_string()),
            Some(20017) => Some("手机号格式不正确".to_string()),
            Some(20015) => Some("该号码验证码发送次数超过上限".to_string()),
            Some(20016) => Some("操作过于频繁，请稍后再试".to_string()),
            Some(20006) => Some("登录失败（20006）：验证码错误/已过期，或请求参数未被接受。请确认验证码为最新短信且尽快填写；若持续失败，请改用二维码登录".to_string()),
            _ => None,
        };
        match (known, msg, code) {
            (Some(k), Some(m), _) if k != m => Some(format!("{}（服务端：{}）", k, m)),
            (Some(k), _, _) => Some(k),
            (_, Some(m), Some(c)) => Some(format!("登录失败（{}）：{}", c, m)),
            (_, Some(m), None) => Some(m.to_string()),
            (_, None, Some(c)) => Some(format!("登录失败，错误码：{}", c)),
            (None, None, None) => None,
        }
    }

    /// 从响应中提取 token/userid（对齐 Dart：优先 secu_params 解密）。
    /// 字段解析使用宽松策略：酷狗部分接口把 userid 返回为字符串，或把资料放进 data.userinfo。
    fn extract_credentials(
        &self,
        json: &serde_json::Value,
        aes_key: &str,
        clienttime_ms: i64,
    ) -> (Option<String>, Option<i64>, Option<String>, Option<i64>) {
        let data = json.get("data");
        let info = data.and_then(|d| d.get("userinfo")).filter(|v| v.is_object());
        let pick = |key: &str| -> Option<&serde_json::Value> {
            data.and_then(|d| d.get(key))
                .or_else(|| info.and_then(|i| i.get(key)))
        };

        let mut token = loose_str(pick("token"));
        let mut user_id = loose_i64(pick("userid")).or_else(|| loose_i64(pick("user_id")));
        let user_name = loose_str(pick("username"))
            .or_else(|| loose_str(pick("nickname")))
            .or_else(|| loose_str(pick("nick_name")));
        let vip_type = loose_i64(pick("vip_type"));

        if let Some(secu) = data.and_then(|d| d.get("secu_params")).and_then(|v| v.as_str()) {
            // Dart: cryptoAesDecrypt(secu_params, encrypt['key'])
            // 传入本次 AES 的 tempKey，内部以 MD5(tempKey) 作为 AES-256 密钥派生
            if let Some(decoded) = crypto::aes_decrypt_with_key(secu, aes_key, None) {
                if let Ok(obj) = serde_json::from_str::<serde_json::Value>(&decoded) {
                    if let Some(t) = loose_str(obj.get("token")) {
                        token = Some(t);
                    }
                    if let Some(uid) = loose_i64(obj.get("userid"))
                        .or_else(|| loose_i64(obj.get("user_id")))
                    {
                        user_id = Some(uid);
                    }
                } else if !decoded.trim().is_empty() {
                    token = Some(decoded);
                }
            }
        }
        let _ = clienttime_ms;
        (token, user_id, user_name, vip_type)
    }

    fn now_secs() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }

    fn save_session(&self, token: &str, user_id: Option<i64>, user_name: Option<String>) {
        if let Ok(mut c) = self.creds.write() {
            c.token = Some(token.to_string());
            c.user_id = user_id;
            c.user_name = user_name;
            c.vip_type = None;
            c.t1 = None;
            c.token_refreshed_at = Some(Self::now_secs());
        }
        self.persist_session();
    }

    /// 用服务端返回的资料补全/刷新会话（不覆盖缺失字段）
    fn update_profile(&self, uid: Option<i64>, name: Option<String>, vip: Option<i64>) {
        if let Ok(mut c) = self.creds.write() {
            if uid.is_some() {
                c.user_id = uid;
            }
            if let Some(n) = &name {
                if !n.trim().is_empty() {
                    c.user_name = Some(n.clone());
                }
            }
            if vip.is_some() {
                c.vip_type = vip;
            }
        }
        self.persist_session();
    }

    pub fn logout(&self) {
        if let Ok(mut c) = self.creds.write() {
            *c = Credentials::default();
        }
        // 清除磁盘会话文件，避免退出后仍保留登录态
        if let Some(path) = self.session_path() {
            let _ = std::fs::remove_file(&path);
        }
    }

    /// 诊断用途：发送带完整签名的验证码请求并返回原始响应文本（含状态码）。
    /// 用于排查服务端返回体格式（如 KG 标签前缀）。
    pub async fn send_captcha_raw(&self, phone: &str) -> Result<(u16, String)> {
        self.require_enabled()?;
        let body_str = ordered_json(&[
            ("businessid", serde_json::json!(5)),
            ("mobile", serde_json::json!(phone)),
            ("plat", serde_json::json!(3)),
        ]);
        let signed = self.build_signed_request(
            LOGIN_HOST,
            "/v7/send_mobile_code",
            &body_str,
            &[],
            &[("mid", self.mid())],
            None,
        );
        let mut req = self.client.post(&signed.url)
            .header("Content-Type", "application/json")
            .body(body_str);
        for (k, v) in &signed.headers {
            req = req.header(k, v);
        }
        let resp = req.send().await
            .map_err(|e| ProviderError::Network(format!("发送验证码请求失败: {}", e)))?;
        let status = resp.status().as_u16();
        let text = resp.text().await
            .map_err(|e| ProviderError::Parse(format!("读取响应失败: {}", e)))?;
        Ok((status, text))
    }

    /// 发送验证码：POST /v7/send_mobile_code
    pub async fn send_captcha(&self, phone: &str) -> Result<CaptchaResult> {
        self.require_enabled()?;
        if phone.len() != 11 || !phone.chars().all(|c| c.is_ascii_digit()) {
            return Ok(CaptchaResult {
                success: false,
                error_code: Some(20017),
                message: Some("手机号格式不正确".into()),
            });
        }
        let body_str = ordered_json(&[
            ("businessid", serde_json::json!(5)),
            ("mobile", serde_json::json!(phone)),
            ("plat", serde_json::json!(3)),
        ]);
        // Dart sendCaptcha 额外带 mid 头（值与默认参数 mid 相同）
        let signed = self.build_signed_request(
            LOGIN_HOST,
            "/v7/send_mobile_code",
            &body_str,
            &[],
            &[("mid", self.mid())],
            None,
        );
        let mut req = self.client.post(&signed.url)
            .header("Content-Type", "application/json")
            .body(body_str);
        for (k, v) in &signed.headers {
            req = req.header(k, v);
        }
        let resp = req.send().await
            .map_err(|e| ProviderError::Network(format!("发送验证码请求失败: {}", e)))?;
        let json: serde_json::Value = resp.json().await
            .map_err(|e| ProviderError::Parse(format!("验证码响应解析失败: {}", e)))?;
        let status = json.get("status").and_then(|v| v.as_i64()).unwrap_or(0);
        let error_code = json.get("error_code").and_then(|v| v.as_i64());
        if status == 1 {
            return Ok(CaptchaResult { success: true, error_code, message: None });
        }
        let message = match error_code {
            Some(20015) => "该号码发送的短信数已经超过上限".to_string(),
            Some(20016) => "验证码发送过于频繁，请稍后再试".to_string(),
            Some(20017) => "手机号格式不正确".to_string(),
            Some(20006) => "登录验证失败（20006）：验证码可能错误或已过期，请重新获取验证码后尽快填写；或改用二维码登录".to_string(),
            _ => json.get("data").and_then(|v| v.as_str()).map(String::from)
                .unwrap_or_else(|| format!("验证码发送失败 (错误码: {:?})", error_code)),
        };
        Ok(CaptchaResult { success: false, error_code, message: Some(message) })
    }

    /// 诊断用途：验证码登录返回原始响应文本（含状态码），用于排查签名校验。
    pub async fn login_by_captcha_raw(&self, phone: &str, captcha: &str) -> Result<(u16, String)> {
        self.require_enabled()?;
        let ct = Self::clienttime_ms();
        let (encrypted, temp_key) = crypto::aes_encrypt(
            &serde_json::json!({"mobile": phone, "code": captcha}).to_string(), None, None,
        );
        let key = temp_key.ok_or_else(|| ProviderError::Other("AES 密钥生成失败".into()))?;
        let pk = crypto::rsa_encrypt(
            &serde_json::json!({"clienttime_ms": ct, "key": key}).to_string(),
            crypto::STANDARD_RSA_PUBLIC_KEY_B64,
        ).map_err(ProviderError::Other)?;
        let masked = format!("{}*****{}", &phone[..2], &phone[10..]);
        let body_str = ordered_json(&[
            ("plat", serde_json::json!(1)),
            ("support_multi", serde_json::json!(1)),
            ("t1", serde_json::json!(0)),
            ("t2", serde_json::json!(0)),
            ("clienttime_ms", serde_json::json!(ct)),
            ("mobile", serde_json::json!(masked)),
            ("key", serde_json::json!(crypto::sign_params_key(ct))),
            ("pk", serde_json::json!(pk)),
            ("params", serde_json::json!(encrypted)),
            ("t3", serde_json::json!(crypto::STANDARD_LOGIN_T3)),
        ]);
        let signed = self.build_signed_request(
            LOGIN_SERVICE_HOST, "/v7/login_by_verifycode", &body_str, &[],
            &[("support-calm", "1".into()), ("User-Agent", "Android16-1070-11440-130-0-LOGIN-wifi".into())],
            None,
        );
        let mut req = self.client.post(&signed.url)
            .header("Content-Type", "application/json").body(body_str);
        for (k, v) in &signed.headers { req = req.header(k, v); }
        let resp = req.send().await
            .map_err(|e| ProviderError::Network(format!("验证码登录请求失败: {}", e)))?;
        let status = resp.status().as_u16();
        let text = resp.text().await.map_err(|e| ProviderError::Parse(format!("读取响应失败: {}", e)))?;
        Ok((status, text))
    }

    /// 验证码登录：POST /v7/login_by_verifycode
    pub async fn login_by_captcha(&self, phone: &str, captcha: &str) -> Result<LoginResult> {
        self.require_enabled()?;
        let ct = Self::clienttime_ms();
        let (encrypted, temp_key) = crypto::aes_encrypt(
            &serde_json::json!({"mobile": phone, "code": captcha}).to_string(),
            None, None,
        );
        let key = temp_key.ok_or_else(|| ProviderError::Other("AES 密钥生成失败".into()))?;
        let pk = crypto::rsa_encrypt(
            &serde_json::json!({"clienttime_ms": ct, "key": key}).to_string(),
            crypto::STANDARD_RSA_PUBLIC_KEY_B64,
        ).map_err(ProviderError::Other)?;

        let masked = format!("{}*****{}", &phone[..2], &phone[10..]);
        // 字段顺序严格对齐 Dart byCaptcha 的 dataMap 插入顺序
        let body_str = ordered_json(&[
            ("plat", serde_json::json!(1)),
            ("support_multi", serde_json::json!(1)),
            ("t1", serde_json::json!(0)),
            ("t2", serde_json::json!(0)),
            ("clienttime_ms", serde_json::json!(ct)),
            ("mobile", serde_json::json!(masked)),
            ("key", serde_json::json!(crypto::sign_params_key(ct))),
            ("pk", serde_json::json!(pk)),
            ("params", serde_json::json!(encrypted)),
            ("t3", serde_json::json!(crypto::STANDARD_LOGIN_T3)),
        ]);

        // 对齐参考包：byCaptcha 用 kLoginBaseUrl（loginserviceretry.kugou.com）
        let signed = self.build_signed_request(
            LOGIN_SERVICE_HOST,
            "/v7/login_by_verifycode",
            &body_str,
            &[],
            &[("support-calm", "1".into()), ("User-Agent", "Android16-1070-11440-130-0-LOGIN-wifi".into())],
            None,
        );
        let mut req = self.client.post(&signed.url)
            .header("Content-Type", "application/json")
            .body(body_str);
        for (k, v) in &signed.headers {
            req = req.header(k, v);
        }
        let resp = req.send().await
            .map_err(|e| ProviderError::Network(format!("验证码登录请求失败: {}", e)))?;
        let json: serde_json::Value = resp.json().await
            .map_err(|e| ProviderError::Parse(format!("登录响应解析失败: {}", e)))?;

        let (token, uid, name, vip) = self.extract_credentials(&json, &key, ct);
        let message = if token.is_some() {
            json.get("error_msg").and_then(|v| v.as_str()).map(String::from)
        } else {
            Self::login_error_message(&json)
                .or_else(|| Some("登录失败：账号或验证码错误，请检查后重试".to_string()))
        };
        if let Some(ref t) = token {
            self.save_session(t, uid, name.clone());
            // save_session 会重置为"未知会员"，这里把登录响应里的会员类型补回去，
            // 否则每次重新登录都会丢掉 VIP 身份（后续只能靠 /v3/get_my_info 补全）。
            self.update_profile(None, None, vip);
            // 登录成功后注册设备指纹，避免后续云歌单请求被风控拦截
            self.ensure_device_registered().await;
        }
        Ok(LoginResult {
            success: token.is_some(),
            token: None, // token 不返回前端
            user_id: uid,
            user_name: name,
            vip_type: vip,
            message,
        })
    }

    /// 密码登录：POST /v9/login_by_pwd
    pub async fn login_by_password(&self, username: &str, password: &str) -> Result<LoginResult> {
        self.require_enabled()?;
        let ct = Self::clienttime_ms();
        let (encrypted, temp_key) = crypto::aes_encrypt(
            &serde_json::json!({
                "pwd": password,
                "code": "",
                "clienttime_ms": ct,
            }).to_string(),
            None, None,
        );
        let key = temp_key.ok_or_else(|| ProviderError::Other("AES 密钥生成失败".into()))?;
        let pk = crypto::rsa_encrypt(
            &serde_json::json!({"clienttime_ms": ct, "key": key}).to_string(),
            crypto::STANDARD_RSA_PUBLIC_KEY_B64,
        ).map_err(ProviderError::Other)?;

        // 对齐 Dart byPassword：t1/t2 固定常量，字段顺序与插入顺序一致
        let body_str = ordered_json(&[
            ("plat", serde_json::json!(1)),
            ("support_multi", serde_json::json!(1)),
            ("clienttime_ms", serde_json::json!(ct)),
            ("t1", serde_json::json!(crypto::STANDARD_LOGIN_T1)),
            ("t2", serde_json::json!(crypto::STANDARD_LOGIN_T2)),
            ("t3", serde_json::json!(crypto::STANDARD_LOGIN_T3)),
            ("username", serde_json::json!(username)),
            ("params", serde_json::json!(encrypted)),
            ("pk", serde_json::json!(pk)),
        ]);

        // Dart byPassword: 用 config.baseUrl(gateway) + router=login.user.kugou.com → x-router 头
        let signed = self.build_signed_request(
            GATEWAY_HOST,
            "/v9/login_by_pwd",
            &body_str,
            &[],
            &[],
            Some("login.user.kugou.com"),
        );
        let mut req = self.client.post(&signed.url)
            .header("Content-Type", "application/json")
            .body(body_str);
        for (k, v) in &signed.headers {
            req = req.header(k, v);
        }
        let resp = req.send().await
            .map_err(|e| ProviderError::Network(format!("密码登录请求失败: {}", e)))?;
        let json: serde_json::Value = resp.json().await
            .map_err(|e| ProviderError::Parse(format!("登录响应解析失败: {}", e)))?;

        let error_code = json.get("error_code").and_then(|v| v.as_i64());
        if error_code == Some(20028) {
            return Ok(LoginResult::failed("密码登录失败，可能需要验证码登录。请使用验证码方式。"));
        }
        let (token, uid, name, vip) = self.extract_credentials(&json, &key, ct);
        let message = if token.is_some() {
            json.get("error_msg").and_then(|v| v.as_str()).map(String::from)
        } else {
            Self::login_error_message(&json)
                .or_else(|| Some("密码登录失败：账号或密码错误".to_string()))
        };
        if let Some(ref t) = token {
            self.save_session(t, uid, name.clone());
            // save_session 会重置为"未知会员"，这里把登录响应里的会员类型补回去，
            // 否则每次重新登录都会丢掉 VIP 身份（后续只能靠 /v3/get_my_info 补全）。
            self.update_profile(None, None, vip);
            // 登录成功后注册设备指纹，避免后续云歌单请求被风控拦截
            self.ensure_device_registered().await;
        }
        Ok(LoginResult {
            success: token.is_some(),
            token: None,
            user_id: uid,
            user_name: name,
            vip_type: vip,
            message,
        })
    }

    /// 刷新登录：POST /v5/login_by_token
    ///
    /// 注意：刷新失败**不**会清除本地会话——已登录用户在弱网或服务端限流时
    /// 仍可继续使用本地会话，界面只在明确"凭据失效"时才提示重新登录。
    pub async fn refresh_token(&self) -> Result<LoginResult> {
        self.require_enabled()?;
        let (token, uid) = {
            let c = self.creds.read().map_err(|e| ProviderError::Other(e.to_string()))?;
            match (c.token.clone(), c.user_id) {
                // userid 缺失时按 0 发送：服务端以 p3 内的 token 为准，
                // 返回体里通常会带回真实 userid。
                (Some(t), id) => (t, id.unwrap_or(0)),
                (None, _) => return Ok(LoginResult::failed("本地没有登录凭据，请先登录")),
            }
        };
        let ct = Self::clienttime_ms();
        let p3 = crypto::aes_encrypt(
            &serde_json::json!({"clienttime": ct / 1000, "token": token}).to_string(),
            Some(crypto::REFRESH_KEY), Some(crypto::REFRESH_IV),
        ).0;
        let (params, temp_key) = crypto::aes_encrypt("{}", None, None);
        let key = temp_key.ok_or_else(|| ProviderError::Other("AES 密钥生成失败".into()))?;
        let pk = crypto::rsa_encrypt(
            &serde_json::json!({"clienttime_ms": ct, "key": key}).to_string(),
            crypto::STANDARD_RSA_PUBLIC_KEY_B64,
        ).map_err(ProviderError::Other)?;
        // dfid 必须与登录时一致（参考实现用 cookie 里的 dfid），随机值会触发风控
        let dfid = self.dfid();
        let body_str = ordered_json(&[
            ("dfid", serde_json::json!(dfid)),
            ("p3", serde_json::json!(p3)),
            ("plat", serde_json::json!(1)),
            ("t1", serde_json::json!(0)),
            ("t2", serde_json::json!(0)),
            ("t3", serde_json::json!(crypto::STANDARD_LOGIN_T3)),
            ("pk", serde_json::json!(pk)),
            ("params", serde_json::json!(params)),
            ("userid", serde_json::json!(uid)),
            ("clienttime_ms", serde_json::json!(ct)),
        ]);
        let signed = self.build_signed_request(
            LOGIN_HOST,
            "/v5/login_by_token",
            &body_str,
            &[],
            &[],
            None,
        );
        let mut req = self.client.post(&signed.url)
            .header("Content-Type", "application/json")
            .body(body_str);
        for (k, v) in &signed.headers {
            req = req.header(k, v);
        }
        let resp = req.send().await
            .map_err(|e| ProviderError::Network(format!("刷新登录请求失败: {}", e)))?;
        let json: serde_json::Value = resp.json().await
            .map_err(|e| ProviderError::Parse(format!("刷新响应解析失败: {}", e)))?;
        let (new_token, new_uid, name, vip) = self.extract_credentials(&json, &key, ct);
        let message = if new_token.is_some() {
            None
        } else {
            Self::login_error_message(&json)
                .or_else(|| Some("登录态刷新未成功，本地凭据已保留".to_string()))
        };
        if let Some(ref t) = new_token {
            if let Ok(mut c) = self.creds.write() {
                c.token = Some(t.clone());
                if let Some(id) = new_uid.or(Some(uid)) {
                    c.user_id = Some(id);
                }
                if let Some(ref n) = name {
                    if !n.trim().is_empty() {
                        c.user_name = Some(n.clone());
                    }
                }
                if vip.is_some() {
                    c.vip_type = vip;
                }
                if let Some(t1) = loose_str(json.pointer("/data/t1")) {
                    c.t1 = Some(t1);
                }
                c.token_refreshed_at = Some(Self::now_secs());
            }
            self.persist_session();
        }
        Ok(LoginResult {
            success: new_token.is_some(),
            token: None,
            user_id: new_uid.or(Some(uid)),
            user_name: name,
            vip_type: vip,
            message,
        })
    }

    /// 判断当前已保存的酷狗会话是否到达定期静默续期窗口
    pub(crate) fn needs_auto_refresh(&self, now_secs: u64) -> bool {
        if !self.is_enabled() {
            return false;
        }
        let Ok(c) = self.creds.read() else {
            return false;
        };
        if c.token.as_deref().map(|s| s.is_empty()).unwrap_or(true) {
            return false;
        }
        match c.token_refreshed_at {
            Some(ts) => now_secs.saturating_sub(ts) >= AUTO_REFRESH_INTERVAL_SECS,
            // 升级前遗留会话没有记录刷新时间，首次联网静默续期一次以建立时间基线
            None => true,
        }
    }

    /// 若达到静默续期窗口则后台换发一次新 token；失败绝不清空本地凭据
    pub async fn auto_refresh_if_due(&self) -> bool {
        if !self.needs_auto_refresh(Self::now_secs()) {
            return false;
        }
        self.ensure_device_registered().await;
        match self.refresh_token().await {
            Ok(res) if res.success => {
                eprintln!("[kugou] 后台静默续期成功");
                true
            }
            Ok(res) => {
                eprintln!(
                    "[kugou] 后台静默续期未成功（本地会话已保留）：{}",
                    res.message.as_deref().unwrap_or("未知原因")
                );
                false
            }
            Err(e) => {
                eprintln!("[kugou] 后台静默续期异常（本地会话已保留）：{}", e);
                false
            }
        }
    }

    /// 拉取当前账号资料：POST /v3/get_my_info（x-router: usercenter.kugou.com）
    ///
    /// 用途：验证 token 是否仍然有效，并补全 userid / 昵称 / VIP（二维码登录
    /// 返回体有时不含 userid，缺失会导致刷新登录被误判为"没有可用的 token"）。
    async fn fetch_user_info(&self) -> Result<UserInfo> {
        let token = self
            .token_only()
            .ok_or_else(|| ProviderError::AuthRequired("请先登录酷狗账号".into()))?;
        let uid = self
            .creds
            .read()
            .ok()
            .and_then(|c| c.user_id)
            .unwrap_or(0);
        let clienttime = Self::clienttime_ms() / 1000;
        let p = crypto::rsa_encrypt(
            &serde_json::json!({"token": token, "clienttime": clienttime}).to_string(),
            crypto::STANDARD_RSA_PUBLIC_KEY_B64,
        )
        .map_err(ProviderError::Other)?
        .to_uppercase();
        let body_str = ordered_json(&[
            ("visit_time", serde_json::json!(clienttime)),
            ("usertype", serde_json::json!(1)),
            ("p", serde_json::json!(p)),
            ("userid", serde_json::json!(uid)),
        ]);
        let signed = self.build_signed_request(
            GATEWAY_HOST,
            "/v3/get_my_info",
            &body_str,
            &[("plat", "1".to_string())],
            &[],
            Some("usercenter.kugou.com"),
        );
        let mut req = self
            .client
            .post(&signed.url)
            .header("Content-Type", "application/json")
            .body(body_str);
        for (k, v) in &signed.headers {
            req = req.header(k, v);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| ProviderError::Network(format!("获取账号资料失败: {}", e)))?;
        let status = resp.status().as_u16();
        let text = resp
            .text()
            .await
            .map_err(|e| ProviderError::Parse(format!("读取账号资料响应失败: {}", e)))?;
        let json: serde_json::Value = serde_json::from_str(&text).map_err(|e| {
            ProviderError::Parse(format!("账号资料响应解析失败（HTTP {}）: {}", status, e))
        })?;

        let code = json.get("status").and_then(|v| v.as_i64())
            .or_else(|| json.get("error_code").and_then(|v| v.as_i64()))
            .unwrap_or(0);
        let data = json.get("data").filter(|v| v.is_object());
        let err_msg = json
            .get("error_msg")
            .or_else(|| json.get("msg"))
            .or_else(|| json.get("message"))
            .and_then(|v| v.as_str())
            .map(String::from);
        // status=1 表示成功；部分版本成功时 status 缺失但带 data
        let ok = code == 1 || (data.is_some() && code == 0);
        if !ok {
            let msg = err_msg.unwrap_or_else(|| format!("账号资料校验失败（状态码 {}）", code));
            // 20017/20018/30020 属于 token 失效/未授权族
            if matches!(code, 20017 | 20018 | 30020) {
                return Err(ProviderError::Unauthorized(msg));
            }
            return Err(ProviderError::Other(msg));
        }

        let data = data.ok_or_else(|| ProviderError::Parse("账号资料缺少 data".into()))?;
        Ok(UserInfo {
            user_id: loose_i64(data.get("userid")).or_else(|| loose_i64(data.get("user_id"))),
            nickname: loose_str(data.get("nickname"))
                .or_else(|| loose_str(data.get("username")))
                .or_else(|| loose_str(data.get("nick_name"))),
            vip_type: loose_i64(data.get("vip_type"))
                .or_else(|| loose_i64(data.get("vip_type_id"))),
        })
    }

    /// 校验并刷新会话（供界面"刷新"按钮使用）。
    ///
    /// 设计原则：**校验失败不等于登录失败**。
    /// - 服务端确认有效 → 刷新昵称/VIP，valid=true
    /// - token 明确失效 → 再尝试一次 login_by_token；仍失败才 valid=false（保留本地凭据，提示重新登录）
    /// - 网络异常 → 保留会话，valid=true 但给出提示
    pub async fn session_status(&self) -> SessionStatus {
        let logged_in = self.has_session();
        if !logged_in {
            return SessionStatus {
                logged_in: false,
                valid: false,
                user_id: None,
                user_name: None,
                vip_type: None,
                message: Some("尚未登录".into()),
            };
        }

        self.ensure_device_registered().await;

        match self.fetch_user_info().await {
            Ok(info) => {
                self.update_profile(info.user_id, info.nickname, info.vip_type);
                self.snapshot_status(true, None)
            }
            Err(ProviderError::Network(e)) => SessionStatus {
                message: Some(format!("网络异常，暂无法在服务端校验登录态；本地会话已保留（{}）", e)),
                ..self.snapshot_status(true, None)
            },
            Err(ProviderError::Unauthorized(e)) => {
                // 服务端明确判定 token 失效：再尝试一次 token 换发，仍失败才提示重新登录
                match self.refresh_token().await {
                    Ok(r) if r.success => SessionStatus {
                        message: Some("登录态已刷新".into()),
                        ..self.snapshot_status(true, None)
                    },
                    other => {
                        let why = match other {
                            Ok(r) => r.message,
                            Err(e2) => Some(e2.to_string()),
                        };
                        SessionStatus {
                            message: Some(format!(
                                "服务端判定登录态已失效（{}）{}，请退出后重新扫码登录",
                                e,
                                why.map(|w| format!("：{}", w)).unwrap_or_default()
                            )),
                            ..self.snapshot_status(false, None)
                        }
                    }
                }
            }
            // 解析失败 / 接口临时不可用：不能据此判定用户掉线，保留会话并如实说明
            Err(e) => SessionStatus {
                message: Some(format!(
                    "暂无法在服务端确认登录态（{}）；本地会话已保留，云端数据仍可尝试同步",
                    e
                )),
                ..self.snapshot_status(true, None)
            },
        }
    }

    fn snapshot_status(&self, valid: bool, message: Option<String>) -> SessionStatus {
        let c = self.creds.read().ok();
        SessionStatus {
            logged_in: c.as_ref().and_then(|c| c.token.clone()).is_some(),
            valid,
            user_id: c.as_ref().and_then(|c| c.user_id),
            user_name: c.as_ref().and_then(|c| c.user_name.clone()),
            vip_type: c.as_ref().and_then(|c| c.vip_type),
            message,
        }
    }

    // ---------------- 二维码登录 ----------------

    /// 构造 Web 签名（EncryptType.web）的 GET 请求 URL。
    /// 注意：Web 签名只覆盖业务参数，不叠加 Android 默认参数与 KG 头。
    fn build_web_signed_url(&self, base_url: &str, path: &str, params: &[(&str, String)]) -> String {
        // 参考包 httpClient.get 会先合并 buildDefaultParams()，再用 Web 签名，
        // 因此默认参数（appid/clientver/clienttime/mid/dfid/uuid）必须参与签名与 query。
        let clienttime_secs = Self::clienttime_ms() / 1000;
        let mut map: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
        map.insert("appid".into(), crypto::STANDARD_APPID.to_string());
        map.insert("clientver".into(), crypto::STANDARD_CLIENTVER.to_string());
        map.insert("clienttime".into(), clienttime_secs.to_string());
        map.insert("mid".into(), self.mid());
        map.insert("dfid".into(), self.dfid());
        map.insert("uuid".into(), "-".to_string());
        for (k, v) in params {
            map.insert((*k).to_string(), v.clone());
        }
        let signature = crypto::signature_web_params(&map);
        map.insert("signature".into(), signature);
        let query = map
            .iter()
            .map(|(k, v)| format!("{}={}", k, url_encode(v)))
            .collect::<Vec<_>>()
            .join("&");
        format!("{}{}?{}", base_url, path, query)
    }

    /// 获取二维码：GET https://login-user.kugou.com/v2/qrcode
    pub async fn get_qr_code(&self, with_image: bool) -> Result<QrCodeInfo> {
        self.require_enabled()?;
        let qrcode_txt = format!(
            "https://h5.kugou.com/apps/loginQRCode/html/index.html?appid={}&",
            crypto::STANDARD_APPID
        );
        let mut params: Vec<(&str, String)> = vec![
            ("appid", "1001".to_string()),
            ("type", "1".to_string()),
            ("plat", "4".to_string()),
            ("qrcode_txt", qrcode_txt),
            ("srcappid", crypto::SRC_APPID.to_string()),
        ];
        if with_image {
            params.push(("qrimg", "1".to_string()));
        }
        let url = self.build_web_signed_url("https://login-user.kugou.com", "/v2/qrcode", &params);
        let resp = self.client.get(&url)
            .header("User-Agent", DEFAULT_USER_AGENT)
            .send().await
            .map_err(|e| ProviderError::Network(format!("获取二维码请求失败: {}", e)))?;
        let json: serde_json::Value = resp.json().await
            .map_err(|e| ProviderError::Parse(format!("二维码响应解析失败: {}", e)))?;
        let data = json.get("data");
        let qr_code = data.and_then(|d| d.get("qrcode")).and_then(|v| v.as_str())
            .map(String::from)
            .ok_or_else(|| ProviderError::Other(
                json.get("error_msg").and_then(|v| v.as_str()).unwrap_or("未返回二维码").to_string()
            ))?;
        Ok(QrCodeInfo {
            qr_code,
            qr_url: data.and_then(|d| d.get("qrcode_txt")).and_then(|v| v.as_str()).map(String::from),
            qr_img: data.and_then(|d| d.get("qrcode_img")).and_then(|v| v.as_str()).map(String::from),
            expire_secs: data.and_then(|d| d.get("expire_time")).and_then(|v| v.as_i64()),
        })
    }

    /// 查询二维码扫码状态：GET https://login-user.kugou.com/v2/get_userinfo_qrcode
    /// 状态：0=已过期, 1=等待扫码, 2=已扫码待确认, 4=已确认(带 token)
    pub async fn check_qr_code(&self, info: &QrCodeInfo) -> Result<QrCheckResult> {
        self.require_enabled()?;
        let params: Vec<(&str, String)> = vec![
            ("plat", "4".to_string()),
            ("appid", crypto::STANDARD_APPID.to_string()),
            ("srcappid", crypto::SRC_APPID.to_string()),
            ("qrcode", info.qr_code.clone()),
        ];
        let url = self.build_web_signed_url(
            "https://login-user.kugou.com", "/v2/get_userinfo_qrcode", &params,
        );
        let resp = self.client.get(&url)
            .header("User-Agent", DEFAULT_USER_AGENT)
            .send().await
            .map_err(|e| ProviderError::Network(format!("查询二维码状态失败: {}", e)))?;
        let json: serde_json::Value = resp.json().await
            .map_err(|e| ProviderError::Parse(format!("二维码状态响应解析失败: {}", e)))?;
        let data = json.get("data");
        let status = data.and_then(|d| d.get("status")).and_then(|v| v.as_i64());
        let (state, login_result) = match status {
            Some(0) => (QrCodeState::Expired, None),
            Some(1) => (QrCodeState::Waiting, None),
            Some(2) => (QrCodeState::Scanned, None),
            Some(4) => {
                let token = loose_str(data.and_then(|d| d.get("token")));
                let mut uid = loose_i64(data.and_then(|d| d.get("userid")))
                    .or_else(|| loose_i64(data.and_then(|d| d.get("user_id"))));
                let mut name = loose_str(data.and_then(|d| d.get("username")))
                    .or_else(|| loose_str(data.and_then(|d| d.get("nickname"))));
                let mut vip = loose_i64(data.and_then(|d| d.get("vip_type")))
                    .or_else(|| loose_i64(data.and_then(|d| d.get("vip_type_id"))));
                if let Some(ref t) = token {
                    self.save_session(t, uid, name.clone());
                    self.update_profile(None, None, vip);
                    // 二维码登录同样需要真实 dfid，否则云歌单/收藏会被拒
                    self.ensure_device_registered().await;
                    // 二维码确认响应有时不含 userid / 昵称。缺字段会让后续"刷新登录"
                    // 被判成没有可用凭据，因此这里主动拉一次资料补全。
                    if uid.is_none() || name.is_none() {
                        if let Ok(info) = self.fetch_user_info().await {
                            uid = info.user_id.or(uid);
                            name = info.nickname.clone().or(name);
                            vip = info.vip_type.or(vip);
                            self.update_profile(info.user_id, info.nickname, info.vip_type);
                        }
                    }
                    let confirmed = LoginResult {
                        success: true,
                        token: None,
                        user_id: uid,
                        user_name: name,
                        vip_type: vip,
                        message: None,
                    };
                    (QrCodeState::Confirmed, Some(confirmed))
                } else {
                    (QrCodeState::Error, None)
                }
            }
            _ => (QrCodeState::Error, None),
        };
        Ok(QrCheckResult {
            state,
            login_result,
            message: json.get("error_msg").and_then(|v| v.as_str()).map(String::from),
        })
    }
}

impl Default for CommunityAuth {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enabled_by_default() {
        // 用户要求直接使用逆向登录接口，因此默认可用
        let auth = CommunityAuth::new();
        assert!(auth.is_enabled());
    }

    #[test]
    fn disabling_blocks_requests() {
        let auth = CommunityAuth::new();
        auth.set_enabled(false);
        assert!(!auth.is_enabled());
    }

    #[tokio::test]
    async fn phone_validation() {
        let auth = CommunityAuth::new();
        let r = auth.send_captcha("123").await.unwrap();
        assert!(!r.success);
        assert_eq!(r.error_code, Some(20017));
    }

    #[test]
    fn signed_request_has_default_params_and_signature() {
        let auth = CommunityAuth::new();
        let body_str = ordered_json(&[("businessid", serde_json::json!(5)), ("mobile", serde_json::json!("13800138000")), ("plat", serde_json::json!(3))]);
        let req = auth.build_signed_request(
            LOGIN_HOST,
            "/v7/send_mobile_code",
            &body_str,
            &[],
            &[("mid", auth.mid())],
            None,
        );
        // URL 必须带默认参数与签名
        assert!(req.url.starts_with("http://login.user.kugou.com/v7/send_mobile_code?"));
        for key in ["appid=1005", "clientver=20489", "clienttime=", "mid=", "dfid=-", "uuid=-", "signature="] {
            assert!(req.url.contains(key), "缺少参数 {}：{}", key, req.url);
        }
        // 签名应为 32 位十六进制（从 query 中精确提取该参数）
        let query = req.url.split('?').nth(1).unwrap();
        let sig = query
            .split('&')
            .find_map(|kv| kv.strip_prefix("signature="))
            .expect("应存在 signature 参数");
        assert_eq!(sig.len(), 32, "signature 长度异常: {}", sig);
        assert!(sig.chars().all(|c| c.is_ascii_hexdigit()));
        // 必须带 KG 通用头
        let header_names: Vec<&str> = req.headers.iter().map(|(k, _)| k.as_str()).collect();
        for h in ["User-Agent", "Accept", "dfid", "clienttime", "mid", "kg-rc", "kg-thash", "kg-rec", "kg-rf"] {
            assert!(header_names.contains(&h), "缺少头 {}", h);
        }
    }

    #[test]
    fn signed_request_router_sets_x_router_header() {
        let auth = CommunityAuth::new();
        let body_str = ordered_json(&[("username", serde_json::json!("u")), ("params", serde_json::json!("p"))]);
        let req = auth.build_signed_request(
            GATEWAY_HOST,
            "/v9/login_by_pwd",
            &body_str,
            &[],
            &[],
            Some("login.user.kugou.com"),
        );
        assert!(req.url.starts_with("https://gateway.kugou.com/v9/login_by_pwd?"));
        assert!(req.headers.iter().any(|(k, v)| k == "x-router" && v == "login.user.kugou.com"));
    }

    #[test]
    fn login_error_message_maps_known_codes() {
        let msg = CommunityAuth::login_error_message(&serde_json::json!({
            "error_code": 20028, "error_msg": "risk control"
        })).unwrap();
        assert!(msg.contains("验证码登录"), "风控错误应提示改用验证码：{}", msg);

        let msg2 = CommunityAuth::login_error_message(&serde_json::json!({
            "error_code": 12345, "error_msg": "bad credential"
        })).unwrap();
        assert!(msg2.contains("12345") && msg2.contains("bad credential"));
    }

    #[test]
    fn session_persists_and_logout_clears() {
        let dir = std::env::temp_dir().join(format!("rustmusic_auth_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let auth = CommunityAuth::new();
        auth.init_data_dir(dir.clone());
        auth.save_session("test-token", Some(42), Some("tester".into()));
        assert!(auth.has_session());

        // 新建实例应能从磁盘恢复会话
        let auth2 = CommunityAuth::new();
        auth2.init_data_dir(dir.clone());
        assert!(auth2.has_session());
        let (id, name) = auth2.session_info().unwrap();
        assert_eq!(id, 42);
        assert_eq!(name, "tester");

        auth2.logout();
        assert!(!auth2.has_session());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_restores_device_identity() {
        let dir = std::env::temp_dir().join(format!("rustmusic_auth_mid_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);

        let auth = CommunityAuth::new();
        auth.init_data_dir(dir.clone());
        auth.save_session("tok", Some(7), Some("n".into()));
        // 会话改成 DPAPI 密文落盘：读回来要能解开，且里面必须含 mid
        let cipher = std::fs::read(dir.join("kugou_session.bin")).expect("应生成加密会话文件");
        let plain = crate::system::secure::unprotect(&cipher).expect("会话文件应可解密");
        let text = String::from_utf8(plain).unwrap();
        assert!(text.contains("\"mid\""), "会话文件应保存 mid：{}", text);
        assert!(
            !dir.join("kugou_session.json").exists(),
            "加密写入后不应再留明文文件"
        );

        // 重启后 mid 必须与上次一致，否则 token 会因设备指纹变更被服务端拒绝
        let auth2 = CommunityAuth::new();
        auth2.init_data_dir(dir.clone());
        assert_eq!(auth2.mid(), auth.mid());
        assert_eq!(auth2.session_info().unwrap().0, 7);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_plaintext_session_is_migrated() {
        let dir = std::env::temp_dir().join(format!("rustmusic_auth_mig_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        // 旧版本留下的明文会话
        let legacy = dir.join("kugou_session.json");
        std::fs::write(
            &legacy,
            r#"{"token":"old-token","user_id":9,"user_name":"legacy","mid":"M1","dfid":"D1","guid":"G1"}"#,
        )
        .unwrap();

        let auth = CommunityAuth::new();
        auth.init_data_dir(dir.clone());
        assert!(auth.has_session(), "应能从旧明文文件恢复登录态");
        assert_eq!(auth.session_info().unwrap().0, 9);
        assert_eq!(auth.mid(), "M1");
        assert!(!legacy.exists(), "迁移后应删除明文文件");
        let cipher = std::fs::read(dir.join("kugou_session.bin")).expect("应生成加密文件");
        assert!(crate::system::secure::unprotect(&cipher).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn session_status_without_token_is_not_logged_in() {
        let auth = CommunityAuth::new();
        let st = auth.session_status().await;
        assert!(!st.logged_in);
        assert!(!st.valid);
        assert!(st.message.is_some());
    }

    #[test]
    fn token_refreshed_at_persists_and_controls_auto_refresh() {
        let dir = std::env::temp_dir().join(format!(
            "rustmusic_auth_autorefresh_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);

        // 未登录不需要自动续期
        let auth = CommunityAuth::new();
        auth.init_data_dir(dir.clone());
        let now = CommunityAuth::now_secs();
        assert!(!auth.needs_auto_refresh(now));

        // 刚登录保存的会话记录时间戳，短期内不重复续期；满 3 天后触发
        auth.save_session("fresh-tok", Some(100), Some("alice".into()));
        assert!(!auth.needs_auto_refresh(now + 3600));
        assert!(auth.needs_auto_refresh(now + AUTO_REFRESH_INTERVAL_SECS + 5));

        // 重启恢复后仍保留 token_refreshed_at
        let auth2 = CommunityAuth::new();
        auth2.init_data_dir(dir.clone());
        assert!(!auth2.needs_auto_refresh(now + 3600));
        assert!(auth2.needs_auto_refresh(now + AUTO_REFRESH_INTERVAL_SECS + 5));

        // 禁用社区登录后不再触发自动续期
        auth2.set_enabled(false);
        assert!(!auth2.needs_auto_refresh(now + AUTO_REFRESH_INTERVAL_SECS + 5));

        // 升级前老会话无 token_refreshed_at 时应触发一次静默续期
        let legacy_dir = std::env::temp_dir().join(format!(
            "rustmusic_auth_legacy_ts_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&legacy_dir);
        let _ = std::fs::create_dir_all(&legacy_dir);
        std::fs::write(
            legacy_dir.join("kugou_session.json"),
            r#"{"token":"old-tok","user_id":11,"user_name":"old","mid":"M2","dfid":"D2","guid":"G2"}"#,
        )
        .unwrap();
        let auth3 = CommunityAuth::new();
        auth3.init_data_dir(legacy_dir.clone());
        assert!(auth3.needs_auto_refresh(now));

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&legacy_dir);
    }
}
