import { visualApi, type AlbumVisual } from '../services/visual';

const KEY_BACKDROP = 'rustmusic-visual-backdrop';
const KEY_VINYL = 'rustmusic-visual-vinyl';
const KEY_QUALITY = 'rustmusic-visual-quality';

/**
 * 视觉性能档位。
 *
 * 实测（0.6.3）：播放/暂停之间总私有内存差 7–38 MB，增量几乎全在 WebView2 的
 * GPU 与渲染进程——也就是说，真正吃内存的是视觉效果而不是音频。
 * 所以给一个可关闭重效果的档位，默认仍是完整效果。
 *
 * - high：全效果（动态氛围 + 42px 模糊光斑 + 封面 3D 倾斜 + 频谱满帧）
 * - balanced：去掉全屏模糊光斑与 3D 倾斜，频谱 30 fps
 * - low：再去掉氛围底图（只留纯色渐变），频谱 20 fps
 */
export type VisualQuality = 'high' | 'balanced' | 'low';

export const QUALITY_LABEL: Record<VisualQuality, string> = {
  high: '高清',
  balanced: '均衡',
  low: '省电',
};

/** 频谱绘制的最小帧间隔（毫秒）：0 表示不额外限帧 */
export const QUALITY_FRAME_MS: Record<VisualQuality, number> = {
  high: 0,
  balanced: 33,
  low: 50,
};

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
  /** 视觉性能档位 */
  quality = $state<VisualQuality>('high');

  constructor() {
    if (typeof localStorage !== 'undefined') {
      this.backdrop = localStorage.getItem(KEY_BACKDROP) !== '0';
      this.vinyl = localStorage.getItem(KEY_VINYL) === '1';
      const q = localStorage.getItem(KEY_QUALITY);
      if (q === 'high' || q === 'balanced' || q === 'low') this.quality = q;
    }
  }

  setQuality(q: VisualQuality) {
    this.quality = q;
    localStorage.setItem(KEY_QUALITY, q);
  }

  /** 按 高清 → 均衡 → 省电 → 高清 循环 */
  cycleQuality() {
    const order: VisualQuality[] = ['high', 'balanced', 'low'];
    this.setQuality(order[(order.indexOf(this.quality) + 1) % order.length]);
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
