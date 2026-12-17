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

export interface LyricLine {
  timeMs: number;
  text: string;
}

export interface Lyrics {
  lines: LyricLine[];
  title: string | null;
  artist: string | null;
  offsetMs: number;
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
