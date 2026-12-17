import {
  backgroundApi,
  DEFAULT_CUSTOM_BACKGROUND,
  normalizeImageFileToBase64,
  type CustomBackgroundConfig,
} from '../services/background';

const LS_KEY = 'rustmusic-custom-bg-v1';

function clamp(n: number, min: number, max: number): number {
  return Math.max(min, Math.min(max, n));
}

function readCached(): CustomBackgroundConfig {
  if (typeof localStorage === 'undefined') return { ...DEFAULT_CUSTOM_BACKGROUND };
  try {
    const raw = localStorage.getItem(LS_KEY);
    if (!raw) return { ...DEFAULT_CUSTOM_BACKGROUND };
    const parsed = JSON.parse(raw) as Partial<CustomBackgroundConfig>;
    return { ...DEFAULT_CUSTOM_BACKGROUND, ...parsed };
  } catch {
    return { ...DEFAULT_CUSTOM_BACKGROUND };
  }
}

function writeCached(cfg: CustomBackgroundConfig) {
  if (typeof localStorage === 'undefined') return;
  try {
    localStorage.setItem(LS_KEY, JSON.stringify(cfg));
  } catch {
    /* 忽略容量限制 */
  }
}

/**
 * 自定义背景全局状态。
 *
 * 亮点设计：
 * - 启动瞬间从 `localStorage` 恢复配置并同步根属性，零闪烁；随后从 SQLite 校准权威路径；
 * - 拖动滑块（遮罩/通透度/模糊度）时即时更新内存状态与 CSS 变量（60fps 零卡顿），
 *   防抖 200ms 后再落库并由 Rust 后台按需预渲染模糊图；
 * - 全程不使用实时全屏 `backdrop-filter` / `filter: blur()`，保持低 WebView2 显存占用。
 */
class BackgroundStore {
  config = $state<CustomBackgroundConfig>(readCached());
  loaded = $state(false);
  importing = $state(false);
  renderingBlur = $state(false);
  error = $state<string | null>(null);

  private saveTimer: ReturnType<typeof setTimeout> | null = null;
  private saveSeq = 0;

  constructor() {
    this.syncDocumentTokens();
  }

  /** 当前是否真正激活了自定义背景 */
  get active(): boolean {
    if (this.config.mode === 'none') return false;
    if (this.config.mode === 'image') return !!this.config.imagePath;
    return true;
  }

  /** 将当前背景状态与通透度变量同步到 `<html>`，驱动全局半透明卡片与画布 */
  syncDocumentTokens() {
    if (typeof document === 'undefined') return;
    const root = document.documentElement;
    if (this.active) {
      root.dataset.hasBg = 'true';
      const base = clamp(this.config.surfaceOpacity, 20, 95) / 100;
      const canvasAlpha = clamp(base * 0.52, 0.08, 0.82);
      const sidebarAlpha = clamp(base * 0.9, 0.2, 0.94);
      const cardAlpha = clamp(base * 0.96, 0.24, 0.95);
      const cardAlpha2 = clamp(base * 1.04, 0.3, 0.96);
      const hoverAlpha = clamp(base * 1.12, 0.36, 0.98);
      const inputAlpha = clamp(base * 0.84, 0.2, 0.92);
      const dockAlpha = clamp(base * 1.05, 0.34, 0.96);

      root.style.setProperty('--custom-canvas-alpha', canvasAlpha.toFixed(3));
      root.style.setProperty('--custom-surface-alpha', sidebarAlpha.toFixed(3));
      root.style.setProperty('--custom-card-alpha', cardAlpha.toFixed(3));
      root.style.setProperty('--custom-card-alpha-2', cardAlpha2.toFixed(3));
      root.style.setProperty('--custom-hover-alpha', hoverAlpha.toFixed(3));
      root.style.setProperty('--custom-input-alpha', inputAlpha.toFixed(3));
      root.style.setProperty('--custom-dock-alpha', dockAlpha.toFixed(3));
    } else {
      delete root.dataset.hasBg;
      root.style.removeProperty('--custom-canvas-alpha');
      root.style.removeProperty('--custom-surface-alpha');
      root.style.removeProperty('--custom-card-alpha');
      root.style.removeProperty('--custom-card-alpha-2');
      root.style.removeProperty('--custom-hover-alpha');
      root.style.removeProperty('--custom-input-alpha');
      root.style.removeProperty('--custom-dock-alpha');
    }
  }

  async init() {
    this.syncDocumentTokens();
    try {
      const serverCfg = await backgroundApi.get();
      this.config = { ...DEFAULT_CUSTOM_BACKGROUND, ...serverCfg };
      writeCached(this.config);
      this.syncDocumentTokens();
    } catch {
      /* 后端暂不可用时保留本地缓存配置 */
    } finally {
      this.loaded = true;
    }
  }

  /**
   * 立即更新前端状态并同步 CSS，再按需防抖落盘到 Rust 后端。
   */
  update(patch: Partial<CustomBackgroundConfig>, options?: { immediate?: boolean }) {
    this.error = null;
    const prevBlur = this.config.blur;
    this.config = { ...this.config, ...patch };
    writeCached(this.config);
    this.syncDocumentTokens();

    const blurChanged =
      this.config.mode === 'image' &&
      !!this.config.imagePath &&
      patch.blur !== undefined &&
      patch.blur !== prevBlur;

    if (this.saveTimer) {
      clearTimeout(this.saveTimer);
      this.saveTimer = null;
    }

    const delay = options?.immediate ? 0 : blurChanged ? 240 : 180;
    this.saveTimer = setTimeout(() => {
      this.saveTimer = null;
      void this.persistCurrent(blurChanged);
    }, delay);
  }

  private async persistCurrent(showBlurSpinner: boolean) {
    const seq = ++this.saveSeq;
    const snapshot = { ...this.config };
    if (showBlurSpinner) this.renderingBlur = true;
    try {
      const saved = await backgroundApi.save(snapshot);
      if (seq === this.saveSeq) {
        this.config = { ...DEFAULT_CUSTOM_BACKGROUND, ...saved };
        writeCached(this.config);
        this.syncDocumentTokens();
      }
    } catch (e) {
      if (seq === this.saveSeq) {
        this.error = String(e);
      }
    } finally {
      if (seq === this.saveSeq && showBlurSpinner) {
        this.renderingBlur = false;
      }
    }
  }

  async importFile(file: File): Promise<boolean> {
    this.error = null;
    this.importing = true;
    try {
      const base64 = await normalizeImageFileToBase64(file);
      const saved = await backgroundApi.importImage(base64, this.config.blur);
      this.saveSeq += 1;
      this.config = { ...DEFAULT_CUSTOM_BACKGROUND, ...saved };
      writeCached(this.config);
      this.syncDocumentTokens();
      return true;
    } catch (e) {
      this.error = e instanceof Error ? e.message : String(e);
      return false;
    } finally {
      this.importing = false;
    }
  }

  async clearImage(): Promise<boolean> {
    this.error = null;
    try {
      const saved = await backgroundApi.clearImage();
      this.saveSeq += 1;
      this.config = { ...DEFAULT_CUSTOM_BACKGROUND, ...saved };
      writeCached(this.config);
      this.syncDocumentTokens();
      return true;
    } catch (e) {
      this.error = String(e);
      return false;
    }
  }

  async resetToDefault(): Promise<boolean> {
    this.error = null;
    if (this.saveTimer) {
      clearTimeout(this.saveTimer);
      this.saveTimer = null;
    }
    const next: CustomBackgroundConfig = {
      ...DEFAULT_CUSTOM_BACKGROUND,
      imagePath: this.config.imagePath,
      blurredPath: this.config.blurredPath,
      mode: 'none',
    };
    this.config = next;
    writeCached(next);
    this.syncDocumentTokens();
    await this.persistCurrent(false);
    return !this.error;
  }
}

export const backgroundStore = new BackgroundStore();
