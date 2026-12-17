import { convertFileSrc } from '@tauri-apps/api/core';
import { mediaApi } from '../services/media';
import type { PlayerState } from '../types/music';

const initialState: PlayerState = {
  playing: false,
  positionMs: 0,
  durationMs: 0,
  volume: 80,
  muted: false,
  mode: 'listLoop',
  currentSongId: null,
  currentSongTitle: '',
  currentSongArtist: '',
  queueLen: 0,
  sampleRate: 0,
  bitsPerSample: 0,
};

/// 全局播放状态（Svelte 5 runes），由 App 初始化并订阅后端事件
class PlayerStore {
  state = $state<PlayerState>({ ...initialState });
  connected = $state(false);
  /** 当前播放歌曲的共享封面 URL（多组件复用，避免 PlayerBar / SideQueue / LyricsPanel 重复拉取） */
  currentCover = $state<string | null>(null);

  private coverFor: number | null | undefined = undefined;
  private coverSeq = 0;
  private pendingCoverSong: number | null | undefined = undefined;

  constructor() {
    if (typeof document !== 'undefined') {
      document.addEventListener('visibilitychange', () => {
        if (document.hidden || this.pendingCoverSong === undefined) return;
        const id = this.pendingCoverSong;
        this.pendingCoverSong = undefined;
        void this.syncCover(id);
      });
    }
  }

  update(next: PlayerState) {
    /*
     * 后端每 250ms 推一次完整状态。
     * 以前是整体替换 `this.state = next`，导致播放中 positionMs 每次变化都会触发
     * 所有读取 currentSongId / playing / queueLen / volume 的组件重算。
     * 改为逐字段就地赋值：Svelte 5 细粒度响应式只会通知真正读取了变更字段的订阅者
     * （例如进度条），列表/队列/封面/控制栏不再 4Hz 跟着重算。
     */
    const cur = this.state as unknown as Record<string, unknown>;
    const src = next as unknown as Record<string, unknown>;
    for (const key of Object.keys(next)) {
      if (cur[key] !== src[key]) {
        cur[key] = src[key];
      }
    }
    this.connected = true;
    void this.syncCover(next.currentSongId ?? null);
  }

  private async syncCover(songId: number | null) {
    if (songId === this.coverFor && this.pendingCoverSong === undefined) return;
    // 窗口隐藏时不拉封面：后台连播时避免无意义的磁盘读取与图片解码
    if (typeof document !== 'undefined' && document.hidden) {
      this.pendingCoverSong = songId;
      return;
    }
    this.pendingCoverSong = undefined;
    this.coverFor = songId;
    const seq = ++this.coverSeq;
    if (songId === null) {
      this.currentCover = null;
      return;
    }
    try {
      const p = await mediaApi.getCurrentCover();
      if (seq === this.coverSeq) {
        this.currentCover = p ? convertFileSrc(p) : null;
      }
    } catch {
      if (seq === this.coverSeq) {
        this.currentCover = null;
      }
    }
  }
}

export const playerStore = new PlayerStore();
