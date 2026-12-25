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
 * - high：全效果（动态氛围 + 封面 3D 倾斜 + 频谱满帧）
 * - balanced：默认档位，保留完整动态氛围且去掉 3D 倾斜，频谱 30 fps（低内存占用）
 * - low：去掉氛围模糊底图（仅留轻渐变），频谱 20 fps
 */
export type VisualQuality = 'high' | 'balanced' | 'low';

export const QUALITY_LABEL: Record<VisualQuality, string> = {
  high: '高清',
  balanced: '均衡',
  low: '省电',
};

/** 频谱绘制的最小帧间隔（毫秒）：高清锁定 60fps（避免 144Hz/240Hz 高刷屏空耗 GPU），均衡 30fps，省电 20fps */
export const QUALITY_FRAME_MS: Record<VisualQuality, number> = {
  high: 16,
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
  /** 视觉性能档位（默认均衡，显著降低 WebView2 显存与渲染内存） */
  quality = $state<VisualQuality>('balanced');
  /** 隐藏期间被跳过的歌曲 id，重新可见时补加载 */
  private pending: number | null = null;

  constructor() {
    if (typeof localStorage !== 'undefined') {
      this.backdrop = localStorage.getItem(KEY_BACKDROP) !== '0';
      this.vinyl = localStorage.getItem(KEY_VINYL) === '1';
      const q = localStorage.getItem(KEY_QUALITY);
      if (q === 'high' || q === 'balanced' || q === 'low') this.quality = q;
    }
    // 重新可见时补上隐藏期间跳过的专辑氛围
    if (typeof document !== 'undefined') {
      document.addEventListener('visibilitychange', () => {
        if (document.hidden || this.pending === null) return;
        const id = this.pending;
        this.pending = null;
        this.forSong = undefined as unknown as number | null;
        void this.load(id);
      });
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
    /*
     * 窗口不可见时先不拉：切歌会触发一次 get_album_visual（读封面、算配色、
     * 生成 64x64 模糊图），而隐藏状态下这些结果没人看得见。
     * 长时间后台播放时这属于纯浪费；记下待加载的歌曲，重新可见时再补。
     */
    if (typeof document !== 'undefined' && document.hidden) {
      this.pending = songId;
      return;
    }
    this.pending = null;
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
