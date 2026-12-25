/**
 * 歌词时间轴同步、60fps 插值与双语展示编排引擎（纯函数，无 UI/DOM 依赖）。
 *
 * 与 Rust 后端 `src-tauri/src/lyrics/sync.rs` 保持完全一致的偏移与二分语义，
 * 以播放器权威 `positionMs` 为唯一时间锚点，绝不自建独立漂移计时器。
 */
import type {
  BilingualMode,
  LyricFormat,
  LyricLine,
  LyricSource,
  LyricWord,
  Lyrics,
} from '../types/music';

export interface LyricSyncState {
  effectiveTimeMs: number;
  prevLineIndex: number;
  lineIndex: number;
  nextLineIndex: number;
  /** 当前行整体进度 0..1 */
  lineProgress: number;
  /** 当前逐字索引；无逐字时间轴时为 -1 */
  wordIndex: number;
  /** 当前字词播放进度 0..1 */
  wordProgress: number;
  /** 当前是否处于两行间的间奏空档 */
  inGap: boolean;
}

export const EMPTY_SYNC: LyricSyncState = {
  effectiveTimeMs: 0,
  prevLineIndex: -1,
  lineIndex: -1,
  nextLineIndex: -1,
  lineProgress: 0,
  wordIndex: -1,
  wordProgress: 0,
  inGap: false,
};

/**
 * 基于播放器权威位置锚点做有界插值（仅在播放中推进，暂停立即冻结，拖动立即跳变）。
 * `maxLeadMs` 防止后端音频缓冲卡顿时歌词越跑越远。
 */
export function interpolatePlaybackMs(
  anchorPosMs: number,
  elapsedWallMs: number,
  playing: boolean,
  durationMs: number,
  playbackRate = 1,
  maxLeadMs = 340,
): number {
  if (!playing || !Number.isFinite(elapsedWallMs) || elapsedWallMs <= 0) {
    return Math.max(0, anchorPosMs);
  }
  const rate =
    Number.isFinite(playbackRate) && playbackRate > 0
      ? Math.min(4, Math.max(0.25, playbackRate))
      : 1;
  const lead = Math.min(maxLeadMs, Math.max(0, elapsedWallMs * rate));
  const next = anchorPosMs + lead;
  return durationMs > 0 ? Math.min(durationMs, next) : next;
}

/** 计算给定播放器时间与用户单曲偏移下的行级 + 逐字级同步状态 */
export function evaluateLyricSync(
  lyrics: Lyrics | null,
  positionMs: number,
  userOffsetMs: number,
): LyricSyncState {
  if (!lyrics || lyrics.lines.length === 0) return EMPTY_SYNC;
  const effective = Math.max(0, positionMs + (lyrics.offsetMs ?? 0) - userOffsetMs);
  const lines = lyrics.lines;

  // 二分查找最后一个 timeMs <= effective 的行
  let lo = 0;
  let hi = lines.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (lines[mid].timeMs <= effective) {
      lo = mid + 1;
    } else {
      hi = mid;
    }
  }

  const lineIndex = lo === 0 ? -1 : lo - 1;
  const prevLineIndex = lineIndex > 0 ? lineIndex - 1 : -1;
  const nextLineIndex =
    lineIndex < 0 ? 0 : lineIndex + 1 < lines.length ? lineIndex + 1 : -1;

  if (lineIndex < 0) {
    return {
      effectiveTimeMs: effective,
      prevLineIndex: -1,
      lineIndex: -1,
      nextLineIndex,
      lineProgress: 0,
      wordIndex: -1,
      wordProgress: 0,
      inGap: true,
    };
  }

  const line = lines[lineIndex];
  const inferredEnd =
    line.endMs ?? (nextLineIndex >= 0 ? lines[nextLineIndex].timeMs : null);
  const inGap =
    inferredEnd !== null && inferredEnd > line.timeMs && effective > inferredEnd;

  let lineProgress = 1;
  if (inferredEnd !== null && inferredEnd > line.timeMs) {
    lineProgress = Math.min(
      1,
      Math.max(0, (effective - line.timeMs) / (inferredEnd - line.timeMs)),
    );
  }

  let wordIndex = -1;
  let wordProgress = 0;
  const words = line.words;
  if (line.isWordTimed && words && words.length > 0) {
    for (let i = 0; i < words.length; i++) {
      if (effective >= words[i].startMs) {
        wordIndex = i;
      } else {
        break;
      }
    }
    if (wordIndex >= 0) {
      wordProgress = computeWordProgress(words[wordIndex], effective);
    }
  }

  return {
    effectiveTimeMs: effective,
    prevLineIndex,
    lineIndex,
    nextLineIndex,
    lineProgress,
    wordIndex,
    wordProgress,
    inGap,
  };
}

/** 计算单个字词在 `effectiveTimeMs` 时刻的填充比例 0..1 */
export function computeWordProgress(word: LyricWord, effectiveTimeMs: number): number {
  if (effectiveTimeMs <= word.startMs) return 0;
  const dur = word.durationMs > 0 ? word.durationMs : Math.max(0, word.endMs - word.startMs);
  if (dur <= 0 || effectiveTimeMs >= word.endMs) return 1;
  return Math.min(1, Math.max(0, (effectiveTimeMs - word.startMs) / dur));
}

/** 从歌词行按偏好语言提取译文文本 */
export function pickTranslationText(
  line: LyricLine | null | undefined,
  preferredLang = 'zh',
): string | null {
  if (!line) return null;
  const map = line.translations;
  if (map && preferredLang) {
    const exact = map[preferredLang];
    if (exact && exact.trim()) return exact.trim();
    const low = preferredLang.toLowerCase();
    for (const [k, v] of Object.entries(map)) {
      if (k.toLowerCase().startsWith(low) && v.trim()) return v.trim();
    }
  }
  if (line.translation && line.translation.trim()) return line.translation.trim();
  if (map) {
    for (const v of Object.values(map)) {
      if (v && v.trim()) return v.trim();
    }
  }
  return null;
}

export interface BilingualRenderPlan {
  showOriginal: boolean;
  showTranslation: boolean;
  translationFirst: boolean;
  dualColumns: boolean;
  translationText: string | null;
}

/** 根据双语显示模式与开关决定单行的原文/译文排版结构 */
export function buildBilingualPlan(
  line: LyricLine,
  mode: BilingualMode,
  showTranslation: boolean,
  preferredLang = 'zh',
): BilingualRenderPlan {
  const tr = pickTranslationText(line, preferredLang);
  const hasTr = showTranslation && Boolean(tr);

  if (!hasTr || mode === 'original') {
    return {
      showOriginal: true,
      showTranslation: false,
      translationFirst: false,
      dualColumns: false,
      translationText: null,
    };
  }
  if (mode === 'translation') {
    return {
      showOriginal: false,
      showTranslation: true,
      translationFirst: true,
      dualColumns: false,
      translationText: tr,
    };
  }
  if (mode === 'translationTop') {
    return {
      showOriginal: true,
      showTranslation: true,
      translationFirst: true,
      dualColumns: false,
      translationText: tr,
    };
  }
  if (mode === 'dual') {
    return {
      showOriginal: true,
      showTranslation: true,
      translationFirst: false,
      dualColumns: true,
      translationText: tr,
    };
  }
  return {
    showOriginal: true,
    showTranslation: true,
    translationFirst: false,
    dualColumns: false,
    translationText: tr,
  };
}

export function formatLyricFormatLabel(fmt?: LyricFormat | null): string {
  if (!fmt) return 'LRC';
  if (typeof fmt === 'object' && 'unknown' in fmt) return fmt.unknown.toUpperCase();
  switch (fmt) {
    case 'enhancedLrc':
      return 'Enhanced LRC';
    case 'ttml':
      return 'TTML';
    case 'yrc':
      return 'YRC';
    case 'krc':
      return 'KRC';
    case 'plainText':
      return '纯文本';
    default:
      return 'LRC';
  }
}

export function formatLyricSourceLabel(src?: LyricSource | null): string {
  switch (src) {
    case 'localFile':
      return '本地文件';
    case 'embeddedTag':
      return '音频内嵌';
    case 'remoteKugou':
      return '酷狗云端';
    case 'remoteNetease':
      return '网易云端';
    case 'userImported':
      return '手动导入';
    case 'userEdited':
      return '手动编辑';
    default:
      return '自动匹配';
  }
}

export const BILINGUAL_MODE_OPTIONS: { id: BilingualMode; label: string; short: string }[] = [
  { id: 'original', label: '仅显示原文', short: '原文' },
  { id: 'translation', label: '仅显示翻译', short: '仅译' },
  { id: 'originalTop', label: '原文在上 · 翻译在下', short: '原/译' },
  { id: 'translationTop', label: '翻译在上 · 原文在下', short: '译/原' },
  { id: 'dual', label: '双语独立样式并显', short: '双语' },
];
