//! ReplayGain 2.0 与 EBU R128 音量标准化（Loudness Normalization）。
//!
//! 支持双数据源融合：
//! 1. 优先读取音频文件内嵌标签（`REPLAYGAIN_TRACK_GAIN` / `PEAK`、`REPLAYGAIN_ALBUM_GAIN` / `PEAK`，
//!    同时兼容 Opus/Ogg `R128_TRACK_GAIN` / `R128_ALBUM_GAIN` Q7.8 定点标签）；
//! 2. 若文件无内嵌标签，自动回退读取本地 SQLite 响度分析缓存（由 `audio::loudness` 按 ITU-R BS.1770-4
//!    扫描生成，**分析与原始音频文件严格分离，默认绝不篡改用户原始音频文件**）；
//! 3. 支持可配置目标响度（默认 `-18.0 LUFS` ReplayGain 2.0 标准，可切 `-14 / -16 / -23 LUFS`）、
//!    可配置预放大（Pre-amp）、无标签回退增益、真峰值防削波（Peak Protection）及最大提升上限。

use std::path::Path;

use lofty::file::TaggedFileExt;
use lofty::prelude::ItemKey;
use lofty::probe::Probe;
use serde::{Deserialize, Serialize};

/// ReplayGain 2.0 标准参考响度（-18.0 LUFS）
pub const RG2_REFERENCE_LUFS: f32 = -18.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RgMode {
    #[default]
    Off,
    Track,
    Album,
}

impl RgMode {
    pub fn as_u32(self) -> u32 {
        match self {
            RgMode::Off => 0,
            RgMode::Track => 1,
            RgMode::Album => 2,
        }
    }

    pub fn from_u32(value: u32) -> Self {
        match value {
            1 => RgMode::Track,
            2 => RgMode::Album,
            _ => RgMode::Off,
        }
    }

    pub fn as_key(self) -> &'static str {
        match self {
            RgMode::Off => "off",
            RgMode::Track => "track",
            RgMode::Album => "album",
        }
    }

    pub fn from_key(key: &str) -> Self {
        match key.trim().to_ascii_lowercase().as_str() {
            "track" => RgMode::Track,
            "album" => RgMode::Album,
            _ => RgMode::Off,
        }
    }
}

/// 完整的 ReplayGain 与响度标准化用户配置
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplayGainSettings {
    pub mode: RgMode,
    /// 目标感知响度（LUFS，范围 -30.0..=-10.0，ReplayGain 2.0 默认 -18.0）
    #[serde(default = "default_target_lufs")]
    pub target_lufs: f32,
    /// 已含标签/已扫描曲目的额外前置增益（dB，-12.0..=+12.0）
    #[serde(default)]
    pub preamp_db: f32,
    /// 无标签且尚未扫描曲目的回退前置增益（dB，-12.0..=+12.0）
    #[serde(default)]
    pub fallback_preamp_db: f32,
    /// 真峰值防削波保护（当 `gain * peak > ceiling` 时自动回退增益防破音）
    #[serde(default = "default_true")]
    pub prevent_clipping: bool,
    /// 允许的最大正向提升增益（dB，0.0..=18.0，默认 +12.0 dB）
    #[serde(default = "default_max_boost")]
    pub max_boost_db: f32,
}

const fn default_target_lufs() -> f32 {
    RG2_REFERENCE_LUFS
}

const fn default_true() -> bool {
    true
}

const fn default_max_boost() -> f32 {
    12.0
}

impl Default for ReplayGainSettings {
    fn default() -> Self {
        Self {
            mode: RgMode::Off,
            target_lufs: RG2_REFERENCE_LUFS,
            preamp_db: 0.0,
            fallback_preamp_db: 0.0,
            prevent_clipping: true,
            max_boost_db: 12.0,
        }
    }
}

impl ReplayGainSettings {
    pub fn sanitized(mut self) -> Self {
        if !self.target_lufs.is_finite() {
            self.target_lufs = RG2_REFERENCE_LUFS;
        }
        self.target_lufs = self.target_lufs.clamp(-30.0, -10.0);
        if !self.preamp_db.is_finite() {
            self.preamp_db = 0.0;
        }
        self.preamp_db = self.preamp_db.clamp(-12.0, 12.0);
        if !self.fallback_preamp_db.is_finite() {
            self.fallback_preamp_db = 0.0;
        }
        self.fallback_preamp_db = self.fallback_preamp_db.clamp(-12.0, 12.0);
        if !self.max_boost_db.is_finite() {
            self.max_boost_db = 12.0;
        }
        self.max_boost_db = self.max_boost_db.clamp(0.0, 18.0);
        self
    }
}

/// 从文件标签或响度缓存读取到的曲目响度元数据
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackLoudnessMeta {
    /// 数据来源：`"tag"` / `"scanned"` / `"none"`
    pub source: String,
    /// 相对 -18.0 LUFS 基准的单曲增益（dB）
    pub track_gain_db: Option<f32>,
    pub track_peak: Option<f32>,
    /// 相对 -18.0 LUFS 基准的专辑增益（dB）
    pub album_gain_db: Option<f32>,
    pub album_peak: Option<f32>,
    pub integrated_lufs: Option<f32>,
    pub loudness_range_lu: Option<f32>,
}

/// dB → 线性增益（兼容旧单测：默认防削波、上限 4.0 [+12.04dB]、下限 0.05 [-26dB]）
pub fn linear_gain(gain_db: f32, peak: Option<f32>) -> f32 {
    if !gain_db.is_finite() {
        return 1.0;
    }
    let mut gain = 10f32.powf(gain_db / 20.0);
    if let Some(peak) = peak.filter(|p| p.is_finite() && *p > 0.0) {
        if gain * peak > 1.0 {
            gain = 1.0 / peak;
        }
    }
    gain.clamp(0.05, 4.0)
}

/// 带完整策略控制的 dB → 线性增益换算
pub fn compute_linear_gain(
    gain_db: f32,
    peak: Option<f32>,
    prevent_clipping: bool,
    max_boost_db: f32,
) -> f32 {
    if !gain_db.is_finite() {
        return 1.0;
    }
    let clamped_db = gain_db.clamp(-26.0, max_boost_db.clamp(0.0, 18.0));
    let mut gain = 10f32.powf(clamped_db / 20.0);
    if prevent_clipping {
        if let Some(peak) = peak.filter(|p| p.is_finite() && *p > 0.0) {
            if gain * peak > 1.0 {
                gain = 1.0 / peak;
            }
        }
    }
    let max_lin = 10f32.powf(max_boost_db.clamp(0.0, 18.0) / 20.0);
    gain.clamp(0.05, max_lin)
}

/// 解析 "-7.23 dB" / "+3.10 dB" / "-7.23" 这类增益标签
pub fn parse_db(raw: &str) -> Option<f32> {
    let trimmed = raw.trim();
    let without_unit = trimmed
        .strip_suffix("dB")
        .or_else(|| trimmed.strip_suffix("db"))
        .or_else(|| trimmed.strip_suffix("LU"))
        .or_else(|| trimmed.strip_suffix("lu"))
        .unwrap_or(trimmed)
        .trim();
    without_unit.parse::<f32>().ok().filter(|v| v.is_finite())
}

/// 解析 Opus R128 Q7.8 定点标签（单位 1/256 dB，参考 -23 LUFS -> 换算回 ReplayGain -18 LUFS 需 +5 dB）
fn parse_r128_q78_to_rg18_db(raw: &str) -> Option<f32> {
    let q = raw.trim().parse::<i32>().ok()?;
    Some((q as f32 / 256.0) + 5.0)
}

/// 解析峰值标签（0.0 - 2.0 附近的线性峰值）
pub fn parse_peak(raw: &str) -> Option<f32> {
    raw.trim()
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite() && *v > 0.0)
}

/// 读取文件内嵌的全部 ReplayGain / R128 标签信息（严格只读）
pub fn read_tags_from_file(path: &Path) -> Option<TrackLoudnessMeta> {
    let tagged = Probe::open(path).ok()?.read().ok()?;
    let tag = tagged.primary_tag().or_else(|| tagged.first_tag())?;

    let mut track_gain_db = tag
        .get_string(ItemKey::ReplayGainTrackGain)
        .and_then(parse_db);
    let track_peak = tag
        .get_string(ItemKey::ReplayGainTrackPeak)
        .and_then(parse_peak);
    let mut album_gain_db = tag
        .get_string(ItemKey::ReplayGainAlbumGain)
        .and_then(parse_db);
    let album_peak = tag
        .get_string(ItemKey::ReplayGainAlbumPeak)
        .and_then(parse_peak);

    // 兼容 R128_TRACK_GAIN / R128_ALBUM_GAIN（常见于 Opus / Ogg）
    if track_gain_db.is_none() {
        track_gain_db = ItemKey::from_key(tag.tag_type(), "R128_TRACK_GAIN")
            .and_then(|k| tag.get_string(k))
            .and_then(parse_r128_q78_to_rg18_db);
    }
    if album_gain_db.is_none() {
        album_gain_db = ItemKey::from_key(tag.tag_type(), "R128_ALBUM_GAIN")
            .and_then(|k| tag.get_string(k))
            .and_then(parse_r128_q78_to_rg18_db);
    }

    if track_gain_db.is_none() && album_gain_db.is_none() {
        return None;
    }

    let integrated_lufs = track_gain_db.map(|g| RG2_REFERENCE_LUFS - g);
    Some(TrackLoudnessMeta {
        source: "tag".to_string(),
        track_gain_db,
        track_peak,
        album_gain_db,
        album_peak,
        integrated_lufs,
        loudness_range_lu: None,
    })
}

/// 根据 `ReplayGainSettings` 与曲目响度元数据（标签或扫描缓存）计算最终应用线性增益与有效 dB。
pub fn resolve_gain_with_settings(
    settings: &ReplayGainSettings,
    meta: Option<&TrackLoudnessMeta>,
) -> (f32, f32) {
    let clean = settings.clone().sanitized();
    if clean.mode == RgMode::Off {
        return (1.0, 0.0);
    }

    // 目标响度偏移：标签中的 gain_db 是相对 -18.0 LUFS 算的，
    // 当用户把目标改为 -14.0 LUFS 时额外 +4.0 dB，改为 -23.0 LUFS 时额外 -5.0 dB
    let target_offset_db = clean.target_lufs - RG2_REFERENCE_LUFS;

    if let Some(m) = meta {
        let (base_db, peak) = match clean.mode {
            RgMode::Track => (
                m.track_gain_db.or(m.album_gain_db),
                m.track_peak.or(m.album_peak),
            ),
            RgMode::Album => (
                m.album_gain_db.or(m.track_gain_db),
                m.album_peak.or(m.track_peak),
            ),
            RgMode::Off => (None, None),
        };
        if let Some(db_18) = base_db {
            let desired_db = db_18 + target_offset_db + clean.preamp_db;
            let lin = compute_linear_gain(
                desired_db,
                peak,
                clean.prevent_clipping,
                clean.max_boost_db,
            );
            let effective_db = 20.0 * lin.max(1e-6).log10();
            return (lin, effective_db);
        }
    }

    // 无标签且无扫描缓存：应用 fallback_preamp_db
    if clean.fallback_preamp_db.abs() > 0.01 {
        let lin = compute_linear_gain(
            clean.fallback_preamp_db,
            None,
            clean.prevent_clipping,
            clean.max_boost_db,
        );
        let effective_db = 20.0 * lin.max(1e-6).log10();
        (lin, effective_db)
    } else {
        (1.0, 0.0)
    }
}

/// 兼容旧签名：读取文件标签算出默认 -18 LUFS 下的线性增益
pub fn gain_for_file(path: &Path, mode: RgMode) -> Option<f32> {
    if mode == RgMode::Off {
        return None;
    }
    let meta = read_tags_from_file(path)?;
    let settings = ReplayGainSettings {
        mode,
        ..ReplayGainSettings::default()
    };
    let (lin, _) = resolve_gain_with_settings(&settings, Some(&meta));
    Some(lin)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_db_is_unity() {
        assert!((linear_gain(0.0, None) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn negative_gain_attenuates() {
        assert!((linear_gain(-6.0, None) - 0.501).abs() < 0.01);
    }

    #[test]
    fn positive_gain_is_limited_by_peak() {
        let limited = linear_gain(6.0, Some(0.9));
        assert!((limited - 1.111).abs() < 0.01, "实测 {limited}");
        let free = linear_gain(6.0, Some(0.1));
        assert!((free - 1.995).abs() < 0.01, "实测 {free}");
    }

    #[test]
    fn out_of_range_tags_are_clamped() {
        assert_eq!(linear_gain(60.0, None), 4.0);
        assert_eq!(linear_gain(-60.0, None), 0.05);
        assert_eq!(linear_gain(f32::NAN, None), 1.0);
        assert!((linear_gain(6.0, Some(0.0)) - 1.995).abs() < 0.01);
    }

    #[test]
    fn target_lufs_and_preamp_adjust_gain_accurately() {
        let meta = TrackLoudnessMeta {
            source: "scanned".to_string(),
            track_gain_db: Some(-4.0), // track is -14 LUFS -> needs -4 dB to reach -18 LUFS
            track_peak: Some(0.5),
            album_gain_db: Some(-6.0),
            album_peak: Some(0.6),
            integrated_lufs: Some(-14.0),
            loudness_range_lu: Some(7.5),
        };
        let settings = ReplayGainSettings {
            mode: RgMode::Track,
            target_lufs: -14.0, // target = -14 LUFS (+4 dB offset) => net 0 dB + preamp 2 dB = +2 dB
            preamp_db: 2.0,
            fallback_preamp_db: -3.0,
            prevent_clipping: true,
            max_boost_db: 12.0,
        };
        let (_, eff_db) = resolve_gain_with_settings(&settings, Some(&meta));
        assert!((eff_db - 2.0).abs() < 0.05, "预期 +2dB，实际 {eff_db}");

        // 无标签回退增益
        let (_, fb_db) = resolve_gain_with_settings(&settings, None);
        assert!((fb_db - (-3.0)).abs() < 0.05);
    }

    #[test]
    fn tag_parsing_handles_units_and_garbage() {
        assert_eq!(parse_db("-7.23 dB"), Some(-7.23));
        assert_eq!(parse_db("-7.23 dB "), Some(-7.23));
        assert_eq!(parse_db("3.5"), Some(3.5));
        assert_eq!(parse_db("loud"), None);
        assert_eq!(parse_peak("0.988525"), Some(0.988525));
        assert_eq!(parse_peak("0"), None);
    }

    #[test]
    fn mode_roundtrip() {
        for mode in [RgMode::Off, RgMode::Track, RgMode::Album] {
            assert_eq!(RgMode::from_u32(mode.as_u32()), mode);
            assert_eq!(RgMode::from_key(mode.as_key()), mode);
        }
        assert_eq!(RgMode::from_key("ALBUM"), RgMode::Album);
        assert_eq!(RgMode::from_key("whatever"), RgMode::Off);
    }

    #[test]
    fn missing_file_has_no_gain() {
        assert!(gain_for_file(Path::new("C:/definitely/not/here.mp3"), RgMode::Track).is_none());
        assert!(gain_for_file(Path::new("C:/definitely/not/here.mp3"), RgMode::Off).is_none());
    }
}
