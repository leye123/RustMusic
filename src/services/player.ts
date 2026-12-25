import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type { PlayerState, PlayMode, Song } from '../types/music';
import type { RemoteTrack } from './provider';

export type CloudShuffleScope = 'all' | 'favorites';
export type CloudShuffleStrategy = 'balanced' | 'uniform';
export type QueuePlayMode = 'replaceAndPlay' | 'appendToQueue';

export interface ProviderPoolStats {
  providerId: string;
  displayName: string;
  loggedIn: boolean;
  isVip: boolean;
  totalTracks: number;
  playableFreeTracks: number;
  favoriteTracks: number;
  favoriteFreeTracks: number;
}

export interface CloudShuffleRequest {
  count: number;
  providers: string[];
  scope?: CloudShuffleScope;
  strategy?: CloudShuffleStrategy;
  excludeVip?: boolean;
  dedupeByTitle?: boolean;
}

export interface CloudShufflePreview {
  tracks: RemoteTrack[];
  providerCounts: Record<string, number>;
  poolTotal: number;
}

export interface RemoteTrackRef {
  providerId: string;
  remoteId: string;
}

export interface SaveToPlaylistOption {
  playlistId?: number | null;
  newName?: string | null;
}

export interface MiniModeState {
  /** 是否处于灵动岛模式（主窗口隐藏，仅保留顶部灵动岛） */
  island: boolean;
  /** 灵动岛当前是否展开为完整卡片（非灵动岛模式恒为 true） */
  expanded: boolean;
}

export interface CloudShufflePlayResult {
  playerState: PlayerState;
  queuedCount: number;
  providerCounts: Record<string, number>;
  savedPlaylistId: number | null;
  savedPlaylistName: string | null;
  savedCount: number;
}

export const playerApi = {
  async getState(): Promise<PlayerState> {
    return invoke('get_player_state');
  },

  /** 当前播放歌曲的完整信息（收藏 / 加入歌单需要来源与远端标识） */
  async getCurrentSong(): Promise<Song | null> {
    return invoke('get_current_song');
  },

  /** 切入灵动岛迷你播放器模式（隐藏主窗口，仅保留顶部灵动岛胶囊） */
  async enterMiniIsland(): Promise<MiniModeState> {
    return invoke('mini_enter_island');
  },

  /** 退出灵动岛模式（showMain=true 时恢复主窗口） */
  async exitMiniIsland(showMain = true): Promise<void> {
    return invoke('mini_exit_island', { showMain });
  },

  /** 展开或收起灵动岛卡片 */
  async setMiniExpanded(expanded: boolean): Promise<MiniModeState> {
    return invoke('mini_set_expanded', { expanded });
  },

  /** 查询当前迷你播放器模式 */
  async getMiniMode(): Promise<MiniModeState> {
    return invoke('mini_get_mode');
  },

  /** 监听灵动岛模式 / 展开态变更 */
  onMiniMode(callback: (mode: MiniModeState) => void): Promise<() => void> {
    return listen<MiniModeState>('mini-mode', (event) => callback(event.payload));
  },

  /** 迷你播放器：拖动进度条时告诉后端"正在交互"，避免被自动隐藏 */
  async setMiniInteracting(interacting: boolean): Promise<void> {
    return invoke('mini_set_interacting', { interacting });
  },

  /** 迷你播放器：固定/取消固定在桌面（固定后不自动隐藏） */
  async setMiniPinned(pinned: boolean): Promise<boolean> {
    return invoke('mini_set_pinned', { pinned });
  },

  /** 迷你播放器：主动隐藏 */
  async hideMini(): Promise<void> {
    return invoke('mini_hide');
  },

  async playAll(): Promise<PlayerState> {
    return invoke('play_all');
  },

  async playSong(songId: number): Promise<PlayerState> {
    return invoke('play_song', { songId });
  },

  /** 播放云端歌曲：后端按平台解析直链并缓存为本地文件后开始播放 */
  async playRemote(remoteId: string, providerId?: string | null): Promise<PlayerState> {
    return invoke('play_remote_song', { remoteId, providerId: providerId ?? null });
  },

  /** 播放整个本地歌单（可指定从哪首开始） */
  async playPlaylist(playlistId: number, startSongId?: number): Promise<PlayerState> {
    return invoke('play_playlist', { playlistId, startSongId: startSongId ?? null });
  },

  /** 批量播放本地歌曲（按传入顺序） */
  async playLocalIds(songIds: number[]): Promise<PlayerState> {
    return invoke('play_local_ids', { songIds });
  },

  /** 播放一批云端歌曲：整队列入队，逐首解析缓存（遇到 VIP 歌曲自动顺延跳过） */
  async playRemoteIds(
    remoteIds: string[],
    startRemoteId?: string,
    providerId?: string | null,
  ): Promise<PlayerState> {
    return invoke('play_remote_ids', {
      remoteIds,
      startRemoteId: startRemoteId ?? null,
      providerId: providerId ?? null,
    });
  },

  /** 播放队列中的第 index 首 */
  async playIndex(index: number): Promise<PlayerState> {
    return invoke('play_index', { index });
  },

  /** 当前播放队列 */
  async getQueue(): Promise<Song[]> {
    return invoke('get_queue');
  },

  /** 队列编辑：追加本地/云端歌曲 */
  async queueAddLocal(songIds: number[]): Promise<PlayerState> {
    return invoke('queue_add_local', { songIds });
  },
  async queueAddRemote(remoteIds: string[], providerId?: string | null): Promise<PlayerState> {
    return invoke('queue_add_remote', { remoteIds, providerId: providerId ?? null });
  },
  async queueRemove(index: number): Promise<PlayerState> {
    return invoke('queue_remove', { index });
  },
  async queueMove(from: number, to: number): Promise<PlayerState> {
    return invoke('queue_move', { from, to });
  },
  async queueClear(): Promise<PlayerState> {
    return invoke('queue_clear');
  },

  async play(): Promise<PlayerState> {
    return invoke('play');
  },

  async pause(): Promise<PlayerState> {
    return invoke('pause');
  },

  async stop(): Promise<PlayerState> {
    return invoke('stop');
  },

  async next(): Promise<PlayerState> {
    return invoke('next');
  },

  async previous(): Promise<PlayerState> {
    return invoke('previous');
  },

  async seek(seconds: number): Promise<PlayerState> {
    return invoke('seek', { seconds });
  },

  async setVolume(volume: number): Promise<PlayerState> {
    return invoke('set_volume', { volume });
  },

  async setMuted(muted: boolean): Promise<PlayerState> {
    return invoke('set_muted', { muted });
  },

  async setMode(mode: PlayMode): Promise<PlayerState> {
    return invoke('set_play_mode', { mode });
  },

  async recentlyPlayed(limit: number): Promise<Song[]> {
    return invoke('get_recently_played', { limit });
  },

  async clearRecentPlays(): Promise<void> {
    return invoke('clear_recent_plays');
  },

  /** 获取各云平台已同步可随机抽选曲库统计 */
  async getCloudShuffleSummary(): Promise<ProviderPoolStats[]> {
    return invoke('get_cloud_shuffle_summary');
  },

  /** 按条件跨平台随机抽选一批云歌曲（用于实时预览与换一批） */
  async previewCloudShuffle(request: CloudShuffleRequest): Promise<CloudShufflePreview> {
    return invoke('preview_cloud_shuffle', { request });
  },

  /** 批量播放跨平台云歌曲，并可选保存到新建或已有本地歌单 */
  async playCloudTracksBatch(
    items: RemoteTrackRef[],
    mode: QueuePlayMode = 'replaceAndPlay',
    saveToPlaylist?: SaveToPlaylistOption | null,
  ): Promise<CloudShufflePlayResult> {
    return invoke('play_cloud_tracks_batch', {
      items,
      mode,
      saveToPlaylist: saveToPlaylist ?? null,
    });
  },

  onState(callback: (state: PlayerState) => void): Promise<() => void> {
    return listen<PlayerState>('player-state', (event) => callback(event.payload));
  },
};
