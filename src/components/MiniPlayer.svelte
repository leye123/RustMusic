<script lang="ts">
  import { onMount } from 'svelte';
  import { getCurrentWindow } from '@tauri-apps/api/window';
  import {
    Play, Pause, SkipBack, SkipForward, Music2,
    Shuffle, Repeat, Repeat1, ArrowRightLeft,
    Volume2, Volume1, VolumeX, Pin, Maximize2, X, Heart,
    ChevronDown, ChevronUp,
  } from '@lucide/svelte';
  import { playerApi, type MiniModeState } from '../services/player';
  import { manageApi } from '../services/manage';
  import { playerStore } from '../stores/player.svelte';
  import { systemApi } from '../services/system';
  import { formatDuration, type PlayMode } from '../types/music';

  const appWindow = getCurrentWindow();

  let ps = $derived(playerStore.state);
  const positionSec = $derived(ps.positionMs / 1000);
  const durationSec = $derived(Math.max(ps.durationMs / 1000, 0));
  const cover = $derived(playerStore.currentCover);

  // ---- 灵动岛模式状态（首帧按窗口高度推断，彻底消除 58px 胶囊闪现大卡片）----
  let mode = $state<MiniModeState>({
    island: true,
    expanded: typeof window !== 'undefined' ? window.innerHeight >= 140 : false,
  });
  const isPill = $derived(mode.island && !mode.expanded);

  let lastPillDownAt = 0;

  async function setExpanded(expanded: boolean) {
    try {
      mode = await playerApi.setMiniExpanded(expanded);
      if (!expanded) pinned = false;
    } catch {
      /* ignore */
    }
  }

  // ---- 进度条拖动状态 ----
  let dragging = $state(false);
  let dragValue = $state(0);
  /// 标记尚未提交的拖动：避免 window.pointerup 先把 dragging 置回 false 导致 change 跳过提交
  let pendingSeek = false;

  // ---- 音量拖动状态 ----
  let volDragging = $state(false);
  let volValue = $state(80);
  let pendingVol = false;

  // ---- 桌面固定状态 ----
  let pinned = $state(false);

  // ---- 本地收藏快捷状态（仅针对纯本地音频启用，排除已物化进歌单的云端曲目） ----
  let isFav = $state(false);
  let isLocalSong = $state(false);
  let favBusy = $state(false);
  let favSeq = 0;

  $effect(() => {
    const id = ps.currentSongId;
    const seq = ++favSeq;
    if (id === null || id <= 0) {
      isLocalSong = false;
      isFav = false;
      return;
    }
    void (async () => {
      try {
        const song = await playerApi.getCurrentSong();
        if (seq !== favSeq) return;
        if (!song || song.sourceType !== 'local') {
          isLocalSong = false;
          isFav = false;
          return;
        }
        isLocalSong = true;
        const res = await manageApi.isFavorite(id);
        if (seq === favSeq) isFav = res;
      } catch {
        if (seq === favSeq) {
          isLocalSong = false;
          isFav = false;
        }
      }
    })();
  });

  async function toggleFavorite() {
    const id = ps.currentSongId;
    if (id === null || id <= 0 || !isLocalSong || favBusy) return;
    favBusy = true;
    const next = !isFav;
    isFav = next;
    try {
      if (next) await manageApi.addFavorite(id, 'local');
      else await manageApi.removeFavorite(id);
    } catch {
      isFav = !next;
    } finally {
      favBusy = false;
    }
  }

  async function interact(value: boolean) {
    try {
      await playerApi.setMiniInteracting(value);
    } catch {
      /* 面板已关闭时忽略 */
    }
  }

  // ---- 进度条交互 ----
  function startSeekDrag() {
    dragging = true;
    pendingSeek = true;
    dragValue = Math.floor(positionSec);
    void interact(true);
  }

  function onSeekInput(e: Event) {
    dragValue = Number((e.currentTarget as HTMLInputElement).value);
  }

  async function commitSeekDrag() {
    if (!pendingSeek) return;
    pendingSeek = false;
    const target = Math.max(0, Math.round(dragValue));
    void interact(false);
    try {
      playerStore.update(await playerApi.seek(target));
    } catch {
      /* ignore */
    } finally {
      dragging = false;
    }
  }

  // ---- 音量交互（拖动 + 静音开关 + 滚轮微调） ----
  function startVolDrag() {
    volDragging = true;
    pendingVol = true;
    volValue = ps.muted ? 0 : ps.volume;
    void interact(true);
  }

  function onVolInput(e: Event) {
    volDragging = true;
    pendingVol = true;
    volValue = Number((e.currentTarget as HTMLInputElement).value);
  }

  async function commitVolDrag() {
    if (!pendingVol) return;
    pendingVol = false;
    const target = Math.max(0, Math.min(100, Math.round(volValue)));
    void interact(false);
    try {
      if (ps.muted && target > 0) {
        await playerApi.setMuted(false);
      }
      playerStore.update(await playerApi.setVolume(target));
    } catch {
      /* ignore */
    } finally {
      volDragging = false;
    }
  }

  async function toggleMute() {
    try {
      playerStore.update(await playerApi.setMuted(!ps.muted));
    } catch {
      /* ignore */
    }
  }

  async function onVolumeWheel(e: WheelEvent) {
    e.preventDefault();
    const step = e.deltaY < 0 ? 5 : -5;
    const base = ps.muted ? 0 : ps.volume;
    const next = Math.max(0, Math.min(100, base + step));
    try {
      if (ps.muted && next > 0) {
        await playerApi.setMuted(false);
      }
      playerStore.update(await playerApi.setVolume(next));
    } catch {
      /* ignore */
    }
  }

  // ---- 播放控制 ----
  async function togglePlay() {
    try {
      playerStore.update(ps.playing ? await playerApi.pause() : await playerApi.play());
    } catch {
      /* ignore */
    }
  }

  async function nextTrack() {
    try {
      playerStore.update(await playerApi.next());
    } catch {
      /* ignore */
    }
  }

  async function prevTrack() {
    try {
      playerStore.update(await playerApi.previous());
    } catch {
      /* ignore */
    }
  }

  // ---- 播放模式 ----
  const MODE_ORDER: PlayMode[] = ['listLoop', 'sequential', 'singleLoop', 'shuffle'];
  const MODE_ICON = { sequential: ArrowRightLeft, listLoop: Repeat, singleLoop: Repeat1, shuffle: Shuffle };
  const MODE_LABEL: Record<PlayMode, string> = {
    sequential: '顺序播放',
    listLoop: '列表循环',
    singleLoop: '单曲循环',
    shuffle: '随机播放',
  };
  const ModeIcon = $derived(MODE_ICON[ps.mode] ?? Repeat);
  const modeLabel = $derived(MODE_LABEL[ps.mode] ?? '列表循环');

  async function cycleMode() {
    const idx = MODE_ORDER.indexOf(ps.mode);
    const nextMode = MODE_ORDER[(idx + 1) % MODE_ORDER.length];
    try {
      playerStore.update(await playerApi.setMode(nextMode));
    } catch {
      /* ignore */
    }
  }

  // ---- 窗口操作：固定 / 打开主窗口 / 隐藏 ----
  async function togglePin() {
    const next = !pinned;
    try {
      pinned = await playerApi.setMiniPinned(next);
    } catch {
      pinned = false;
    }
  }

  function showMain() {
    pinned = false;
    if (mode.island) {
      void playerApi.exitMiniIsland(true).catch(() => {
        void systemApi.showMainWindow().catch(() => {});
      });
    } else {
      void systemApi.showMainWindow().catch(() => {});
    }
  }

  async function hideSelf() {
    pinned = false;
    try {
      if (mode.island) {
        await playerApi.exitMiniIsland(false);
      } else {
        await playerApi.hideMini();
      }
    } catch {
      /* ignore */
    }
  }

  /// 双击空白处快捷呼出主窗口；按钮/滑杆上的双击忽略
  function openMainOnDblClick(e: MouseEvent) {
    const el = e.target as HTMLElement | null;
    if (el && el.closest('button, input')) return;
    showMain();
  }

  /// 灵动岛胶囊拖拽：单击按住平滑拖动位置，双击直接返回主界面
  function onPillPointerDown(e: PointerEvent) {
    if (e.button !== 0) return;
    const el = e.target as HTMLElement | null;
    if (el?.closest('button, input')) return;
    const now = Date.now();
    if (e.detail >= 2 || now - lastPillDownAt < 320) {
      lastPillDownAt = 0;
      showMain();
      return;
    }
    lastPillDownAt = now;
    void appWindow.startDragging().catch(() => {});
  }

  /// 展开态顶部拖拽区：平滑拖动位置，且不置位 interacting 避免窗口松手后卡住
  function onHeadDragPointerDown(e: PointerEvent) {
    if (e.button !== 0) return;
    if (e.detail >= 2) {
      showMain();
      return;
    }
    void appWindow.startDragging().catch(() => {});
  }

  const barMax = $derived(Math.max(1, Math.floor(durationSec)));
  const barVal = $derived(dragging ? dragValue : Math.floor(positionSec));
  const displaySec = $derived(
    dragging
      ? Math.min(dragValue, durationSec)
      : durationSec > 0
        ? Math.min(positionSec, durationSec)
        : positionSec,
  );
  const barPct = $derived(durationSec > 0 ? Math.min(100, (barVal / barMax) * 100) : 0);
  const volDisplay = $derived(volDragging ? volValue : ps.muted ? 0 : ps.volume);
  const isHiRes = $derived(ps.sampleRate >= 48000 || ps.bitsPerSample >= 24);
  const canFavorite = $derived(isLocalSong && ps.currentSongId !== null && ps.currentSongId > 0);
  const hasTrack = $derived(ps.currentSongId !== null);

  onMount(() => {
    let disposed = false;
    let unlistenState: (() => void) | null = null;
    let unlistenMode: (() => void) | null = null;

    const refreshState = () => {
      playerApi
        .getState()
        .then((s) => {
          if (!disposed) playerStore.update(s);
        })
        .catch(() => {});
      playerApi
        .getMiniMode()
        .then((m) => {
          if (!disposed) {
            mode = m;
            if (!m.expanded) pinned = false;
          }
        })
        .catch(() => {});
    };

    refreshState();
    playerApi
      .onState((s) => playerStore.update(s))
      .then((un) => {
        if (disposed) un();
        else unlistenState = un;
      })
      .catch(() => {});
    playerApi
      .onMiniMode((m) => {
        if (disposed) return;
        mode = m;
        if (!m.expanded) {
          pinned = false;
        }
      })
      .then((un) => {
        if (disposed) un();
        else unlistenMode = un;
      })
      .catch(() => {});

    // 面板从隐藏状态重新唤起时补刷最新状态，防止长时间后台后短暂显示旧状态
    const onVisChange = () => {
      if (document.visibilityState === 'visible') {
        refreshState();
      }
    };

    // 鼠标拖出窗口外松手时兜底提交进度/音量并结束"交互中"状态
    const stopInteraction = () => {
      if (pendingSeek) void commitSeekDrag();
      if (pendingVol) void commitVolDrag();
      if (!pendingSeek && !pendingVol) {
        dragging = false;
        volDragging = false;
        void interact(false);
      }
    };

    document.addEventListener('visibilitychange', onVisChange);
    window.addEventListener('pointerup', stopInteraction);
    window.addEventListener('pointercancel', stopInteraction);

    return () => {
      disposed = true;
      unlistenState?.();
      unlistenMode?.();
      document.removeEventListener('visibilitychange', onVisChange);
      window.removeEventListener('pointerup', stopInteraction);
      window.removeEventListener('pointercancel', stopInteraction);
    };
  });

  function onCardPointerDown(e: PointerEvent) {
    const el = e.target as HTMLElement | null;
    // 拖拽标题区会进入系统级移动循环，WebView 可能收不到对应的 pointerup，避免卡在 interacting=true
    if (el?.closest('.drag-strip')) return;
    void interact(true);
  }
</script>

{#if isPill}
  <!-- 灵动岛胶囊态（296×58 逻辑尺寸） -->
  <div class="island-shell">
    <div
      class="island-pill"
      class:is-playing={ps.playing}
      role="group"
      aria-label="灵动岛迷你播放器"
      onpointerdown={onPillPointerDown}
      title="按住拖动位置 · 点击展开按钮查看完整控制 · 双击返回主界面"
    >
      <div class="pill-cover" class:spinning={ps.playing} aria-hidden="true">
        {#if cover}
          <img src={cover} alt="" />
        {:else}
          <Music2 size={14} strokeWidth={1.9} />
        {/if}
      </div>

      <div class="pill-meta">
        <div class="pill-title">{ps.currentSongTitle || 'RustMusic'}</div>
        {#if ps.currentSongArtist}
          <div class="pill-sub">{ps.currentSongArtist}</div>
        {/if}
      </div>

      {#if ps.playing}
        <span class="eq-bars pill-eq" aria-hidden="true"><span></span><span></span><span></span></span>
      {/if}

      <div class="pill-actions">
        <button
          type="button"
          class="pill-btn play"
          onclick={togglePlay}
          title={ps.playing ? '暂停' : '播放'}
          aria-label={ps.playing ? '暂停' : '播放'}
        >
          {#if ps.playing}
            <Pause size={12.5} fill="currentColor" />
          {:else}
            <Play size={12.5} fill="currentColor" class="play-ico" />
          {/if}
        </button>
        <button
          type="button"
          class="pill-btn"
          onclick={() => setExpanded(true)}
          title="展开迷你播放器"
          aria-label="展开迷你播放器"
        >
          <ChevronDown size={13.5} />
        </button>
      </div>

      {#if durationSec > 0}
        <div class="pill-progress" aria-hidden="true">
          <div class="pill-progress-fill" style="width:{barPct}%"></div>
        </div>
      {/if}
    </div>
  </div>
{:else}
  <!-- 展开态完整迷你播放器卡片（396×224 逻辑尺寸） -->
  <div class="mini-shell">
    <div
      class="mini"
      class:is-playing={ps.playing}
      class:is-pinned={pinned}
      class:is-island={mode.island}
      role="group"
      aria-label="迷你播放器"
      onpointerdown={onCardPointerDown}
      onpointerup={() => interact(false)}
      ondblclick={openMainOnDblClick}
    >
      <!-- 顶部工具栏：状态指示 + 拖拽区 + 收起/固定/返回主界面/隐藏 -->
      <header class="mini-head">
        <div
          class="drag-strip"
          role="presentation"
          onpointerdown={onHeadDragPointerDown}
          title="按住拖动位置 · 双击返回主界面"
        >
          <span class="status-pill">
            {#if ps.playing}
              <span class="eq-bars" aria-hidden="true"><span></span><span></span><span></span></span>
              <span>{mode.island ? '灵动岛 · 播放中' : '正在播放'}</span>
            {:else if hasTrack}
              <span class="dot paused" aria-hidden="true"></span>
              <span>{mode.island ? '灵动岛 · 已暂停' : '已暂停'}</span>
            {:else}
              <span class="dot" aria-hidden="true"></span>
              <span>{mode.island ? 'RustMusic 灵动岛' : 'RustMusic'}</span>
            {/if}
          </span>
          {#if isHiRes && hasTrack}
            <span class="spec-badge">Hi-Res</span>
          {:else if ps.queueLen > 0}
            <span class="queue-badge t-num">{ps.queueLen} 首</span>
          {/if}
        </div>

        <div class="head-actions">
          {#if mode.island}
            <button
              type="button"
              class="head-btn"
              onclick={() => setExpanded(false)}
              title="收起为灵动岛胶囊"
              aria-label="收起为灵动岛胶囊"
            >
              <ChevronUp size={13.5} />
            </button>
          {/if}
          <button
            type="button"
            class="head-btn"
            class:active={pinned}
            onclick={togglePin}
            title={pinned
              ? mode.island
                ? '取消固定（移开鼠标将自动收起为胶囊）'
                : '取消固定（移开鼠标将自动隐藏）'
              : mode.island
                ? '保持展开（移开鼠标不自动收起）'
                : '固定在桌面（不自动隐藏，可拖动位置）'}
            aria-label={pinned ? '取消固定' : '固定展开'}
            aria-pressed={pinned}
          >
            <Pin size={12.5} />
          </button>
          <button
            type="button"
            class="head-btn"
            onclick={showMain}
            title="返回主界面"
            aria-label="返回主界面"
          >
            <Maximize2 size={12.5} />
          </button>
          <button
            type="button"
            class="head-btn close"
            onclick={hideSelf}
            title={mode.island ? '关闭灵动岛（隐藏到托盘）' : '隐藏迷你播放器'}
            aria-label="隐藏迷你播放器"
          >
            <X size={13} />
          </button>
        </div>
      </header>

      <!-- 曲目主信息区：封面 + 标题/歌手 + 收藏 -->
      <div class="hero">
        <button
          type="button"
          class="cover-btn"
          class:playing={ps.playing}
          onclick={showMain}
          title="点击返回主界面"
          aria-label="返回主界面查看当前歌曲"
        >
          {#if cover}
            <img src={cover} alt="" />
          {:else}
            <Music2 size={22} strokeWidth={1.6} />
          {/if}
        </button>

        <div class="track-meta">
          <div class="title" title={ps.currentSongTitle}>{ps.currentSongTitle || '暂无播放曲目'}</div>
          <div class="artist" title={ps.currentSongArtist}>{ps.currentSongArtist || '点击返回主界面选择歌曲'}</div>
        </div>

        {#if canFavorite}
          <button
            type="button"
            class="fav-btn"
            class:active={isFav}
            onclick={toggleFavorite}
            disabled={favBusy}
            title={isFav ? '取消收藏' : '添加到我的收藏'}
            aria-label={isFav ? '取消收藏' : '添加到我的收藏'}
            aria-pressed={isFav}
          >
            <Heart size={15} fill={isFav ? 'currentColor' : 'none'} />
          </button>
        {/if}
      </div>

      <!-- 全宽精密进度条 -->
      <div class="scrub-wrap">
        <div class="scrub-slider" class:disabled={durationSec <= 0}>
          <div class="scrub-rail" aria-hidden="true">
            <div class="scrub-track">
              <div class="scrub-fill" style="width:{barPct}%"></div>
            </div>
            {#if durationSec > 0}
              <div class="scrub-thumb" style="left:{barPct}%"></div>
            {/if}
          </div>
          <input
            type="range"
            min="0"
            max={barMax}
            step="1"
            value={barVal}
            disabled={durationSec <= 0}
            onpointerdown={startSeekDrag}
            oninput={onSeekInput}
            onchange={commitSeekDrag}
            aria-label="播放进度"
          />
        </div>
        <div class="time-row t-num">
          <span>{formatDuration(Math.floor(displaySec))}</span>
          <span>{formatDuration(Math.floor(durationSec))}</span>
        </div>
      </div>

      <!-- 底部均衡控制栏：模式 | 切歌/播放 | 静音/音量（支持滚轮） -->
      <div class="deck">
        <div class="deck-left">
          <button
            type="button"
            class="ctl mode-btn"
            class:active={ps.mode !== 'listLoop'}
            onclick={cycleMode}
            title={`播放模式：${modeLabel}（点击切换）`}
            aria-label={`播放模式：${modeLabel}`}
          >
            <ModeIcon size={14} />
          </button>
        </div>

        <div class="deck-center">
          <button
            type="button"
            class="ctl nav-btn"
            onclick={prevTrack}
            disabled={!hasTrack}
            title="上一首"
            aria-label="上一首"
          >
            <SkipBack size={16} fill="currentColor" />
          </button>
          <button
            type="button"
            class="ctl play-btn"
            onclick={togglePlay}
            title={ps.playing ? '暂停' : '播放'}
            aria-label={ps.playing ? '暂停' : '播放'}
          >
            {#if ps.playing}
              <Pause size={18} fill="currentColor" />
            {:else}
              <Play size={18} fill="currentColor" class="play-ico" />
            {/if}
          </button>
          <button
            type="button"
            class="ctl nav-btn"
            onclick={nextTrack}
            disabled={!hasTrack}
            title="下一首"
            aria-label="下一首"
          >
            <SkipForward size={16} fill="currentColor" />
          </button>
        </div>

        <div class="deck-right" onwheel={onVolumeWheel} title="滚轮可快速调节音量">
          <button
            type="button"
            class="ctl vol-btn"
            class:muted={ps.muted || volDisplay === 0}
            onclick={toggleMute}
            title={ps.muted ? '取消静音' : '静音'}
            aria-label={ps.muted ? '取消静音' : '静音'}
          >
            {#if ps.muted || volDisplay === 0}
              <VolumeX size={14} />
            {:else if volDisplay < 50}
              <Volume1 size={14} />
            {:else}
              <Volume2 size={14} />
            {/if}
          </button>
          <div class="vol-slider">
            <div class="vol-rail" aria-hidden="true">
              <div class="vol-track">
                <div class="vol-fill" style="width:{volDisplay}%"></div>
              </div>
              <div class="vol-thumb" style="left:{volDisplay}%"></div>
            </div>
            <input
              type="range"
              min="0"
              max="100"
              step="1"
              value={volDisplay}
              onpointerdown={startVolDrag}
              oninput={onVolInput}
              onchange={commitVolDrag}
              aria-label="音量"
            />
          </div>
          <span class="vol-num t-num">{volDisplay}</span>
        </div>
      </div>
    </div>
  </div>
{/if}

<style>
  /* ================= 灵动岛胶囊态 ================= */
  .island-shell {
    box-sizing: border-box;
    width: 100vw;
    height: 100vh;
    padding: 8px 10px 10px;
    background: transparent;
    display: flex;
    align-items: flex-start;
    justify-content: center;
  }

  .island-pill {
    position: relative;
    box-sizing: border-box;
    width: 100%;
    height: 40px;
    padding: 0 7px 0 6px;
    display: flex;
    align-items: center;
    gap: 8px;
    border-radius: 999px;
    background:
      radial-gradient(90% 140% at 8% 50%, color-mix(in srgb, var(--accent) 26%, transparent) 0%, transparent 62%),
      rgba(11, 13, 19, 0.94);
    border: 1px solid rgba(255, 255, 255, 0.13);
    box-shadow:
      inset 0 1px 0 rgba(255, 255, 255, 0.12),
      0 6px 18px -4px rgba(0, 0, 0, 0.52);
    color: #f4f5f8;
    user-select: none;
    overflow: hidden;
    cursor: grab;
    transition: border-color var(--t-fast) var(--ease), box-shadow var(--t-fast) var(--ease);
  }
  .island-pill:active {
    cursor: grabbing;
  }
  .island-pill.is-playing {
    border-color: color-mix(in srgb, var(--accent) 46%, rgba(255, 255, 255, 0.14));
  }
  .island-pill:hover {
    border-color: color-mix(in srgb, var(--accent) 68%, rgba(255, 255, 255, 0.22));
    box-shadow:
      inset 0 1px 0 rgba(255, 255, 255, 0.16),
      0 8px 22px -4px rgba(0, 0, 0, 0.6);
  }

  .pill-cover {
    width: 28px;
    height: 28px;
    flex-shrink: 0;
    border-radius: 50%;
    overflow: hidden;
    display: grid;
    place-items: center;
    background: rgba(255, 255, 255, 0.08);
    border: 1px solid rgba(255, 255, 255, 0.18);
    color: rgba(255, 255, 255, 0.72);
    animation: pill-spin 16s linear infinite;
    animation-play-state: paused;
  }
  .pill-cover.spinning {
    animation-play-state: running;
    border-color: color-mix(in srgb, var(--accent) 70%, #ffffff 20%);
  }
  .pill-cover img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    display: block;
  }
  @keyframes pill-spin {
    from { transform: rotate(0deg); }
    to { transform: rotate(360deg); }
  }

  .pill-meta {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    justify-content: center;
    gap: 1px;
  }
  .pill-title {
    font-size: 12px;
    font-weight: 650;
    line-height: 1.2;
    color: #f8fafc;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .pill-sub {
    font-size: 10px;
    line-height: 1.15;
    color: rgba(226, 232, 240, 0.64);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .pill-eq {
    flex-shrink: 0;
    margin-right: 1px;
  }

  .pill-actions {
    display: flex;
    align-items: center;
    gap: 4px;
    flex-shrink: 0;
  }
  .pill-btn {
    width: 28px;
    height: 28px;
    border: none;
    border-radius: 50%;
    display: grid;
    place-items: center;
    background: rgba(255, 255, 255, 0.09);
    color: rgba(248, 250, 252, 0.88);
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease),
      transform var(--t-fast) var(--ease);
  }
  .pill-btn:hover {
    background: rgba(255, 255, 255, 0.18);
    color: #ffffff;
  }
  .pill-btn:active {
    transform: scale(0.9);
  }
  .pill-btn.play {
    background: linear-gradient(135deg, var(--accent) 0%, var(--accent-2) 100%);
    color: var(--accent-contrast);
  }
  .pill-btn.play:hover {
    filter: brightness(1.08);
  }
  .pill-btn :global(.play-ico) {
    transform: translateX(0.8px);
  }

  .pill-progress {
    position: absolute;
    left: 16px;
    right: 16px;
    bottom: 0;
    height: 2px;
    border-radius: 999px;
    background: rgba(255, 255, 255, 0.08);
    overflow: hidden;
    pointer-events: none;
  }
  .pill-progress-fill {
    height: 100%;
    border-radius: 999px;
    background: linear-gradient(90deg, var(--accent) 0%, var(--accent-2) 100%);
    transition: width 0.25s linear;
  }

  /* ================= 展开态完整卡片 ================= */
  .mini-shell {
    box-sizing: border-box;
    width: 100vw;
    height: 100vh;
    padding: 10px;
    background: transparent;
  }

  .mini {
    box-sizing: border-box;
    width: 100%;
    height: 100%;
    display: flex;
    flex-direction: column;
    justify-content: space-between;
    gap: 8px;
    padding: 11px 15px 12px;
    border-radius: 20px;
    border: 1px solid var(--border);
    background:
      radial-gradient(95% 115% at 6% 0%, var(--accent-soft-2) 0%, transparent 56%),
      radial-gradient(85% 95% at 96% 100%, var(--teal-soft) 0%, transparent 54%),
      var(--mini-bg);
    box-shadow: var(--rim), 0 8px 22px -4px rgba(0, 0, 0, 0.42);
    color: var(--text);
    user-select: none;
    overflow: hidden;
    transition: border-color var(--t-base) var(--ease);
  }
  .mini.is-island {
    border-radius: 22px;
  }
  .mini.is-pinned {
    border-color: var(--accent-border);
  }

  /* ---- 顶部工具栏 ---- */
  .mini-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    height: 22px;
  }
  .drag-strip {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
    gap: 7px;
    height: 100%;
    cursor: grab;
  }
  .drag-strip:active {
    cursor: grabbing;
  }
  .status-pill {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 11px;
    font-weight: 600;
    color: var(--text-muted);
    letter-spacing: 0.01em;
  }
  .dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--text-faint);
  }
  .dot.paused {
    background: var(--warning);
  }
  .eq-bars {
    display: inline-flex;
    align-items: flex-end;
    gap: 2px;
    height: 10px;
  }
  .eq-bars span {
    width: 2px;
    border-radius: 2px;
    background: var(--accent);
    animation: mini-eq 0.9s ease-in-out infinite;
  }
  .eq-bars span:nth-child(1) {
    height: 5px;
    animation-delay: 0s;
  }
  .eq-bars span:nth-child(2) {
    height: 10px;
    animation-delay: 0.2s;
  }
  .eq-bars span:nth-child(3) {
    height: 7px;
    animation-delay: 0.4s;
  }
  @keyframes mini-eq {
    0%, 100% { transform: scaleY(0.42); }
    50% { transform: scaleY(1); }
  }
  .spec-badge,
  .queue-badge {
    font-size: 10px;
    font-weight: 650;
    padding: 1px 6px;
    border-radius: var(--r-full);
    line-height: 1.5;
  }
  .spec-badge {
    background: var(--accent-soft);
    border: 1px solid var(--accent-border);
    color: var(--accent);
    letter-spacing: 0.03em;
  }
  .queue-badge {
    background: var(--panel-hover);
    color: var(--text-faint);
  }

  .head-actions {
    display: flex;
    align-items: center;
    gap: 2px;
    flex-shrink: 0;
  }
  .head-btn {
    display: grid;
    place-items: center;
    width: 24px;
    height: 24px;
    border: none;
    border-radius: 7px;
    background: transparent;
    color: var(--text-faint);
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease);
  }
  .head-btn:hover {
    background: var(--panel-hover);
    color: var(--text);
  }
  .head-btn.active {
    background: var(--accent-soft);
    color: var(--accent);
  }
  .head-btn.close:hover {
    background: var(--danger-soft);
    color: var(--danger-text);
  }

  /* ---- 曲目主信息区 ---- */
  .hero {
    display: flex;
    align-items: center;
    gap: 12px;
    min-width: 0;
  }
  .cover-btn {
    position: relative;
    width: 56px;
    height: 56px;
    flex-shrink: 0;
    padding: 0;
    border-radius: 13px;
    border: 1px solid var(--border-soft);
    background: var(--panel-hover);
    color: var(--text-muted);
    display: grid;
    place-items: center;
    overflow: hidden;
    cursor: pointer;
    box-shadow: 0 8px 18px -6px rgba(0, 0, 0, 0.42);
    transition: transform var(--t-fast) var(--ease), border-color var(--t-fast) var(--ease);
  }
  .cover-btn:hover {
    transform: scale(1.04);
    border-color: var(--accent-border);
  }
  .cover-btn.playing {
    border-color: var(--accent-border);
  }
  .cover-btn img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    display: block;
  }

  .track-meta {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .title {
    font-size: 14px;
    font-weight: 700;
    letter-spacing: -0.015em;
    line-height: 1.25;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .artist {
    font-size: 12px;
    color: var(--text-muted);
    line-height: 1.25;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .fav-btn {
    display: grid;
    place-items: center;
    width: 30px;
    height: 30px;
    flex-shrink: 0;
    border: none;
    border-radius: 50%;
    background: transparent;
    color: var(--text-faint);
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease),
      transform var(--t-fast) var(--ease);
  }
  .fav-btn:hover {
    background: var(--panel-hover);
    color: var(--rose);
  }
  .fav-btn.active {
    color: var(--rose);
  }
  .fav-btn:active {
    transform: scale(0.9);
  }

  /* ---- 全宽精密进度条 ---- */
  .scrub-wrap {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .scrub-slider {
    position: relative;
    height: 18px;
    display: flex;
    align-items: center;
  }
  .scrub-slider.disabled {
    opacity: 0.45;
  }
  .scrub-rail {
    position: absolute;
    left: 6px;
    right: 6px;
    top: 0;
    bottom: 0;
    display: flex;
    align-items: center;
    pointer-events: none;
  }
  .scrub-track {
    position: relative;
    width: 100%;
    height: 4px;
    border-radius: var(--r-full);
    background: color-mix(in srgb, var(--text-faint) 24%, transparent);
    overflow: hidden;
    transition: height var(--t-fast) var(--ease);
  }
  .scrub-slider:not(.disabled):hover .scrub-track {
    height: 5.5px;
  }
  .scrub-fill {
    position: absolute;
    left: 0;
    top: 0;
    bottom: 0;
    border-radius: var(--r-full);
    background: linear-gradient(90deg, var(--accent) 0%, var(--accent-2) 100%);
  }
  .scrub-thumb {
    position: absolute;
    top: 50%;
    width: 12px;
    height: 12px;
    border-radius: 50%;
    background: #ffffff;
    border: 2px solid var(--accent);
    box-shadow: 0 2px 6px rgba(0, 0, 0, 0.32);
    transform: translate(-50%, -50%) scale(0.88);
    transition: transform var(--t-fast) var(--ease);
  }
  .scrub-slider:not(.disabled):hover .scrub-thumb {
    transform: translate(-50%, -50%) scale(1.12);
  }
  .scrub-slider input {
    position: relative;
    z-index: 2;
    width: 100%;
    height: 18px;
    margin: 0;
    opacity: 0;
    cursor: pointer;
  }
  .scrub-slider input:disabled {
    cursor: default;
  }
  .scrub-slider input::-webkit-slider-thumb {
    -webkit-appearance: none;
    width: 12px;
    height: 12px;
  }
  .time-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    font-size: 10.5px;
    color: var(--text-faint);
    padding: 0 2px;
    line-height: 1.2;
  }

  /* ---- 底部控制栏 ---- */
  .deck {
    display: grid;
    grid-template-columns: 1fr auto 1fr;
    align-items: center;
    gap: 6px;
  }
  .deck-left {
    display: flex;
    align-items: center;
    justify-content: flex-start;
  }
  .deck-center {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 8px;
  }
  .deck-right {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: 5px;
  }

  .ctl {
    display: grid;
    place-items: center;
    border: none;
    background: transparent;
    color: var(--text-muted);
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease),
      transform var(--t-fast) var(--ease), box-shadow var(--t-fast) var(--ease);
  }
  .ctl:disabled {
    opacity: 0.4;
    cursor: default;
  }
  .ctl:not(:disabled):active {
    transform: scale(0.92);
  }

  .mode-btn,
  .vol-btn {
    width: 28px;
    height: 28px;
    border-radius: 8px;
  }
  .mode-btn:hover,
  .vol-btn:hover {
    background: var(--panel-hover);
    color: var(--text);
  }
  .mode-btn.active {
    color: var(--accent);
    background: var(--accent-soft);
  }
  .vol-btn.muted {
    color: var(--danger-text);
  }

  .nav-btn {
    width: 32px;
    height: 32px;
    border-radius: 50%;
    color: var(--text);
  }
  .nav-btn:not(:disabled):hover {
    background: var(--panel-hover);
  }

  .play-btn {
    width: 38px;
    height: 38px;
    border-radius: 50%;
    background: linear-gradient(135deg, var(--accent) 0%, var(--accent-2) 100%);
    color: var(--accent-contrast);
    box-shadow: 0 6px 16px -4px color-mix(in srgb, var(--accent) 60%, transparent);
  }
  .play-btn:hover {
    transform: scale(1.06);
    filter: brightness(1.06);
  }
  .play-btn :global(.play-ico) {
    transform: translateX(1px);
  }

  /* ---- 精密音量条 ---- */
  .vol-slider {
    position: relative;
    width: 62px;
    height: 18px;
    display: flex;
    align-items: center;
  }
  .vol-rail {
    position: absolute;
    left: 5px;
    right: 5px;
    top: 0;
    bottom: 0;
    display: flex;
    align-items: center;
    pointer-events: none;
  }
  .vol-track {
    position: relative;
    width: 100%;
    height: 3.5px;
    border-radius: var(--r-full);
    background: color-mix(in srgb, var(--text-faint) 24%, transparent);
    overflow: hidden;
  }
  .vol-fill {
    position: absolute;
    left: 0;
    top: 0;
    bottom: 0;
    border-radius: var(--r-full);
    background: var(--accent);
  }
  .vol-thumb {
    position: absolute;
    top: 50%;
    width: 10px;
    height: 10px;
    border-radius: 50%;
    background: #ffffff;
    border: 2px solid var(--accent);
    box-shadow: 0 1px 4px rgba(0, 0, 0, 0.3);
    transform: translate(-50%, -50%) scale(0.88);
    transition: transform var(--t-fast) var(--ease);
  }
  .vol-slider:hover .vol-thumb {
    transform: translate(-50%, -50%) scale(1.15);
  }
  .vol-slider input {
    position: relative;
    z-index: 2;
    width: 100%;
    height: 18px;
    margin: 0;
    opacity: 0;
    cursor: pointer;
  }
  .vol-slider input::-webkit-slider-thumb {
    -webkit-appearance: none;
    width: 10px;
    height: 10px;
  }
  .vol-num {
    font-size: 10.5px;
    color: var(--text-faint);
    min-width: 21px;
    text-align: right;
  }
</style>
