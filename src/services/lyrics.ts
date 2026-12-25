import { invoke } from '@tauri-apps/api/core';
import type {
  AudioTagSummary,
  DesktopLyricsConfig,
  LocalLyricCandidate,
  LyricDisplaySettings,
  Lyrics,
} from '../types/music';

export interface ManualTranslationEdit {
  lineIndex: number;
  timeMs: number;
  text: string;
}

export const lyricsApi = {
  /** 导入并绑定指定歌曲的主歌词（支持路径或上传文件内容） */
  async importSongLyrics(params: {
    songId: number;
    filePath?: string | null;
    fileName?: string | null;
    content?: string | null;
  }): Promise<Lyrics> {
    return invoke('import_song_lyrics', {
      songId: params.songId,
      filePath: params.filePath ?? null,
      fileName: params.fileName ?? null,
      content: params.content ?? null,
    });
  },

  /** 导入并关联翻译歌词文件 */
  async importSongTranslation(params: {
    songId: number;
    lang?: string;
    filePath?: string | null;
    fileName?: string | null;
    content?: string | null;
  }): Promise<Lyrics> {
    return invoke('import_song_translation', {
      songId: params.songId,
      lang: params.lang ?? 'zh',
      filePath: params.filePath ?? null,
      fileName: params.fileName ?? null,
      content: params.content ?? null,
    });
  },

  /** 保存用户手动编辑的逐行译文 */
  async saveSongTranslations(
    songId: number,
    edits: ManualTranslationEdit[],
    lang = 'zh',
  ): Promise<Lyrics> {
    return invoke('save_song_translations', { songId, lang, edits });
  },

  /** 解除自定义歌词/翻译绑定并回退默认自动源 */
  async clearSongLyricBinding(
    songId: number,
    opts?: { clearLyric?: boolean; clearTranslation?: boolean; clearManual?: boolean },
  ): Promise<Lyrics> {
    return invoke('clear_song_lyric_binding', {
      songId,
      clearLyric: opts?.clearLyric ?? true,
      clearTranslation: opts?.clearTranslation ?? false,
      clearManual: opts?.clearManual ?? false,
    });
  },

  /** 主动从平台（酷狗 KRC / 网易云 YRC+双语）拉取逐字与双语歌词并保存到本地 */
  async fetchPlatformLyrics(songId: number, saveNextToAudio = false): Promise<Lyrics> {
    return invoke('fetch_platform_lyrics', { songId, saveNextToAudio });
  },

  /** 只读解析本地音频标签与内嵌歌词摘要 */
  async readSongAudioTags(songId: number): Promise<AudioTagSummary | null> {
    return invoke('read_song_audio_tags', { songId });
  },

  /** 检索本地音乐目录与导入目录中的歌词文件 */
  async searchLocalLyrics(query: string, limit = 40): Promise<LocalLyricCandidate[]> {
    return invoke('search_local_lyrics', { query, limit });
  },

  async getDisplaySettings(): Promise<LyricDisplaySettings> {
    return invoke('get_lyric_display_settings');
  },

  async setDisplaySettings(settings: LyricDisplaySettings): Promise<LyricDisplaySettings> {
    return invoke('set_lyric_display_settings', { settings });
  },

  async getDesktopConfig(): Promise<DesktopLyricsConfig> {
    return invoke('get_desktop_lyrics_config');
  },

  async setDesktopConfig(
    config: DesktopLyricsConfig,
    applySize = false,
  ): Promise<DesktopLyricsConfig> {
    return invoke('set_desktop_lyrics_config', { config, applySize });
  },

  async toggleDesktopLyrics(): Promise<DesktopLyricsConfig> {
    return invoke('toggle_desktop_lyrics');
  },

  async setDesktopVisible(visible: boolean): Promise<DesktopLyricsConfig> {
    return invoke('set_desktop_lyrics_visible', { visible });
  },

  async setDesktopLocked(locked: boolean): Promise<DesktopLyricsConfig> {
    return invoke('set_desktop_lyrics_locked', { locked });
  },

  async setDesktopClickThrough(clickThrough: boolean): Promise<DesktopLyricsConfig> {
    return invoke('set_desktop_lyrics_click_through', { clickThrough });
  },

  async isDesktopVisible(): Promise<boolean> {
    return invoke('is_desktop_lyrics_visible');
  },

  async openLyricsSettings(): Promise<void> {
    return invoke('open_lyrics_settings');
  },
};
