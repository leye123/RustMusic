import { invoke } from '@tauri-apps/api/core';
import type { CapabilityInfo } from '../types/provider';
import type { FeeType } from '../types/music';

export interface ProviderSummary {
  providerId: string;
  providerName: string;
  capabilities: CapabilityInfo[];
}

export type AuthorizationStatus = 'disconnected' | 'pending' | 'connected' | 'expired';

export interface SyncReport {
  providerId: string;
  startedAt: number;
  finishedAt: number | null;
  status: string;
  added: number;
  updated: number;
  removed: number;
  error: string | null;
}

export interface RemoteTrack {
  id: number;
  providerId: string;
  remoteId: string;
  title: string;
  artist: string;
  album: string;
  duration: number;
  coverUrl: string | null;
  externalUrl: string | null;
  feeType?: FeeType | null;
  addedAt: number | null;
  syncedAt: number;
}

export interface RemotePlaylist {
  id: number;
  providerId: string;
  remoteId: string;
  name: string;
  description: string;
  coverUrl: string | null;
  trackCount: number;
  syncedAt: number;
}

export const providerApi = {
  async listProviders(): Promise<ProviderSummary[]> {
    return invoke('list_providers');
  },
  async getStatus(providerId: string): Promise<AuthorizationStatus> {
    return invoke('get_provider_status', { providerId });
  },
  async login(providerId: string): Promise<void> {
    return invoke('provider_login', { providerId });
  },
  async logout(providerId: string): Promise<void> {
    return invoke('provider_logout', { providerId });
  },
  async sync(providerId: string): Promise<void> {
    return invoke('provider_sync', { providerId });
  },
  /** 同步酷狗云数据（我喜欢 + 云歌单），返回真实同步报告 */
  async syncKugou(): Promise<SyncReport> {
    return invoke('sync_kugou');
  },
  /** 同步网易云云数据（我喜欢的音乐 + 全部歌单），返回真实同步报告 */
  async syncNetease(): Promise<SyncReport> {
    return invoke('sync_netease');
  },
  async remoteFavorites(providerId: string): Promise<RemoteTrack[]> {
    return invoke('get_remote_favorites', { providerId });
  },
  async remotePlaylists(providerId: string): Promise<RemotePlaylist[]> {
    return invoke('get_remote_playlists', { providerId });
  },
  /** 补齐云端歌曲缺失的封面（按歌名+歌手搜索），返回补齐数量 */
  async backfillCovers(limit = 50): Promise<number> {
    return invoke('backfill_remote_covers', { limit });
  },
  /** 搜索酷狗歌曲（结果会写入远程表，可直接播放/入队） */
  async searchSongs(keyword: string, limit = 30): Promise<RemoteTrack[]> {
    return invoke('search_kugou_songs', { keyword, limit });
  },
  /** 搜索网易云歌曲（结果会写入远程表，可直接播放/入队） */
  async searchNeteaseSongs(keyword: string, limit = 30): Promise<RemoteTrack[]> {
    return invoke('search_netease_songs', { keyword, limit });
  },
  /** 某个云歌单内的歌曲（按云端顺序） */
  async remotePlaylistTracks(providerId: string, playlistRemoteId: string): Promise<RemoteTrack[]> {
    return invoke('get_remote_playlist_tracks', { providerId, playlistRemoteId });
  },
  async remoteTracks(providerId: string): Promise<RemoteTrack[]> {
    return invoke('get_remote_tracks', { providerId });
  },
  async syncHistory(providerId: string): Promise<SyncReport[]> {
    return invoke('get_sync_history', { providerId });
  },
};
