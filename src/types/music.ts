export type FeeType = 'free' | 'vip' | 'paid' | 'unavailable';

export interface Song {
  id: number;
  title: string;
  artist: string;
  album: string;
  duration: number;
  coverPath: string | null;
  /** 云端歌曲封面直链（本地歌曲为空） */
  coverUrl?: string | null;
  sourceType: 'local' | 'remote';
  providerId: string | null;
  remoteId: string | null;
  /** 云端曲目权益：free（免费）/ vip（VIP 专享）/ paid（付费专辑或单曲）/ unavailable（无版权） */
  feeType?: FeeType | null;
  localPath: string | null;
  fileMtime: number | null;
  fileSize: number | null;
  createdAt: number;
}

/** 专辑聚合（本地歌曲） */
export interface AlbumSummary {
  album: string;
  artist: string;
  songCount: number;
  coverPath: string | null;
  firstSongId: number;
}

/** 艺术家聚合（本地歌曲） */
export interface ArtistSummary {
  artist: string;
  songCount: number;
  albumCount: number;
}

export interface SongPage {
  songs: Song[];
  total: number;
}

export interface MusicDirectory {
  id: number;
  path: string;
  enabled: boolean;
  createdAt: number;
}

export interface ScanProgress {
  scanned: number;
  found: number;
  added: number;
  updated: number;
  skipped: number;
  currentPath: string;
  finished: boolean;
  cancelled: boolean;
}

export interface ScanResult {
  scanned: number;
  added: number;
  updated: number;
  skipped: number;
  removed: number;
  errors: number;
  cancelled: boolean;
}

export type LyricFormat =
  | 'lrc'
  | 'enhancedLrc'
  | 'ttml'
  | 'yrc'
  | 'krc'
  | 'plainText'
  | { unknown: string };

export type LyricSource =
  | 'localFile'
  | 'embeddedTag'
  | 'remoteKugou'
  | 'remoteNetease'
  | 'userImported'
  | 'userEdited'
  | 'unknown';

export interface LyricMetadata {
  title: string | null;
  artist: string | null;
  album: string | null;
  lyricist: string | null;
  by: string | null;
  version: string | null;
  language: string | null;
  sourceLabel: string | null;
  offsetMs: number;
  unknownTags: [string, string][];
}

export interface LyricWord {
  text: string;
  startMs: number;
  endMs: number;
  durationMs: number;
}

export interface LyricLine {
  timeMs: number;
  endMs?: number | null;
  text: string;
  language?: string | null;
  words?: LyricWord[];
  isWordTimed?: boolean;
  translation?: string | null;
  translations?: Record<string, string>;
  agent?: string | null;
  isBackground?: boolean;
}

export interface Lyrics {
  lines: LyricLine[];
  title: string | null;
  artist: string | null;
  offsetMs: number;
  format?: LyricFormat;
  source?: LyricSource;
  sourcePath?: string | null;
  metadata?: LyricMetadata;
  hasWordTiming?: boolean;
  hasTranslation?: boolean;
  availableLanguages?: string[];
  translationSource?: string | null;
  translationPath?: string | null;
  warnings?: string[];
}

export interface AudioTagSummary {
  path: string;
  title: string | null;
  artist: string | null;
  album: string | null;
  lyricist: string | null;
  language: string | null;
  year: number | null;
  trackNumber: number | null;
  hasEmbeddedLyrics: boolean;
  embeddedLyricsFormat: LyricFormat | null;
  embeddedLyricsPreview: string | null;
}

export interface LocalLyricCandidate {
  path: string;
  fileName: string;
  format: string;
  title: string | null;
  artist: string | null;
  lineCount: number;
  hasWordTiming: boolean;
  hasTranslation: boolean;
}

export type BilingualMode =
  | 'original'
  | 'translation'
  | 'originalTop'
  | 'translationTop'
  | 'dual';

export type LyricAlignment = 'left' | 'center' | 'right';
export type LyricAnimationStyle = 'karaoke' | 'glow' | 'step';
export type DesktopLyricsOrientation = 'horizontal' | 'vertical';

export interface LyricDisplaySettings {
  bilingualMode: BilingualMode;
  showTranslation: boolean;
  preferredLang: string;
  originalFontSize: number;
  translationFontSize: number;
  originalFontFamily: string;
  translationFontFamily: string;
  originalColor: string;
  highlightColor: string;
  translationColor: string;
  originalOpacity: number;
  translationOpacity: number;
  lineSpacing: number;
  alignment: LyricAlignment;
  animationStyle: LyricAnimationStyle;
  animationSpeed: number;
  wordByWordEnabled: boolean;
}

export interface DesktopLyricsConfig {
  enabled: boolean;
  locked: boolean;
  clickThrough: boolean;
  x: number | null;
  y: number | null;
  width: number;
  height: number;
  fontFamily: string;
  fontSize: number;
  translationFontSize: number;
  textColor: string;
  highlightColor: string;
  translationColor: string;
  bgOpacity: number;
  shadowEnabled: boolean;
  strokeEnabled: boolean;
  strokeColor: string;
  alignment: LyricAlignment;
  lineSpacing: number;
  displayLines: 1 | 2 | 3;
  bilingualMode: BilingualMode;
  showSongInfo: boolean;
  showProgress: boolean;
  animationStyle: LyricAnimationStyle;
  animationSpeed: number;
  orientation: DesktopLyricsOrientation;
}

export type SourceType = 'local' | 'remote';

export type PlayMode = 'sequential' | 'listLoop' | 'singleLoop' | 'shuffle';

export interface PlayerState {
  playing: boolean;
  positionMs: number;
  durationMs: number;
  volume: number;
  muted: boolean;
  mode: PlayMode;
  currentSongId: number | null;
  currentSongTitle: string;
  currentSongArtist: string;
  queueLen: number;
  /** 当前播放源采样率（Hz）；0 表示未知 */
  sampleRate: number;
  /** 当前播放源位深；0 表示未知 */
  bitsPerSample: number;
}

/**
 * 秒 → m:ss。
 * 兼容历史数据：酷狗部分接口把时长按毫秒返回（如 189000），
 * 超过 10000 秒的一律按毫秒处理，避免显示成 "3150:00"。
 */
export function formatDuration(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds < 0) return '0:00';
  const total = seconds > 10000 ? Math.round(seconds / 1000) : Math.round(seconds);
  const m = Math.floor(total / 60);
  const s = total % 60;
  return `${m}:${s.toString().padStart(2, '0')}`;
}
