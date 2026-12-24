import {
  mediaApi,
  exportTargetFromSong,
  type ExportSongTarget,
} from './media';
import { noticeStore } from '../stores/notice.svelte';
import type { Lyrics, Song } from '../types/music';

function formatBytes(bytes: number): string {
  if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  if (bytes >= 1024) return `${Math.max(1, Math.round(bytes / 1024))} KB`;
  return `${bytes} B`;
}

function openAction(path: string, extraPaths?: string[]) {
  return {
    label: '打开位置',
    run: () => {
      mediaApi
        .revealInExplorer(path, extraPaths)
        .catch((e) => noticeStore.show(String(e), 4500));
    },
  };
}

export async function exportLyricsWithNotice(
  target?: ExportSongTarget | null,
  label?: string,
): Promise<boolean> {
  noticeStore.show(`正在导出${label ? `「${label}」` : ''}歌词…`, 15000);
  try {
    const res = await mediaApi.exportLyrics(target);
    noticeStore.show(
      `已导出歌词「${res.fileName}」（下载/RustMusic）`,
      6500,
      openAction(res.path),
    );
    return true;
  } catch (e) {
    noticeStore.show(`导出歌词失败：${String(e)}`, 5500);
    return false;
  }
}

export async function exportAudioWithNotice(
  target?: ExportSongTarget | null,
  label?: string,
  preferMp3 = true,
): Promise<boolean> {
  noticeStore.show(`正在导出${label ? `「${label}」` : ''} MP3…`, 30000);
  try {
    const res = await mediaApi.exportAudio(target, preferMp3);
    noticeStore.show(
      `已导出 ${res.format.toUpperCase()}「${res.fileName}」（${formatBytes(res.bytes)}）`,
      6500,
      openAction(res.path),
    );
    return true;
  } catch (e) {
    noticeStore.show(`导出音频失败：${String(e)}`, 6000);
    return false;
  }
}

export async function exportBundleWithNotice(
  target?: ExportSongTarget | null,
  label?: string,
  preferMp3 = true,
): Promise<boolean> {
  noticeStore.show(`正在一键导出${label ? `「${label}」` : ''} MP3 与歌词…`, 30000);
  try {
    const res = await mediaApi.exportBundle(target, preferMp3);
    if (res.audio && res.lyrics) {
      noticeStore.show(
        `已一键导出「${res.audio.fileName}」与同名 .lrc 歌词（${formatBytes(res.audio.bytes)}）`,
        7000,
        openAction(res.audio.path, [res.lyrics.path]),
      );
      return true;
    }
    if (res.audio) {
      noticeStore.show(
        `已导出「${res.audio.fileName}」（${res.lyricsError ?? '暂无可用歌词'}）`,
        7000,
        openAction(res.audio.path),
      );
      return true;
    }
    if (res.lyrics) {
      noticeStore.show(
        `已导出歌词「${res.lyrics.fileName}」（音频未导出：${res.audioError ?? '不可用'}）`,
        7000,
        openAction(res.lyrics.path),
      );
      return true;
    }
    noticeStore.show('未能导出音频或歌词', 5000);
    return false;
  } catch (e) {
    noticeStore.show(`导出失败：${String(e)}`, 6000);
    return false;
  }
}

export function exportSongByKind(song: Song, kind: 'audio' | 'lyrics' | 'bundle') {
  const target = exportTargetFromSong(song);
  if (kind === 'audio') return exportAudioWithNotice(target, song.title, true);
  if (kind === 'lyrics') return exportLyricsWithNotice(target, song.title);
  return exportBundleWithNotice(target, song.title, true);
}

export async function copyPlainLyricsWithNotice(lyrics: Lyrics | null): Promise<boolean> {
  const lines = lyrics?.lines.map((l) => l.text.trim()).filter(Boolean) ?? [];
  if (lines.length === 0) {
    noticeStore.show('当前歌曲暂无可复制的歌词', 3500);
    return false;
  }
  const text = lines.join('\n');
  try {
    await navigator.clipboard.writeText(text);
    noticeStore.show(`已复制纯文本歌词（共 ${lines.length} 行）`, 3500);
    return true;
  } catch {
    try {
      const ta = document.createElement('textarea');
      ta.value = text;
      ta.style.position = 'fixed';
      ta.style.opacity = '0';
      document.body.appendChild(ta);
      ta.select();
      document.execCommand('copy');
      document.body.removeChild(ta);
      noticeStore.show(`已复制纯文本歌词（共 ${lines.length} 行）`, 3500);
      return true;
    } catch (e) {
      noticeStore.show(`复制歌词失败：${String(e)}`, 4000);
      return false;
    }
  }
}
