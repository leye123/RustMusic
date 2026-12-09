import { invoke } from '@tauri-apps/api/core';

export interface StorageItem {
  key: string;
  name: string;
  path: string;
  bytes: number;
  kind: string;
}

export interface StorageInfo {
  baseDir: string;
  dataDir: string;
  isCustom: boolean;
  dbBytes: number;
  cacheBytes: number;
  totalBytes: number;
  items: StorageItem[];
}

export const storageApi = {
  /** 当前存储位置与占用 */
  async getInfo(): Promise<StorageInfo> {
    return invoke('get_storage_info');
  },

  /** 迁移到新目录（复制完成后需要重启应用才生效） */
  async migrate(target: string): Promise<StorageInfo> {
    return invoke('migrate_storage', { target });
  },

  /** 清理某一类缓存（covers / remote_audio / remote_covers / remote_lyrics / all），返回释放字节数 */
  async clearCache(kind: string): Promise<number> {
    return invoke('clear_cache', { kind });
  },

  /** 在资源管理器中打开当前数据目录 */
  async openDir(): Promise<void> {
    return invoke('open_storage_dir');
  },

  /** 重启应用 */
  async restart(): Promise<void> {
    return invoke('restart_app');
  },
};

/** 字节数 → 人类可读 */
export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 B';
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  let value = bytes;
  let i = 0;
  while (value >= 1024 && i < units.length - 1) {
    value /= 1024;
    i += 1;
  }
  return `${value >= 100 || i === 0 ? Math.round(value) : value.toFixed(1)} ${units[i]}`;
}
