//! 统一音频处理中心 Tauri IPC 命令：
//! - 多段参数/图形均衡器（5/10/15/31/自定义段、真实传递函数频响曲线、导入导出）
//! - 音效预设管理（12 套内置 + 自定义 CRUD + 按歌曲/设备自动绑定 + 导入导出）
//! - 9 大模块化 DSP 音效链开关、参数与顺序编排
//! - ReplayGain & ITU-R BS.1770-4 / EBU R128 单曲/专辑/全库异步响度扫描（严格只读音频文件）
//! - 淡入淡出、双流 Crossfade 与 Gapless 无缝播放配置
//! - 声道平衡与 ITU-R BS.775-3 多声道下混矩阵
//! - 实时频谱分析器 FFT / 窗函数 / 颜色 / 帧率配置
//! - 重采样质量、输出设备、WASAPI 共享/独占模式、设备配置档案与全链路实时状态遥测

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::Ordering;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::audio::channel::ChannelSettings;
use crate::audio::effects::{describe_effects, EffectDescriptor, EffectsChainSettings};
use crate::audio::eq::{compute_frequency_response, EqFrequencyResponse, EqMode, EqSettings};
use crate::audio::fade::PlaybackTransitionSettings;
use crate::audio::loudness::analyze_audio_file;
use crate::audio::output::{
    platform_output_capabilities, AudioOutputMode, AudioPipelineStatus, OutputSettings,
    PlatformBackendCapability,
};
use crate::audio::presets::{AudioPreset, AudioPresetStore};
use crate::audio::replaygain::{read_tags_from_file, ReplayGainSettings, RgMode, TrackLoudnessMeta};
use crate::audio::{AudioEngine, OutputDevice};
use crate::database::repositories::{
    loudness_repo::{self, CachedLoudnessRow},
    settings_repo, song_repo,
};
use crate::database::Db;
use crate::error::AppError;
use crate::state::AppState;
use crate::visualizer::models::SpectrumAnalyzerConfig;

const KEY_EQ: &str = "eq_settings";
const KEY_EFFECTS: &str = "effects_settings";
const KEY_PRESETS: &str = "audio_presets_store";
const KEY_REPLAYGAIN: &str = "replaygain_settings";
const KEY_TRANSITION: &str = "transition_settings";
const KEY_CHANNEL: &str = "channel_settings";
const KEY_SPECTRUM: &str = "spectrum_analyzer_config";
const KEY_OUTPUT: &str = "output_settings";
const KEY_DEVICE_PROFILES: &str = "audio_device_profiles";

/// 按输出设备自动切换的音频配置档案
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceAudioProfile {
    pub eq: EqSettings,
    pub effects: EffectsChainSettings,
    pub channel: ChannelSettings,
    pub output_mode: AudioOutputMode,
    pub target_sample_rate: u32,
}

/// 完整音频中心可版本化导入/导出配置包
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MasterAudioConfig {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub eq: EqSettings,
    #[serde(default)]
    pub effects: EffectsChainSettings,
    #[serde(default)]
    pub presets: AudioPresetStore,
    #[serde(default)]
    pub replaygain: ReplayGainSettings,
    #[serde(default)]
    pub transition: PlaybackTransitionSettings,
    #[serde(default)]
    pub channel: ChannelSettings,
    #[serde(default)]
    pub spectrum: SpectrumAnalyzerConfig,
    #[serde(default)]
    pub output: OutputSettings,
    #[serde(default)]
    pub device_profiles: HashMap<String, DeviceAudioProfile>,
}

const fn default_schema_version() -> u32 {
    1
}

fn load_json_setting<T: for<'de> Deserialize<'de> + Default>(
    conn: &rusqlite::Connection,
    key: &str,
) -> T {
    settings_repo::get_or(conn, key, "")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .and_then(|s| serde_json::from_str::<T>(&s).ok())
        .unwrap_or_default()
}

fn save_json_setting<T: Serialize>(
    conn: &rusqlite::Connection,
    key: &str,
    val: &T,
) -> Result<(), AppError> {
    let text = serde_json::to_string(val).map_err(|e| AppError::new("JSON_ERROR", e.to_string()))?;
    settings_repo::set(conn, key, &text).map_err(|e| AppError::new("DB_ERROR", e.to_string()))
}

fn load_preset_store(conn: &rusqlite::Connection) -> AudioPresetStore {
    load_json_setting::<AudioPresetStore>(conn, KEY_PRESETS)
}

fn load_replaygain_settings_from_db(conn: &rusqlite::Connection) -> ReplayGainSettings {
    if let Ok(raw) = settings_repo::get_or(conn, KEY_REPLAYGAIN, "") {
        if !raw.trim().is_empty() {
            if let Ok(parsed) = serde_json::from_str::<ReplayGainSettings>(&raw) {
                return parsed.sanitized();
            }
        }
    }
    // 向后兼容旧版仅存 replaygain_mode 字符串的配置
    let legacy_mode = settings_repo::get_or(conn, "replaygain_mode", "off")
        .unwrap_or_else(|_| "off".to_string());
    ReplayGainSettings {
        mode: RgMode::from_key(&legacy_mode),
        ..ReplayGainSettings::default()
    }
}

/// 启动时一次性恢复所有 7 大音频子系统持久化配置（必须在第一首歌播放之前完成）
pub fn restore_all_audio_settings(state: &AppState) {
    let Ok(conn) = state.db.conn.lock() else {
        return;
    };

    let eq = load_json_setting::<EqSettings>(&conn, KEY_EQ).sanitized();
    let effects = load_json_setting::<EffectsChainSettings>(&conn, KEY_EFFECTS).sanitized();
    let rg = load_replaygain_settings_from_db(&conn);
    let transition = load_json_setting::<PlaybackTransitionSettings>(&conn, KEY_TRANSITION).sanitized();
    let channel = load_json_setting::<ChannelSettings>(&conn, KEY_CHANNEL).sanitized();
    let spectrum = load_json_setting::<SpectrumAnalyzerConfig>(&conn, KEY_SPECTRUM).sanitized();
    let mut output = load_json_setting::<OutputSettings>(&conn, KEY_OUTPUT).sanitized();
    if output.device_id.is_empty() {
        output.device_id = settings_repo::get_or(&conn, "output_device", "").unwrap_or_default();
    }
    drop(conn);

    crate::visualizer::analyzer::set_config(spectrum);

    if let Some(engine) = &state.audio {
        // 先应用重采样质量与输出模式/采样率（若独占设备启动时被占则温和回退共享，不阻断启动）
        if let Err(e) = engine.set_output_settings(output) {
            eprintln!("[audio_center] 启动恢复输出设置时回退到默认/共享模式：{}", e);
        }
        engine.set_eq(eq);
        engine.set_effects_settings(effects);
        engine.set_replaygain_settings(rg);
        engine.set_transition_settings(transition);
        engine.set_channel_settings(channel);
    }
}

/// 切歌时检查该歌曲或当前输出设备是否绑定了专属预设，如有则自动无损热切换
pub fn apply_auto_preset_for_song(db: &Db, engine: &AudioEngine, song_id: i64) {
    let store = match db.conn.lock() {
        Ok(conn) => load_preset_store(&conn),
        Err(_) => return,
    };
    let dev_id = engine.current_output_device().id;
    let has_song_binding = store.song_bindings.contains_key(&song_id.to_string());
    let has_dev_binding = !dev_id.is_empty() && store.device_bindings.contains_key(&dev_id);
    if !has_song_binding && !has_dev_binding {
        return;
    }
    if let Some(preset) = store.resolve_auto_preset(Some(song_id), Some(&dev_id)) {
        engine.set_eq(preset.eq);
        engine.set_effects_settings(preset.effects);
    }
}

// ==================== 1. 均衡器扩展命令 ====================

#[tauri::command]
pub fn get_eq_frequency_response(
    state: State<'_, AppState>,
    settings: Option<EqSettings>,
    points: Option<usize>,
) -> Result<EqFrequencyResponse, AppError> {
    let sr = state
        .audio
        .as_ref()
        .map(|e| e.current_output_sample_rate())
        .unwrap_or(48_000);
    let effective = match settings {
        Some(s) => s.sanitized(),
        None => state
            .audio
            .as_ref()
            .map(|e| e.eq_settings())
            .unwrap_or_default(),
    };
    Ok(compute_frequency_response(&effective, sr, points.unwrap_or(160)))
}

#[tauri::command]
pub fn set_eq_mode(
    state: State<'_, AppState>,
    mode: EqMode,
    keep_enabled: Option<bool>,
) -> Result<EqSettings, AppError> {
    let enabled = keep_enabled.unwrap_or_else(|| {
        state
            .audio
            .as_ref()
            .map(|e| e.eq_settings().enabled)
            .unwrap_or(true)
    });
    let next = EqSettings::from_mode(mode, enabled);
    {
        let conn = state
            .db
            .conn
            .lock()
            .map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
        save_json_setting(&conn, KEY_EQ, &next)?;
    }
    if let Some(engine) = &state.audio {
        engine.set_eq(next.clone());
    }
    Ok(next)
}

#[tauri::command]
pub fn export_eq_config(state: State<'_, AppState>) -> Result<String, AppError> {
    let eq = state
        .audio
        .as_ref()
        .map(|e| e.eq_settings())
        .unwrap_or_default();
    serde_json::to_string_pretty(&eq).map_err(|e| AppError::new("JSON_ERROR", e.to_string()))
}

#[tauri::command]
pub fn import_eq_config(state: State<'_, AppState>, json: String) -> Result<EqSettings, AppError> {
    let parsed: EqSettings = serde_json::from_str(&json)
        .map_err(|e| AppError::new("INVALID_JSON", format!("EQ 配置格式无效：{}", e)))?;
    let clean = parsed.sanitized();
    {
        let conn = state
            .db
            .conn
            .lock()
            .map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
        save_json_setting(&conn, KEY_EQ, &clean)?;
    }
    if let Some(engine) = &state.audio {
        engine.set_eq(clean.clone());
    }
    Ok(clean)
}

// ==================== 2. DSP 音效链与预设管理 ====================

#[tauri::command]
pub fn get_effects_settings(state: State<'_, AppState>) -> Result<EffectsChainSettings, AppError> {
    Ok(state
        .audio
        .as_ref()
        .map(|e| e.effects_settings())
        .unwrap_or_default())
}

#[tauri::command]
pub fn set_effects_settings(
    state: State<'_, AppState>,
    settings: EffectsChainSettings,
) -> Result<EffectsChainSettings, AppError> {
    let clean = settings.sanitized();
    {
        let conn = state
            .db
            .conn
            .lock()
            .map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
        save_json_setting(&conn, KEY_EFFECTS, &clean)?;
    }
    if let Some(engine) = &state.audio {
        engine.set_effects_settings(clean.clone());
    }
    Ok(clean)
}

#[tauri::command]
pub fn get_effect_descriptors(state: State<'_, AppState>) -> Result<Vec<EffectDescriptor>, AppError> {
    let sr = state
        .audio
        .as_ref()
        .map(|e| e.current_output_sample_rate())
        .unwrap_or(48_000);
    let cfg = state
        .audio
        .as_ref()
        .map(|e| e.effects_settings())
        .unwrap_or_default();
    Ok(describe_effects(&cfg, sr))
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PresetCatalogResponse {
    pub presets: Vec<AudioPreset>,
    pub store: AudioPresetStore,
}

fn catalog_response(store: AudioPresetStore) -> PresetCatalogResponse {
    let presets = store.all_presets();
    PresetCatalogResponse { presets, store }
}

#[tauri::command]
pub fn get_preset_catalog(state: State<'_, AppState>) -> Result<PresetCatalogResponse, AppError> {
    let conn = state
        .db
        .conn
        .lock()
        .map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
    Ok(catalog_response(load_preset_store(&conn)))
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyPresetResponse {
    pub preset: AudioPreset,
    pub eq: EqSettings,
    pub effects: EffectsChainSettings,
}

#[tauri::command]
pub fn apply_audio_preset(
    state: State<'_, AppState>,
    preset_id: String,
) -> Result<ApplyPresetResponse, AppError> {
    let preset = {
        let conn = state
            .db
            .conn
            .lock()
            .map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
        let mut store = load_preset_store(&conn);
        let found = store
            .find_preset(&preset_id)
            .ok_or_else(|| AppError::new("NOT_FOUND", format!("未找到音效预设：{}", preset_id)))?;
        store.active_preset_id = Some(found.id.clone());
        save_json_setting(&conn, KEY_PRESETS, &store)?;
        save_json_setting(&conn, KEY_EQ, &found.eq)?;
        save_json_setting(&conn, KEY_EFFECTS, &found.effects)?;
        found
    };
    if let Some(engine) = &state.audio {
        engine.set_eq(preset.eq.clone());
        engine.set_effects_settings(preset.effects.clone());
    }
    Ok(ApplyPresetResponse {
        eq: preset.eq.clone(),
        effects: preset.effects.clone(),
        preset,
    })
}

#[tauri::command]
pub fn save_custom_preset(
    state: State<'_, AppState>,
    id: Option<String>,
    name: String,
    description: String,
    eq: Option<EqSettings>,
    effects: Option<EffectsChainSettings>,
) -> Result<PresetCatalogResponse, AppError> {
    let trimmed_name = name.trim();
    if trimmed_name.is_empty() {
        return Err(AppError::new("INVALID_INPUT", "预设名称不能为空"));
    }
    let eq_cfg = eq
        .or_else(|| state.audio.as_ref().map(|e| e.eq_settings()))
        .unwrap_or_default()
        .sanitized();
    let fx_cfg = effects
        .or_else(|| state.audio.as_ref().map(|e| e.effects_settings()))
        .unwrap_or_default()
        .sanitized();

    let conn = state
        .db
        .conn
        .lock()
        .map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
    let mut store = load_preset_store(&conn);
    let target_id = id
        .filter(|s| !s.trim().is_empty() && !s.starts_with("builtin:"))
        .unwrap_or_else(|| {
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            format!("custom:{}", ts)
        });

    let item = AudioPreset {
        id: target_id.clone(),
        name: trimmed_name.to_string(),
        description: description.trim().to_string(),
        builtin: false,
        eq: eq_cfg,
        effects: fx_cfg,
    };

    if let Some(existing) = store.custom_presets.iter_mut().find(|p| p.id == target_id) {
        *existing = item;
    } else {
        store.custom_presets.push(item);
    }
    store.active_preset_id = Some(target_id);
    save_json_setting(&conn, KEY_PRESETS, &store)?;
    Ok(catalog_response(store))
}

#[tauri::command]
pub fn delete_custom_preset(
    state: State<'_, AppState>,
    preset_id: String,
) -> Result<PresetCatalogResponse, AppError> {
    if preset_id.starts_with("builtin:") {
        return Err(AppError::new("FORBIDDEN", "内置预设不可删除，仅可复制为自定义预设修改"));
    }
    let conn = state
        .db
        .conn
        .lock()
        .map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
    let mut store = load_preset_store(&conn);
    store.custom_presets.retain(|p| p.id != preset_id);
    store.device_bindings.retain(|_, v| v != &preset_id);
    store.song_bindings.retain(|_, v| v != &preset_id);
    if store.active_preset_id.as_deref() == Some(preset_id.as_str()) {
        store.active_preset_id = Some("builtin:flat".to_string());
    }
    save_json_setting(&conn, KEY_PRESETS, &store)?;
    Ok(catalog_response(store))
}

#[tauri::command]
pub fn duplicate_audio_preset(
    state: State<'_, AppState>,
    preset_id: String,
    new_name: String,
) -> Result<PresetCatalogResponse, AppError> {
    let conn = state
        .db
        .conn
        .lock()
        .map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
    let mut store = load_preset_store(&conn);
    let source = store
        .find_preset(&preset_id)
        .ok_or_else(|| AppError::new("NOT_FOUND", "找不到要复制的预设"))?;
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let copy_id = format!("custom:{}", ts);
    let final_name = if new_name.trim().is_empty() {
        format!("{} (副本)", source.name)
    } else {
        new_name.trim().to_string()
    };
    store.custom_presets.push(AudioPreset {
        id: copy_id.clone(),
        name: final_name,
        description: source.description,
        builtin: false,
        eq: source.eq,
        effects: source.effects,
    });
    store.active_preset_id = Some(copy_id);
    save_json_setting(&conn, KEY_PRESETS, &store)?;
    Ok(catalog_response(store))
}

#[tauri::command]
pub fn rename_custom_preset(
    state: State<'_, AppState>,
    preset_id: String,
    new_name: String,
) -> Result<PresetCatalogResponse, AppError> {
    let trimmed = new_name.trim();
    if trimmed.is_empty() {
        return Err(AppError::new("INVALID_INPUT", "预设名称不能为空"));
    }
    let conn = state
        .db
        .conn
        .lock()
        .map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
    let mut store = load_preset_store(&conn);
    let target = store
        .custom_presets
        .iter_mut()
        .find(|p| p.id == preset_id)
        .ok_or_else(|| AppError::new("NOT_FOUND", "内置预设不可重命名，请先复制为自定义预设"))?;
    target.name = trimmed.to_string();
    save_json_setting(&conn, KEY_PRESETS, &store)?;
    Ok(catalog_response(store))
}

#[tauri::command]
pub fn bind_preset_to_device(
    state: State<'_, AppState>,
    device_id: String,
    preset_id: Option<String>,
) -> Result<PresetCatalogResponse, AppError> {
    let conn = state
        .db
        .conn
        .lock()
        .map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
    let mut store = load_preset_store(&conn);
    if let Some(pid) = preset_id.filter(|s| !s.trim().is_empty()) {
        store.device_bindings.insert(device_id, pid);
    } else {
        store.device_bindings.remove(&device_id);
    }
    save_json_setting(&conn, KEY_PRESETS, &store)?;
    Ok(catalog_response(store))
}

#[tauri::command]
pub fn bind_preset_to_song(
    state: State<'_, AppState>,
    song_id: i64,
    preset_id: Option<String>,
) -> Result<PresetCatalogResponse, AppError> {
    let conn = state
        .db
        .conn
        .lock()
        .map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
    let mut store = load_preset_store(&conn);
    let key = song_id.to_string();
    if let Some(pid) = preset_id.filter(|s| !s.trim().is_empty()) {
        store.song_bindings.insert(key, pid);
    } else {
        store.song_bindings.remove(&key);
    }
    save_json_setting(&conn, KEY_PRESETS, &store)?;
    Ok(catalog_response(store))
}

#[tauri::command]
pub fn reset_audio_presets(state: State<'_, AppState>) -> Result<PresetCatalogResponse, AppError> {
    let fresh = AudioPresetStore::default();
    let eq = EqSettings::default();
    let fx = EffectsChainSettings::default();
    {
        let conn = state
            .db
            .conn
            .lock()
            .map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
        save_json_setting(&conn, KEY_PRESETS, &fresh)?;
        save_json_setting(&conn, KEY_EQ, &eq)?;
        save_json_setting(&conn, KEY_EFFECTS, &fx)?;
    }
    if let Some(engine) = &state.audio {
        engine.set_eq(eq);
        engine.set_effects_settings(fx);
    }
    Ok(catalog_response(fresh))
}

#[tauri::command]
pub fn export_audio_presets(state: State<'_, AppState>) -> Result<String, AppError> {
    let conn = state
        .db
        .conn
        .lock()
        .map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
    let store = load_preset_store(&conn);
    serde_json::to_string_pretty(&store).map_err(|e| AppError::new("JSON_ERROR", e.to_string()))
}

#[tauri::command]
pub fn import_audio_presets(
    state: State<'_, AppState>,
    json: String,
) -> Result<PresetCatalogResponse, AppError> {
    let conn = state
        .db
        .conn
        .lock()
        .map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
    let mut store = load_preset_store(&conn);

    // 既支持导入完整 AudioPresetStore，也兼容导入单个 AudioPreset 或 Vec<AudioPreset>
    if let Ok(incoming_store) = serde_json::from_str::<AudioPresetStore>(&json) {
        for mut p in incoming_store.custom_presets {
            p.builtin = false;
            p.eq = p.eq.sanitized();
            p.effects = p.effects.sanitized();
            if let Some(slot) = store.custom_presets.iter_mut().find(|x| x.id == p.id) {
                *slot = p;
            } else {
                store.custom_presets.push(p);
            }
        }
    } else if let Ok(list) = serde_json::from_str::<Vec<AudioPreset>>(&json) {
        for mut p in list {
            if p.id.starts_with("builtin:") {
                p.id = format!("custom:imp-{}", p.name);
            }
            p.builtin = false;
            p.eq = p.eq.sanitized();
            p.effects = p.effects.sanitized();
            store.custom_presets.push(p);
        }
    } else if let Ok(mut single) = serde_json::from_str::<AudioPreset>(&json) {
        if single.id.starts_with("builtin:") {
            single.id = format!("custom:imp-{}", single.name);
        }
        single.builtin = false;
        single.eq = single.eq.sanitized();
        single.effects = single.effects.sanitized();
        store.custom_presets.push(single);
    } else {
        return Err(AppError::new("INVALID_JSON", "无法识别的音效预设 JSON 格式"));
    }

    save_json_setting(&conn, KEY_PRESETS, &store)?;
    Ok(catalog_response(store))
}

// ==================== 3. ReplayGain 与 EBU R128 响度扫描 ====================

#[tauri::command]
pub fn get_replaygain_settings(state: State<'_, AppState>) -> Result<ReplayGainSettings, AppError> {
    Ok(state
        .audio
        .as_ref()
        .map(|e| e.replaygain_settings())
        .unwrap_or_default())
}

#[tauri::command]
pub fn set_replaygain_settings(
    state: State<'_, AppState>,
    settings: ReplayGainSettings,
) -> Result<ReplayGainSettings, AppError> {
    let clean = settings.sanitized();
    {
        let conn = state
            .db
            .conn
            .lock()
            .map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
        save_json_setting(&conn, KEY_REPLAYGAIN, &clean)?;
        let _ = settings_repo::set(&conn, "replaygain_mode", clean.mode.as_key());
    }
    if let Some(engine) = &state.audio {
        engine.set_replaygain_settings(clean.clone());
    }
    Ok(clean)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SongLoudnessDetail {
    pub song_id: i64,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub embedded_tag: Option<TrackLoudnessMeta>,
    pub cached_scan: Option<CachedLoudnessRow>,
}

#[tauri::command]
pub fn get_song_loudness_info(
    state: State<'_, AppState>,
    song_id: i64,
) -> Result<SongLoudnessDetail, AppError> {
    let conn = state
        .db
        .conn
        .lock()
        .map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
    let song = song_repo::get_by_ids(&conn, &[song_id])
        .map_err(|e| AppError::new("DB_ERROR", e.to_string()))?
        .into_iter()
        .next();
    let (title, artist, album, local_path) = match song {
        Some(s) => (s.title, s.artist, s.album, s.local_path),
        None => {
            // 可能是当前正在播的云端已缓存曲目
            let cur_path = state.audio.as_ref().and_then(|e| e.current_source_path());
            let ps = state.player_state();
            (
                ps.current_song_title,
                ps.current_song_artist,
                String::new(),
                cur_path,
            )
        }
    };
    let embedded_tag = local_path
        .as_deref()
        .and_then(|p| read_tags_from_file(Path::new(p)));
    let cached_scan = match local_path.as_deref() {
        Some(p) => loudness_repo::get_by_path(&conn, p).ok().flatten(),
        None => loudness_repo::get_by_song_id(&conn, song_id).ok().flatten(),
    };
    Ok(SongLoudnessDetail {
        song_id,
        title,
        artist,
        album,
        embedded_tag,
        cached_scan,
    })
}

#[tauri::command]
pub async fn analyze_song_loudness(
    state: State<'_, AppState>,
    song_id: i64,
) -> Result<CachedLoudnessRow, AppError> {
    let (path, album, artist, mtime, size) = {
        let conn = state
            .db
            .conn
            .lock()
            .map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
        if let Some(song) = song_repo::get_by_ids(&conn, &[song_id])
            .map_err(|e| AppError::new("DB_ERROR", e.to_string()))?
            .into_iter()
            .next()
        {
            let p = song
                .local_path
                .ok_or_else(|| AppError::new("NO_FILE", "该曲目尚无本地音频文件"))?;
            (
                p,
                song.album,
                song.artist,
                song.file_mtime.unwrap_or(0),
                song.file_size.unwrap_or(0),
            )
        } else {
            let p = state
                .audio
                .as_ref()
                .and_then(|e| e.current_source_path())
                .ok_or_else(|| AppError::new("NO_FILE", "找不到要分析的音频文件"))?;
            (p, String::new(), String::new(), 0, 0)
        }
    };

    let p_clone = path.clone();
    let analysis = tauri::async_runtime::spawn_blocking(move || {
        analyze_audio_file(Path::new(&p_clone), None)
    })
    .await
    .map_err(|e| AppError::new("TASK_ERROR", e.to_string()))?
    .map_err(|e| AppError::new("ANALYZE_ERROR", e))?;

    let row = {
        let conn = state
            .db
            .conn
            .lock()
            .map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
        loudness_repo::upsert_track_analysis(
            &conn,
            &path,
            Some(song_id),
            &album,
            &artist,
            mtime,
            size,
            &analysis,
        )
        .map_err(|e| AppError::new("DB_ERROR", e.to_string()))?;
        if !album.trim().is_empty() {
            let _ = loudness_repo::recompute_album_loudness(&conn, &album, &artist);
        }
        loudness_repo::get_by_path(&conn, &path)
            .map_err(|e| AppError::new("DB_ERROR", e.to_string()))?
            .ok_or_else(|| AppError::new("DB_ERROR", "写入响度缓存后读取失败"))?
    };

    // 若分析的正是当前正在播的曲目，立即刷新实时 ReplayGain 增益
    if let Some(engine) = &state.audio {
        let rg = engine.replaygain_settings();
        engine.set_replaygain_settings(rg);
    }
    Ok(row)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlbumLoudnessReport {
    pub album: String,
    pub artist: String,
    pub track_count: usize,
    pub album_lufs: Option<f32>,
    pub album_gain_db: Option<f32>,
    pub album_peak: Option<f32>,
    pub tracks: Vec<CachedLoudnessRow>,
}

#[tauri::command]
pub async fn analyze_album_loudness(
    state: State<'_, AppState>,
    album: String,
    artist: String,
) -> Result<AlbumLoudnessReport, AppError> {
    let songs = {
        let conn = state
            .db
            .conn
            .lock()
            .map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
        song_repo::songs_in_album(&conn, &album, &artist)
            .map_err(|e| AppError::new("DB_ERROR", e.to_string()))?
    };
    if songs.is_empty() {
        return Err(AppError::new("NOT_FOUND", "该专辑在本地音乐库中没有可分析的音频文件"));
    }

    let db = state.db.clone();
    let album_cl = album.clone();
    let artist_cl = artist.clone();
    let (agg, tracks) = tauri::async_runtime::spawn_blocking(move || -> Result<_, String> {
        let mut results = Vec::new();
        for song in songs {
            let Some(path) = song.local_path.as_deref() else {
                continue;
            };
            if let Ok(analysis) = analyze_audio_file(Path::new(path), None) {
                if let Ok(conn) = db.conn.lock() {
                    let _ = loudness_repo::upsert_track_analysis(
                        &conn,
                        path,
                        Some(song.id),
                        &song.album,
                        &song.artist,
                        song.file_mtime.unwrap_or(0),
                        song.file_size.unwrap_or(0),
                        &analysis,
                    );
                }
            }
        }
        let conn = db.conn.lock().map_err(|e| e.to_string())?;
        let agg = loudness_repo::recompute_album_loudness(&conn, &album_cl, &artist_cl)
            .map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare(
                "SELECT file_path FROM audio_loudness_cache WHERE album = ?1 AND artist = ?2 ORDER BY song_id",
            )
            .map_err(|e| e.to_string())?;
        let paths: Vec<String> = stmt
            .query_map(rusqlite::params![&album_cl, &artist_cl], |r| r.get(0))
            .map_err(|e| e.to_string())?
            .filter_map(|r| r.ok())
            .collect();
        for p in paths {
            if let Ok(Some(row)) = loudness_repo::get_by_path(&conn, &p) {
                results.push(row);
            }
        }
        Ok((agg, results))
    })
    .await
    .map_err(|e| AppError::new("TASK_ERROR", e.to_string()))?
    .map_err(|e| AppError::new("ANALYZE_ERROR", e))?;

    if let Some(engine) = &state.audio {
        let rg = engine.replaygain_settings();
        engine.set_replaygain_settings(rg);
    }

    Ok(AlbumLoudnessReport {
        album,
        artist,
        track_count: tracks.len(),
        album_lufs: agg.map(|a| a.0),
        album_gain_db: agg.map(|a| a.1),
        album_peak: agg.map(|a| a.2),
        tracks,
    })
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoudnessScanProgress {
    pub done: usize,
    pub total: usize,
    pub analyzed: usize,
    pub skipped: usize,
    pub failed: usize,
    pub current_title: String,
    pub finished: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoudnessScanStart {
    pub started: bool,
    pub total: usize,
}

#[tauri::command]
pub fn scan_library_loudness(
    app: AppHandle,
    state: State<'_, AppState>,
    force_rescan: Option<bool>,
) -> Result<LoudnessScanStart, AppError> {
    let songs = {
        let conn = state
            .db
            .conn
            .lock()
            .map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
        song_repo::list_all_local_songs(&conn)
            .map_err(|e| AppError::new("DB_ERROR", e.to_string()))?
    };
    let total = songs.len();
    let force = force_rescan.unwrap_or(false);
    let cancel = state.loudness_scan_cancel.clone();
    cancel.store(false, Ordering::Release);
    let db = state.db.clone();

    std::thread::Builder::new()
        .name("rustmusic-loudness-scan".into())
        .spawn(move || {
            let mut done = 0usize;
            let mut analyzed = 0usize;
            let mut skipped = 0usize;
            let mut failed = 0usize;
            let mut touched_albums: std::collections::HashSet<(String, String)> =
                std::collections::HashSet::new();

            for song in songs {
                if cancel.load(Ordering::Acquire) {
                    break;
                }
                let Some(path) = song.local_path.as_deref() else {
                    done += 1;
                    skipped += 1;
                    continue;
                };
                if !force {
                    let already = db
                        .conn
                        .lock()
                        .ok()
                        .and_then(|c| loudness_repo::get_by_path(&c, path).ok().flatten())
                        .is_some();
                    if already {
                        done += 1;
                        skipped += 1;
                        if done % 10 == 0 || done == total {
                            let _ = app.emit(
                                "loudness-scan-progress",
                                LoudnessScanProgress {
                                    done,
                                    total,
                                    analyzed,
                                    skipped,
                                    failed,
                                    current_title: song.title.clone(),
                                    finished: false,
                                },
                            );
                        }
                        continue;
                    }
                }

                let _ = app.emit(
                    "loudness-scan-progress",
                    LoudnessScanProgress {
                        done,
                        total,
                        analyzed,
                        skipped,
                        failed,
                        current_title: song.title.clone(),
                        finished: false,
                    },
                );

                match analyze_audio_file(Path::new(path), Some(&cancel)) {
                    Ok(report) => {
                        if let Ok(conn) = db.conn.lock() {
                            let _ = loudness_repo::upsert_track_analysis(
                                &conn,
                                path,
                                Some(song.id),
                                &song.album,
                                &song.artist,
                                song.file_mtime.unwrap_or(0),
                                song.file_size.unwrap_or(0),
                                &report,
                            );
                        }
                        if !song.album.trim().is_empty() {
                            touched_albums.insert((song.album.clone(), song.artist.clone()));
                        }
                        analyzed += 1;
                    }
                    Err(_) => {
                        failed += 1;
                    }
                }
                done += 1;
            }

            // 按专辑能量加权聚合计算 Album Gain & Album Peak
            if let Ok(conn) = db.conn.lock() {
                for (album, artist) in touched_albums {
                    let _ = loudness_repo::recompute_album_loudness(&conn, &album, &artist);
                }
            }

            if let Some(st) = app.try_state::<AppState>() {
                if let Some(engine) = &st.audio {
                    let rg = engine.replaygain_settings();
                    engine.set_replaygain_settings(rg);
                }
            }

            let _ = app.emit(
                "loudness-scan-progress",
                LoudnessScanProgress {
                    done,
                    total,
                    analyzed,
                    skipped,
                    failed,
                    current_title: String::new(),
                    finished: true,
                },
            );
        })
        .map_err(|e| AppError::new("THREAD_ERROR", e.to_string()))?;

    Ok(LoudnessScanStart {
        started: true,
        total,
    })
}

#[tauri::command]
pub fn cancel_loudness_scan(state: State<'_, AppState>) {
    state.loudness_scan_cancel.store(true, Ordering::Release);
}

#[tauri::command]
pub fn list_analyzed_loudness(
    state: State<'_, AppState>,
    limit: Option<usize>,
) -> Result<Vec<CachedLoudnessRow>, AppError> {
    let conn = state
        .db
        .conn
        .lock()
        .map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
    loudness_repo::list_recent(&conn, limit.unwrap_or(120).clamp(1, 500))
        .map_err(|e| AppError::new("DB_ERROR", e.to_string()))
}

// ==================== 4. 淡入淡出、Crossfade 与 Gapless ====================

#[tauri::command]
pub fn get_transition_settings(
    state: State<'_, AppState>,
) -> Result<PlaybackTransitionSettings, AppError> {
    Ok(state
        .audio
        .as_ref()
        .map(|e| e.transition_settings())
        .unwrap_or_default())
}

#[tauri::command]
pub fn set_transition_settings(
    state: State<'_, AppState>,
    settings: PlaybackTransitionSettings,
) -> Result<PlaybackTransitionSettings, AppError> {
    let clean = settings.sanitized();
    {
        let conn = state
            .db
            .conn
            .lock()
            .map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
        save_json_setting(&conn, KEY_TRANSITION, &clean)?;
    }
    if let Some(engine) = &state.audio {
        engine.set_transition_settings(clean.clone());
    }
    Ok(clean)
}

// ==================== 5. 声道平衡与多声道混音 ====================

#[tauri::command]
pub fn get_channel_settings(state: State<'_, AppState>) -> Result<ChannelSettings, AppError> {
    Ok(state
        .audio
        .as_ref()
        .map(|e| e.channel_settings())
        .unwrap_or_default())
}

#[tauri::command]
pub fn set_channel_settings(
    state: State<'_, AppState>,
    settings: ChannelSettings,
) -> Result<ChannelSettings, AppError> {
    let clean = settings.sanitized();
    {
        let conn = state
            .db
            .conn
            .lock()
            .map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
        save_json_setting(&conn, KEY_CHANNEL, &clean)?;
    }
    if let Some(engine) = &state.audio {
        engine.set_channel_settings(clean.clone());
    }
    Ok(clean)
}

// ==================== 6. 频谱分析器配置 ====================

#[tauri::command]
pub fn get_spectrum_config() -> SpectrumAnalyzerConfig {
    crate::visualizer::analyzer::get_config()
}

#[tauri::command]
pub fn set_spectrum_config(
    state: State<'_, AppState>,
    config: SpectrumAnalyzerConfig,
) -> Result<SpectrumAnalyzerConfig, AppError> {
    let clean = crate::visualizer::analyzer::set_config(config);
    {
        let conn = state
            .db
            .conn
            .lock()
            .map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
        save_json_setting(&conn, KEY_SPECTRUM, &clean)?;
    }
    Ok(clean)
}

// ==================== 7. 输出设备、重采样与全链路遥测 ====================

#[tauri::command]
pub fn get_output_settings(state: State<'_, AppState>) -> Result<OutputSettings, AppError> {
    Ok(state
        .audio
        .as_ref()
        .map(|e| e.output_settings())
        .unwrap_or_default())
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetOutputSettingsResponse {
    pub device: OutputDevice,
    pub settings: OutputSettings,
}

#[tauri::command]
pub fn set_output_settings(
    state: State<'_, AppState>,
    settings: OutputSettings,
) -> Result<SetOutputSettingsResponse, AppError> {
    let Some(engine) = &state.audio else {
        return Err(AppError::new("NO_AUDIO", "音频设备不可用"));
    };
    let clean = settings.sanitized();
    let prev_dev_id = engine.current_output_device().id;

    let actual_dev = engine
        .set_output_settings(clean.clone())
        .map_err(|e| AppError::new("AUDIO_OUTPUT", e))?;
    let actual_settings = engine.output_settings();

    // 落库新输出设置，并在切换设备时自动检查该设备专属档案或绑定预设
    let device_changed = actual_dev.id != prev_dev_id;
    {
        let conn = state
            .db
            .conn
            .lock()
            .map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
        save_json_setting(&conn, KEY_OUTPUT, &actual_settings)?;
        let _ = settings_repo::set(&conn, "output_device", &actual_settings.device_id);

        if device_changed && !actual_dev.id.is_empty() {
            let profiles =
                load_json_setting::<HashMap<String, DeviceAudioProfile>>(&conn, KEY_DEVICE_PROFILES);
            if let Some(prof) = profiles.get(&actual_dev.id) {
                engine.set_eq(prof.eq.clone());
                engine.set_effects_settings(prof.effects.clone());
                engine.set_channel_settings(prof.channel.clone());
                let _ = save_json_setting(&conn, KEY_EQ, &prof.eq);
                let _ = save_json_setting(&conn, KEY_EFFECTS, &prof.effects);
                let _ = save_json_setting(&conn, KEY_CHANNEL, &prof.channel);
            } else {
                let store = load_preset_store(&conn);
                if let Some(preset) = store.resolve_auto_preset(None, Some(&actual_dev.id)) {
                    engine.set_eq(preset.eq.clone());
                    engine.set_effects_settings(preset.effects.clone());
                    let _ = save_json_setting(&conn, KEY_EQ, &preset.eq);
                    let _ = save_json_setting(&conn, KEY_EFFECTS, &preset.effects);
                }
            }
        }
    }

    Ok(SetOutputSettingsResponse {
        device: actual_dev,
        settings: actual_settings,
    })
}

#[tauri::command]
pub fn get_platform_output_capabilities() -> Vec<PlatformBackendCapability> {
    platform_output_capabilities()
}

#[tauri::command]
pub fn get_audio_pipeline_status(
    state: State<'_, AppState>,
) -> Result<AudioPipelineStatus, AppError> {
    state
        .audio
        .as_ref()
        .map(|e| e.pipeline_status())
        .ok_or_else(|| AppError::new("NO_AUDIO", "音频设备不可用"))
}

#[tauri::command]
pub fn reset_audio_clip_counter(state: State<'_, AppState>) {
    if let Some(engine) = &state.audio {
        engine.reset_clip_counter();
    }
}

// ==================== 8. 全局音频配置持久化、导入/导出与设备档案 ====================

#[tauri::command]
pub fn save_device_audio_profile(
    state: State<'_, AppState>,
    device_id: String,
) -> Result<(), AppError> {
    if device_id.trim().is_empty() {
        return Err(AppError::new("INVALID_INPUT", "请先选择具体的音频输出设备"));
    }
    let Some(engine) = &state.audio else {
        return Err(AppError::new("NO_AUDIO", "音频设备不可用"));
    };
    let out_cfg = engine.output_settings();
    let profile = DeviceAudioProfile {
        eq: engine.eq_settings(),
        effects: engine.effects_settings(),
        channel: engine.channel_settings(),
        output_mode: out_cfg.output_mode,
        target_sample_rate: out_cfg.target_sample_rate,
    };
    let conn = state
        .db
        .conn
        .lock()
        .map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
    let mut profiles =
        load_json_setting::<HashMap<String, DeviceAudioProfile>>(&conn, KEY_DEVICE_PROFILES);
    profiles.insert(device_id, profile);
    save_json_setting(&conn, KEY_DEVICE_PROFILES, &profiles)
}

#[tauri::command]
pub fn export_master_audio_config(state: State<'_, AppState>) -> Result<String, AppError> {
    let conn = state
        .db
        .conn
        .lock()
        .map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
    let cfg = MasterAudioConfig {
        schema_version: 1,
        eq: state
            .audio
            .as_ref()
            .map(|e| e.eq_settings())
            .unwrap_or_else(|| load_json_setting(&conn, KEY_EQ)),
        effects: state
            .audio
            .as_ref()
            .map(|e| e.effects_settings())
            .unwrap_or_else(|| load_json_setting(&conn, KEY_EFFECTS)),
        presets: load_preset_store(&conn),
        replaygain: state
            .audio
            .as_ref()
            .map(|e| e.replaygain_settings())
            .unwrap_or_else(|| load_replaygain_settings_from_db(&conn)),
        transition: state
            .audio
            .as_ref()
            .map(|e| e.transition_settings())
            .unwrap_or_else(|| load_json_setting(&conn, KEY_TRANSITION)),
        channel: state
            .audio
            .as_ref()
            .map(|e| e.channel_settings())
            .unwrap_or_else(|| load_json_setting(&conn, KEY_CHANNEL)),
        spectrum: crate::visualizer::analyzer::get_config(),
        output: state
            .audio
            .as_ref()
            .map(|e| e.output_settings())
            .unwrap_or_else(|| load_json_setting(&conn, KEY_OUTPUT)),
        device_profiles: load_json_setting(&conn, KEY_DEVICE_PROFILES),
    };
    serde_json::to_string_pretty(&cfg).map_err(|e| AppError::new("JSON_ERROR", e.to_string()))
}

#[tauri::command]
pub fn import_master_audio_config(
    state: State<'_, AppState>,
    json: String,
) -> Result<(), AppError> {
    let parsed: MasterAudioConfig = serde_json::from_str(&json)
        .map_err(|e| AppError::new("INVALID_JSON", format!("音频配置包格式无效：{}", e)))?;

    let eq = parsed.eq.sanitized();
    let effects = parsed.effects.sanitized();
    let rg = parsed.replaygain.sanitized();
    let transition = parsed.transition.sanitized();
    let channel = parsed.channel.sanitized();
    let spectrum = crate::visualizer::analyzer::set_config(parsed.spectrum);
    let output = parsed.output.sanitized();

    {
        let conn = state
            .db
            .conn
            .lock()
            .map_err(|e| AppError::new("LOCK_ERROR", e.to_string()))?;
        save_json_setting(&conn, KEY_EQ, &eq)?;
        save_json_setting(&conn, KEY_EFFECTS, &effects)?;
        save_json_setting(&conn, KEY_PRESETS, &parsed.presets)?;
        save_json_setting(&conn, KEY_REPLAYGAIN, &rg)?;
        let _ = settings_repo::set(&conn, "replaygain_mode", rg.mode.as_key());
        save_json_setting(&conn, KEY_TRANSITION, &transition)?;
        save_json_setting(&conn, KEY_CHANNEL, &channel)?;
        save_json_setting(&conn, KEY_SPECTRUM, &spectrum)?;
        save_json_setting(&conn, KEY_OUTPUT, &output)?;
        save_json_setting(&conn, KEY_DEVICE_PROFILES, &parsed.device_profiles)?;
    }

    if let Some(engine) = &state.audio {
        engine.set_eq(eq);
        engine.set_effects_settings(effects);
        engine.set_replaygain_settings(rg);
        engine.set_transition_settings(transition);
        engine.set_channel_settings(channel);
        let _ = engine.set_output_settings(output);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn master_audio_config_roundtrip_and_backward_compatibility() {
        // 旧版缺少部分字段的 JSON 必须能安全反序列化并补全默认值
        let minimal_legacy = r#"{"schemaVersion": 1, "eq": {"enabled": true, "gains": [3, 2, 0, 0, 0, 0, 0, 0, 0, 0]}}"#;
        let parsed: MasterAudioConfig = serde_json::from_str(minimal_legacy).unwrap();
        let eq = parsed.eq.clone().sanitized();
        assert!(eq.enabled);
        assert_eq!(eq.bands.len(), 10);
        assert!((eq.bands[0].gain - 3.0).abs() < 1e-4);
        assert!(parsed.transition.gapless_enabled);
        assert!(!parsed.transition.crossfade_enabled);
        assert!(!parsed.effects.any_active());

        let serialized = serde_json::to_string(&parsed).unwrap();
        let reparsed: MasterAudioConfig = serde_json::from_str(&serialized).unwrap();
        assert_eq!(reparsed.schema_version, 1);
    }
}
