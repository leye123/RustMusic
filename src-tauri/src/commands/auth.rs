//! 酷狗社区接口登录命令（opt-in）。
//! 所有 token 仅存后端内存，不返回前端、不落 SQLite。

use tauri::State;

use crate::error::AppError;
use crate::providers::kugou::community_auth::{
    CaptchaResult, LoginResult, QrCheckResult, QrCodeInfo, SessionStatus,
};
use crate::state::AppState;

/// 是否启用社区接口登录（默认关闭）
#[tauri::command]
pub fn get_community_login_enabled(state: State<'_, AppState>) -> bool {
    state.providers.kugou_community_auth().is_enabled()
}

/// 启用/关闭社区接口登录（opt-in，用户需自行承担逆向接口风险）
#[tauri::command]
pub fn set_community_login_enabled(state: State<'_, AppState>, enabled: bool) {
    let auth = state.providers.kugou_community_auth();
    auth.set_enabled(enabled);
    if !enabled {
        auth.logout();
    }
}

/// 当前会话信息（不含 token）
#[tauri::command]
pub fn get_login_session(state: State<'_, AppState>) -> Option<LoginSession> {
    state.providers.kugou_community_auth().session_info().map(|(id, name)| LoginSession {
        user_id: id,
        user_name: name,
    })
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginSession {
    pub user_id: i64,
    pub user_name: String,
}

#[tauri::command]
pub async fn send_captcha(
    state: State<'_, AppState>,
    phone: String,
) -> Result<CaptchaResult, AppError> {
    state.providers.kugou_community_auth().send_captcha(&phone).await
        .map_err(|e| e.to_app_error())
}

#[tauri::command]
pub async fn login_by_captcha(
    state: State<'_, AppState>,
    phone: String,
    captcha: String,
) -> Result<LoginResult, AppError> {
    let res = state
        .providers
        .kugou_community_auth()
        .login_by_captcha(&phone, &captcha)
        .await
        .map_err(|e| e.to_app_error())?;
    if res.success {
        state.clear_failed_cache();
    }
    Ok(res)
}

#[tauri::command]
pub async fn login_by_password(
    state: State<'_, AppState>,
    username: String,
    password: String,
) -> Result<LoginResult, AppError> {
    let res = state
        .providers
        .kugou_community_auth()
        .login_by_password(&username, &password)
        .await
        .map_err(|e| e.to_app_error())?;
    if res.success {
        state.clear_failed_cache();
    }
    Ok(res)
}

#[tauri::command]
pub async fn refresh_login(state: State<'_, AppState>) -> Result<LoginResult, AppError> {
    let res = state
        .providers
        .kugou_community_auth()
        .refresh_token()
        .await
        .map_err(|e| e.to_app_error())?;
    if res.success {
        state.clear_failed_cache();
    }
    Ok(res)
}

/// 校验当前登录态（服务端确认 token 是否有效），并补全昵称/VIP。
/// 与 refresh_login 的区别：校验失败不会清空本地会话，界面用它判断"是否真的掉线"。
#[tauri::command]
pub async fn get_login_session_status(state: State<'_, AppState>) -> Result<SessionStatus, AppError> {
    Ok(state.providers.kugou_community_auth().session_status().await)
}

#[tauri::command]
pub fn community_logout(state: State<'_, AppState>) {
    state.providers.kugou_community_auth().logout();
}

/// 获取酷狗登录二维码（含 base64 图片）
#[tauri::command]
pub async fn qr_get_code(state: State<'_, AppState>) -> Result<QrCodeInfo, AppError> {
    state.providers.kugou_community_auth().get_qr_code(true).await
        .map_err(|e| e.to_app_error())
}

/// 查询二维码扫码状态；确认登录时返回会话信息（不含 token）
#[tauri::command]
pub async fn qr_check_state(
    state: State<'_, AppState>,
    info: QrCodeInfo,
) -> Result<QrCheckResult, AppError> {
    let res = state
        .providers
        .kugou_community_auth()
        .check_qr_code(&info)
        .await
        .map_err(|e| e.to_app_error())?;
    if res.login_result.as_ref().map(|r| r.success).unwrap_or(false) {
        state.clear_failed_cache();
    }
    Ok(res)
}

// ===== 网易云音乐（仅二维码扫码登录，原生直连） =====

#[tauri::command]
pub fn netease_get_community_login_enabled(state: State<'_, AppState>) -> bool {
    state.providers.netease_auth().is_enabled()
}

#[tauri::command]
pub fn netease_set_community_login_enabled(state: State<'_, AppState>, enabled: bool) {
    state.providers.netease_auth().set_enabled(enabled);
}

#[tauri::command]
pub fn netease_get_login_session(state: State<'_, AppState>) -> Option<LoginSession> {
    state.providers.netease_auth().session_info().map(|(id, name)| LoginSession {
        user_id: id,
        user_name: name,
    })
}

#[tauri::command]
pub async fn netease_get_login_session_status(
    state: State<'_, AppState>,
) -> Result<SessionStatus, AppError> {
    Ok(state.providers.netease_auth().session_status().await)
}

#[tauri::command]
pub fn netease_logout(state: State<'_, AppState>) {
    state.providers.netease_auth().logout();
}

#[tauri::command]
pub async fn netease_qr_get_code(state: State<'_, AppState>) -> Result<QrCodeInfo, AppError> {
    state
        .providers
        .netease_auth()
        .get_qr_code()
        .await
        .map_err(|e| e.to_app_error())
}

#[tauri::command]
pub async fn netease_qr_check_state(
    state: State<'_, AppState>,
    info: QrCodeInfo,
) -> Result<QrCheckResult, AppError> {
    let res = state
        .providers
        .netease_auth()
        .check_qr_code(&info)
        .await
        .map_err(|e| e.to_app_error())?;
    if res.login_result.as_ref().map(|r| r.success).unwrap_or(false) {
        state.clear_failed_cache();
    }
    Ok(res)
}
