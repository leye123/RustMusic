//! LRC 歌词解析。支持 [mm:ss.xx] / [mm:ss:xx] 时间标签，
//! 一行多个时间标签，元数据标签（[ar:] 等）忽略。

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricLine {
    /// 时间戳（毫秒）
    pub time_ms: u64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Lyrics {
    pub lines: Vec<LyricLine>,
    /// 标题（若 LRC 含 [ti:]）
    pub title: Option<String>,
    pub artist: Option<String>,
    pub offset_ms: i64,
}

impl Lyrics {
    pub fn empty() -> Self {
        Self { lines: Vec::new(), title: None, artist: None, offset_ms: 0 }
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// 返回在当前时间应高亮的行索引（最后一个 time <= current 的行）
    pub fn active_index(&self, time_ms: u64) -> Option<usize> {
        let t = (time_ms as i64 + self.offset_ms).max(0) as u64;
        let mut result = None;
        for (i, line) in self.lines.iter().enumerate() {
            if line.time_ms <= t {
                result = Some(i);
            } else {
                break;
            }
        }
        result
    }

    /// 点击某行后应跳转到的时间（毫秒）
    pub fn seek_time(&self, index: usize) -> Option<u64> {
        self.lines.get(index).map(|l| {
            let t = l.time_ms as i64 - self.offset_ms;
            t.max(0) as u64
        })
    }
}

/// 解析单个时间标签 [mm:ss.xx] 或 [mm:ss:xx]，返回毫秒
fn parse_timestamp(s: &str) -> Option<u64> {
    let s = s.trim();
    // 支持 mm:ss.xx 和 mm:ss:xx
    let (mm, rest) = s.split_once(':')?;
    let minutes: u64 = mm.trim().parse().ok()?;
    let rest = rest.replace(':', ".");
    let (ss, frac) = rest.split_once('.').unwrap_or((&rest, "0"));
    let seconds: u64 = ss.trim().parse().ok()?;
    let frac_clean: String = frac.chars().take(3).collect();
    let millis: u64 = if frac_clean.is_empty() {
        0
    } else {
        let padded = format!("{:0<3}", frac_clean);
        padded.parse().ok()?
    };
    Some(minutes * 60_000 + seconds * 1000 + millis)
}

/// 解析 LRC 文本
pub fn parse(text: &str) -> Lyrics {
    let mut lyrics = Lyrics::empty();
    let mut entries: Vec<(u64, String)> = Vec::new();

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        // 收集所有 [...] 标签
        let mut tags: Vec<String> = Vec::new();
        let mut rest = line;
        while let Some(after_open) = rest.strip_prefix('[') {
            if let Some(end) = after_open.find(']') {
                let tag = &after_open[..end];
                tags.push(tag.to_string());
                rest = after_open[end + 1..].trim_start();
            } else {
                break;
            }
        }

        let text_part = rest.trim().to_string();

        // 处理元数据标签
        let mut is_metadata = false;
        for tag in &tags {
            if let Some(v) = tag.strip_prefix("ti:") {
                lyrics.title = Some(v.to_string());
                is_metadata = true;
            } else if let Some(v) = tag.strip_prefix("ar:") {
                lyrics.artist = Some(v.to_string());
                is_metadata = true;
            } else if let Some(v) = tag.strip_prefix("offset:") {
                lyrics.offset_ms = v.trim().parse().unwrap_or(0);
                is_metadata = true;
            }
        }
        if is_metadata {
            continue;
        }

        // 时间标签 -> 歌词行（可能一行多个时间）
        for tag in tags {
            if let Some(time_ms) = parse_timestamp(&tag) {
                entries.push((time_ms, text_part.clone()));
            }
        }
    }

    entries.sort_by_key(|(t, _)| *t);
    lyrics.lines = entries.into_iter().map(|(time_ms, text)| LyricLine { time_ms, text }).collect();
    lyrics
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_basic_lrc() {
        let lrc = "[00:12.50]第一句\n[00:15.00]第二句";
        let lyrics = parse(lrc);
        assert_eq!(lyrics.lines.len(), 2);
        assert_eq!(lyrics.lines[0].time_ms, 12500);
        assert_eq!(lyrics.lines[0].text, "第一句");
        assert_eq!(lyrics.lines[1].time_ms, 15000);
    }

    #[test]
    fn parse_multiple_timestamps_one_line() {
        let lrc = "[00:01.00][00:03.00]重复歌词";
        let lyrics = parse(lrc);
        assert_eq!(lyrics.lines.len(), 2);
        assert_eq!(lyrics.lines[0].time_ms, 1000);
        assert_eq!(lyrics.lines[1].time_ms, 3000);
        assert_eq!(lyrics.lines[1].text, "重复歌词");
    }

    #[test]
    fn parse_metadata_and_offset() {
        let lrc = "[ti:标题]\n[ar:歌手]\n[offset:500]\n[00:10.00]歌词";
        let lyrics = parse(lrc);
        assert_eq!(lyrics.title.as_deref(), Some("标题"));
        assert_eq!(lyrics.artist.as_deref(), Some("歌手"));
        assert_eq!(lyrics.offset_ms, 500);
        assert_eq!(lyrics.lines.len(), 1);
    }

    #[test]
    fn active_index_and_seek() {
        let lyrics = parse("[00:01.00]A\n[00:02.00]B\n[00:03.00]C");
        assert_eq!(lyrics.active_index(0), None);
        assert_eq!(lyrics.active_index(1000), Some(0));
        assert_eq!(lyrics.active_index(2500), Some(1));
        assert_eq!(lyrics.active_index(9999), Some(2));
        assert_eq!(lyrics.seek_time(1), Some(2000));
    }

    #[test]
    fn offset_affects_active_index() {
        let lyrics = parse("[offset:-1000]\n[00:02.00]A");
        // offset=-1000 表示歌词延后 1s：播放到 3000ms 时，2000ms 的歌词才生效
        assert_eq!(lyrics.active_index(2999), None);
        assert_eq!(lyrics.active_index(3000), Some(0));
    }

    #[test]
    fn colon_fraction_supported() {
        // LRC 第三部分为百分秒：50 = 0.50s = 500ms
        let lyrics = parse("[00:01:50]歌词");
        assert_eq!(lyrics.lines[0].time_ms, 1500);
    }
}
