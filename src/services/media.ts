import { invoke } from '@tauri-apps/api/core';
import type { Lyrics } from '../types/music';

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
};
