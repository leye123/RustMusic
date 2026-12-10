import { invoke } from '@tauri-apps/api/core';

export interface AppSettings {
  theme: string;
  exitBehavior: string;
  minimizeToTray: boolean;
  /** 窗口隐藏时是否挂起 WebView2（省内存，默认关闭） */
  suspendOnHide: boolean;
}

export const systemApi = {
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
];
