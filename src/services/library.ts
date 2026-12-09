import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type {
  MusicDirectory,
  ScanProgress,
  ScanResult,
  SongPage,
  Song,
} from '../types/music';

export const libraryApi = {
  async listDirectories(): Promise<MusicDirectory[]> {
    return invoke('list_music_directories');
  },

  async addDirectory(path: string): Promise<void> {
    return invoke('add_music_directory', { path });
  },

  async removeDirectory(path: string): Promise<void> {
    return invoke('remove_music_directory', { path });
  },

  async scan(): Promise<ScanResult> {
    return invoke('scan_music');
  },

  async cancelScan(): Promise<void> {
    return invoke('cancel_scan');
  },

  async querySongs(query: string | null, limit: number, offset: number): Promise<SongPage> {
    return invoke('query_songs', { query, limit, offset });
  },

  async recentlyAdded(limit: number): Promise<Song[]> {
    return invoke('recently_added', { limit });
  },

  async songCount(): Promise<number> {
    return invoke('song_count');
  },

  onScanProgress(callback: (progress: ScanProgress) => void): Promise<() => void> {
    return listen<ScanProgress>('scan-progress', (event) => callback(event.payload));
  },
};
