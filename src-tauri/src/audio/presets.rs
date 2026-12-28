//! 统一音效预设管理系统（12 套内置专业 DSP 预设 + 自定义预设 CRUD + 按歌曲/输出设备自动绑定 + 导入导出）。
//!
//! 声学调校原则：
//! 1. **等响度匹配（Equal-Loudness Matched）**：所有非 Flat 预设均关闭过度削减的“单点峰值自动回退”，
//!    改用精确标定的中频等响度 `preamp_db` + 链末 `Limiter` 防削波保护，避免切换预设时出现 -8~-12 dB
//!    的整体音量塌陷；
//! 2. **鲜明可辨的声学特征**：12 套预设在低频/中频/高频塑形与空间/动态 DSP 效果器（BassBoost、
//!    Freeverb 音乐厅/俱乐部混响、WarmTube/AcousticBody 卷积、StereoWidener、VirtualSurround、
//!    Compressor、bs2b Crossfeed）上各具鲜明听感差异。

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::effects::{ConvolutionModel, EffectsChainSettings};
use super::eq::{EqBand, EqBandChannel, EqFilterType, EqMode, EqSettings, BANDS_HZ};

/// 单套完整音效预设（同时涵盖多段参数 EQ 与 DSP 效果器链参数）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioPreset {
    pub id: String,
    pub name: String,
    pub description: String,
    pub builtin: bool,
    pub eq: EqSettings,
    pub effects: EffectsChainSettings,
}

/// 预设库与自动关联配置（持久化在 SQLite `settings` 表 `audio_presets_store`）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioPresetStore {
    #[serde(default = "default_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub active_preset_id: Option<String>,
    #[serde(default)]
    pub custom_presets: Vec<AudioPreset>,
    /// 输出设备 ID → 预设 ID 自动映射
    #[serde(default)]
    pub device_bindings: HashMap<String, String>,
    /// 歌曲 ID（字符串化键）→ 预设 ID 自动映射
    #[serde(default)]
    pub song_bindings: HashMap<String, String>,
}

const fn default_version() -> u32 {
    1
}

impl Default for AudioPresetStore {
    fn default() -> Self {
        Self {
            schema_version: 1,
            active_preset_id: Some("builtin:flat".to_string()),
            custom_presets: Vec::new(),
            device_bindings: HashMap::new(),
            song_bindings: HashMap::new(),
        }
    }
}

/// 构造经等响度标定的 10 段参数 EQ（使用 Q=1.65 减少相邻频段重叠发闷，并采用标定 `preamp_db` 维持与原声一致响度）
fn make_voiced_eq(enabled: bool, gains_10: [f32; 10], preamp_db: f32) -> EqSettings {
    let bands = BANDS_HZ
        .iter()
        .enumerate()
        .map(|(i, &f)| {
            let filter_type = if i == 0 {
                EqFilterType::LowShelf
            } else if i == 9 {
                EqFilterType::HighShelf
            } else {
                EqFilterType::Peaking
            };
            EqBand {
                freq: f,
                gain: gains_10[i],
                q: if matches!(filter_type, EqFilterType::LowShelf | EqFilterType::HighShelf) {
                    0.75
                } else {
                    1.65
                },
                enabled: true,
                filter_type,
                channel: EqBandChannel::Stereo,
            }
        })
        .collect();
    EqSettings {
        enabled,
        mode: EqMode::Parametric,
        // 内置预设已配合链末 Limiter 做等响度标定，不再按最高单频峰值粗暴压低整曲音量
        auto_gain: false,
        preamp_db,
        gains: gains_10.to_vec(),
        bands,
    }
}

/// 生成 12 套听感差异鲜明、响度均衡的专业内置 DSP 预设
pub fn builtin_presets() -> Vec<AudioPreset> {
    vec![
        AudioPreset {
            id: "builtin:flat".into(),
            name: "Flat（平直原音）".into(),
            description: "全频段 0 dB 直通、关闭全部音效染色，忠实还原母带原始平衡".into(),
            builtin: true,
            eq: make_voiced_eq(false, [0.0; 10], 0.0),
            effects: EffectsChainSettings::default(),
        },
        AudioPreset {
            id: "builtin:bass-boost".into(),
            name: "Bass Boost（重低音增强）".into(),
            description: "强力下潜超低频与厚重底鼓冲击，搭配低频谐振器与砖墙限制防破音".into(),
            builtin: true,
            eq: make_voiced_eq(
                true,
                [6.5, 7.5, 5.0, 1.5, -1.5, -2.0, -1.0, 0.0, 0.5, 0.5],
                -2.0,
            ),
            effects: {
                let mut fx = EffectsChainSettings::default();
                fx.bass_boost.enabled = true;
                fx.bass_boost.freq_hz = 82.0;
                fx.bass_boost.gain_db = 5.5;
                fx.bass_boost.q = 0.85;
                fx.limiter.enabled = true;
                fx.limiter.ceiling_db = -0.3;
                fx
            },
        },
        AudioPreset {
            id: "builtin:treble-boost".into(),
            name: "Treble Boost（通透高音）".into(),
            description: "收敛冗余低频，大幅提亮 4k–16kHz 泛音、空气感与镲片解析度".into(),
            builtin: true,
            eq: make_voiced_eq(
                true,
                [-3.0, -2.5, -1.5, -1.0, 0.0, 1.5, 4.5, 7.0, 8.5, 9.0],
                -2.0,
            ),
            effects: {
                let mut fx = EffectsChainSettings::default();
                fx.limiter.enabled = true;
                fx.limiter.ceiling_db = -0.3;
                fx
            },
        },
        AudioPreset {
            id: "builtin:vocal".into(),
            name: "Vocal（人声清澈突出）".into(),
            description: "削减 125Hz 以下低频轰鸣，显著拉近 1k–4kHz 人声结像并柔顺动态压缩".into(),
            builtin: true,
            eq: make_voiced_eq(
                true,
                [-6.5, -5.5, -3.5, 1.0, 4.5, 6.5, 5.5, 2.5, -1.5, -3.0],
                0.5,
            ),
            effects: {
                let mut fx = EffectsChainSettings::default();
                fx.compressor.enabled = true;
                fx.compressor.threshold_db = -18.0;
                fx.compressor.ratio = 2.4;
                fx.compressor.makeup_db = 3.0;
                fx.limiter.enabled = true;
                fx
            },
        },
        AudioPreset {
            id: "builtin:classical".into(),
            name: "Classical（古典音乐厅）".into(),
            description: "模拟大型交响音乐厅空间残响与宽阔声场，舒展弦乐泛音与低音提琴层次".into(),
            builtin: true,
            eq: make_voiced_eq(
                true,
                [2.5, 1.5, 0.0, -1.5, -1.5, 0.0, 1.5, 3.5, 5.0, 6.0],
                -2.0,
            ),
            effects: {
                let mut fx = EffectsChainSettings::default();
                fx.stereo_widener.enabled = true;
                fx.stereo_widener.width = 1.48;
                fx.reverb.enabled = true;
                fx.reverb.room_size = 0.78;
                fx.reverb.damping = 0.35;
                fx.reverb.wet = 0.38;
                fx.reverb.dry = 0.88;
                fx.reverb.width = 0.96;
                fx.limiter.enabled = true;
                fx
            },
        },
        AudioPreset {
            id: "builtin:jazz".into(),
            name: "Jazz（暖声爵士俱乐部）".into(),
            description: "温暖厚实的大提琴/萨克斯中低频，滚降刺耳高频，叠加电子管卷积与小俱乐部氛围".into(),
            builtin: true,
            eq: make_voiced_eq(
                true,
                [2.5, 4.5, 5.0, 3.5, 0.5, -1.5, -3.0, -4.5, -6.0, -7.0],
                -1.5,
            ),
            effects: {
                let mut fx = EffectsChainSettings::default();
                fx.convolution.enabled = true;
                fx.convolution.model = ConvolutionModel::WarmTube;
                fx.convolution.mix = 0.55;
                fx.reverb.enabled = true;
                fx.reverb.room_size = 0.36;
                fx.reverb.damping = 0.75;
                fx.reverb.wet = 0.20;
                fx.reverb.dry = 0.94;
                fx.reverb.width = 0.72;
                fx.limiter.enabled = true;
                fx
            },
        },
        AudioPreset {
            id: "builtin:rock".into(),
            name: "Rock（摇滚现场冲击）".into(),
            description: "鲜明 V 型摇滚曲线：深挖中频浑浊、强推底鼓与 2k–6kHz 电吉他咬合力及舞台空间感".into(),
            builtin: true,
            eq: make_voiced_eq(
                true,
                [6.0, 6.5, 2.0, -4.0, -6.0, -2.5, 4.5, 7.0, 6.0, 4.5],
                -2.5,
            ),
            effects: {
                let mut fx = EffectsChainSettings::default();
                fx.compressor.enabled = true;
                fx.compressor.threshold_db = -16.0;
                fx.compressor.ratio = 3.2;
                fx.compressor.attack_ms = 12.0;
                fx.compressor.makeup_db = 2.2;
                fx.virtual_surround.enabled = true;
                fx.virtual_surround.depth = 0.42;
                fx.virtual_surround.room_width = 0.68;
                fx.limiter.enabled = true;
                fx
            },
        },
        AudioPreset {
            id: "builtin:pop".into(),
            name: "Pop（现代流行润色）".into(),
            description: "弹性紧致低频、清透人声与适度立体声光泽，贴合主流流行唱片听感".into(),
            builtin: true,
            eq: make_voiced_eq(
                true,
                [2.5, 4.5, 2.5, -1.5, -1.5, 2.0, 4.0, 4.5, 3.0, 2.0],
                0.2,
            ),
            effects: {
                let mut fx = EffectsChainSettings::default();
                fx.stereo_widener.enabled = true;
                fx.stereo_widener.width = 1.32;
                fx.compressor.enabled = true;
                fx.compressor.threshold_db = -19.0;
                fx.compressor.ratio = 2.0;
                fx.compressor.makeup_db = 1.5;
                fx.limiter.enabled = true;
                fx
            },
        },
        AudioPreset {
            id: "builtin:electronic".into(),
            name: "Electronic（电音宽广声场）".into(),
            description: "强力合成器超低频 + 深度中频凹槽 + 175% 超宽立体声环绕（140Hz 以下低音居中锁死）".into(),
            builtin: true,
            eq: make_voiced_eq(
                true,
                [7.5, 6.5, 2.0, -3.5, -5.0, -1.5, 3.5, 6.0, 7.5, 8.0],
                -2.8,
            ),
            effects: {
                let mut fx = EffectsChainSettings::default();
                fx.bass_boost.enabled = true;
                fx.bass_boost.freq_hz = 60.0;
                fx.bass_boost.gain_db = 4.5;
                fx.stereo_widener.enabled = true;
                fx.stereo_widener.width = 1.75;
                fx.stereo_widener.bass_mono_hz = 140.0;
                fx.virtual_surround.enabled = true;
                fx.virtual_surround.depth = 0.55;
                fx.virtual_surround.room_width = 0.88;
                fx.limiter.enabled = true;
                fx
            },
        },
        AudioPreset {
            id: "builtin:acoustic".into(),
            name: "Acoustic（原声木吉他民谣）".into(),
            description: "消除轰头超低频，突出木箱共鸣（250Hz）与拨弦泛音细节，搭配木箱卷积与小房混响".into(),
            builtin: true,
            eq: make_voiced_eq(
                true,
                [-4.0, -1.5, 3.0, 4.5, 1.5, 2.0, 4.5, 5.5, 4.0, 2.0],
                -1.8,
            ),
            effects: {
                let mut fx = EffectsChainSettings::default();
                fx.convolution.enabled = true;
                fx.convolution.model = ConvolutionModel::AcousticBody;
                fx.convolution.mix = 0.48;
                fx.reverb.enabled = true;
                fx.reverb.room_size = 0.34;
                fx.reverb.damping = 0.60;
                fx.reverb.wet = 0.20;
                fx.reverb.dry = 0.94;
                fx.limiter.enabled = true;
                fx
            },
        },
        AudioPreset {
            id: "builtin:hip-hop".into(),
            name: "Hip-Hop（808 重拍说唱）".into(),
            description: "深沉 52Hz 808 鼓点下潜、干净中低频与锐利说唱咬字，配合高冲力压缩器与限制器".into(),
            builtin: true,
            eq: make_voiced_eq(
                true,
                [8.5, 7.0, 2.0, -4.5, -3.5, 1.5, 4.5, 4.0, 2.5, 1.5],
                -0.5,
            ),
            effects: {
                let mut fx = EffectsChainSettings::default();
                fx.bass_boost.enabled = true;
                fx.bass_boost.freq_hz = 52.0;
                fx.bass_boost.gain_db = 5.5;
                fx.bass_boost.q = 1.0;
                fx.compressor.enabled = true;
                fx.compressor.threshold_db = -18.0;
                fx.compressor.ratio = 3.2;
                fx.compressor.attack_ms = 6.0;
                fx.compressor.makeup_db = 3.2;
                fx.limiter.enabled = true;
                fx
            },
        },
        AudioPreset {
            id: "builtin:headphone".into(),
            name: "Headphone（耳机自然音箱场）".into(),
            description: "Harman 耳机目标调音 + Bauer bs2b 强交叉馈送（700Hz/4.5dB）+ 轻室反射，显著消除头中效应".into(),
            builtin: true,
            eq: make_voiced_eq(
                true,
                [3.5, 2.5, 1.0, -1.5, -1.0, 1.0, 2.5, -2.0, 1.5, 2.5],
                1.2,
            ),
            effects: {
                let mut fx = EffectsChainSettings::default();
                fx.crossfeed.enabled = true;
                fx.crossfeed.cutoff_hz = 700.0;
                fx.crossfeed.feed_db = 4.5;
                fx.virtual_surround.enabled = true;
                fx.virtual_surround.depth = 0.28;
                fx.virtual_surround.room_width = 0.52;
                fx.limiter.enabled = true;
                fx
            },
        },
    ]
}

impl AudioPresetStore {
    /// 合并内置预设与用户自定义预设返回完整列表
    pub fn all_presets(&self) -> Vec<AudioPreset> {
        let mut out = builtin_presets();
        for p in &self.custom_presets {
            let mut clean = p.clone();
            clean.builtin = false;
            clean.eq = clean.eq.sanitized();
            clean.effects = clean.effects.sanitized();
            out.push(clean);
        }
        out
    }

    pub fn find_preset(&self, id: &str) -> Option<AudioPreset> {
        self.all_presets().into_iter().find(|p| p.id == id)
    }

    /// 按优先级（单曲绑定 > 当前输出设备绑定 > 当前激活预设）决定应自动套用的预设
    pub fn resolve_auto_preset(
        &self,
        song_id: Option<i64>,
        device_id: Option<&str>,
    ) -> Option<AudioPreset> {
        if let Some(sid) = song_id {
            if let Some(pid) = self.song_bindings.get(&sid.to_string()) {
                if let Some(p) = self.find_preset(pid) {
                    return Some(p);
                }
            }
        }
        if let Some(did) = device_id.filter(|s| !s.is_empty()) {
            if let Some(pid) = self.device_bindings.get(did) {
                if let Some(p) = self.find_preset(pid) {
                    return Some(p);
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::dsp::{AudioStreamFormat, DspProcessor};
    use crate::audio::effects::{EffectsProcessor, EffectsShared};
    use crate::audio::eq::{compute_frequency_response, EqProcessor, EqShared};
    use std::sync::Arc;

    #[test]
    fn provides_all_twelve_required_builtin_presets_with_distinct_dsp_configs() {
        let presets = builtin_presets();
        assert_eq!(presets.len(), 12);
        let ids: Vec<&str> = presets.iter().map(|p| p.id.as_str()).collect();
        for required in [
            "builtin:flat",
            "builtin:bass-boost",
            "builtin:treble-boost",
            "builtin:vocal",
            "builtin:classical",
            "builtin:jazz",
            "builtin:rock",
            "builtin:pop",
            "builtin:electronic",
            "builtin:acoustic",
            "builtin:hip-hop",
            "builtin:headphone",
        ] {
            assert!(ids.contains(&required), "缺少内置预设 {required}");
        }
        let hp = presets.iter().find(|p| p.id == "builtin:headphone").unwrap();
        assert!(hp.effects.crossfeed.enabled, "耳机优化预设应启用真实 bs2b 交叉馈送");
    }

    #[test]
    fn presets_produce_unmistakably_distinct_tonal_spatial_and_matched_loudness_outputs() {
        // 真实声学对比测试：验证各内置预设不会因 auto_gain 塌陷成“都一样小声”，
        // 且低音/高音/人声/爵士/古典混响/电音声场扩展各自呈现显著不同的物理输出！
        let presets = builtin_presets();
        let find = |id: &str| presets.iter().find(|p| p.id == id).unwrap().clone();

        // 1. 验证 EQ 真实频响在不同频段的鲜明差异（单位：dB）
        let band_avg_db = |preset: &AudioPreset, f_lo: f32, f_hi: f32| -> f32 {
            let r = compute_frequency_response(&preset.eq, 48_000, 180);
            let vals: Vec<f32> = r
                .freqs_hz
                .iter()
                .zip(r.left_db.iter())
                .filter(|&(&f, _)| f >= f_lo && f <= f_hi)
                .map(|(_, &db)| db)
                .collect();
            vals.iter().sum::<f32>() / vals.len().max(1) as f32
        };

        let bass = find("builtin:bass-boost");
        let treble = find("builtin:treble-boost");
        let vocal = find("builtin:vocal");
        let jazz = find("builtin:jazz");
        assert!(
            band_avg_db(&bass, 45.0, 130.0) - band_avg_db(&bass, 600.0, 2_000.0) > 6.5,
            "Bass Boost 低频相对中频应显著突出 (> +6.5 dB)"
        );
        assert!(
            band_avg_db(&treble, 4_000.0, 14_000.0) - band_avg_db(&treble, 45.0, 150.0) > 7.0,
            "Treble Boost 高频相对低频应显著提亮 (> +7 dB)"
        );
        assert!(
            band_avg_db(&vocal, 700.0, 3_000.0) - band_avg_db(&vocal, 40.0, 130.0) > 8.5,
            "Vocal 人声中频相对低频应清晰突出 (> +8.5 dB)"
        );
        assert!(
            band_avg_db(&jazz, 80.0, 300.0) - band_avg_db(&jazz, 6_000.0, 16_000.0) > 7.5,
            "Jazz 应呈现温润低中频与柔和高频滚降 (> +7.5 dB)"
        );

        // 2. 验证 Classical 音乐厅 Freeverb 混响尾音真实可闻（脉冲结束后产生清晰衰减尾音）
        let classical = find("builtin:classical");
        let fx_shared = Arc::new(EffectsShared::new());
        fx_shared.publish(&classical.effects, 48_000, 80);
        let mut fx_proc = EffectsProcessor::new(fx_shared);
        let fmt = AudioStreamFormat {
            sample_rate: 48_000,
            channels: 2,
        };
        fx_proc.prepare(fmt);
        let mut burst = vec![0.0f32; 48_000 * 2]; // 1 秒立体声：前 100ms 1kHz 脉冲 + 后 900ms 静音
        for i in 0..4_800 {
            let v = 0.5 * (2.0 * std::f32::consts::PI * 1_000.0 * i as f32 / 48_000.0).sin();
            burst[i * 2] = v;
            burst[i * 2 + 1] = v;
        }
        fx_proc.process(&mut burst, fmt);
        // 观察 250ms–450ms 处的混响尾音 RMS，必须明显高于 -36 dBFS (0.015) 才清晰可闻
        let tail = &burst[(12_000 * 2)..(21_600 * 2)];
        let tail_rms = (tail.iter().map(|s| s * s).sum::<f32>() / tail.len() as f32).sqrt();
        assert!(
            tail_rms > 0.025,
            "Classical 音乐厅混响尾音 RMS 应清晰可闻 (> 0.025)，实测 {tail_rms:.4}"
        );

        // 3. 验证全套 12 预设在多频复合音乐信号上的等响度一致性（不出现 -10 dB 音量骤降）
        let make_music = || {
            let mut buf = vec![0.0f32; 24_000 * 2];
            for i in 0..24_000 {
                let t = i as f32 / 48_000.0;
                let sig = 0.14 * (2.0 * std::f32::consts::PI * 80.0 * t).sin()
                    + 0.14 * (2.0 * std::f32::consts::PI * 350.0 * t).sin()
                    + 0.14 * (2.0 * std::f32::consts::PI * 1_500.0 * t).sin()
                    + 0.12 * (2.0 * std::f32::consts::PI * 6_500.0 * t).sin();
                buf[i * 2] = sig;
                buf[i * 2 + 1] = sig * 0.85;
            }
            buf
        };

        let run_preset_rms = |p: &AudioPreset| -> f32 {
            let mut buf = make_music();
            let eq_shared = EqShared::new();
            eq_shared.publish(&p.eq, 48_000.0);
            let mut eq_proc = EqProcessor::new(2);
            eq_proc.process(&mut buf, &eq_shared);

            let fx_s = Arc::new(EffectsShared::new());
            fx_s.publish(&p.effects, 48_000, 80);
            let mut fx_p = EffectsProcessor::new(fx_s);
            fx_p.prepare(fmt);
            fx_p.process(&mut buf, fmt);

            let steady = &buf[8_000..];
            (steady.iter().map(|s| s * s).sum::<f32>() / steady.len() as f32).sqrt()
        };

        let flat_rms = run_preset_rms(&find("builtin:flat"));
        let mut failures = Vec::new();
        for p in &presets {
            let rms = run_preset_rms(p);
            let diff_db = 20.0 * (rms / flat_rms.max(1e-6)).log10();
            let lo = band_avg_db(p, 45.0, 150.0);
            let mid = band_avg_db(p, 600.0, 2_500.0);
            let hi = band_avg_db(p, 5_000.0, 15_000.0);
            println!(
                "{:<34} | ΔRMS={:+6.2} dB | EQ(Lo={:+5.1}, Mid={:+5.1}, Hi={:+5.1} dB)",
                p.id, diff_db, lo, mid, hi
            );
            if !(-3.0..=3.5).contains(&diff_db) {
                failures.push(format!("{} ({:+.2} dB)", p.name, diff_db));
            }
        }
        assert!(
            failures.is_empty(),
            "以下预设响度偏离 Flat 过大（目标 -3.0..+3.5 dB）：{}",
            failures.join(", ")
        );
    }
}
