//! 音乐平台 Provider 命令（UI 侧账号管理的数据来源）。
//! 所有能力状态与错误信息均来自真实 Provider 实现，不伪造数据。

use tauri::State;

use crate::domain::AuthorizationStatus;
use crate::error::AppError;
use crate::providers::{ProviderError, ProviderSummary};
use crate::state::AppState;

#[tauri::command]
pub fn list_providers(state: State<'_, AppState>) -> Vec<ProviderSummary> {
    state.providers.list_providers()
}

#[tauri::command]
pub async fn get_provider_status(
    state: State<'_, AppState>,
    provider_id: String,
) -> Result<AuthorizationStatus, AppError> {
    if provider_id == "kugou" && state.providers.kugou_community_auth().has_session() {
        return Ok(AuthorizationStatus::Connected);
    }
    if provider_id == "netease" && state.providers.netease_auth().has_session() {
        return Ok(AuthorizationStatus::Connected);
    }
    let p = state.providers.get(&provider_id)
        .ok_or_else(|| ProviderError::Other(format!("未注册的平台: {}", provider_id)).to_app_error())?;
    Ok(p.authorization_status().await)
}

#[tauri::command]
pub async fn provider_login(
    state: State<'_, AppState>,
    provider_id: String,
) -> Result<(), AppError> {
    state.providers.login(&provider_id).await.map(|_| ()).map_err(|e| e.to_app_error())
}

#[tauri::command]
pub async fn provider_logout(
    state: State<'_, AppState>,
    provider_id: String,
) -> Result<(), AppError> {
    if provider_id == "kugou" {
        state.providers.kugou_community_auth().logout();
    } else if provider_id == "netease" {
        state.providers.netease_auth().logout();
    }
    state.providers.logout(&provider_id).await.map_err(|e| e.to_app_error())
}

/// 同步（酷狗走社区接口云同步；其他平台当前不支持，明确返回错误）
#[tauri::command]
pub async fn provider_sync(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    provider_id: String,
) -> Result<(), AppError> {
    if provider_id == "kugou" {
        let auth = state.providers.kugou_community_auth();
        if auth.has_session() {
            let handle = app.clone();
            return crate::services::sync::sync_kugou_cloud(
                &state.db,
                auth,
                "kugou",
                move |name, done, total| {
                    let _ = tauri::Emitter::emit(
                        &handle,
                        "sync-progress",
                        serde_json::json!({
                            "stage": "playlists",
                            "name": name,
                            "done": done,
                            "total": total,
                        }),
                    );
                },
            )
            .await
            .map(|_| ())
            .map_err(|e| e.to_app_error());
        }
    }
    if provider_id == "netease" {
        let auth = state.providers.netease_auth();
        if auth.has_session() {
            let handle = app.clone();
            return crate::services::sync::sync_netease_cloud(&state.db, auth, move |name, done, total| {
                let _ = tauri::Emitter::emit(
                    &handle,
                    "sync-progress",
                    serde_json::json!({
                        "providerId": "netease",
                        "stage": "playlists",
                        "name": name,
                        "done": done,
                        "total": total,
                    }),
                );
            })
            .await
            .map(|_| ())
            .map_err(|e| e.to_app_error());
        }
    }
    match state.providers.get(&provider_id) {
        Some(p) => p.sync_library().await.map(|_| ()).map_err(|e| e.to_app_error()),
        None => Err(ProviderError::Other(format!("未注册的平台: {}", provider_id)).to_app_error()),
    }
}
