import { invoke } from '@tauri-apps/api/core';
import type { Lyrics, Song } from '../types/music';

export interface ExportSongTarget {
  songId?: number | null;
  providerId?: string | null;
  remoteId?: string | null;
}

export interface ExportFileResult {
  path: string;
  dir: string;
  fileName: string;
  format: string;
  bytes: number;
}

export interface ExportBundleResult {
  dir: string;
  audio: ExportFileResult | null;
  lyrics: ExportFileResult | null;
  audioError: string | null;
  lyricsError: string | null;
}

export function exportTargetFromSong(song: Song): ExportSongTarget {
  if (song.sourceType === 'remote' && song.remoteId) {
    return {
      songId: song.id,
      providerId: song.providerId ?? 'kugou',
      remoteId: song.remoteId,
    };
  }
  return { songId: song.id };
}

export const mediaApi = {
  async getCurrentLyrics(): Promise<Lyrics> {
    return invoke('get_current_lyrics');
  },
  async getLyrics(songId: number): Promise<Lyrics> {
    return invoke('get_lyrics', { songId });
  },
  /** 当前播放歌曲的封面（本地提取 / 云端下载缓存，统一返回本地路径） */
  async getCurrentCover(): Promise<string | null> {
    return invoke('get_current_cover');
  },
  async getCover(songId: number): Promise<string | null> {
    return invoke('get_cover', { songId });
  },
  /**
   * 云端封面本地路径。
   * 默认只读磁盘；`prefetch=true` 时对缺失的封面做一次有界下载（最多 4 并发）。
   */
  async remoteCoverPaths(
    remoteIds: string[],
    prefetch = false,
    providerId?: string | null,
  ): Promise<Record<string, string>> {
    return invoke('remote_cover_paths', {
      remoteIds,
      prefetch,
      providerId: providerId ?? null,
    });
  },
  /** 歌词时间轴偏移（毫秒）：用户手动微调，按歌曲持久化 */
  async getLyricOffset(songId: number): Promise<number> {
    return invoke('get_lyric_offset', { songId });
  },
  /** 保存歌词偏移，返回限幅后的实际值 */
  async setLyricOffset(songId: number, offsetMs: number): Promise<number> {
    return invoke('set_lyric_offset', { songId, offsetMs });
  },
  /** 把云端封面预下载到本地缓存，返回新缓存数量 */
  async prefetchRemoteCovers(limit = 120, providerId?: string | null): Promise<number> {
    return invoke('prefetch_remote_covers', { limit, providerId: providerId ?? null });
  },
  /** 一键导出单曲歌词（.lrc）到「下载/RustMusic」目录 */
  async exportLyrics(target?: ExportSongTarget | null): Promise<ExportFileResult> {
    return invoke('export_song_lyrics', { target: target ?? null });
  },
  /** 一键导出单曲 MP3（或原音频格式）到「下载/RustMusic」目录 */
  async exportAudio(
    target?: ExportSongTarget | null,
    preferMp3 = true,
  ): Promise<ExportFileResult> {
    return invoke('export_song_audio', { target: target ?? null, preferMp3 });
  },
  /** 一键同时导出单曲 MP3 与同名 .lrc 歌词 */
  async exportBundle(
    target?: ExportSongTarget | null,
    preferMp3 = true,
  ): Promise<ExportBundleResult> {
    return invoke('export_song_bundle', { target: target ?? null, preferMp3 });
  },
  /** 在系统文件管理器中高亮定位刚导出的文件（可选同时高亮多个同目录文件） */
  async revealInExplorer(path: string, extraPaths?: string[]): Promise<void> {
    return invoke('reveal_file_in_explorer', {
      path,
      extraPaths: extraPaths && extraPaths.length > 0 ? extraPaths : null,
    });
  },
};
