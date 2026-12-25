//! 双语歌词关联与多语言轨道对齐引擎。
//!
//! 设计原则：
//! - 绝不假设原文与翻译文件的行数或顺序完全一致（例如网易云 `tlyric` 常省略开头的制作人员行与间奏空行）；
//! - 优先按时间戳在容差窗口（默认 ±450ms）内做单调最近匹配；
//! - 若两份文件都没有时间戳（纯文本），再按非空行序兜底对齐并附上告警提示；
//! - 用户手动编辑的译文具有最高优先级，不会被自动同步或重新导入覆盖；
//! - 预留可选的 [`OnlineTranslationProvider`] 扩展接口，不硬编码不可用的免费翻译接口。

use std::collections::HashMap;

use crate::lyrics::model::{LyricLine, Lyrics};

/// 默认时间戳匹配容差（毫秒）：覆盖网易云 `lrc` / `tlyric` / `yrc` 之间常见的 100–350ms 偏差
pub const DEFAULT_ALIGN_TOLERANCE_MS: u64 = 450;

/// 双语对齐统计报告（便于前端提示「翻译未匹配」或匹配率）
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AlignReport {
    pub matched_lines: usize,
    pub total_translation_lines: usize,
    pub used_order_fallback: bool,
}

/// 可选的在线翻译扩展接口（仅在显式配置可靠服务商时接入；默认不启用）
#[async_trait::async_trait]
pub trait OnlineTranslationProvider: Send + Sync {
    fn provider_id(&self) -> &'static str;
    async fn translate_lines(
        &self,
        lines: &[String],
        source_lang: Option<&str>,
        target_lang: &str,
    ) -> Result<Vec<String>, String>;
}

/// 把译文轨道 `translation` 合并对齐到主歌词 `primary` 上。
///
/// - `lang`: 语言代码（如 `"zh"`、`"romaji"`、`"en"`）；
/// - `source_tag`: 翻译来源标识（如 `"netease:tlyric"`、`"local:file"`、`"user:imported"`）；
/// - `set_as_primary`: 是否作为主翻译字段 `line.translation` 展示（例如 `"zh"` 为 true，`"romaji"` 若已有中文则为 false）。
pub fn merge_translation_track(
    primary: &mut Lyrics,
    translation: &Lyrics,
    lang: &str,
    source_tag: &str,
    set_as_primary: bool,
    tolerance_ms: u64,
) -> AlignReport {
    let mut report = AlignReport::default();
    if primary.lines.is_empty() || translation.lines.is_empty() {
        return report;
    }

    let trans_candidates: Vec<&LyricLine> = translation
        .lines
        .iter()
        .filter(|l| !l.text.trim().is_empty())
        .collect();
    report.total_translation_lines = trans_candidates.len();
    if trans_candidates.is_empty() {
        return report;
    }

    let primary_has_times = primary.lines.iter().any(|l| l.time_ms > 0);
    let trans_has_times = trans_candidates.iter().any(|l| l.time_ms > 0);

    if primary_has_times && trans_has_times {
        // 策略 1：时间戳单调最近匹配（容错行偏移、缺失间奏、制作人员行不齐等真实场景）
        let mut cursor = 0usize;
        for tline in &trans_candidates {
            let t_ms = tline.time_ms;
            let mut best_idx: Option<usize> = None;
            let mut best_diff = u64::MAX;

            // 先在 cursor 附近向前搜索，同时允许轻微回溯 1 行（应对极少数时间乱序）
            let start_scan = cursor.saturating_sub(1);
            for (i, pline) in primary.lines.iter().enumerate().skip(start_scan) {
                if pline.text.trim().is_empty() {
                    continue;
                }
                let diff = pline.time_ms.abs_diff(t_ms);
                if diff <= tolerance_ms && diff < best_diff {
                    // 若 t_ms == 0 且主歌词有多行 0ms，跳过已写入同语言翻译的行
                    if pline.translations.contains_key(lang) {
                        continue;
                    }
                    best_diff = diff;
                    best_idx = Some(i);
                    if diff == 0 {
                        break;
                    }
                }
                // 一旦主歌词时间远超容差窗口，停止继续向后扫描
                if pline.time_ms > t_ms.saturating_add(tolerance_ms) {
                    break;
                }
            }

            if let Some(idx) = best_idx {
                attach_translation(&mut primary.lines[idx], lang, tline.text.trim(), set_as_primary);
                cursor = idx + 1;
                report.matched_lines += 1;
            }
        }
    } else {
        // 策略 2：纯文本无时间轴时按非空行顺序兜底对应
        report.used_order_fallback = true;
        let primary_indices: Vec<usize> = primary
            .lines
            .iter()
            .enumerate()
            .filter(|(_, l)| !l.text.trim().is_empty())
            .map(|(i, _)| i)
            .collect();
        for (slot, tline) in trans_candidates.iter().enumerate() {
            if let Some(&pidx) = primary_indices.get(slot) {
                attach_translation(&mut primary.lines[pidx], lang, tline.text.trim(), set_as_primary);
                report.matched_lines += 1;
            }
        }
        if report.matched_lines > 0 {
            primary
                .warnings
                .push("翻译文件缺少时间轴，已按非空行序兜底关联".to_string());
        }
    }

    if report.matched_lines > 0 {
        if set_as_primary || primary.translation_source.is_none() {
            primary.translation_source = Some(source_tag.to_string());
        }
    } else {
        primary
            .warnings
            .push(format!("翻译轨道（{}）与原文时间轴未能匹配到有效行", source_tag));
    }

    primary.finalize();
    report
}

fn attach_translation(line: &mut LyricLine, lang: &str, text: &str, set_as_primary: bool) {
    if text.is_empty() {
        return;
    }
    line.translations.insert(lang.to_string(), text.to_string());
    if set_as_primary || line.translation.is_none() {
        line.translation = Some(text.to_string());
    }
}

/// 叠加用户手动编辑的翻译（最高优先级，绝不被在线/本地自动翻译覆盖）。
///
/// 匹配顺序：
/// 1. 优先按 `line_index` 定位（若该行时间戳与保存时相近或未变）；
/// 2. 若歌词文件更换导致行号偏移，则按 `time_ms` 在 ±450ms 内寻找对应行。
pub fn apply_manual_translations(
    primary: &mut Lyrics,
    edits: &[(usize, u64, String, String)], // (line_index, time_ms, lang, text)
) -> usize {
    if primary.lines.is_empty() || edits.is_empty() {
        return 0;
    }
    let mut applied = 0usize;
    let mut by_key: HashMap<(usize, String), (u64, String)> = HashMap::new();
    for (idx, ts, lang, text) in edits {
        by_key.insert((*idx, lang.clone()), (*ts, text.clone()));
    }

    for ((idx, lang), (saved_ts, text)) in by_key {
        let target_idx = if let Some(line) = primary.lines.get(idx) {
            if saved_ts == 0 || line.time_ms.abs_diff(saved_ts) <= DEFAULT_ALIGN_TOLERANCE_MS {
                Some(idx)
            } else {
                find_nearest_line_by_time(&primary.lines, saved_ts, DEFAULT_ALIGN_TOLERANCE_MS)
                    .or(Some(idx))
            }
        } else {
            find_nearest_line_by_time(&primary.lines, saved_ts, DEFAULT_ALIGN_TOLERANCE_MS)
        };

        if let Some(i) = target_idx {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                primary.lines[i].translations.remove(&lang);
                if primary.lines[i].translation.is_some() && lang == "zh" {
                    primary.lines[i].translation = primary.lines[i]
                        .translations
                        .values()
                        .next()
                        .cloned();
                }
            } else {
                attach_translation(&mut primary.lines[i], &lang, trimmed, true);
                applied += 1;
            }
        }
    }

    if applied > 0 {
        primary.translation_source = Some("user:manual".to_string());
    }
    primary.finalize();
    applied
}

fn find_nearest_line_by_time(lines: &[LyricLine], time_ms: u64, tol: u64) -> Option<usize> {
    let mut best: Option<(usize, u64)> = None;
    for (i, line) in lines.iter().enumerate() {
        let diff = line.time_ms.abs_diff(time_ms);
        if diff <= tol && best.map_or(true, |(_, bd)| diff < bd) {
            best = Some((i, diff));
        }
    }
    best.map(|(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lyrics::lrc;

    #[test]
    fn aligns_mismatched_line_counts_and_offset_timestamps() {
        // 原文包含制作人员行与间奏行，译文省略了开头 2 行且时间戳差 120ms
        let mut orig = lrc::parse(
            "[00:00.00]作词：Mili\n[00:00.20]作曲：Mili\n[00:10.00]Switch on the power line\n[00:12.00]\n[00:15.50]Remember to put on protection",
        );
        let trans = lrc::parse("[00:10.12]接通电源线\n[00:15.35]记得做好防护");

        let report = merge_translation_track(
            &mut orig,
            &trans,
            "zh",
            "netease:tlyric",
            true,
            DEFAULT_ALIGN_TOLERANCE_MS,
        );
        assert_eq!(report.matched_lines, 2);
        assert!(!report.used_order_fallback);
        assert!(orig.has_translation);
        assert_eq!(orig.lines[0].translation, None);
        assert_eq!(orig.lines[2].translation.as_deref(), Some("接通电源线"));
        assert_eq!(orig.lines[4].translation.as_deref(), Some("记得做好防护"));
        assert_eq!(orig.translation_source.as_deref(), Some("netease:tlyric"));
    }

    #[test]
    fn manual_edits_override_and_survive_minor_shifts() {
        let mut orig = lrc::parse("[00:10.00]Hello\n[00:15.00]World");
        let trans = lrc::parse("[00:10.00]自动译文A\n[00:15.00]自动译文B");
        merge_translation_track(&mut orig, &trans, "zh", "netease:tlyric", true, 450);

        let applied = apply_manual_translations(
            &mut orig,
            &[(0, 10_000, "zh".to_string(), "用户精修译文".to_string())],
        );
        assert_eq!(applied, 1);
        assert_eq!(orig.lines[0].translation.as_deref(), Some("用户精修译文"));
        assert_eq!(orig.lines[1].translation.as_deref(), Some("自动译文B"));
        assert_eq!(orig.translation_source.as_deref(), Some("user:manual"));
    }

    #[test]
    fn unmatched_translation_records_warning() {
        let mut orig = lrc::parse("[00:10.00]Line A");
        let trans = lrc::parse("[02:00.00]完全错位的译文");
        let report = merge_translation_track(&mut orig, &trans, "zh", "local:file", true, 450);
        assert_eq!(report.matched_lines, 0);
        assert!(!orig.has_translation);
        assert!(!orig.warnings.is_empty());
    }
}
