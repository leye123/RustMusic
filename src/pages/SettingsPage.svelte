<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import { Palette, LogOut, Mic2, Keyboard, Check, Minus, Minimize2, HardDrive, FolderOpen, ArrowRightLeft, Loader2, RotateCcw, Trash2, Timer, SlidersHorizontal, Volume2, Download, RefreshCw, ShieldCheck, Zap, RotateCw } from '@lucide/svelte';
  import { invoke } from '@tauri-apps/api/core';
  import { listen } from '@tauri-apps/api/event';
  import { systemApi, DEFAULT_SHORTCUTS, type AppSettings } from '../services/system';
  import { playerApi } from '../services/player';
  import { storageApi, formatBytes, type StorageInfo } from '../services/storage';
  import { libraryApi } from '../services/library';
  import { visualStore, QUALITY_LABEL, type VisualQuality } from '../stores/visual.svelte';
  import { themeStore } from '../stores/theme.svelte';
  import { updaterStore } from '../stores/updater.svelte';
  import type { UpdateRouteMode } from '../services/updater';
  import CustomBackgroundCard from '../components/settings/CustomBackgroundCard.svelte';
  import LyricsSettingsCard from '../components/settings/LyricsSettingsCard.svelte';

  let appVersion = $state('');
  let mirrorInput = $state('');
  let mirrorErr = $state<string | null>(null);

  const routeModeOptions: { value: UpdateRouteMode; label: string; desc: string }[] = [
    { value: 'auto', label: '智能测速择优', desc: '并发测试国内代理与 GitHub 直连，按速率和稳定性自动选最优路线' },
    { value: 'proxy', label: '国内代理优先', desc: '优先使用国内加速节点，全部不可用时回退 GitHub 直连' },
    { value: 'direct', label: 'GitHub 直连', desc: '优先直连 GitHub 官方源，不可用时回退国内代理' },
  ];

  async function toggleAutoUpdate(on: boolean) {
    mirrorErr = null;
    try {
      await updaterStore.updateSettings({ autoCheck: on });
      flashSaved();
    } catch (e) {
      mirrorErr = String(e);
    }
  }

  async function chooseRouteMode(mode: UpdateRouteMode) {
    mirrorErr = null;
    try {
      await updaterStore.updateSettings({ routeMode: mode });
      flashSaved();
      void updaterStore.probe(true);
    } catch (e) {
      mirrorErr = String(e);
    }
  }

  async function saveCustomMirror(raw = mirrorInput) {
    mirrorErr = null;
    try {
      const savedSet = await updaterStore.updateSettings({ customMirror: raw });
      mirrorInput = savedSet.customMirror;
      flashSaved();
      void updaterStore.probe(true);
    } catch (e) {
      mirrorErr = String(e);
    }
  }

  const routeKindLabel = (kind: string) =>
    kind === 'direct' ? '官方直连' : kind === 'custom' ? '自定义' : '国内代理';

  let settings = $state<AppSettings | null>(null);
  let error = $state<string | null>(null);
  let saved = $state(false);

  // ---- 音频输出设备 ----
  let devices = $state<{ id: string; name: string; isDefault: boolean }[]>([]);
  let currentDeviceId = $state('');
  let deviceError = $state<string | null>(null);

  async function loadDevices() {
    try {
      devices = await systemApi.listOutputDevices();
      // 以引擎实际生效的设备为准：保存的设备可能已经不在了（回退到默认）
      const current = await systemApi.getOutputDevice().catch(() => null);
      currentDeviceId = current?.id ?? settings?.outputDevice ?? '';
    } catch (e) {
      deviceError = String(e);
    }
  }

  async function changeReplaygain(mode: string) {
    if (!settings) return;
    try {
      const actual = await systemApi.setReplaygainMode(mode);
      settings.replaygainMode = actual;
      flashSaved();
    } catch (e) {
      deviceError = String(e);
    }
  }

  const audioQualityOptions = [
    { value: '128', label: '标准 128k', desc: '体积小、加载快' },
    { value: '320', label: '高品质 320k', desc: 'HQ 高码率' },
    { value: 'flac', label: '无损 FLAC', desc: 'SQ 录音室级' },
    { value: 'high', label: 'Hi-Res', desc: '高解析度优先' },
  ];

  const neteaseAudioQualityOptions = [
    { value: '128', label: '标准 128k', desc: 'standard 标准音质，体积小加载快' },
    { value: '320', label: '极高 320k', desc: 'exhigh 极高音质，高频细节更完整' },
    { value: 'flac', label: '无损 FLAC', desc: 'lossless SQ 无损音质（需账号支持）' },
    { value: 'high', label: 'Hi-Res', desc: 'hires 高解析度无损优先，不支持自动降级' },
  ];

  async function changeAudioQuality(quality: string) {
    if (!settings) return;
    deviceError = null;
    try {
      const actual = await systemApi.setAudioQuality(quality);
      settings.audioQuality = actual;
      flashSaved();
    } catch (e) {
      deviceError = String(e);
    }
  }

  async function changeNeteaseAudioQuality(quality: string) {
    if (!settings) return;
    deviceError = null;
    try {
      const actual = await systemApi.setNeteaseAudioQuality(quality);
      settings.neteaseAudioQuality = actual;
      flashSaved();
    } catch (e) {
      deviceError = String(e);
    }
  }

  // ---- 多风格视觉皮肤 ----
  const styleOptions = [
    { id: 'obsidian', name: '曜石霓虹', desc: '深邃曜石与电光紫', bg: '#0d0f16', accent: 'linear-gradient(135deg,#7c75ff,#a78bfa)' },
    { id: 'aurora', name: '午夜极光', desc: '极光青蓝与冷冽夜空', bg: '#091119', accent: 'linear-gradient(135deg,#22d3ee,#60a5fa)' },
    { id: 'vinyl', name: '黑胶暖棕', desc: '模拟胶片与暖琥珀金', bg: '#14100d', accent: 'linear-gradient(135deg,#f59e0b,#fb923c)' },
    { id: 'emerald', name: '翠玉松林', desc: '沉静森林与翡翠微光', bg: '#0b130e', accent: 'linear-gradient(135deg,#10b981,#34d399)' },
    { id: 'rose', name: '玫瑰鎏金', desc: '丝绒暗红与绯红流光', bg: '#150d11', accent: 'linear-gradient(135deg,#fb7185,#f43f5e)' },
    { id: 'minimal', name: '极简纯黑', desc: 'OLED 零干扰黑白灰', bg: '#09090b', accent: 'linear-gradient(135deg,#f4f4f5,#a1a1aa)' },
  ];
  const currentStyle = $derived(themeStore.style);

  function chooseStyle(id: string) {
    themeStore.setStyle(id);
    flashSaved();
  }

  async function changeDevice(id: string) {
    deviceError = null;
    try {
      const actual = await systemApi.setOutputDevice(id || null);
      currentDeviceId = actual.id;
      if (settings) settings.outputDevice = actual.id;
      flashSaved();
    } catch (e) {
      deviceError = String(e);
    }
  }

  // ---- 已隐藏的文件（移除但保留磁盘文件）----
  let hiddenCount = $state(0);
  let restoring = $state(false);

  async function loadHidden() {
    try {
      hiddenCount = await libraryApi.countHiddenPaths();
    } catch {
      /* 忽略：只是个计数 */
    }
  }

  async function restoreHidden() {
    restoring = true;
    try {
      await libraryApi.clearHiddenPaths();
      hiddenCount = 0;
      await libraryApi.scan();
      await loadHidden();
      flashSaved();
    } catch (e) {
      error = String(e);
    } finally {
      restoring = false;
    }
  }

  // ---- 均衡器 ----
  let eqEnabled = $state(false);
  let eqGains = $state<number[]>(new Array(10).fill(0));
  let eqBands = $state<number[]>([31, 62, 125, 250, 500, 1000, 2000, 4000, 8000, 16000]);
  let eqMax = $state(12);
  let eqTimer: ReturnType<typeof setTimeout> | null = null;

  /// 预设只是增益数组；点选时顺带打开均衡器，符合"选了就等于要用"的预期
  const EQ_PRESETS: { name: string; gains: number[] }[] = [
    { name: '平直', gains: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0] },
    { name: '流行', gains: [-1, 0, 2, 4, 4, 2, 0, -1, -1, -2] },
    { name: '摇滚', gains: [4, 3, 1, -1, -1, 1, 3, 4, 4, 4] },
    { name: '古典', gains: [3, 2, 1, 0, -1, -1, 0, 2, 3, 4] },
    { name: '爵士', gains: [3, 2, 1, 2, -1, -1, 0, 1, 2, 3] },
    { name: '低音增强', gains: [6, 5, 4, 2, 0, 0, 0, 0, 0, 0] },
    { name: '人声', gains: [-2, -1, 0, 2, 4, 4, 3, 1, 0, -1] },
    { name: '电子', gains: [5, 4, 1, 0, -2, -1, 1, 3, 4, 5] },
  ];

  function formatEqFreq(hz: number): string {
    return hz >= 1000 ? `${hz / 1000}k` : `${hz}`;
  }

  /// 拖动时只改本地状态，停手 250ms 再下发，避免每个 input 事件都跑一次滤波重算 + 写库
  function saveEq() {
    if (eqTimer) clearTimeout(eqTimer);
    eqTimer = setTimeout(() => {
      systemApi
        .setEqSettings({ enabled: eqEnabled, gains: [...eqGains] })
        .catch((e) => (error = String(e)));
    }, 250);
  }

  function setEqGain(index: number, value: number) {
    eqGains = eqGains.map((g, i) => (i === index ? value : g));
    saveEq();
  }

  function setEqEnabled(on: boolean) {
    eqEnabled = on;
    saveEq();
  }

  function applyEqPreset(gains: number[]) {
    eqGains = [...gains];
    eqEnabled = true;
    saveEq();
  }

  // ---- 睡眠定时器 ----
  /// 剩余秒数；0 表示未启用。后端到点会暂停播放并发一条事件回来。
  let sleepRemaining = $state(0);
  let sleepChoice = $state<number | null>(null);

  async function chooseSleep(minutes: number | null) {
    try {
      const remaining = await systemApi.setSleepTimer(minutes);
      sleepChoice = minutes;
      sleepRemaining = remaining;
    } catch (e) {
      error = String(e);
    }
  }

  function formatRemaining(secs: number): string {
    const m = Math.floor(secs / 60);
    const s = secs % 60;
    return `${m}:${s.toString().padStart(2, '0')}`;
  }

  onMount(() => {
    let disposed = false;
    void loadHidden();
    void loadDevices();
    systemApi
      .getEqMeta()
      .then((m) => {
        if (disposed) return;
        if (m.bands.length) eqBands = m.bands;
        eqMax = m.maxGainDb;
      })
      .catch(() => {});
    systemApi
      .getEqSettings()
      .then((s) => {
        if (disposed) return;
        eqEnabled = s.enabled;
        eqGains = [...s.gains];
      })
      .catch(() => {});
    // 启动时可能已经有一个在跑的定时器（设置页关掉再打开）
    systemApi
      .getSleepTimer()
      .then((s) => {
        if (!disposed) sleepRemaining = s;
      })
      .catch(() => {});
    // 本地每秒递减；后端到点会发事件把剩余时间归零，两者不会打架
    const tick = setInterval(() => {
      if (sleepRemaining > 0) sleepRemaining = Math.max(0, sleepRemaining - 1);
    }, 1000);
    let unlisten: (() => void) | null = null;
    listen<{ active: boolean; remainingSecs: number }>('sleep-timer', (e) => {
      if (disposed) return;
      sleepRemaining = e.payload.remainingSecs;
      if (!e.payload.active) sleepChoice = null;
    })
      .then((un) => {
        if (disposed) un();
        else unlisten = un;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      clearInterval(tick);
      unlisten?.();
    };
  });

  // ---- 存储位置 ----
  let storage = $state<StorageInfo | null>(null);
  let targetDir = $state('');
  let migrating = $state(false);
  let migrateMsg = $state<{ kind: 'ok' | 'err'; text: string } | null>(null);
  let restartHint = $state(false);
  let clearing = $state(false);
  let cacheMsg = $state<string | null>(null);

  async function clearCache(kind: string) {
    clearing = true;
    cacheMsg = null;
    try {
      const freed = await storageApi.clearCache(kind);
      await loadStorage();
      cacheMsg = freed > 0 ? `已清理，释放 ${formatBytes(freed)}` : '没有可清理的文件';
    } catch (e) {
      cacheMsg = String(e);
    } finally {
      clearing = false;
    }
  }

  async function loadStorage() {
    try {
      storage = await storageApi.getInfo();
    } catch (e) {
      migrateMsg = { kind: 'err', text: String(e) };
    }
  }

  async function migrateTo(target: string) {
    const path = target.trim().replace(/^"|"$/g, '');
    if (!path) {
      migrateMsg = { kind: 'err', text: '请先填写目标目录，例如 D://RustMusicData' };
      return;
    }
    const confirmed = confirm(
      `将把音乐库数据库、封面与云端缓存复制到：\n${path}\n\n原目录的数据不会被删除，确认后马上开始复制。`,
    );
    if (!confirmed) return;

    migrating = true;
    migrateMsg = null;
    try {
      storage = await storageApi.migrate(path);
      migrateMsg = {
        kind: 'ok',
        text: `已复制到新位置（共 ${formatBytes(storage.totalBytes)}）。应用将自动重启以使用新目录…`,
      };
      restartHint = true;
      setTimeout(() => {
        void storageApi.restart();
      }, 1500);
    } catch (e) {
      migrateMsg = { kind: 'err', text: String(e) };
    } finally {
      migrating = false;
    }
  }

  function useDefaultLocation() {
    if (!storage) return;
    targetDir = storage.baseDir;
    void migrateTo(storage.baseDir);
  }

  const themeOptions = [
    { value: 'system', label: '跟随系统' },
    { value: 'light', label: '浅色' },
    { value: 'dark', label: '深色' },
  ];

  async function load() {
    try {
      settings = await systemApi.getSettings();
    } catch (e) {
      error = String(e);
    }
  }

  let savedTimer: ReturnType<typeof setTimeout> | null = null;

  function flashSaved() {
    saved = true;
    if (savedTimer) clearTimeout(savedTimer);
    savedTimer = setTimeout(() => {
      saved = false;
      savedTimer = null;
    }, 1600);
  }

  onDestroy(() => {
    if (eqTimer) clearTimeout(eqTimer);
    if (savedTimer) clearTimeout(savedTimer);
  });

  function applyThemeLocal(theme: string) {
    themeStore.setMode(theme);
  }

  async function chooseTheme(theme: string) {
    applyThemeLocal(theme);
    if (settings) settings.theme = theme;
    try { await systemApi.setTheme(theme); flashSaved(); } catch (e) { error = String(e); }
  }

  async function toggleMinimize(enabled: boolean) {
    if (!settings) return;
    settings.minimizeToTray = enabled;
    try { await systemApi.setMinimizeToTray(enabled); flashSaved(); } catch (e) { error = String(e); }
  }

  /// 隐藏时挂起 WebView2：能省下渲染进程/GPU 侧内存，但恢复瞬间可能有一帧空白，
  /// 所以默认关闭，由用户自己决定要不要用。
  async function toggleWatch(enabled: boolean) {
    if (!settings) return;
    settings.watchMusicDirs = enabled;
    try {
      await systemApi.setWatchMusicDirs(enabled);
      flashSaved();
    } catch (e) {
      error = String(e);
    }
  }

  async function toggleResume(enabled: boolean) {
    if (!settings) return;
    settings.resumePosition = enabled;
    try {
      await systemApi.setResumePosition(enabled);
      flashSaved();
    } catch (e) {
      error = String(e);
    }
  }

  async function toggleSuspend(enabled: boolean) {
    if (!settings) return;
    settings.suspendOnHide = enabled;
    try { await systemApi.setSuspendOnHide(enabled); flashSaved(); } catch (e) { error = String(e); }
  }

  async function toggleLowMemory(enabled: boolean) {
    if (!settings) return;
    settings.lowMemoryMode = enabled;
    try { await systemApi.setLowMemoryMode(enabled); flashSaved(); } catch (e) { error = String(e); }
  }

  async function toggleMiniHover(enabled: boolean) {
    if (!settings) return;
    settings.miniHoverEnabled = enabled;
    try { await systemApi.setMiniHoverEnabled(enabled); flashSaved(); } catch (e) { error = String(e); }
  }

  function restartNow() {
    void systemApi.restartApp().catch((e) => (error = String(e)));
  }

  onMount(() => {
    mirrorInput = updaterStore.settings.customMirror;
    invoke<{ version: string }>('get_app_info')
      .then((info) => { appVersion = info.version; })
      .catch(() => {});
    if (!updaterStore.loaded) {
      import('../services/updater')
        .then(({ updaterApi }) => updaterApi.getSettings())
        .then((s) => {
          updaterStore.settings = s;
          updaterStore.loaded = true;
          mirrorInput = s.customMirror;
        })
        .catch(() => {});
    }
    void load();
    void loadStorage();
  });
</script>

<div class="page settings-page">
  {#if error}
    <div class="error">{error}</div>
  {/if}
  {#if saved}<div class="saved" role="status"><Check size={14} /> 已保存</div>{/if}

  <section class="card">
    <div class="head"><span class="head-ico tone-indigo"><Palette size={16} /></span><h3>外观与样式</h3></div>
    <p class="muted">自由组合明暗模式与视觉皮肤，实时生效于主窗口与迷你播放器。</p>

    <div class="setting-row">
      <div>
        <p class="row-title">明暗模式</p>
        <p class="muted">切换深色、浅色或跟随系统自动切换。</p>
      </div>
      <div class="options inline">
        {#each themeOptions as opt (opt.value)}
          <button class="option" class:active={themeStore.mode === opt.value} onclick={() => chooseTheme(opt.value)}>
            {opt.label}
          </button>
        {/each}
      </div>
    </div>

    <div class="style-section">
      <p class="row-title">界面风格皮肤</p>
      <div class="style-grid">
        {#each styleOptions as s (s.id)}
          <button
            type="button"
            class="style-card"
            class:active={currentStyle === s.id}
            onclick={() => chooseStyle(s.id)}
          >
            <span class="style-swatch" style="background:{s.bg}">
              <span class="swatch-orb" style="background:{s.accent}"></span>
              <span class="swatch-bar" style="background:{s.accent}"></span>
            </span>
            <span class="style-meta">
              <span class="style-name">{s.name}</span>
              <span class="style-desc">{s.desc}</span>
            </span>
            {#if currentStyle === s.id}
              <span class="style-check"><Check size={13} /></span>
            {/if}
          </button>
        {/each}
      </div>
    </div>

    <div class="setting-row">
      <div>
        <p class="row-title">动态专辑氛围光幕</p>
        <p class="muted">根据当前播放封面实时渲染柔和背景光晕。</p>
      </div>
      <div class="options inline">
        <button class="option" class:active={visualStore.backdrop} onclick={() => { visualStore.setBackdrop(true); flashSaved(); }}>开启</button>
        <button class="option" class:active={!visualStore.backdrop} onclick={() => { visualStore.setBackdrop(false); flashSaved(); }}>关闭</button>
      </div>
    </div>

    <div class="setting-row">
      <div>
        <p class="row-title">沉浸页黑胶唱片旋转</p>
        <p class="muted">将播放详情页的专辑封面切换为旋转黑胶样式。</p>
      </div>
      <div class="options inline">
        <button class="option" class:active={visualStore.vinyl} onclick={() => { visualStore.setVinyl(true); flashSaved(); }}>开启</button>
        <button class="option" class:active={!visualStore.vinyl} onclick={() => { visualStore.setVinyl(false); flashSaved(); }}>关闭</button>
      </div>
    </div>

    <div class="setting-row">
      <div>
        <p class="row-title">视觉性能档位</p>
        <p class="muted">控制频谱帧率、3D 封面倾斜与氛围光斑的 GPU 占用。</p>
      </div>
      <div class="options inline">
        {#each (['high', 'balanced', 'low'] as VisualQuality[]) as q (q)}
          <button
            class="option"
            class:active={visualStore.quality === q}
            onclick={() => { visualStore.setQuality(q); flashSaved(); }}
          >{QUALITY_LABEL[q]}</button>
        {/each}
      </div>
    </div>
  </section>

  <CustomBackgroundCard onsaved={flashSaved} />

  <LyricsSettingsCard onsaved={flashSaved} />

  <section class="card">
    <div class="head">
      <span class="head-ico tone-indigo"><Download size={16} /></span>
      <h3>在线更新与加速线路</h3>
      {#if appVersion}<span class="badge t-num">v{appVersion}</span>{/if}
    </div>
    <p class="muted">
      基于 GitHub Releases 与内置多国内代理节点，自动并发测速并综合延迟与抖动择优；所有更新包均强制通过 Ed25519（Minisign）数字签名校验。
    </p>

    <div class="update-hero">
      <div class="update-summary">
        <p class="row-title">
          {#if updaterStore.readyToInstall && updaterStore.checkResult?.version}
            新版本 v{updaterStore.checkResult.version} 已下载并验签完成
          {:else if updaterStore.hasAvailableUpdate && updaterStore.checkResult?.version}
            发现新版本 v{updaterStore.checkResult.version}
          {:else}
            当前版本 {appVersion ? `v${appVersion}` : '读取中…'}
          {/if}
        </p>
        <p class="muted">
          {#if updaterStore.statusNote}
            {updaterStore.statusNote}
          {:else if updaterStore.probeReport}
            当前优选：{updaterStore.probeReport.selectedLabel}
          {:else}
            点击右侧「检查更新」自动测速并检测最新版本。
          {/if}
        </p>
      </div>
      <div class="update-actions">
        {#if updaterStore.readyToInstall}
          <button class="btn primary" onclick={() => updaterStore.install()} disabled={updaterStore.installing}>
            {#if updaterStore.installing}<Loader2 size={14} class="rm-spin" />{:else}<RotateCw size={14} />{/if}
            立即重启并安装
          </button>
        {:else if updaterStore.hasAvailableUpdate}
          <button class="btn primary" onclick={() => updaterStore.openModal()}>
            <Download size={14} /> 查看并更新
          </button>
        {/if}
        <button
          class="btn"
          onclick={() => updaterStore.check({ forceProbe: true, openModalIfFound: true })}
          disabled={updaterStore.checking || updaterStore.downloading}
        >
          {#if updaterStore.checking}<Loader2 size={14} class="rm-spin" />{:else}<RefreshCw size={14} />{/if}
          {updaterStore.checking ? '检查中…' : '检查更新'}
        </button>
      </div>
    </div>

    {#if updaterStore.error}
      <div class="msg err">{updaterStore.error}</div>
    {/if}

    <div class="setting-row">
      <div>
        <p class="row-title">启动时自动静默检查</p>
        <p class="muted">打开软件数秒后在后台检查更新，网络异常时静默不打扰。</p>
      </div>
      <div class="options inline">
        <button class="option" class:active={updaterStore.settings.autoCheck} onclick={() => toggleAutoUpdate(true)}>开启</button>
        <button class="option" class:active={!updaterStore.settings.autoCheck} onclick={() => toggleAutoUpdate(false)}>关闭</button>
      </div>
    </div>

    <div class="setting-row">
      <div>
        <p class="row-title">分发线路选择策略</p>
        <p class="muted">智能模式下会对比国内代理与 GitHub 直连的双轮连接速率和抖动，自动选最稳最快的一路。</p>
      </div>
      <div class="options inline">
        {#each routeModeOptions as opt (opt.value)}
          <button
            class="option"
            class:active={updaterStore.settings.routeMode === opt.value}
            onclick={() => chooseRouteMode(opt.value)}
            title={opt.desc}
          >{opt.label}</button>
        {/each}
      </div>
    </div>

    <div class="mirror-row">
      <input
        class="field path-input"
        type="text"
        placeholder="可选：自定义 HTTPS 镜像前缀，例如 https://your-proxy.example.com/"
        bind:value={mirrorInput}
        onkeydown={(e) => e.key === 'Enter' && saveCustomMirror()}
      />
      <button class="btn" onclick={() => saveCustomMirror()} disabled={updaterStore.probing}>保存镜像</button>
      {#if updaterStore.settings.customMirror}
        <button class="btn" onclick={() => saveCustomMirror('')} disabled={updaterStore.probing}>清除</button>
      {/if}
    </div>
    {#if mirrorErr}<div class="msg err">{mirrorErr}</div>{/if}

    <div class="probe-panel">
      <div class="probe-head">
        <span class="probe-title">
          <Zap size={13} />
          线路速率与稳定性探测
          {#if updaterStore.probeReport}
            <span class="probe-winner">优选：{updaterStore.probeReport.selectedLabel}</span>
          {/if}
        </span>
        <button class="link-btn" onclick={() => updaterStore.probe(true)} disabled={updaterStore.probing}>
          {#if updaterStore.probing}<Loader2 size={12} class="rm-spin" /> 测速中…{:else}重新测速{/if}
        </button>
      </div>

      {#if updaterStore.probeReport && updaterStore.probeReport.routes.length > 0}
        <div class="probe-list">
          {#each updaterStore.probeReport.routes as r (r.id)}
            <div class="probe-row" class:winner={r.id === updaterStore.probeReport.selectedId && r.reachable}>
              <div class="probe-main">
                <span class="probe-name">{r.label}</span>
                <span class="probe-kind">{routeKindLabel(r.kind)}</span>
                {#if r.id === updaterStore.probeReport.selectedId && r.reachable}
                  <span class="probe-star">当前首选</span>
                {/if}
              </div>
              <div class="probe-metrics t-num">
                {#if r.reachable && r.avgMs !== null}
                  <span class="metric-ms" class:fast={r.avgMs < 500}>{r.avgMs} ms</span>
                  {#if r.jitterMs !== null}
                    <span class="metric-muted">抖动 ±{r.jitterMs}ms</span>
                  {/if}
                  <span class="metric-stab" class:high={r.stability >= 80} class:low={r.stability < 60}>
                    稳定 {r.stability}%
                  </span>
                {:else}
                  <span class="metric-err">{r.error || '不可达'}</span>
                {/if}
              </div>
            </div>
          {/each}
        </div>
      {:else}
        <p class="probe-empty">尚未测速；点击「重新测速」或「检查更新」即可对比国内代理与 GitHub 直连的实际速率与稳定性。</p>
      {/if}

      <div class="probe-foot">
        <ShieldCheck size={12} />
        <span>所有线路下载的安装包均强制执行 Ed25519（Minisign）公钥签名校验，任一节点异常自动回退。</span>
      </div>
    </div>
  </section>

  <section class="card">
    <div class="head">
      <span class="head-ico tone-teal"><HardDrive size={16} /></span><h3>存储位置</h3>
      {#if storage?.isCustom}<span class="badge">自定义</span>{/if}
    </div>
    <p class="muted">
      音乐库数据库、封面与云端音频缓存都存放在这里。可以迁到容量更大的磁盘；
      本地音乐目录请在「本地音乐」页添加，不受此设置影响。
    </p>

    {#if storage}
      <div class="path-box">
        <span class="path-label">当前目录</span>
        <code class="path">{storage.dataDir}</code>
      </div>
      <div class="usage">
        <span>总计 <strong>{formatBytes(storage.totalBytes)}</strong></span>
        <span>数据库 {formatBytes(storage.dbBytes)}</span>
        <span>缓存 {formatBytes(storage.cacheBytes)}</span>
      </div>

      <div class="cache-list">
        {#each storage.items as item (item.key)}
          <div class="cache-row">
            <span class="cache-name">{item.name}</span>
            <span class="cache-size">{formatBytes(item.bytes)}</span>
            {#if item.kind === 'cache'}
              <button
                class="link-btn"
                onclick={() => clearCache(item.key)}
                disabled={clearing || item.bytes === 0}
              >
                清理
              </button>
            {:else}
              <span class="cache-keep">保留</span>
            {/if}
          </div>
        {/each}
      </div>

      <div class="cache-actions">
        <button class="btn" onclick={() => clearCache('all')} disabled={clearing || storage.cacheBytes === 0}>
          {#if clearing}<Loader2 size={14} class="rm-spin" />{:else}<Trash2 size={14} />{/if}
          {clearing ? '清理中…' : '清理全部缓存'}
        </button>
        <span class="muted small">清理缓存不会删除歌曲与收藏；正在播放的音频文件会跳过。</span>
      </div>
      {#if cacheMsg}<div class="msg ok">{cacheMsg}</div>{/if}

      <div class="migrate-row">
        <input
          class="field path-input"
          type="text"
          placeholder="目标目录，例如 D://RustMusicData"
          bind:value={targetDir}
          disabled={migrating}
        />
        <button class="btn primary" onclick={() => migrateTo(targetDir)} disabled={migrating || !targetDir.trim()}>
          {#if migrating}<Loader2 size={14} class="rm-spin" />{:else}<ArrowRightLeft size={14} />{/if}
          {migrating ? '正在迁移…' : '迁移到此目录'}
        </button>
      </div>
      <div class="btn-row">
        <button class="btn" onclick={() => storageApi.openDir().catch((e) => (migrateMsg = { kind: 'err', text: String(e) }))}>
          <FolderOpen size={14} /> 打开目录
        </button>
        {#if storage.isCustom}
          <button class="btn" onclick={useDefaultLocation} disabled={migrating}>
            <RotateCcw size={14} /> 恢复到默认位置
          </button>
        {/if}
        {#if restartHint}
          <button class="btn" onclick={() => storageApi.restart()}>立即重启</button>
        {/if}
      </div>

      {#if migrateMsg}
        <div class="msg" class:ok={migrateMsg.kind === 'ok'} class:err={migrateMsg.kind === 'err'}>
          {migrateMsg.text}
        </div>
      {/if}

      <p class="muted hint">
        迁移只做复制，不会删除原目录。确认新位置能正常使用后，可手动删除旧目录里的
        <code>rustmusic.db</code> 与缓存文件夹以释放空间。
      </p>
    {:else}
      <p class="muted">读取存储信息…</p>
    {/if}
  </section>

  <section class="card">
    <div class="head"><span class="head-ico tone-rose"><LogOut size={16} /></span><h3>窗口与退出</h3></div>
    <div class="setting-row">
      <div>
        <p class="row-title">关闭按钮行为</p>
        <p class="muted">选择点击窗口关闭按钮时的动作。</p>
      </div>
      <div class="options inline">
        <button class="option" class:active={settings?.minimizeToTray === true} onclick={() => toggleMinimize(true)}>最小化到托盘</button>
        <button class="option" class:active={settings?.minimizeToTray === false} onclick={() => toggleMinimize(false)}>直接退出</button>
      </div>
    </div>
    <div class="setting-row">
      <div>
        <p class="row-title">隐藏时挂起界面（省内存）</p>
        <p class="muted">
          窗口收进托盘后让 WebView2 挂起，实测可释放渲染进程与 GPU 侧缓存；恢复时有一帧空白。
          音频播放、托盘与系统媒体控制不受影响。默认关闭。
        </p>
      </div>
      <div class="options inline">
        <button
          class="option"
          class:active={settings?.suspendOnHide === true}
          onclick={() => toggleSuspend(true)}
          aria-label="隐藏时挂起界面：开启"
        >开启</button>
        <button
          class="option"
          class:active={settings?.suspendOnHide !== true}
          onclick={() => toggleSuspend(false)}
          aria-label="隐藏时挂起界面：关闭"
        >关闭</button>
      </div>
    </div>
    <div class="setting-row">
      <div>
        <p class="row-title">
          极致低内存模式（关闭 GPU 硬件加速）
          {#if settings?.lowMemoryActive}
            <span class="badge">已生效</span>
          {/if}
        </p>
        <p class="muted">
          默认开启：启动时关闭 WebView2 GPU 硬件加速，可彻底省去双显卡下约 100+ MB 独立 GPU 进程内存；
          如需极致顺滑的高帧频谱与大窗动画，可关闭此项以启用 GPU 硬件加速。修改后需重启应用生效。
        </p>
        {#if settings && settings.lowMemoryMode !== settings.lowMemoryActive}
          <p class="muted" style="margin-top:6px; color:var(--accent)">
            配置已保存，重启后即可{settings.lowMemoryMode ? '启用极致低内存模式（关闭 GPU）' : '启用 GPU 硬件加速'}。
            <button type="button" class="btn" style="margin-left:8px; height:26px; padding:0 10px; font-size:12px" onclick={restartNow}>
              立即重启生效
            </button>
          </p>
        {/if}
      </div>
      <div class="options inline">
        <button
          class="option"
          class:active={settings?.lowMemoryMode !== false}
          onclick={() => toggleLowMemory(true)}
          aria-label="极致低内存模式：开启"
        >开启</button>
        <button
          class="option"
          class:active={settings?.lowMemoryMode === false}
          onclick={() => toggleLowMemory(false)}
          aria-label="极致低内存模式：关闭"
        >关闭</button>
      </div>
    </div>
    <div class="setting-row">
      <div>
        <p class="row-title">托盘悬停弹出迷你播放器</p>
        <p class="muted">
          默认关闭（不创建迷你窗进程，零内存占用）。需要时可直接点击顶部标题栏「迷你播放器」按钮进入灵动岛模式；
          开启后鼠标悬停在系统托盘图标上也会自动弹出迷你播放器。
        </p>
      </div>
      <div class="options inline">
        <button
          class="option"
          class:active={settings?.miniHoverEnabled === true}
          onclick={() => toggleMiniHover(true)}
          aria-label="托盘悬停弹出迷你播放器：开启"
        >开启</button>
        <button
          class="option"
          class:active={settings?.miniHoverEnabled !== true}
          onclick={() => toggleMiniHover(false)}
          aria-label="托盘悬停弹出迷你播放器：关闭"
        >关闭</button>
      </div>
    </div>
    <div class="setting-row">
      <div>
        <p class="row-title">退出行为</p>
        <p class="muted">托盘菜单"退出"始终完全退出应用。</p>
      </div>
      <span class="value">完全退出</span>
    </div>
    <div class="btn-row">
      <button class="btn" onclick={() => playerApi.enterMiniIsland().catch((e) => (error = String(e)))}>
        <Minimize2 size={14} /> 切换为灵动岛迷你播放器
      </button>
      <button class="btn" onclick={() => systemApi.minimizeToTray().catch((e) => (error = String(e)))}>
        <Minus size={14} /> 立即最小化到托盘
      </button>
    </div>
  </section>

  <section class="card">
    <div class="head"><span class="head-ico tone-indigo"><Volume2 size={16} /></span><h3>音频输出</h3></div>
    <div class="setting-row">
      <div>
        <p class="row-title">输出设备</p>
        <p class="muted">
          切换播放会自动从原位置继续（不同设备的采样率不同，需要重开当前曲）。
          设备被拔掉时自动回退到系统默认。
        </p>
      </div>
      <select
        class="device-select"
        value={currentDeviceId}
        onchange={(e) => changeDevice((e.currentTarget as HTMLSelectElement).value)}
        aria-label="音频输出设备"
      >
        <option value="">系统默认</option>
        {#each devices as device (device.id)}
          <option value={device.id}>{device.name}{device.isDefault ? '（默认）' : ''}</option>
        {/each}
      </select>
    </div>
    <div class="setting-row">
      <div>
        <p class="row-title">云端播放音质（酷狗曲库）</p>
        <p class="muted">
          选择酷狗在线试听与缓存的首选音质；若当前歌曲或账号权益不支持所选高音质，会自动平滑降级以确保可播。
        </p>
      </div>
      <div class="options inline">
        {#each audioQualityOptions as q (q.value)}
          <button
            class="option"
            class:active={(settings?.audioQuality ?? '128') === q.value}
            onclick={() => changeAudioQuality(q.value)}
            title={q.desc}
          >{q.label}</button>
        {/each}
      </div>
    </div>
    <div class="setting-row">
      <div>
        <p class="row-title">云端播放音质（网易云曲库）</p>
        <p class="muted">
          选择网易云在线试听与缓存的首选音质（标准 / 极高 320k / 无损 FLAC / Hi-Res）；权益不足时自动逐级回退，不同音质独立缓存。
        </p>
      </div>
      <div class="options inline">
        {#each neteaseAudioQualityOptions as q (q.value)}
          <button
            class="option"
            class:active={(settings?.neteaseAudioQuality ?? '128') === q.value}
            onclick={() => changeNeteaseAudioQuality(q.value)}
            title={q.desc}
          >{q.label}</button>
        {/each}
      </div>
    </div>
    <div class="setting-row">
      <div>
        <p class="row-title">响度归一化（ReplayGain）</p>
        <p class="muted">
          按标签里的 ReplayGain 增益统一不同专辑的响度，并对峰值做限制避免削波。
          只有带 ReplayGain 标签的文件会受影响；切换立即对当前曲生效。
        </p>
      </div>
      <div class="options inline">
        <button class="option" class:active={settings?.replaygainMode === 'off'} onclick={() => changeReplaygain('off')}>关闭</button>
        <button class="option" class:active={settings?.replaygainMode === 'track'} onclick={() => changeReplaygain('track')}>单曲</button>
        <button class="option" class:active={settings?.replaygainMode === 'album'} onclick={() => changeReplaygain('album')}>专辑</button>
      </div>
    </div>
    {#if deviceError}<p class="err">{deviceError}</p>{/if}
  </section>

  <section class="card">
    <div class="head"><span class="head-ico tone-teal"><FolderOpen size={16} /></span><h3>音乐库</h3></div>
    <div class="setting-row">
      <div>
        <p class="row-title">目录变化自动扫描</p>
        <p class="muted">
          监听已添加的音乐目录，文件增删改后 3 秒自动增量扫描（一次复制会合并成一次扫描）。
          关闭后只能手动点「扫描音乐」。
        </p>
      </div>
      <div class="options inline">
        <button
          class="option"
          class:active={settings?.watchMusicDirs === true}
          onclick={() => toggleWatch(true)}
        >开启</button>
        <button
          class="option"
          class:active={settings?.watchMusicDirs === false}
          onclick={() => toggleWatch(false)}
        >关闭</button>
      </div>
    </div>
    <div class="setting-row">
      <div>
        <p class="row-title">续播上次进度</p>
        <p class="muted">
          点播某一首时跳回上次听到的位置（听过 30 秒以上才生效，离结尾不到 15 秒按从头播）。
          自动连播与「下一首」不受影响。
        </p>
      </div>
      <div class="options inline">
        <button class="option" class:active={settings?.resumePosition === true} onclick={() => toggleResume(true)}>开启</button>
        <button class="option" class:active={settings?.resumePosition === false} onclick={() => toggleResume(false)}>关闭</button>
      </div>
    </div>
    <div class="setting-row">
      <div>
        <p class="row-title">已隐藏的文件</p>
        <p class="muted">
          从音乐库移除但保留了磁盘文件的路径（共 {hiddenCount} 个），扫描时会跳过。
          恢复后这些文件会被重新导入。
        </p>
      </div>
      <button class="btn" onclick={restoreHidden} disabled={restoring || hiddenCount === 0}>
        {restoring ? '恢复中…' : '恢复并重新扫描'}
      </button>
    </div>
  </section>

  <section class="card">
    <div class="head"><span class="head-ico tone-indigo"><SlidersHorizontal size={16} /></span><h3>均衡器</h3></div>
    <div class="setting-row">
      <div>
        <p class="row-title">10 段均衡（RBJ 峰值滤波）</p>
        <p class="muted">
          在音频回调里逐样本滤波，零分配、零加锁。提升频段时会自动整体预衰减同等量，避免削波；
          关闭即旁路，不参与任何运算。
        </p>
      </div>
      <div class="options inline">
        <button class="option" class:active={eqEnabled} onclick={() => setEqEnabled(true)}>启用</button>
        <button class="option" class:active={!eqEnabled} onclick={() => setEqEnabled(false)}>旁路</button>
      </div>
    </div>
    <div class="eq-presets">
      {#each EQ_PRESETS as preset (preset.name)}
        <button
          class="option"
          class:active={eqEnabled && eqGains.every((g, i) => g === preset.gains[i])}
          onclick={() => applyEqPreset(preset.gains)}
        >{preset.name}</button>
      {/each}
      <button class="option" onclick={() => applyEqPreset(new Array(10).fill(0))}>重置</button>
    </div>
    <div class="eq-bands" class:bypassed={!eqEnabled}>
      {#each eqBands as band, i (band)}
        {@const gain = eqGains[i] ?? 0}
        {@const pct = ((gain + eqMax) / (2 * eqMax)) * 100}
        {@const fillBottom = gain >= 0 ? 50 : pct}
        {@const fillHeight = Math.abs(pct - 50)}
        <div class="eq-band">
          <span class="eq-db" class:nonzero={gain !== 0}>{gain > 0 ? '+' : ''}{gain.toFixed(0)}</span>
          <div class="eq-slider">
            <div class="eq-rail" aria-hidden="true">
              <div class="eq-zero"></div>
              <div class="eq-track">
                <div class="eq-fill" style="bottom:{fillBottom}%;height:{fillHeight}%"></div>
              </div>
              <div class="eq-thumb" style="bottom:{pct}%"></div>
            </div>
            <input
              type="range"
              min={-eqMax}
              max={eqMax}
              step="1"
              value={gain}
              aria-label={`${formatEqFreq(band)} 赫兹增益`}
              oninput={(e) => setEqGain(i, Number((e.currentTarget as HTMLInputElement).value))}
            />
          </div>
          <span class="eq-freq">{formatEqFreq(band)}</span>
        </div>
      {/each}
    </div>
  </section>

  <section class="card">
    <div class="head"><span class="head-ico tone-rose"><Timer size={16} /></span><h3>睡眠定时器</h3></div>
    <div class="setting-row">
      <div>
        <p class="row-title">到点自动暂停</p>
        <p class="muted">
          适合睡前听歌：到点后暂停播放并清空定时，不会影响托盘与系统媒体控制。
          {#if sleepRemaining > 0}
            当前剩余 <strong>{formatRemaining(sleepRemaining)}</strong>。
          {:else}
            当前未启用。
          {/if}
        </p>
      </div>
      <div class="options inline">
        <button class="option" class:active={sleepRemaining === 0} onclick={() => chooseSleep(null)}>关闭</button>
        {#each [15, 30, 60, 90] as minutes (minutes)}
          <button
            class="option"
            class:active={sleepChoice === minutes}
            onclick={() => chooseSleep(minutes)}
          >{minutes} 分钟</button>
        {/each}
      </div>
    </div>
  </section>

  <section class="card">
    <div class="head"><span class="head-ico tone-teal"><Keyboard size={16} /></span><h3>全局快捷键</h3></div>
    <p class="muted">以下快捷键在应用后台时同样有效。</p>
    <div class="shortcut-list">
      {#each DEFAULT_SHORTCUTS as sc (sc.keys)}
        <div class="shortcut-row">
          <span>{sc.action}</span>
          <kbd>{sc.keys}</kbd>
        </div>
      {/each}
    </div>
  </section>

  <section class="card">
    <div class="head"><span class="head-ico tone-indigo"><Mic2 size={16} /></span><h3>系统媒体控制</h3></div>
    <p class="muted">已接入 Windows 系统媒体控制（SMTC）：音量浮层、锁屏与蓝牙耳机按键都能控制播放，并显示歌曲名、歌手、专辑与封面。</p>
    <p class="muted">任务栏缩略图提供「上一首 / 播放暂停 / 下一首」三个原生按钮；隐藏主窗口后这些控制仍然可用。</p>
  </section>
</div>

<style>
  .settings-page {
    max-width: 860px;
    gap: 16px;
  }
  .head {
    display: flex;
    align-items: center;
    gap: 10px;
    margin-bottom: 10px;
  }
  .head-ico {
    width: 30px;
    height: 30px;
    border-radius: var(--r-sm);
    display: grid;
    place-items: center;
    flex-shrink: 0;
  }
  .head-ico.tone-indigo {
    background: var(--accent-soft);
    color: var(--accent);
  }
  .head-ico.tone-rose {
    background: var(--rose-soft);
    color: var(--rose);
  }
  .head-ico.tone-teal {
    background: var(--teal-soft);
    color: var(--teal);
  }
  .head h3 {
    margin: 0;
    font-size: 15.5px;
    font-weight: 650;
    letter-spacing: -0.01em;
  }
  .options {
    display: flex;
    gap: 6px;
    margin-top: 14px;
    flex-wrap: wrap;
  }
  .options.inline {
    margin-top: 0;
    flex-shrink: 0;
  }
  .option {
    padding: 6px 14px;
    font-size: 12.5px;
    font-weight: 550;
    border-radius: var(--r-full);
    border: 1px solid var(--border-soft);
    background: var(--panel-hover);
    color: var(--text-muted);
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease),
      border-color var(--t-fast) var(--ease);
  }
  .option:hover {
    background: var(--selected);
    color: var(--text);
  }
  .option.active {
    background: var(--accent-soft);
    color: var(--accent);
    border-color: var(--accent-border);
    font-weight: 650;
  }
  .setting-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    padding: 14px 0;
    border-bottom: 1px solid var(--divider);
    flex-wrap: wrap;
  }
  .setting-row:last-of-type {
    border-bottom: none;
    padding-bottom: 4px;
  }
  .row-title {
    margin: 0 0 4px;
    font-size: 13px;
    font-weight: 600;
  }
  .value {
    font-size: 12px;
    color: var(--text-muted);
  }
  .shortcut-list {
    margin-top: 14px;
    border: 1px solid var(--border-soft);
    border-radius: var(--r-md);
    overflow: hidden;
  }
  .shortcut-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 10px 14px;
    border-bottom: 1px solid var(--divider);
    font-size: 13px;
  }
  .shortcut-row:last-child {
    border-bottom: none;
  }
  kbd {
    padding: 3px 9px;
    border-radius: var(--r-xs);
    background: var(--panel-hover);
    border: 1px solid var(--border);
    font-size: 11px;
    font-family: inherit;
    font-weight: 500;
    color: var(--text-muted);
  }
  .badge {
    padding: 2px 8px;
    border-radius: var(--r-full);
    background: var(--accent-soft);
    color: var(--accent);
    font-size: 11px;
    font-weight: 600;
  }
  .path-box {
    margin-top: 14px;
    padding: 10px 13px;
    border: 1px solid var(--border-soft);
    border-radius: var(--r-md);
    background: var(--bg);
  }
  .path-label {
    display: block;
    font-size: 11px;
    color: var(--text-muted);
    margin-bottom: 4px;
  }
  .path {
    font-size: 12px;
    word-break: break-all;
  }
  .usage {
    display: flex;
    gap: 16px;
    margin-top: 10px;
    font-size: 12px;
    color: var(--text-muted);
    flex-wrap: wrap;
    font-variant-numeric: tabular-nums;
  }
  .usage strong {
    color: var(--text);
  }
  .migrate-row {
    display: flex;
    gap: 8px;
    margin-top: 14px;
    flex-wrap: wrap;
    align-items: center;
  }
  .path-input {
    flex: 1;
    min-width: 220px;
    height: 34px;
  }
  .btn-row {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
    margin-top: 10px;
  }
  .cache-list {
    margin-top: 12px;
    border: 1px solid var(--border-soft);
    border-radius: var(--r-md);
    overflow: hidden;
  }
  .cache-row {
    display: grid;
    grid-template-columns: 1fr auto 64px;
    align-items: center;
    gap: 10px;
    padding: 9px 13px;
    border-bottom: 1px solid var(--divider);
    font-size: 12.5px;
  }
  .cache-row:last-child {
    border-bottom: none;
  }
  .cache-name {
    color: var(--text);
  }
  .cache-size {
    color: var(--text-muted);
    font-variant-numeric: tabular-nums;
  }
  .cache-keep {
    color: var(--text-faint);
    font-size: 11px;
    text-align: center;
  }
  .link-btn {
    border: none;
    background: transparent;
    color: var(--accent);
    font-size: 12px;
    font-weight: 500;
    cursor: pointer;
    padding: 3px 6px;
    border-radius: var(--r-xs);
    transition: background var(--t-fast) var(--ease);
  }
  .link-btn:hover:not(:disabled) {
    background: var(--accent-soft);
  }
  .link-btn:disabled {
    color: var(--text-muted);
    cursor: default;
    opacity: 0.5;
  }
  .cache-actions {
    display: flex;
    align-items: center;
    gap: 10px;
    margin-top: 12px;
    flex-wrap: wrap;
  }
  .small {
    font-size: 11.5px;
  }
  .msg {
    margin-top: 12px;
    padding: 10px 12px;
    border-radius: var(--r-md);
    font-size: 12px;
    line-height: 1.5;
  }
  .msg.ok {
    border: 1px solid var(--success-border);
    background: var(--success-soft);
    color: var(--success-text);
  }
  .msg.err {
    border: 1px solid var(--danger-border);
    background: var(--danger-soft);
    color: var(--danger-text);
  }
  .err {
    margin: 10px 0 0;
    font-size: 12px;
    color: var(--danger-text);
  }
  .hint {
    margin-top: 12px;
    font-size: 12px;
    line-height: 1.6;
  }
  .hint code {
    background: var(--panel-hover);
    padding: 1px 6px;
    border-radius: var(--r-xs);
  }
  /* 悬浮保存提示：避免插入文档流时把整页设置项向下推造成跳动 */
  .saved {
    position: fixed;
    left: 50%;
    bottom: calc(var(--player-h) + 16px);
    transform: translateX(-50%);
    z-index: 65;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 7px 14px;
    border-radius: var(--r-full);
    border: 1px solid var(--success-border);
    background: var(--panel);
    color: var(--success-text);
    font-size: 12px;
    font-weight: 500;
    box-shadow: var(--shadow-md);
    animation: toast-in var(--t-base) var(--ease);
  }
  .device-select {
    min-width: 220px;
    max-width: 320px;
    height: 36px;
    padding: 0 11px;
    border: 1px solid var(--border);
    border-radius: var(--r-md);
    background: var(--input-bg);
    color: var(--text);
    font-size: 12.5px;
    outline: none;
    cursor: pointer;
    transition: border-color var(--t-fast) var(--ease), box-shadow var(--t-fast) var(--ease);
  }
  .device-select:hover {
    border-color: var(--text-faint);
  }
  .device-select:focus {
    border-color: var(--accent);
    box-shadow: var(--focus-ring);
  }

  /* 风格皮肤卡片网格 */
  .style-section {
    padding: 14px 0;
    border-bottom: 1px solid var(--divider);
  }
  .style-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(220px, 1fr));
    gap: 10px;
    margin-top: 10px;
  }
  .style-card {
    position: relative;
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 10px 12px;
    border-radius: var(--r-md);
    border: 1px solid var(--border-soft);
    background: var(--bg);
    color: var(--text);
    text-align: left;
    cursor: pointer;
    transition: border-color var(--t-fast) var(--ease), background var(--t-fast) var(--ease),
      transform var(--t-fast) var(--ease);
  }
  .style-card:hover {
    border-color: var(--border);
    background: var(--panel-hover);
    transform: translateY(-1px);
  }
  .style-card.active {
    border-color: var(--accent-border);
    background: var(--accent-soft);
  }
  .style-swatch {
    position: relative;
    width: 42px;
    height: 36px;
    flex-shrink: 0;
    border-radius: var(--r-sm);
    border: 1px solid rgba(255, 255, 255, 0.14);
    overflow: hidden;
    display: flex;
    flex-direction: column;
    justify-content: space-between;
    padding: 6px;
  }
  .swatch-orb {
    width: 12px;
    height: 12px;
    border-radius: 50%;
  }
  .swatch-bar {
    width: 100%;
    height: 4px;
    border-radius: var(--r-full);
    opacity: 0.85;
  }
  .style-meta {
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .style-name {
    font-size: 13px;
    font-weight: 650;
  }
  .style-desc {
    font-size: 11px;
    color: var(--text-muted);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .style-check {
    margin-left: auto;
    width: 22px;
    height: 22px;
    flex-shrink: 0;
    border-radius: 50%;
    display: grid;
    place-items: center;
    background: var(--accent);
    color: var(--accent-contrast);
  }

  /* 均衡器：10 列精确等分网格 + 数学对齐垂直推子（彻底消除 rotate 造成的错位） */
  .eq-presets {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    margin: 6px 0 14px;
  }
  .eq-bands {
    display: grid;
    grid-template-columns: repeat(10, minmax(0, 1fr));
    gap: 6px;
    padding: 16px 12px 14px;
    border-radius: var(--r-md);
    border: 1px solid var(--border-soft);
    background: var(--bg);
    transition: opacity var(--t-base) var(--ease);
  }
  .eq-bands.bypassed {
    opacity: 0.45;
  }
  .eq-band {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 10px;
    min-width: 0;
  }
  .eq-db {
    font-size: 11px;
    font-weight: 600;
    height: 18px;
    line-height: 18px;
    color: var(--text-faint);
    font-variant-numeric: tabular-nums;
  }
  .eq-db.nonzero {
    color: var(--accent);
  }
  .eq-freq {
    font-size: 11px;
    font-weight: 550;
    color: var(--text-muted);
    font-variant-numeric: tabular-nums;
  }
  .eq-slider {
    position: relative;
    width: 32px;
    height: 140px;
    flex-shrink: 0;
  }
  .eq-rail {
    position: absolute;
    left: 0;
    right: 0;
    top: 7.5px;
    bottom: 7.5px;
    pointer-events: none;
  }
  .eq-zero {
    position: absolute;
    left: 2px;
    right: 2px;
    top: 50%;
    height: 1px;
    background: var(--border);
  }
  .eq-track {
    position: absolute;
    left: 50%;
    top: 0;
    bottom: 0;
    width: 4px;
    transform: translateX(-50%);
    border-radius: var(--r-full);
    background: color-mix(in srgb, var(--text-faint) 24%, transparent);
    overflow: hidden;
  }
  .eq-fill {
    position: absolute;
    left: 0;
    right: 0;
    border-radius: var(--r-full);
    background: linear-gradient(180deg, var(--accent-2) 0%, var(--accent) 100%);
  }
  .eq-thumb {
    position: absolute;
    left: 50%;
    width: 15px;
    height: 15px;
    border-radius: 50%;
    background: #ffffff;
    border: 2.5px solid var(--accent);
    box-shadow: 0 2px 7px rgba(0, 0, 0, 0.34);
    transform: translate(-50%, 50%);
    transition: transform var(--t-fast) var(--ease), box-shadow var(--t-fast) var(--ease);
  }
  .eq-slider:hover .eq-thumb {
    transform: translate(-50%, 50%) scale(1.14);
  }
  .eq-slider:has(input:focus-visible) .eq-thumb {
    box-shadow: var(--focus-ring), 0 2px 7px rgba(0, 0, 0, 0.34);
  }
  .eq-slider input {
    position: absolute;
    top: 50%;
    left: 50%;
    width: 140px;
    height: 30px;
    margin: 0;
    transform: translate(-50%, -50%) rotate(-90deg);
    opacity: 0;
    cursor: pointer;
    z-index: 2;
  }
  .eq-slider input::-webkit-slider-thumb {
    -webkit-appearance: none;
    width: 15px;
    height: 15px;
  }

  /* 在线更新与测速面板 */
  .update-hero {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    flex-wrap: wrap;
    padding: 12px 14px;
    margin: 4px 0 8px;
    border-radius: var(--r-md);
    border: 1px solid var(--border-soft);
    background: var(--bg);
  }
  .update-summary {
    min-width: 0;
    flex: 1;
  }
  .update-actions {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }
  .mirror-row {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-top: 8px;
  }
  .probe-panel {
    margin-top: 12px;
    padding: 12px 14px;
    border-radius: var(--r-md);
    border: 1px solid var(--border-soft);
    background: var(--bg);
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .probe-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }
  .probe-title {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 12.5px;
    font-weight: 600;
    color: var(--text);
  }
  .probe-winner {
    font-size: 11px;
    font-weight: 550;
    padding: 2px 8px;
    border-radius: var(--r-full);
    background: var(--accent-soft);
    color: var(--accent);
  }
  .probe-list {
    display: flex;
    flex-direction: column;
    gap: 5px;
  }
  .probe-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-wrap: wrap;
    padding: 7px 10px;
    border-radius: var(--r-sm);
    border: 1px solid var(--border-soft);
    background: var(--panel);
    font-size: 12px;
  }
  .probe-row.winner {
    border-color: var(--accent-border);
    background: color-mix(in srgb, var(--accent-soft) 45%, var(--panel));
  }
  .probe-main {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
  }
  .probe-name {
    font-weight: 600;
  }
  .probe-kind {
    font-size: 10.5px;
    padding: 1px 6px;
    border-radius: var(--r-full);
    background: var(--panel-hover);
    color: var(--text-muted);
  }
  .probe-star {
    font-size: 10.5px;
    font-weight: 650;
    padding: 1px 7px;
    border-radius: var(--r-full);
    background: var(--accent);
    color: var(--accent-contrast);
  }
  .probe-metrics {
    display: inline-flex;
    align-items: center;
    gap: 10px;
    font-size: 11.5px;
  }
  .metric-ms {
    font-weight: 650;
    color: var(--text);
  }
  .metric-ms.fast {
    color: var(--success-text);
  }
  .metric-muted {
    color: var(--text-faint);
  }
  .metric-stab {
    padding: 1px 7px;
    border-radius: var(--r-full);
    background: var(--panel-hover);
    color: var(--text-muted);
    font-size: 11px;
    font-weight: 600;
  }
  .metric-stab.high {
    background: var(--success-soft);
    color: var(--success-text);
  }
  .metric-stab.low {
    background: var(--warning-soft);
    color: var(--warning-text);
  }
  .metric-err {
    color: var(--danger-text);
    font-size: 11.5px;
  }
  .probe-empty {
    margin: 0;
    font-size: 12px;
    color: var(--text-muted);
  }
  .probe-foot {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 11px;
    color: var(--text-faint);
  }
  @media (max-width: 640px) {
    .eq-bands {
      overflow-x: auto;
      grid-template-columns: repeat(10, 44px);
    }
  }
</style>
