//! 音频响度分析缓存仓储（EBU R128 LUFS / True Peak / 单曲与专辑增益）。
//!
//! 严格坚持只读音频文件红线：所有扫描出来的响度与真峰值结果均保存在 SQLite，
//! 不直接改写用户磁盘上的原始音频标签。

use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension, Result};
use serde::{Deserialize, Serialize};

use crate::audio::loudness::LoudnessAnalysis;
use crate::audio::replaygain::{TrackLoudnessMeta, RG2_REFERENCE_LUFS};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedLoudnessRow {
    pub file_path: String,
    pub song_id: Option<i64>,
    pub album: String,
    pub artist: String,
    pub integrated_lufs: f32,
    pub loudness_range_lu: f32,
    pub sample_peak: f32,
    pub true_peak: f32,
    pub true_peak_dbtp: f32,
    pub track_gain_db: f32,
    pub album_lufs: Option<f32>,
    pub album_peak: Option<f32>,
    pub album_gain_db: Option<f32>,
    pub duration_ms: u64,
    pub analyzed_at: i64,
}

impl CachedLoudnessRow {
    pub fn to_loudness_meta(&self) -> TrackLoudnessMeta {
        TrackLoudnessMeta {
            source: "scanned".to_string(),
            track_gain_db: Some(self.track_gain_db),
            track_peak: Some(self.true_peak.max(self.sample_peak)),
            album_gain_db: self.album_gain_db,
            album_peak: self.album_peak,
            integrated_lufs: Some(self.integrated_lufs),
            loudness_range_lu: Some(self.loudness_range_lu),
        }
    }
}

fn now_ts() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[allow(clippy::too_many_arguments)]
pub fn upsert_track_analysis(
    conn: &Connection,
    file_path: &str,
    song_id: Option<i64>,
    album: &str,
    artist: &str,
    file_mtime: i64,
    file_size: i64,
    analysis: &LoudnessAnalysis,
) -> Result<()> {
    let now = now_ts();
    conn.execute(
        "INSERT INTO audio_loudness_cache (
            file_path, song_id, album, artist, file_mtime, file_size,
            integrated_lufs, loudness_range_lu, sample_peak, true_peak, true_peak_dbtp,
            track_gain_db, duration_ms, analyzed_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
         ON CONFLICT(file_path) DO UPDATE SET
            song_id = excluded.song_id,
            album = excluded.album,
            artist = excluded.artist,
            file_mtime = excluded.file_mtime,
            file_size = excluded.file_size,
            integrated_lufs = excluded.integrated_lufs,
            loudness_range_lu = excluded.loudness_range_lu,
            sample_peak = excluded.sample_peak,
            true_peak = excluded.true_peak,
            true_peak_dbtp = excluded.true_peak_dbtp,
            track_gain_db = excluded.track_gain_db,
            duration_ms = excluded.duration_ms,
            analyzed_at = excluded.analyzed_at",
        params![
            file_path,
            song_id,
            album,
            artist,
            file_mtime,
            file_size,
            analysis.integrated_lufs,
            analysis.loudness_range_lu,
            analysis.sample_peak,
            analysis.true_peak,
            analysis.true_peak_dbtp,
            analysis.replaygain_18_db,
            analysis.duration_ms as i64,
            now
        ],
    )?;
    Ok(())
}

/// 根据同一张专辑（`album + artist`）已扫描的所有曲目，按时长能量加权更新整张专辑的 `album_lufs` / `album_gain_db` / `album_peak`
pub fn recompute_album_loudness(conn: &Connection, album: &str, artist: &str) -> Result<Option<(f32, f32, f32)>> {
    if album.trim().is_empty() {
        return Ok(None);
    }
    let mut stmt = conn.prepare(
        "SELECT integrated_lufs, true_peak, duration_ms
         FROM audio_loudness_cache
         WHERE album = ?1 AND artist = ?2",
    )?;
    let rows: Vec<(f32, f32, u64)> = stmt
        .query_map(params![album, artist], |r| {
            Ok((
                r.get::<_, f32>(0)?,
                r.get::<_, f32>(1)?,
                r.get::<_, i64>(2)?.max(0) as u64,
            ))
        })?
        .filter_map(|r| r.ok())
        .collect();

    if rows.is_empty() {
        return Ok(None);
    }

    let analyses: Vec<LoudnessAnalysis> = rows
        .into_iter()
        .map(|(lufs, tp, dur)| LoudnessAnalysis {
            integrated_lufs: lufs,
            loudness_range_lu: 0.0,
            sample_peak: tp,
            true_peak: tp,
            true_peak_dbtp: 20.0 * tp.max(1e-9).log10(),
            replaygain_18_db: RG2_REFERENCE_LUFS - lufs,
            sample_rate: 48_000,
            channels: 2,
            duration_ms: dur,
        })
        .collect();

    let Some((album_lufs, album_peak)) = crate::audio::loudness::aggregate_album_loudness(&analyses) else {
        return Ok(None);
    };
    let album_gain_db = (RG2_REFERENCE_LUFS - album_lufs).clamp(-30.0, 24.0);

    conn.execute(
        "UPDATE audio_loudness_cache
         SET album_lufs = ?1, album_peak = ?2, album_gain_db = ?3
         WHERE album = ?4 AND artist = ?5",
        params![album_lufs, album_peak, album_gain_db, album, artist],
    )?;
    Ok(Some((album_lufs, album_gain_db, album_peak)))
}

pub fn get_by_path(conn: &Connection, file_path: &str) -> Result<Option<CachedLoudnessRow>> {
    conn.query_row(
        "SELECT file_path, song_id, album, artist, integrated_lufs, loudness_range_lu,
                sample_peak, true_peak, true_peak_dbtp, track_gain_db,
                album_lufs, album_peak, album_gain_db, duration_ms, analyzed_at
         FROM audio_loudness_cache
         WHERE file_path = ?1",
        params![file_path],
        map_row,
    )
    .optional()
}

pub fn get_by_song_id(conn: &Connection, song_id: i64) -> Result<Option<CachedLoudnessRow>> {
    conn.query_row(
        "SELECT file_path, song_id, album, artist, integrated_lufs, loudness_range_lu,
                sample_peak, true_peak, true_peak_dbtp, track_gain_db,
                album_lufs, album_peak, album_gain_db, duration_ms, analyzed_at
         FROM audio_loudness_cache
         WHERE song_id = ?1
         ORDER BY analyzed_at DESC
         LIMIT 1",
        params![song_id],
        map_row,
    )
    .optional()
}

pub fn list_recent(conn: &Connection, limit: usize) -> Result<Vec<CachedLoudnessRow>> {
    let mut stmt = conn.prepare(
        "SELECT file_path, song_id, album, artist, integrated_lufs, loudness_range_lu,
                sample_peak, true_peak, true_peak_dbtp, track_gain_db,
                album_lufs, album_peak, album_gain_db, duration_ms, analyzed_at
         FROM audio_loudness_cache
         ORDER BY analyzed_at DESC
         LIMIT ?1",
    )?;
    let out = stmt
        .query_map([limit as i64], map_row)?
        .filter_map(|r| r.ok())
        .collect();
    Ok(out)
}

pub fn count_analyzed(conn: &Connection) -> Result<usize> {
    let n: i64 = conn.query_row("SELECT COUNT(*) FROM audio_loudness_cache", [], |r| r.get(0))?;
    Ok(n.max(0) as usize)
}

fn map_row(r: &rusqlite::Row<'_>) -> Result<CachedLoudnessRow> {
    Ok(CachedLoudnessRow {
        file_path: r.get(0)?,
        song_id: r.get(1)?,
        album: r.get(2)?,
        artist: r.get(3)?,
        integrated_lufs: r.get(4)?,
        loudness_range_lu: r.get(5)?,
        sample_peak: r.get(6)?,
        true_peak: r.get(7)?,
        true_peak_dbtp: r.get(8)?,
        track_gain_db: r.get(9)?,
        album_lufs: r.get(10)?,
        album_peak: r.get(11)?,
        album_gain_db: r.get(12)?,
        duration_ms: r.get::<_, i64>(13)?.max(0) as u64,
        analyzed_at: r.get(14)?,
    })
}
