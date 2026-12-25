//! 歌词播放同步与时间轴定位计算（行级 + 逐字级）。
//!
//! 以播放器实际播放位置 `position_ms` 为唯一时间基准，支持：
//! - 歌词自带 `[offset:]` 与单曲用户手动偏移叠加；
//! - O(log n) 二分查找当前行、上一行与下一行；
//! - 逐字时间轴当前字词索引与 `0.0..=1.0` 连续进度；
//! - 不连续时间轴（间奏空档 `in_gap`）识别；
//! - 支持倍速插值助手（当前音频引擎固定 1.0x，接口已就绪以便后续扩展）。

use crate::lyrics::model::{LyricSyncSnapshot, Lyrics};

/// 根据播放器权威锚点与经过的墙钟毫秒数计算插值播放位置（供 60fps 逐字动画使用）。
///
/// - `playing == false` 时冻结在 `anchor_position_ms`；
/// - `playing == true` 时按 `playback_rate` 推进，但最多前推 `max_lead_ms`（防音频卡顿时歌词漂移）
///   且不超过 `duration_ms`（当 `duration_ms > 0`）。
pub fn interpolate_position_ms(
    anchor_position_ms: u64,
    elapsed_wall_ms: f64,
    playing: bool,
    playback_rate: f64,
    duration_ms: u64,
    max_lead_ms: f64,
) -> u64 {
    if !playing || !elapsed_wall_ms.is_finite() || elapsed_wall_ms <= 0.0 {
        return anchor_position_ms;
    }
    let rate = if playback_rate.is_finite() && playback_rate > 0.0 {
        playback_rate.clamp(0.25, 4.0)
    } else {
        1.0
    };
    let delta = (elapsed_wall_ms * rate).clamp(0.0, max_lead_ms.max(0.0));
    let mut pos = anchor_position_ms.saturating_add(delta.round() as u64);
    if duration_ms > 0 {
        pos = pos.min(duration_ms);
    }
    pos
}

/// 根据播放器当前位置与单曲用户偏移，计算完整的行级 + 逐字级同步快照。
///
/// 偏移约定（与既有 `LyricsPanel` / `lrc::tests::offset_affects_active_index` 完全一致）：
/// - `lyrics.offset_ms`（LRC 自带 `[offset:]`）：正值提前、负值延后 → `+ lyrics.offset_ms`；
/// - `user_offset_ms`（用户手动调的 `lyric_offsets`）：正值表示歌词延后、负值表示提前 → `- user_offset_ms`。
pub fn evaluate_sync(lyrics: &Lyrics, position_ms: u64, user_offset_ms: i64) -> LyricSyncSnapshot {
    let effective = (position_ms as i64)
        .saturating_add(lyrics.offset_ms)
        .saturating_sub(user_offset_ms)
        .max(0) as u64;

    if lyrics.lines.is_empty() {
        return LyricSyncSnapshot {
            effective_time_ms: effective,
            prev_line_index: None,
            line_index: None,
            next_line_index: None,
            line_progress: 0.0,
            word_index: None,
            word_progress: 0.0,
            in_gap: false,
        };
    }

    // 二分查找最后一个 `time_ms <= effective` 的行（同时间多行取最后一条）
    let mut lo = 0usize;
    let mut hi = lyrics.lines.len();
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if lyrics.lines[mid].time_ms <= effective {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }

    let line_index = if lo == 0 { None } else { Some(lo - 1) };
    let prev_line_index = line_index.and_then(|i| i.checked_sub(1));
    let next_line_index = match line_index {
        None => Some(0),
        Some(i) if i + 1 < lyrics.lines.len() => Some(i + 1),
        Some(_) => None,
    };

    let Some(idx) = line_index else {
        return LyricSyncSnapshot {
            effective_time_ms: effective,
            prev_line_index: None,
            line_index: None,
            next_line_index,
            line_progress: 0.0,
            word_index: None,
            word_progress: 0.0,
            in_gap: true,
        };
    };

    let line = &lyrics.lines[idx];
    let inferred_end = line.end_ms.or_else(|| {
        next_line_index.map(|ni| lyrics.lines[ni].time_ms)
    });

    let in_gap = inferred_end
        .map(|end| end > line.time_ms && effective > end)
        .unwrap_or(false);

    let line_progress = match inferred_end {
        Some(end) if end > line.time_ms => {
            ((effective.saturating_sub(line.time_ms)) as f64 / (end - line.time_ms) as f64)
                .clamp(0.0, 1.0)
        }
        _ => 1.0,
    };

    let (word_index, word_progress) = if line.is_word_timed && !line.words.is_empty() {
        let mut w_idx: Option<usize> = None;
        for (wi, w) in line.words.iter().enumerate() {
            if effective >= w.start_ms {
                w_idx = Some(wi);
            } else {
                break;
            }
        }
        match w_idx {
            Some(wi) => (Some(wi), line.words[wi].progress_at(effective)),
            None => (None, 0.0),
        }
    } else {
        (None, 0.0)
    };

    LyricSyncSnapshot {
        effective_time_ms: effective,
        prev_line_index,
        line_index: Some(idx),
        next_line_index,
        line_progress,
        word_index,
        word_progress,
        in_gap,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lyrics::yrc::parse_netease_yrc;

    #[test]
    fn word_level_sync_tracks_play_seek_gap_and_offset() {
        let yrc = "[1000,2000](1000,500,0)Hel(1500,500,0)lo(2000,1000,0)!\n\
                   [8000,1500](8000,750,0)World(8750,750,0)!";
        let lyrics = parse_netease_yrc(yrc).unwrap();

        // 开唱前
        let s0 = evaluate_sync(&lyrics, 500, 0);
        assert_eq!(s0.line_index, None);
        assert_eq!(s0.next_line_index, Some(0));
        assert!(s0.in_gap);

        // 第一句第 1 个字中点 (1250ms)
        let s1 = evaluate_sync(&lyrics, 1250, 0);
        assert_eq!(s1.line_index, Some(0));
        assert_eq!(s1.word_index, Some(0));
        assert!((s1.word_progress - 0.5).abs() < 1e-6);
        assert!(!s1.in_gap);

        // 拖动进度条到第二句 (8750ms -> 第 2 个字开始)
        let s2 = evaluate_sync(&lyrics, 8750, 0);
        assert_eq!(s2.line_index, Some(1));
        assert_eq!(s2.prev_line_index, Some(0));
        assert_eq!(s2.next_line_index, None);
        assert_eq!(s2.word_index, Some(1));
        assert!((s2.word_progress - 0.0).abs() < 1e-6);

        // 不连续时间轴间奏空档（5000ms，第一句 3000ms 已结束，第二句 8000ms 未开始）
        let s_gap = evaluate_sync(&lyrics, 5000, 0);
        assert_eq!(s_gap.line_index, Some(0));
        assert!(s_gap.in_gap);
        assert!((s_gap.line_progress - 1.0).abs() < 1e-6);

        // 用户手动延后 500ms：播放到 1500ms 时等效时间 1000ms（回到第一句开头）
        let s_off = evaluate_sync(&lyrics, 1500, 500);
        assert_eq!(s_off.line_index, Some(0));
        assert_eq!(s_off.word_index, Some(0));
        assert!((s_off.word_progress - 0.0).abs() < 1e-6);
    }

    #[test]
    fn interpolation_handles_pause_resume_and_playback_rates() {
        // 暂停时冻结进度
        assert_eq!(interpolate_position_ms(10_000, 200.0, false, 1.0, 60_000, 350.0), 10_000);
        // 1.0x 正常推进
        assert_eq!(interpolate_position_ms(10_000, 120.0, true, 1.0, 60_000, 350.0), 10_120);
        // 1.5x 倍速推进
        assert_eq!(interpolate_position_ms(10_000, 100.0, true, 1.5, 60_000, 350.0), 10_150);
        // 0.5x 慢速推进
        assert_eq!(interpolate_position_ms(10_000, 100.0, true, 0.5, 60_000, 350.0), 10_050);
        // 超出 max_lead 上限不漂移
        assert_eq!(interpolate_position_ms(10_000, 2000.0, true, 1.0, 60_000, 350.0), 10_350);
        // 不超过总时长
        assert_eq!(interpolate_position_ms(59_900, 300.0, true, 1.0, 60_000, 350.0), 60_000);
    }
}
