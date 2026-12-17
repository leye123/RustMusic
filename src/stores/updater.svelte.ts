import {
  updaterApi,
  type RouteProbeReport,
  type UpdateCheckResult,
  type UpdateProgressEvent,
  type UpdateRouteMode,
  type UpdateSettings,
} from '../services/updater';

class UpdaterStore {
  settings = $state<UpdateSettings>({
    autoCheck: true,
    routeMode: 'auto',
    customMirror: '',
    ignoredVersion: '',
  });
  loaded = $state(false);
  checking = $state(false);
  probing = $state(false);
  downloading = $state(false);
  installing = $state(false);
  readyToInstall = $state(false);
  modalOpen = $state(false);

  checkResult = $state<UpdateCheckResult | null>(null);
  probeReport = $state<RouteProbeReport | null>(null);
  progress = $state<UpdateProgressEvent | null>(null);
  error = $state<string | null>(null);
  statusNote = $state<string | null>(null);

  private autoTimer: ReturnType<typeof setTimeout> | null = null;
  private unlistenProgress: (() => void) | null = null;

  get hasAvailableUpdate(): boolean {
    const r = this.checkResult;
    if (!r || !r.hasUpdate || !r.version) return false;
    if (this.settings.ignoredVersion && this.settings.ignoredVersion === r.version) return false;
    return true;
  }

  init(): () => void {
    let disposed = false;

    updaterApi
      .getSettings()
      .then((s) => {
        if (disposed) return;
        this.settings = s;
        this.loaded = true;
        if (s.autoCheck) {
          this.scheduleAutoCheck();
        }
      })
      .catch(() => {});

    updaterApi
      .onProgress((ev) => {
        if (disposed) return;
        this.progress = ev;
        if (ev.stage === 'ready') {
          this.downloading = false;
          this.readyToInstall = true;
          this.error = null;
        } else if (ev.stage === 'error') {
          this.downloading = false;
          this.error = ev.message ?? '下载失败';
        }
      })
      .then((un) => {
        if (disposed) un();
        else this.unlistenProgress = un;
      })
      .catch(() => {});

    return () => {
      disposed = true;
      if (this.autoTimer) {
        clearTimeout(this.autoTimer);
        this.autoTimer = null;
      }
      this.unlistenProgress?.();
      this.unlistenProgress = null;
    };
  }

  private scheduleAutoCheck() {
    if (this.autoTimer) clearTimeout(this.autoTimer);
    // 冷启动 6 秒后静默检查，不抢占首屏资源，失败不弹窗打扰
    this.autoTimer = setTimeout(() => {
      this.autoTimer = null;
      void this.check({ silent: true, forceProbe: false });
    }, 6000);
  }

  openModal() {
    this.modalOpen = true;
  }

  closeModal() {
    if (this.installing) return;
    this.modalOpen = false;
  }

  async updateSettings(patch: {
    autoCheck?: boolean;
    routeMode?: UpdateRouteMode;
    customMirror?: string;
    ignoredVersion?: string;
  }) {
    this.error = null;
    const saved = await updaterApi.setSettings(patch);
    this.settings = saved;
    if (this.checkResult && this.checkResult.version) {
      this.checkResult = {
        ...this.checkResult,
        ignored: !!saved.ignoredVersion && saved.ignoredVersion === this.checkResult.version,
      };
    }
    return saved;
  }

  async probe(force = true) {
    if (this.probing) return;
    this.probing = true;
    this.error = null;
    try {
      this.probeReport = await updaterApi.probeRoutes(force);
    } catch (e) {
      this.error = String(e);
    } finally {
      this.probing = false;
    }
  }

  async check(opts?: { silent?: boolean; forceProbe?: boolean; openModalIfFound?: boolean }) {
    if (this.checking) return;
    const silent = opts?.silent ?? false;
    this.checking = true;
    if (!silent) {
      this.error = null;
      this.statusNote = null;
    }
    try {
      const res = await updaterApi.checkForUpdate(opts?.forceProbe ?? false);
      // 若之前已下载了不同版本则重置就绪状态
      if (
        this.checkResult?.version &&
        res.version &&
        this.checkResult.version !== res.version
      ) {
        this.readyToInstall = false;
        this.progress = null;
      }
      this.checkResult = res;
      this.probeReport = res.probeReport;
      if (res.hasUpdate && res.version) {
        if (!silent) {
          this.statusNote = `发现新版本 v${res.version}（优选线路：${res.selectedRouteLabel}）`;
          if (opts?.openModalIfFound) this.modalOpen = true;
        }
      } else if (!silent) {
        this.statusNote = res.manifestMissing
          ? `当前为 v${res.currentVersion}，远程仓库尚未发布在线更新清单（latest.json）`
          : `当前已是最新版本 v${res.currentVersion}`;
      }
    } catch (e) {
      if (!silent) {
        this.error = String(e);
      }
    } finally {
      this.checking = false;
    }
  }

  async download() {
    if (this.downloading || this.installing) return;
    this.downloading = true;
    this.error = null;
    try {
      const res = await updaterApi.downloadUpdate();
      this.readyToInstall = true;
      this.statusNote = `v${res.version} 已下载并通过签名校验（线路：${res.routeLabel}）`;
    } catch (e) {
      this.error = String(e);
    } finally {
      this.downloading = false;
    }
  }

  async install() {
    if (!this.readyToInstall || this.installing) return;
    this.installing = true;
    this.error = null;
    try {
      await updaterApi.installUpdate();
    } catch (e) {
      this.error = String(e);
      this.installing = false;
    }
  }

  async ignoreCurrentVersion() {
    const ver = this.checkResult?.version;
    if (!ver) return;
    try {
      await this.updateSettings({ ignoredVersion: ver });
      this.modalOpen = false;
    } catch (e) {
      this.error = String(e);
    }
  }
}

export const updaterStore = new UpdaterStore();
