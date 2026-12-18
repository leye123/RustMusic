export type ThemeMode = 'system' | 'light' | 'dark';
export type ResolvedTheme = 'light' | 'dark';
export type ThemeStyle = 'obsidian' | 'aurora' | 'vinyl' | 'emerald' | 'rose' | 'minimal';

const KEY_THEME = 'rustmusic-theme';
const KEY_STYLE = 'rustmusic-style';
const VALID_STYLES: readonly ThemeStyle[] = [
  'obsidian',
  'aurora',
  'vinyl',
  'emerald',
  'rose',
  'minimal',
];

function readSystemDark(): boolean {
  if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return true;
  return window.matchMedia('(prefers-color-scheme: dark)').matches;
}

function readStoredMode(): ThemeMode {
  if (typeof localStorage === 'undefined') return 'dark';
  const raw = localStorage.getItem(KEY_THEME);
  if (raw === 'light' || raw === 'dark' || raw === 'system') return raw;
  return 'dark';
}

function readStoredStyle(): ThemeStyle {
  if (typeof localStorage === 'undefined') return 'obsidian';
  const raw = localStorage.getItem(KEY_STYLE);
  if (raw && (VALID_STYLES as readonly string[]).includes(raw)) {
    return raw as ThemeStyle;
  }
  return 'obsidian';
}

/**
 * 全局外观与皮肤单一事实源：
 * 统一同步顶栏明暗切换、设置页明暗/皮肤切换、沉浸封面页与实时频谱配色，
 * 并继续通过 localStorage 的 `rustmusic-theme` / `rustmusic-style` 驱动迷你播放器同步。
 */
class ThemeStore {
  mode = $state<ThemeMode>(readStoredMode());
  style = $state<ThemeStyle>(readStoredStyle());
  private systemDark = $state<boolean>(readSystemDark());

  readonly resolved = $derived<ResolvedTheme>(
    this.mode === 'dark' || (this.mode === 'system' && this.systemDark) ? 'dark' : 'light',
  );

  constructor() {
    this.syncDocument();
    if (typeof window !== 'undefined' && typeof window.matchMedia === 'function') {
      const media = window.matchMedia('(prefers-color-scheme: dark)');
      const onChange = (e: MediaQueryListEvent) => {
        this.systemDark = e.matches;
        this.syncDocument();
      };
      media.addEventListener('change', onChange);
    }
  }

  private syncDocument() {
    if (typeof document === 'undefined') return;
    document.documentElement.dataset.theme = this.resolved;
    document.documentElement.dataset.style = this.style;
  }

  setMode(mode: string) {
    const next: ThemeMode = mode === 'light' || mode === 'dark' || mode === 'system' ? mode : 'dark';
    this.mode = next;
    if (typeof localStorage !== 'undefined') {
      localStorage.setItem(KEY_THEME, next);
    }
    this.syncDocument();
  }

  toggleLightDark(): ResolvedTheme {
    const next: ResolvedTheme = this.resolved === 'dark' ? 'light' : 'dark';
    this.setMode(next);
    return next;
  }

  setStyle(style: string) {
    const next: ThemeStyle = (VALID_STYLES as readonly string[]).includes(style)
      ? (style as ThemeStyle)
      : 'obsidian';
    this.style = next;
    if (typeof localStorage !== 'undefined') {
      localStorage.setItem(KEY_STYLE, next);
    }
    this.syncDocument();
  }
}

export const themeStore = new ThemeStore();
