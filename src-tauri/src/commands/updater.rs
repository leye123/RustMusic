//! 在线更新 Tauri 命令层：暴露给前端的检查、测速、下载、安装与偏好设置接口。

use tauri::{AppHandle, State};

use crate::state::AppState;
use crate::system::updater::{
    self, RouteProbeReport, UpdateCheckResult, UpdateDownloadResult, UpdateSettings, UpdaterState,
};

/// 读取在线更新偏好（自动检查、线路模式、自定义镜像、忽略版本）
#[tauri::command]
pub fn get_update_settings(state: State<'_, AppState>) -> UpdateSettings {
    updater::read_settings(&state)
}

/// 更新在线更新偏好；线路或镜像变化时自动清空测速缓存
#[tauri::command]
pub fn set_update_settings(
    state: State<'_, AppState>,
    updater_state: State<'_, UpdaterState>,
    auto_check: Option<bool>,
    route_mode: Option<String>,
    custom_mirror: Option<String>,
    ignored_version: Option<String>,
) -> Result<UpdateSettings, String> {
    let route_changed = route_mode.is_some() || custom_mirror.is_some();
    let saved = updater::save_settings(&state, auto_check, route_mode, custom_mirror, ignored_version)?;
    if route_changed {
        updater_state.invalidate_probe();
    }
    Ok(saved)
}

/// 并发测试国内代理与 GitHub 直连速率与稳定性，返回完整测速报告
#[tauri::command]
pub async fn probe_update_routes(
    state: State<'_, AppState>,
    updater_state: State<'_, UpdaterState>,
    force: Option<bool>,
) -> Result<RouteProbeReport, String> {
    let (report, _) = updater::probe_routes(&state, &updater_state, force.unwrap_or(true)).await;
    Ok(report)
}

/// 使用最优线路检查是否有新版本
#[tauri::command]
pub async fn check_for_update(
    app: AppHandle,
    state: State<'_, AppState>,
    updater_state: State<'_, UpdaterState>,
    force_probe: Option<bool>,
) -> Result<UpdateCheckResult, String> {
    updater::check_for_update(&app, &state, &updater_state, force_probe.unwrap_or(false)).await
}

/// 下载安装包并完成 Ed25519 Minisign 签名校验（进度通过 `update-progress` 事件推送）
#[tauri::command]
pub async fn download_update(
    app: AppHandle,
    updater_state: State<'_, UpdaterState>,
) -> Result<UpdateDownloadResult, String> {
    updater::download_update(&app, &updater_state).await
}

/// 优雅退出音频与数据库后，启动已校验的 NSIS 安装包覆盖升级并自动重启
#[tauri::command]
pub fn install_update(
    app: AppHandle,
    state: State<'_, AppState>,
    updater_state: State<'_, UpdaterState>,
) -> Result<(), String> {
    updater::install_ready_update(&app, &state, &updater_state)
}
