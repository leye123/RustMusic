import { invoke } from '@tauri-apps/api/core';

export interface AppSettings {
  theme: string;
  exitBehavior: string;
  minimizeToTray: boolean;
  /** 窗口隐藏时是否挂起 WebView2（省内存，默认关闭） */
  suspendOnHide: boolean;
  /** 极致低内存模式（禁用 WebView2 GPU 硬件加速，重启生效） */
  lowMemoryMode: boolean;
  /** 当前进程是否已运行在极致低内存模式下 */
  lowMemoryActive: boolean;
  /** 悬停托盘图标时是否自动弹出迷你播放器（默认关闭） */
  miniHoverEnabled: boolean;
  /** 音乐目录变化时是否自动增量扫描（默认开启） */
  watchMusicDirs: boolean;
  /** 点播某一首时是否恢复上次进度（默认开启） */
  resumePosition: boolean;
  /** 选中的输出设备 id（空串 = 系统默认） */
  outputDevice: string;
  /** ReplayGain 模式：off / track / album */
  replaygainMode: string;
  /** 酷狗云端播放音质：128 / 320 / flac / high */
  audioQuality: string;
  /** 网易云端播放音质：128 / 320 / flac / high */
  neteaseAudioQuality: string;
}

export interface OutputDevice {
  id: string;
  name: string;
  isDefault: boolean;
}

export interface EqSettings {
  enabled: boolean;
  /** 10 段增益（dB），顺序与 EqMeta.bands 一致 */
  gains: number[];
}

export interface EqMeta {
  bands: number[];
  maxGainDb: number;
}

export interface HotkeyBindingStatus {
  id: string;
  label: string;
  accelerator: string;
  displayKeys: string;
  defaultAccelerator: string;
  defaultDisplayKeys: string;
  registered: boolean;
  error: string | null;
}

export interface GlobalShortcutsStatus {
  enabled: boolean;
  items: HotkeyBindingStatus[];
}

export const systemApi = {
  async getGlobalShortcuts(): Promise<GlobalShortcutsStatus> {
    return invoke('get_global_shortcuts');
  },
  async setGlobalShortcutsEnabled(enabled: boolean): Promise<GlobalShortcutsStatus> {
    return invoke('set_global_shortcuts_enabled', { enabled });
  },
  async updateGlobalShortcut(id: string, accelerator: string): Promise<GlobalShortcutsStatus> {
    return invoke('update_global_shortcut', { id, accelerator });
  },
  async resetGlobalShortcuts(): Promise<GlobalShortcutsStatus> {
    return invoke('reset_global_shortcuts');
  },
  async setGlobalShortcutsRecording(recording: boolean): Promise<void> {
    return invoke('set_global_shortcuts_recording', { recording });
  },
  async getEqMeta(): Promise<EqMeta> {
    return invoke('get_eq_meta');
  },
  async getEqSettings(): Promise<EqSettings> {
    return invoke('get_eq_settings');
  },
  /** 保存并立即生效，返回后端规整后的实际值 */
  async setEqSettings(settings: EqSettings): Promise<EqSettings> {
    return invoke('set_eq_settings', { settings });
  },
  async getSettings(): Promise<AppSettings> {
    return invoke('get_app_settings');
  },
  async setTheme(theme: string): Promise<void> {
    return invoke('set_theme', { theme });
  },
  async setExitBehavior(behavior: string): Promise<void> {
    return invoke('set_exit_behavior', { behavior });
  },
  async setMinimizeToTray(enabled: boolean): Promise<void> {
    return invoke('set_minimize_to_tray', { enabled });
  },
  async setSuspendOnHide(enabled: boolean): Promise<void> {
    return invoke('set_suspend_on_hide', { enabled });
  },
  async setLowMemoryMode(enabled: boolean): Promise<void> {
    return invoke('set_low_memory_mode', { enabled });
  },
  async setMiniHoverEnabled(enabled: boolean): Promise<void> {
    return invoke('set_mini_hover_enabled', { enabled });
  },
  async restartApp(): Promise<void> {
    return invoke('restart_app');
  },
  async setWatchMusicDirs(enabled: boolean): Promise<void> {
    return invoke('set_watch_music_dirs', { enabled });
  },
  async setResumePosition(enabled: boolean): Promise<void> {
    return invoke('set_resume_position', { enabled });
  },
  /** 可用的音频输出设备（默认设备排在最前） */
  async listOutputDevices(): Promise<OutputDevice[]> {
    return invoke('list_output_devices');
  },
  /** 设置 ReplayGain 模式，返回规整后的值 */
  async setReplaygainMode(mode: string): Promise<string> {
    return invoke('set_replaygain_mode', { mode });
  },
  /** 设置酷狗云端播放音质（128 / 320 / flac / high），返回规整后的值 */
  async setAudioQuality(quality: string): Promise<string> {
    return invoke('set_audio_quality', { quality });
  },
  /** 设置网易云端播放音质（128 / 320 / flac / high），返回规整后的值 */
  async setNeteaseAudioQuality(quality: string): Promise<string> {
    return invoke('set_netease_audio_quality', { quality });
  },
  /** 当前实际生效的输出设备 */
  async getOutputDevice(): Promise<OutputDevice> {
    return invoke('get_output_device');
  },
  /** 切换输出设备（id 传 null 表示系统默认），返回实际生效的设备 */
  async setOutputDevice(id: string | null): Promise<OutputDevice> {
    return invoke('set_output_device', { id });
  },
  async minimizeToTray(): Promise<void> {
    return invoke('minimize_to_tray');
  },
  /** 迷你面板 / 托盘需要把主窗口叫出来时用它（挂起态会先唤醒） */
  async showMainWindow(): Promise<void> {
    return invoke('show_main_window');
  },
  /** 睡眠定时器：minutes 传 null 表示取消，返回剩余秒数 */
  async setSleepTimer(minutes: number | null): Promise<number> {
    return invoke('set_sleep_timer', { minutes });
  },
  async getSleepTimer(): Promise<number> {
    return invoke('get_sleep_timer');
  },
  async saveWindowState(): Promise<void> {
    return invoke('save_window_state');
  },
};

export const DEFAULT_SHORTCUTS = [
  { keys: 'Ctrl + Alt + Space', action: '播放 / 暂停' },
  { keys: 'Ctrl + Alt + ←', action: '上一首' },
  { keys: 'Ctrl + Alt + →', action: '下一首' },
  { keys: 'Ctrl + Alt + ↑', action: '音量增加' },
  { keys: 'Ctrl + Alt + ↓', action: '音量降低' },
  { keys: 'Ctrl + Alt + L', action: '显示 / 隐藏桌面悬浮歌词' },
  { keys: 'Ctrl + Alt + Shift + L', action: '切换桌面歌词鼠标穿透' },
];
