import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';

export type UpdateRouteMode = 'auto' | 'proxy' | 'direct';

export interface RouteProbeItem {
  id: string;
  label: string;
  kind: 'custom' | 'proxy' | 'direct' | string;
  reachable: boolean;
  manifestReady: boolean;
  successCount: number;
  totalProbes: number;
  avgMs: number | null;
  jitterMs: number | null;
  stability: number;
  score: number;
  error: string | null;
}

export interface RouteProbeReport {
  mode: UpdateRouteMode | string;
  selectedId: string;
  selectedLabel: string;
  probedAt: number;
  routes: RouteProbeItem[];
}

export interface UpdateSettings {
  autoCheck: boolean;
  routeMode: UpdateRouteMode;
  customMirror: string;
  ignoredVersion: string;
}

export interface UpdateCheckResult {
  hasUpdate: boolean;
  currentVersion: string;
  version: string | null;
  body: string | null;
  pubDate: string | null;
  ignored: boolean;
  selectedRouteId: string;
  selectedRouteLabel: string;
  selectedRouteMs: number | null;
  manifestMissing: boolean;
  probeReport: RouteProbeReport;
}

export interface UpdateProgressEvent {
  stage: 'downloading' | 'verifying' | 'ready' | 'error';
  downloaded: number;
  total: number | null;
  percent: number;
  speedBps: number;
  routeId: string;
  routeLabel: string;
  message: string | null;
}

export interface UpdateDownloadResult {
  version: string;
  bytesLen: number;
  routeId: string;
  routeLabel: string;
}

export const updaterApi = {
  async getSettings(): Promise<UpdateSettings> {
    return invoke('get_update_settings');
  },
  async setSettings(patch: {
    autoCheck?: boolean;
    routeMode?: UpdateRouteMode;
    customMirror?: string;
    ignoredVersion?: string;
  }): Promise<UpdateSettings> {
    return invoke('set_update_settings', {
      autoCheck: patch.autoCheck ?? null,
      routeMode: patch.routeMode ?? null,
      customMirror: patch.customMirror ?? null,
      ignoredVersion: patch.ignoredVersion ?? null,
    });
  },
  async probeRoutes(force = true): Promise<RouteProbeReport> {
    return invoke('probe_update_routes', { force });
  },
  async checkForUpdate(forceProbe = false): Promise<UpdateCheckResult> {
    return invoke('check_for_update', { forceProbe });
  },
  async downloadUpdate(): Promise<UpdateDownloadResult> {
    return invoke('download_update');
  },
  async installUpdate(): Promise<void> {
    return invoke('install_update');
  },
  onProgress(callback: (ev: UpdateProgressEvent) => void): Promise<() => void> {
    return listen<UpdateProgressEvent>('update-progress', (event) => callback(event.payload));
  },
};

export function formatSpeed(bps: number): string {
  if (!Number.isFinite(bps) || bps <= 0) return '0 KB/s';
  if (bps < 1024 * 1024) return `${(bps / 1024).toFixed(0)} KB/s`;
  return `${(bps / (1024 * 1024)).toFixed(2)} MB/s`;
}
