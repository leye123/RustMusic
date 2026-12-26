//! 播放队列与播放模式。纯逻辑，便于单元测试。

use serde::{Deserialize, Serialize};

use crate::domain::song::Song;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[derive(Default)]
pub enum PlayMode {
    /// 顺序播放：播完列表停止
    Sequential,
    /// 列表循环：播完回到开头
    #[default]
    ListLoop,
    /// 单曲循环
    SingleLoop,
    /// 随机播放
    Shuffle,
}

/// 播放队列：持有歌曲列表、当前索引与模式。
pub struct PlayQueue {
    pub songs: Vec<Song>,
    pub current: Option<usize>,
    pub mode: PlayMode,
    /// 随机模式的播放顺序（索引序列）
    shuffle_order: Vec<usize>,
    shuffle_pos: usize,
}

impl PlayQueue {
    pub fn new() -> Self {
        Self {
            songs: Vec::new(),
            current: None,
            mode: PlayMode::ListLoop,
            shuffle_order: Vec::new(),
            shuffle_pos: 0,
        }
    }

    pub fn set_songs(&mut self, songs: Vec<Song>, start_index: Option<usize>) {
        self.songs = songs;
        self.rebuild_shuffle();
        self.current = if self.songs.is_empty() {
            None
        } else {
            Some(start_index.unwrap_or(0).min(self.songs.len() - 1))
        };
        if let Some(idx) = self.current {
            self.sync_shuffle_pos(idx);
        }
    }

    pub fn current_song(&self) -> Option<&Song> {
        self.current.and_then(|i| self.songs.get(i))
    }

    /// 当前歌曲可变引用（用于把云端歌曲解析后的本地缓存路径写回队列）
    pub fn current_song_mut(&mut self) -> Option<&mut Song> {
        match self.current {
            Some(i) => self.songs.get_mut(i),
            None => None,
        }
    }

    pub fn set_mode(&mut self, mode: PlayMode) {
        self.mode = mode;
        if mode == PlayMode::Shuffle {
            self.rebuild_shuffle();
            if let Some(idx) = self.current {
                self.sync_shuffle_pos(idx);
            }
        }
    }

    fn rebuild_shuffle(&mut self) {
        use rand::seq::SliceRandom;
        self.shuffle_order = (0..self.songs.len()).collect();
        // 标准 Fisher-Yates：真正的随机排列。
        // 旧实现 j = (i * 2654435761) % (i + 1) 恒等于 (i + 1) - (K mod (i + 1))，
        // 是一个固定排列：n <= 6 时 j == i（swap 是空操作，洗牌结果与顺序播放完全相同），
        // 且任意长度下每次重建的结果都一样。
        self.shuffle_order.shuffle(&mut rand::thread_rng());
        self.shuffle_pos = 0;
    }

    fn sync_shuffle_pos(&mut self, current_idx: usize) {
        if let Some(pos) = self.shuffle_order.iter().position(|&x| x == current_idx) {
            self.shuffle_pos = pos;
        }
    }

    /// 当前歌曲自然播放结束后，返回下一首要播放的索引。
    /// None 表示停止（顺序模式播完）。
    pub fn on_track_finished(&mut self) -> Option<usize> {
        if self.songs.is_empty() {
            return None;
        }
        match self.mode {
            PlayMode::SingleLoop => self.current,
            PlayMode::Sequential => {
                let next = self.current? + 1;
                if next < self.songs.len() {
                    self.current = Some(next);
                    self.current
                } else {
                    None
                }
            }
            PlayMode::ListLoop => {
                let next = match self.current {
                    Some(i) => (i + 1) % self.songs.len(),
                    None => 0,
                };
                self.current = Some(next);
                self.current
            }
            PlayMode::Shuffle => {
                if self.shuffle_order.is_empty() {
                    self.rebuild_shuffle();
                }
                self.shuffle_pos = (self.shuffle_pos + 1) % self.shuffle_order.len();
                let idx = self.shuffle_order[self.shuffle_pos];
                self.current = Some(idx);
                self.current
            }
        }
    }

    /// 用户主动下一首
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Option<usize> {
        if self.songs.is_empty() {
            return None;
        }
        match self.mode {
            PlayMode::Shuffle => {
                self.shuffle_pos = (self.shuffle_pos + 1) % self.shuffle_order.len();
                let idx = self.shuffle_order[self.shuffle_pos];
                self.current = Some(idx);
                self.current
            }
            _ => {
                let next = match self.current {
                    Some(i) => (i + 1) % self.songs.len(),
                    None => 0,
                };
                self.current = Some(next);
                self.current
            }
        }
    }

    /// 用户主动上一首
    pub fn previous(&mut self) -> Option<usize> {
        if self.songs.is_empty() {
            return None;
        }
        match self.mode {
            PlayMode::Shuffle => {
                if self.shuffle_pos == 0 {
                    self.shuffle_pos = self.shuffle_order.len() - 1;
                } else {
                    self.shuffle_pos -= 1;
                }
                let idx = self.shuffle_order[self.shuffle_pos];
                self.current = Some(idx);
                self.current
            }
            _ => {
                let prev = match self.current {
                    Some(0) => self.songs.len() - 1,
                    Some(i) => i - 1,
                    None => 0,
                };
                self.current = Some(prev);
                self.current
            }
        }
    }

    /// 按索引直接选中
    pub fn select(&mut self, index: usize) -> Option<&Song> {
        if index < self.songs.len() {
            self.current = Some(index);
            self.sync_shuffle_pos(index);
            self.songs.get(index)
        } else {
            None
        }
    }
}

impl Default for PlayQueue {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mock_song(id: i64) -> Song {
        Song::new_local(format!("s{}", id), String::new(), String::new(), 1, format!("C:/{}.mp3", id), 0, 0)
            .with_id(id)
    }

    fn queue_of(n: usize) -> PlayQueue {
        let mut q = PlayQueue::new();
        q.set_songs((0..n).map(|i| mock_song(i as i64)).collect(), Some(0));
        q
    }

    #[test]
    fn sequential_stops_at_end() {
        let mut q = queue_of(3);
        q.set_mode(PlayMode::Sequential);
        assert_eq!(q.on_track_finished(), Some(1));
        assert_eq!(q.on_track_finished(), Some(2));
        assert_eq!(q.on_track_finished(), None);
    }

    #[test]
    fn list_loop_wraps() {
        let mut q = queue_of(3);
        q.set_mode(PlayMode::ListLoop);
        assert_eq!(q.on_track_finished(), Some(1));
        assert_eq!(q.on_track_finished(), Some(2));
        assert_eq!(q.on_track_finished(), Some(0));
    }

    #[test]
    fn single_loop_repeats_current() {
        let mut q = queue_of(3);
        q.set_mode(PlayMode::SingleLoop);
        assert_eq!(q.on_track_finished(), Some(0));
        assert_eq!(q.on_track_finished(), Some(0));
    }

    #[test]
    fn shuffle_is_not_identity_for_small_queues() {
        // 回归：旧实现 j = (i * K) % (i+1) 在 n <= 6 时恒有 j == i，
        // swap 是空操作，洗牌结果与顺序播放完全相同。
        for n in 2..=6usize {
            let mut q = queue_of(n);
            q.set_mode(PlayMode::Shuffle);
            let identity: Vec<usize> = (0..n).collect();
            let mut saw_non_identity = false;
            for _ in 0..50 {
                q.rebuild_shuffle();
                if q.shuffle_order != identity {
                    saw_non_identity = true;
                    break;
                }
            }
            assert!(saw_non_identity, "n={} 时洗牌不应恒等于顺序播放", n);
        }
    }

    #[test]
    fn shuffle_order_varies_between_rebuilds() {
        // 回归：旧实现是固定排列，每次重建结果完全相同。
        let mut q = queue_of(8);
        q.set_mode(PlayMode::Shuffle);
        let first = q.shuffle_order.clone();
        let mut differs = false;
        for _ in 0..20 {
            q.rebuild_shuffle();
            if q.shuffle_order != first {
                differs = true;
                break;
            }
        }
        assert!(differs, "洗牌顺序不应每次都相同");
    }

    #[test]
    fn shuffle_visits_all_indices() {
        let mut q = queue_of(5);
        q.set_mode(PlayMode::Shuffle);
        let mut seen = std::collections::HashSet::new();
        seen.insert(q.current.unwrap());
        for _ in 0..10 {
            seen.insert(q.on_track_finished().unwrap());
        }
        assert_eq!(seen.len(), 5, "随机模式应能覆盖所有歌曲");
    }

    #[test]
    fn next_and_previous_wrap() {
        let mut q = queue_of(3);
        q.set_mode(PlayMode::ListLoop);
        assert_eq!(q.next(), Some(1));
        assert_eq!(q.previous(), Some(0));
        assert_eq!(q.previous(), Some(2));
    }

    #[test]
    fn empty_queue_is_safe() {
        let mut q = PlayQueue::new();
        assert!(q.current_song().is_none());
        assert!(q.next().is_none());
        assert!(q.on_track_finished().is_none());
    }
}
