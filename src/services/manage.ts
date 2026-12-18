import { invoke } from '@tauri-apps/api/core';
import type { Song, SourceType } from '../types/music';

export interface Playlist {
  id: number;
  name: string;
  description: string;
  sourceType: string;
  providerId: string | null;
  remoteId: string | null;
  createdAt: number;
  songCount: number;
}

export interface RemoteFavoriteResult {
  added: number;
  skipped: number;
  missing: number;
  songIds: number[];
}

export const manageApi = {
  async listPlaylists(): Promise<Playlist[]> {
    return invoke('list_playlists');
  },
  async createPlaylist(name: string): Promise<number> {
    return invoke('create_playlist', { name });
  },
  async renamePlaylist(id: number, name: string): Promise<void> {
    return invoke('rename_playlist', { id, name });
  },
  async deletePlaylist(id: number): Promise<void> {
    return invoke('delete_playlist', { id });
  },
  async playlistSongs(id: number): Promise<Song[]> {
    return invoke('playlist_songs', { playlistId: id });
  },
  async addToPlaylist(playlistId: number, songIds: number[]): Promise<number> {
    return invoke('add_to_playlist', { playlistId, songIds });
  },
  async removeFromPlaylist(playlistId: number, songIds: number[]): Promise<number> {
    return invoke('remove_from_playlist', { playlistId, songIds });
  },
  async moveInPlaylist(playlistId: number, songId: number, newPosition: number): Promise<void> {
    return invoke('move_in_playlist', { playlistId, songId, newPosition });
  },
  async getFavorites(source?: SourceType): Promise<Song[]> {
    return invoke('get_favorites', { source: source ?? null });
  },
  /** 把云端歌曲保存到本地收藏（幂等，重复收藏会被跳过） */
  async favoriteRemoteSongs(remoteIds: string[], providerId = 'kugou'): Promise<RemoteFavoriteResult> {
    return invoke('favorite_remote_songs', { remoteIds, providerId });
  },
  /** 取消某首云端歌曲的本地收藏（不影响酷狗云端「我喜欢」） */
  async unfavoriteRemoteSong(remoteId: string, providerId = 'kugou'): Promise<boolean> {
    return invoke('unfavorite_remote_song', { remoteId, providerId });
  },
  /** 已保存到本地收藏的云端歌曲 remote_id 列表 */
  async favoriteRemoteIds(providerId = 'kugou'): Promise<string[]> {
    return invoke('favorite_remote_ids', { providerId });
  },
  async addFavoritesBatch(songIds: number[]): Promise<{ added: number; skipped: number }> {
    return invoke('add_favorites_batch', { songIds });
  },
  /** 统一收藏入口：自动区分本地/多平台云端歌曲，返回新增与重复跳过数量 */
  async favoriteSongs(songs: Song[]): Promise<{ added: number; skipped: number; missing: number }> {
    const localIds: number[] = [];
    const remoteByProvider = new Map<string, string[]>();
    for (const s of songs) {
      if (s.sourceType === 'remote' && s.remoteId) {
        const pid = s.providerId || 'kugou';
        const bucket = remoteByProvider.get(pid) ?? [];
        bucket.push(s.remoteId);
        remoteByProvider.set(pid, bucket);
      } else if (s.id > 0) {
        localIds.push(s.id);
      }
    }
    let added = 0;
    let skipped = 0;
    let missing = 0;
    if (localIds.length > 0) {
      const r = await manageApi.addFavoritesBatch(localIds);
      added += r.added;
      skipped += r.skipped;
    }
    for (const [pid, ids] of remoteByProvider) {
      const r = await manageApi.favoriteRemoteSongs(ids, pid);
      added += r.added;
      skipped += r.skipped;
      missing += r.missing;
    }
    return { added, skipped, missing };
  },
  /** 把云端歌曲加入本地歌单（物化成歌曲行但不写入收藏） */
  async addRemoteToPlaylist(playlistId: number, remoteIds: string[], providerId = 'kugou'): Promise<number> {
    return invoke('add_remote_to_playlist', { playlistId, remoteIds, providerId });
  },
  async addFavorite(songId: number, source: SourceType): Promise<void> {
    return invoke('add_favorite', { songId, source });
  },
  /** 取消本地收藏，返回实际删除的条数（0 表示本来就没收藏） */
  async removeFavorite(songId: number): Promise<number> {
    return invoke('remove_favorite', { songId });
  },
  async isFavorite(songId: number): Promise<boolean> {
    return invoke('is_favorite', { songId });
  },
  async recentlyPlayed(limit: number): Promise<Song[]> {
    return invoke('get_recently_played', { limit });
  },
  async recentlyAdded(limit: number): Promise<Song[]> {
    return invoke('get_recently_added', { limit });
  },
};
