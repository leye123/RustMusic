import { listen } from '@tauri-apps/api/event';
import { lyricsApi } from '../services/lyrics';
import type { DesktopLyricsConfig, LyricDisplaySettings } from '../types/music';

export const DEFAULT_DISPLAY_SETTINGS: LyricDisplaySettings = {
  bilingualMode: 'originalTop',
  showTranslation: true,
  preferredLang: 'zh',
  originalFontSize: 20,
  translationFontSize: 14,
  originalFontFamily: 'inherit',
  translationFontFamily: 'inherit',
  originalColor: '',
  highlightColor: '',
  translationColor: '',
  originalOpacity: 0.92,
  translationOpacity: 0.72,
  lineSpacing: 14,
  alignment: 'left',
  animationStyle: 'karaoke',
  animationSpeed: 1.0,
  wordByWordEnabled: true,
};

export const DEFAULT_DESKTOP_CONFIG: DesktopLyricsConfig = {
  enabled: false,
  locked: false,
  clickThrough: false,
  x: null,
  y: null,
  width: 780,
  height: 168,
  fontFamily: 'system-ui, "Microsoft YaHei UI", sans-serif',
  fontSize: 28,
  translationFontSize: 16,
  textColor: '#ffffff',
  highlightColor: '#38e8ff',
  translationColor: '#f1f5f9',
  bgOpacity: 0,
  shadowEnabled: true,
  strokeEnabled: true,
  strokeColor: '#05070d',
  alignment: 'center',
  lineSpacing: 8,
  displayLines: 2,
  bilingualMode: 'originalTop',
  showSongInfo: true,
  showProgress: true,
  animationStyle: 'karaoke',
  animationSpeed: 1.0,
  orientation: 'horizontal',
};

export interface DesktopLyricsPreset {
  id: string;
  name: string;
  desc: string;
  patch: Partial<DesktopLyricsConfig>;
}

export const DESKTOP_LYRICS_PRESETS: DesktopLyricsPreset[] = [
  {
    id: 'crystal',
    name: '冰蓝纯透',
    desc: '纯透明无底 + 纯白字 / 电光青蓝逐字 + 锐利黑描边（亮暗壁纸皆清晰）',
    patch: {
      bgOpacity: 0,
      textColor: '#ffffff',
      highlightColor: '#38e8ff',
      translationColor: '#f1f5f9',
      strokeEnabled: true,
      strokeColor: '#05070d',
      shadowEnabled: true,
      animationStyle: 'karaoke',
    },
  },
  {
    id: 'gold',
    name: '流金纯透',
    desc: '纯透明无底 + 纯白字 / 暖阳亮金高亮 + 锐利黑描边',
    patch: {
      bgOpacity: 0,
      textColor: '#ffffff',
      highlightColor: '#ffd166',
      translationColor: '#fef3c7',
      strokeEnabled: true,
      strokeColor: '#0a0704',
      shadowEnabled: true,
      animationStyle: 'karaoke',
    },
  },
  {
    id: 'violet',
    name: '紫韵轻雾',
    desc: '半透暗雾 + 纯白字 / 亮紫罗兰逐字 + 清晰描边',
    patch: {
      bgOpacity: 0.32,
      textColor: '#ffffff',
      highlightColor: '#c084fc',
      translationColor: '#e2e8f0',
      strokeEnabled: true,
      strokeColor: '#090612',
      shadowEnabled: true,
      animationStyle: 'karaoke',
    },
  },
  {
    id: 'cinema',
    name: '电影深幕',
    desc: '高对比深暗底 + 暖白 / 琥珀金高亮，适合浅色办公窗口',
    patch: {
      bgOpacity: 0.72,
      textColor: '#fffbeb',
      highlightColor: '#fbbf24',
      translationColor: '#fde68a',
      strokeEnabled: false,
      shadowEnabled: true,
      animationStyle: 'karaoke',
    },
  },
  {
    id: 'emerald',
    name: '翠影纯透',
    desc: '纯透明无底 + 纯白字 / 翡翠青绿高亮 + 强对比描边',
    patch: {
      bgOpacity: 0,
      textColor: '#ffffff',
      highlightColor: '#34d399',
      translationColor: '#ecfdf5',
      strokeEnabled: true,
      strokeColor: '#031912',
      shadowEnabled: true,
      animationStyle: 'karaoke',
    },
  },
];

/**
 * 歌词显示与桌面悬浮歌词全局响应式配置（跨主窗口与悬浮窗口实时同步）。
 */
class LyricsStore {
  display = $state<LyricDisplaySettings>({ ...DEFAULT_DISPLAY_SETTINGS });
  desktop = $state<DesktopLyricsConfig>({ ...DEFAULT_DESKTOP_CONFIG });
  desktopVisible = $state(false);
  initialized = $state(false);

  private displaySaveTimer: ReturnType<typeof setTimeout> | null = null;
  private desktopSaveTimer: ReturnType<typeof setTimeout> | null = null;
  private unlistenFns: (() => void)[] = [];

  async init(): Promise<void> {
    if (this.initialized) return;
    this.initialized = true;
    try {
      const [disp, desk, vis] = await Promise.all([
        lyricsApi.getDisplaySettings(),
        lyricsApi.getDesktopConfig(),
        lyricsApi.isDesktopVisible(),
      ]);
      this.display = disp;
      this.desktop = desk;
      this.desktopVisible = vis || desk.enabled;
    } catch {
      /* 使用默认值 */
    }

    const u1 = await listen<LyricDisplaySettings>('lyric-display-settings', (e) => {
      this.display = e.payload;
    }).catch(() => null);
    const u2 = await listen<DesktopLyricsConfig>('desktop-lyrics-config', (e) => {
      this.desktop = e.payload;
      this.desktopVisible = e.payload.enabled;
    }).catch(() => null);
    if (u1) this.unlistenFns.push(u1);
    if (u2) this.unlistenFns.push(u2);
  }

  dispose() {
    if (this.displaySaveTimer) clearTimeout(this.displaySaveTimer);
    if (this.desktopSaveTimer) clearTimeout(this.desktopSaveTimer);
    for (const fn of this.unlistenFns) fn();
    this.unlistenFns = [];
    this.initialized = false;
  }

  updateDisplay(patch: Partial<LyricDisplaySettings>, immediate = false) {
    const next: LyricDisplaySettings = { ...this.display, ...patch };
    this.display = next;
    if (this.displaySaveTimer) {
      clearTimeout(this.displaySaveTimer);
      this.displaySaveTimer = null;
    }
    const persist = () => {
      lyricsApi
        .setDisplaySettings(next)
        .then((saved) => {
          this.display = saved;
        })
        .catch(() => {});
    };
    if (immediate) persist();
    else this.displaySaveTimer = setTimeout(persist, 180);
  }

  resetDisplay() {
    this.updateDisplay({ ...DEFAULT_DISPLAY_SETTINGS }, true);
  }

  updateDesktop(patch: Partial<DesktopLyricsConfig>, immediate = false) {
    const applySize =
      'width' in patch || 'height' in patch || 'orientation' in patch;
    const next: DesktopLyricsConfig = { ...this.desktop, ...patch };
    this.desktop = next;
    if (this.desktopSaveTimer) {
      clearTimeout(this.desktopSaveTimer);
      this.desktopSaveTimer = null;
    }
    const persist = () => {
      lyricsApi
        .setDesktopConfig(next, applySize)
        .then((saved) => {
          this.desktop = saved;
          this.desktopVisible = saved.enabled;
        })
        .catch(() => {});
    };
    if (immediate) persist();
    else this.desktopSaveTimer = setTimeout(persist, 180);
  }

  resetDesktopStyle() {
    const keepPos = {
      enabled: this.desktop.enabled,
      locked: this.desktop.locked,
      clickThrough: this.desktop.clickThrough,
      x: this.desktop.x,
      y: this.desktop.y,
    };
    this.updateDesktop({ ...DEFAULT_DESKTOP_CONFIG, ...keepPos }, true);
  }

  async toggleDesktop(): Promise<boolean> {
    const cfg = await lyricsApi.toggleDesktopLyrics();
    this.desktop = cfg;
    this.desktopVisible = cfg.enabled;
    return cfg.enabled;
  }

  async setDesktopLocked(locked: boolean): Promise<void> {
    const cfg = await lyricsApi.setDesktopLocked(locked);
    this.desktop = cfg;
  }

  async setDesktopClickThrough(clickThrough: boolean): Promise<void> {
    const cfg = await lyricsApi.setDesktopClickThrough(clickThrough);
    this.desktop = cfg;
  }
}

export const lyricsStore = new LyricsStore();
