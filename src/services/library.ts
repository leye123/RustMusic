import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type {
  AlbumSummary,
  ArtistSummary,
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

  async listAlbums(limit = 500, offset = 0): Promise<AlbumSummary[]> {
    return invoke('list_albums', { limit, offset });
  },

  async listArtists(limit = 500, offset = 0): Promise<ArtistSummary[]> {
    return invoke('list_artists', { limit, offset });
  },

  async songsInAlbum(album: string, artist: string): Promise<Song[]> {
    return invoke('songs_in_album', { album, artist });
  },

  async songsByArtist(artist: string): Promise<Song[]> {
    return invoke('songs_by_artist', { artist });
  },

  async songCount(): Promise<number> {
    return invoke('song_count');
  },

  /** 目录监听触发的自动扫描完成后回调（用于刷新列表） */
  onChange(callback: () => void): Promise<() => void> {
    return listen('library-changed', () => callback());
  },

  onScanProgress(callback: (progress: ScanProgress) => void): Promise<() => void> {
    return listen<ScanProgress>('scan-progress', (event) => callback(event.payload));
  },
};
