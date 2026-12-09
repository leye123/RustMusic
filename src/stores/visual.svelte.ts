import { visualApi, type AlbumVisual } from '../services/visual';

const KEY_BACKDROP = 'rustmusic-visual-backdrop';
const KEY_VINYL = 'rustmusic-visual-vinyl';

/**
 * 专辑氛围状态。
 *
 * 竞态保护：快速连续切歌时，旧歌曲的异步结果不能覆盖新歌曲——
 * 只有请求发起时的歌曲仍是当前歌曲，结果才被采纳。
 *
 * 需求要求「频谱、动态背景、3D 效果均可以独立关闭」，
 * 所以开关各自独立持久化。
 */
class VisualStore {
  current = $state<AlbumVisual | null>(null);
  private forSong = $state<number | null>(null);
  /** 动态氛围背景开关 */
  backdrop = $state(true);
  /** 黑胶唱片旋转开关（需求：不要让所有封面都一直旋转） */
  vinyl = $state(false);

  constructor() {
    if (typeof localStorage !== 'undefined') {
      this.backdrop = localStorage.getItem(KEY_BACKDROP) !== '0';
      this.vinyl = localStorage.getItem(KEY_VINYL) === '1';
    }
  }

  setBackdrop(on: boolean) {
    this.backdrop = on;
    localStorage.setItem(KEY_BACKDROP, on ? '1' : '0');
    if (!on) this.current = null;
  }

  setVinyl(on: boolean) {
    this.vinyl = on;
    localStorage.setItem(KEY_VINYL, on ? '1' : '0');
  }

  async load(songId: number | null) {
    if (songId === this.forSong) return;
    this.forSong = songId;
    if (songId === null || !this.backdrop) {
      this.current = null;
      return;
    }
    try {
      const v = await visualApi.getAlbumVisual(songId);
      if (this.forSong === songId) this.current = v;
    } catch {
      if (this.forSong === songId) this.current = null;
    }
  }
}

export const visualStore = new VisualStore();
