<script lang="ts">
  import { onMount } from 'svelte';
  import { Palette, LogOut, Mic2, Keyboard, Check, Minus, HardDrive, FolderOpen, ArrowRightLeft, Loader2, RotateCcw, Trash2, Timer, SlidersHorizontal, Volume2 } from '@lucide/svelte';
  import { listen } from '@tauri-apps/api/event';
  import { systemApi, DEFAULT_SHORTCUTS, type AppSettings } from '../services/system';
  import { storageApi, formatBytes, type StorageInfo } from '../services/storage';
  import { libraryApi } from '../services/library';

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
    void loadHidden();
    void loadDevices();
    systemApi
      .getEqMeta()
      .then((m) => {
        if (m.bands.length) eqBands = m.bands;
        eqMax = m.maxGainDb;
      })
      .catch(() => {});
    systemApi
      .getEqSettings()
      .then((s) => {
        eqEnabled = s.enabled;
        eqGains = [...s.gains];
      })
      .catch(() => {});
    // 启动时可能已经有一个在跑的定时器（设置页关掉再打开）
    systemApi.getSleepTimer().then((s) => (sleepRemaining = s)).catch(() => {});
    // 本地每秒递减；后端到点会发事件把剩余时间归零，两者不会打架
    const tick = setInterval(() => {
      if (sleepRemaining > 0) sleepRemaining = Math.max(0, sleepRemaining - 1);
    }, 1000);
    let unlisten: (() => void) | null = null;
    listen<{ active: boolean; remainingSecs: number }>('sleep-timer', (e) => {
      sleepRemaining = e.payload.remainingSecs;
      if (!e.payload.active) sleepChoice = null;
    })
      .then((un) => (unlisten = un))
      .catch(() => {});
    return () => {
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

  function flashSaved() {
    saved = true;
    setTimeout(() => (saved = false), 1500);
  }

  function applyThemeLocal(theme: string) {
    const dark = theme === 'dark' || (theme === 'system' && window.matchMedia('(prefers-color-scheme: dark)').matches);
    document.documentElement.dataset.theme = dark ? 'dark' : 'light';
    localStorage.setItem('rustmusic-theme', theme);
  }

  async function chooseTheme(theme: string) {
    if (!settings) return;
    settings.theme = theme;
    applyThemeLocal(theme);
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

  onMount(() => {
    void load();
    void loadStorage();
  });
</script>

<div class="settings-page">
  {#if error}
    <div class="error">{error}</div>
  {/if}
  {#if saved}<div class="saved"><Check size={14} /> 已保存</div>{/if}

  <section class="card">
    <div class="head"><Palette size={18} /><h3>外观主题</h3></div>
    <p class="muted">选择应用主题。深色/浅色主题影响整个界面。</p>
    <div class="options">
      {#each themeOptions as opt (opt.value)}
        <button class="option" class:active={settings?.theme === opt.value} onclick={() => chooseTheme(opt.value)}>
          {opt.label}
        </button>
      {/each}
    </div>
  </section>

  <section class="card">
    <div class="head">
      <HardDrive size={18} /><h3>存储位置</h3>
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
          class="path-input"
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
    <div class="head"><LogOut size={18} /><h3>窗口与退出</h3></div>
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
        <p class="row-title">退出行为</p>
        <p class="muted">托盘菜单"退出"始终完全退出应用。</p>
      </div>
      <span class="value">完全退出</span>
    </div>
    <button class="btn" onclick={() => systemApi.minimizeToTray().catch((e) => (error = String(e)))}>
      <Minus size={14} /> 立即最小化到托盘
    </button>
  </section>

  <section class="card">
    <div class="head"><Volume2 size={18} /><h3>音频输出</h3></div>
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
    <div class="head"><FolderOpen size={18} /><h3>音乐库</h3></div>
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
    <div class="head"><SlidersHorizontal size={18} /><h3>均衡器</h3></div>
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
        <div class="eq-band">
          <span class="eq-db">{(eqGains[i] ?? 0) > 0 ? '+' : ''}{(eqGains[i] ?? 0).toFixed(0)}</span>
          <div class="eq-slider">
            <input
              type="range"
              min={-eqMax}
              max={eqMax}
              step="1"
              value={eqGains[i] ?? 0}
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
    <div class="head"><Timer size={18} /><h3>睡眠定时器</h3></div>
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
    <div class="head"><Keyboard size={18} /><h3>全局快捷键</h3></div>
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
    <div class="head"><Mic2 size={18} /><h3>系统媒体控制</h3></div>
    <p class="muted">已接入 Windows 系统媒体控制（SMTC）：音量浮层、锁屏与蓝牙耳机按键都能控制播放，并显示歌曲名、歌手、专辑与封面。</p>
    <p class="muted">任务栏缩略图提供「上一首 / 播放暂停 / 下一首」三个原生按钮；隐藏主窗口后这些控制仍然可用。</p>
  </section>
</div>

<style>
  .settings-page { display: flex; flex-direction: column; gap: 16px; max-width: 760px; margin: 0 auto; }
  .head { display: flex; align-items: center; gap: 8px; margin-bottom: 8px; }
  .head h3 { margin: 0; font-size: 15px; }
  .options { display: flex; gap: 8px; margin-top: 14px; flex-wrap: wrap; }
  .options.inline { margin-top: 0; }
  .option { padding: 7px 14px; font-size: 13px; border-radius: 10px; border: 1px solid transparent; background: var(--panel-hover); color: var(--text-muted); cursor: pointer; transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease), box-shadow var(--t-fast) var(--ease); }
  .option:hover { background: var(--selected); color: var(--text); }
  .option.active { background: var(--accent-soft); color: var(--accent); border-color: transparent; font-weight: 600; box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--accent) 45%, transparent); }
  .setting-row { display: flex; align-items: center; justify-content: space-between; gap: 16px; padding: 14px 0; border-bottom: 1px solid var(--divider); }
  .row-title { margin: 0 0 4px; font-size: 13px; font-weight: 500; }
  .value { font-size: 12px; color: var(--text-muted); }
  .shortcut-list { margin-top: 14px; border: 1px solid var(--border-soft); border-radius: var(--r-md); overflow: hidden; }
  .shortcut-row { display: flex; align-items: center; justify-content: space-between; padding: 10px 14px; border-bottom: 1px solid var(--divider); font-size: 13px; }
  .shortcut-row:last-child { border-bottom: none; }
  kbd { padding: 3px 8px; border-radius: 8px; background: var(--panel-hover); border: 1px solid var(--border-soft); font-size: 11px; font-family: inherit; color: var(--text-muted); }
  .badge { padding: 1px 8px; border-radius: 999px; background: var(--accent-soft); color: var(--accent); font-size: 11px; font-weight: 600; }
  .path-box { margin-top: 14px; padding: 10px 12px; border: 1px solid var(--border-soft); border-radius: var(--r-md); background: var(--bg); }
  .path-label { display: block; font-size: 11px; color: var(--text-muted); margin-bottom: 4px; }
  .path { font-size: 12px; word-break: break-all; }
  .usage { display: flex; gap: 16px; margin-top: 10px; font-size: 12px; color: var(--text-muted); flex-wrap: wrap; }
  .usage strong { color: var(--text); }
  .migrate-row { display: flex; gap: 8px; margin-top: 14px; flex-wrap: wrap; }
  .path-input { flex: 1; min-width: 220px; padding: 8px 12px; font-size: 13px; border: 1px solid var(--border-soft); border-radius: 10px; background: var(--bg); color: var(--text); outline: none; }
  .path-input:focus { border-color: var(--accent); }
  .btn-row { display: flex; gap: 8px; flex-wrap: wrap; }
  .cache-list { margin-top: 12px; border: 1px solid var(--border-soft); border-radius: var(--r-md); overflow: hidden; }
  .cache-row { display: grid; grid-template-columns: 1fr auto 64px; align-items: center; gap: 10px; padding: 8px 12px; border-bottom: 1px solid var(--divider); font-size: 12px; }
  .cache-row:last-child { border-bottom: none; }
  .cache-name { color: var(--text); }
  .cache-size { color: var(--text-muted); font-variant-numeric: tabular-nums; }
  .cache-keep { color: var(--text-muted); font-size: 11px; text-align: center; }
  .link-btn { border: none; background: transparent; color: var(--accent); font-size: 12px; cursor: pointer; padding: 2px 4px; border-radius: 6px; }
  .link-btn:hover:not(:disabled) { background: var(--accent-soft); }
  .link-btn:disabled { color: var(--text-muted); cursor: default; opacity: 0.6; }
  .cache-actions { display: flex; align-items: center; gap: 10px; margin-top: 10px; flex-wrap: wrap; }
  .cache-actions .btn { margin-top: 0; }
  .small { font-size: 11px; }
  .msg { margin-top: 12px; padding: 10px 12px; border-radius: 8px; font-size: 12px; line-height: 1.5; }
  .msg.ok { background: #dcfce7; color: #166534; }
  .msg.err { background: #fee2e2; color: #991b1b; }
  .hint { margin-top: 12px; }
  .hint code { background: var(--panel-hover); padding: 1px 5px; border-radius: 4px; }
  .error { padding: 10px 14px; border-radius: 8px; background: #fee2e2; color: #991b1b; font-size: 12px; }
  .saved { display: flex; align-items: center; gap: 6px; padding: 10px 14px; border-radius: 8px; background: #dcfce7; color: #166534; font-size: 12px; }
  .device-select {
    min-width: 220px; max-width: 320px; padding: 7px 10px;
    border: 1px solid var(--border); border-radius: 8px;
    background: var(--panel); color: var(--text); font-size: 12.5px;
  }

  /* 均衡器：10 段竖排滑块（旋转 90°，避免依赖各浏览器对垂直 range 的支持差异） */
  .eq-presets { display: flex; flex-wrap: wrap; gap: 6px; margin: 4px 0 14px; }
  .eq-bands { display: flex; justify-content: space-between; gap: 4px; padding: 6px 4px 0; }
  .eq-bands.bypassed { opacity: 0.55; }
  .eq-band { display: flex; flex-direction: column; align-items: center; gap: 6px; min-width: 30px; }
  .eq-db { font-size: 10.5px; color: var(--text-muted); font-variant-numeric: tabular-nums; }
  .eq-freq { font-size: 10px; color: var(--text-muted); }
  .eq-slider { width: 30px; height: 120px; display: grid; place-items: center; }
  .eq-slider input {
    -webkit-appearance: none;
    appearance: none;
    width: 120px;
    height: 4px;
    transform: rotate(-90deg);
    background: var(--border);
    border-radius: 999px;
    cursor: pointer;
  }
  .eq-slider input::-webkit-slider-thumb {
    -webkit-appearance: none;
    appearance: none;
    width: 12px;
    height: 12px;
    border-radius: 50%;
    background: var(--accent);
    box-shadow: 0 1px 3px rgba(0, 0, 0, 0.25);
  }
</style>
