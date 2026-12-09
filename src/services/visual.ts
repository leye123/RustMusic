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

  /**
   * 当前播放歌曲的波形峰值（0..=1，200 个点）。
   * 只对正在播放的歌曲返回数据；其它情况返回空数组，前端退回普通进度条。
   */
  async getWaveform(songId: number): Promise<number[]> {
    return invoke('get_waveform', { songId });
  },

  /** 当前输出电平（RMS，0..≈1）。暂停时为 0。 */
  async getAudioLevel(): Promise<number> {
    return invoke('get_audio_level');
  },
};
