import { invoke } from '@tauri-apps/api/core';

/** 后端 visual::palette::AlbumVisual */
export interface AlbumVisual {
  primary: string;
  secondary: string;
  accent: string;
  background: string;
  /** 预处理好的 64x64 模糊封面路径（前端直接拉伸，不做实时模糊） */
  blurred: string | null;
}

export const visualApi = {
  async getAlbumVisual(songId: number): Promise<AlbumVisual> {
    return invoke('get_album_visual', { songId });
  },
};
