//! ReplayGain：按标签做响度归一化。
//!
//! 只读标签、不扫全曲——逐曲扫全曲要解码整首，代价太大，播放器的通行做法就是信任标签。
//! 增益在音频回调里以一次乘法应用；标签给的峰值会超 1.0 时按峰值回退，避免削波。

use std::path::Path;

use lofty::file::TaggedFileExt;
use lofty::prelude::ItemKey;
use lofty::probe::Probe;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RgMode {
    Off,
    Track,
    Album,
}

impl Default for RgMode {
    fn default() -> Self {
        RgMode::Off
    }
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

    /// 设置项里存的字符串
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

/// dB → 线性增益，并按峰值限制避免削波。
///
/// 夹在 0.05（-26dB）到 4.0（+12dB）之间：标签写坏了也不至于把歌弄成静音或爆音。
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

/// 解析 "-7.23 dB" / "-7.23" 这类增益标签
pub fn parse_db(raw: &str) -> Option<f32> {
    let trimmed = raw.trim();
    let without_unit = trimmed
        .strip_suffix("dB")
        .or_else(|| trimmed.strip_suffix("db"))
        .unwrap_or(trimmed)
        .trim();
    without_unit.parse::<f32>().ok().filter(|v| v.is_finite())
}

/// 解析峰值标签（0.0 - 1.0 附近的线性峰值）
pub fn parse_peak(raw: &str) -> Option<f32> {
    raw.trim().parse::<f32>().ok().filter(|v| v.is_finite() && *v > 0.0)
}

/// 读取文件标签算出增益；没有标签 / 关闭归一化时返回 None（调用方用 1.0）。
///
/// 专辑模式优先用专辑增益，缺了退回单曲增益——很多文件只写了单曲那组。
pub fn gain_for_file(path: &Path, mode: RgMode) -> Option<f32> {
    if mode == RgMode::Off {
        return None;
    }
    let tagged = Probe::open(path).ok()?.read().ok()?;
    let tag = tagged.primary_tag().or_else(|| tagged.first_tag())?;

    let (gain_key, peak_key) = match mode {
        RgMode::Track => (ItemKey::ReplayGainTrackGain, ItemKey::ReplayGainTrackPeak),
        RgMode::Album => (ItemKey::ReplayGainAlbumGain, ItemKey::ReplayGainAlbumPeak),
        RgMode::Off => return None,
    };

    let mut gain_raw = tag.get_string(gain_key);
    let mut peak_raw = tag.get_string(peak_key);
    if gain_raw.is_none() && mode == RgMode::Album {
        gain_raw = tag.get_string(ItemKey::ReplayGainTrackGain);
        peak_raw = tag.get_string(ItemKey::ReplayGainTrackPeak);
    }
    let db = parse_db(gain_raw?)?;
    Some(linear_gain(db, peak_raw.and_then(parse_peak)))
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
