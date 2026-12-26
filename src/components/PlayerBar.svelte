<script lang="ts">
  import { onDestroy } from 'svelte';
  import {
    Play, Pause, SkipBack, SkipForward, Volume2, Volume1, VolumeX,
    Repeat, Repeat1, Shuffle, ArrowRightLeft, ListMusic, Mic2, X, Loader2, Heart, Check, Music2,
    Maximize2, Download, PictureInPicture2, MousePointerClick,
  } from '@lucide/svelte';
  import { playerApi } from '../services/player';
  import { exportBundleWithNotice } from '../services/export';
  import { noticeStore } from '../stores/notice.svelte';
  import { manageApi } from '../services/manage';
  import PlaylistPicker from './music/PlaylistPicker.svelte';
  import { playerStore } from '../stores/player.svelte';
  import { visualStore } from '../stores/visual.svelte';
  import { lyricsStore } from '../stores/lyrics.svelte';
  import { formatDuration, type PlayMode, type Song } from '../types/music';

  interface Props {
    onLyrics?: () => void;
    lyricsActive?: boolean;
    queueSignal?: number;
    queueOpen?: boolean;
    ontogglequeue?: () => void;
  }
  let {
    onLyrics,
    lyricsActive = false,
    queueSignal = 0,
    queueOpen = false,
    ontogglequeue,
  }: Props = $props();

  let ps = $derived(playerStore.state);
  const durationSec = $derived(Math.max(ps.durationMs / 1000, 0));
  const coverUrl = $derived(playerStore.currentCover);

  // ---- 进度条（点击跳转 + 拖动 + 悬停提示）----
  let barEl: HTMLDivElement | null = $state(null);
  let dragging = $state(false);
  let dragSec = $state(0);
  let hoverSec = $state<number | null>(null);
  let hoverX = $state(0);

  let seekSeq = 0;
  let pendingSeek = $state<number | null>(null);

  const positionSec = $derived(
    dragging ? dragSec : (pendingSeek ?? ps.positionMs / 1000),
  );
  const displaySec = $derived(
    durationSec > 0 ? Math.min(positionSec, durationSec) : positionSec,
  );
  const progressPct = $derived(
    durationSec > 0 ? Math.min(100, (positionSec / durationSec) * 100) : 0,
  );

  function ratioAt(clientX: number): number {
    if (!barEl) return 0;
    const rect = barEl.getBoundingClientRect();
    return Math.min(1, Math.max(0, (clientX - rect.left) / rect.width));
  }

  function onBarDown(e: PointerEvent) {
    if (durationSec <= 0) return;
    dragging = true;
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    dragSec = ratioAt(e.clientX) * durationSec;
  }

  function onBarMove(e: PointerEvent) {
    if (durationSec <= 0) return;
    const ratio = ratioAt(e.clientX);
    if (barEl) hoverX = e.clientX - barEl.getBoundingClientRect().left;
    hoverSec = ratio * durationSec;
    if (dragging) dragSec = ratio * durationSec;
  }

  function commitSeek(target: number) {
    const seq = ++seekSeq;
    pendingSeek = target;
    playerApi
      .seek(target)
      .then((s) => {
        if (seq !== seekSeq) return;
        pendingSeek = null;
        playerStore.update(s);
      })
      .catch((err) => {
        if (seq !== seekSeq) return;
        pendingSeek = null;
        console.error(err);
      });
  }

  function onBarUp(e: PointerEvent) {
    if (!dragging) return;
    dragging = false;
    commitSeek(ratioAt(e.clientX) * durationSec);
  }

  function onBarLeave() {
    if (!dragging) hoverSec = null;
  }

  function onBarKey(e: KeyboardEvent) {
    if (durationSec <= 0) return;
    const step = e.shiftKey ? 10 : 5;
    if (e.key === 'ArrowLeft' || e.key === 'ArrowRight') {
      e.preventDefault();
      commitSeek(
        Math.min(durationSec, Math.max(0, positionSec + (e.key === 'ArrowRight' ? step : -step))),
      );
    }
  }

  // ---- 控制 ----
  function togglePlay() {
    playerApi[ps.playing ? 'pause' : 'play']()
      .then((s) => playerStore.update(s))
      .catch((e) => noticeStore.show(String(e)));
  }

  function next() {
    playerApi.next().then((s) => playerStore.update(s)).catch((e) => noticeStore.show(String(e)));
  }

  function prev() {
    playerApi.previous().then((s) => playerStore.update(s)).catch((e) => noticeStore.show(String(e)));
  }

  // ---- 音量 ----
  let volumeDraft = $state<number | null>(null);
  let volumeTimer: ReturnType<typeof setTimeout> | null = null;
  let volumeSettleTimer: ReturnType<typeof setTimeout> | null = null;
  let volumeSeq = 0;

  const displayVolume = $derived(volumeDraft ?? (ps.muted ? 0 : ps.volume));

  function commitVolume(value: number) {
    const seq = ++volumeSeq;
    playerApi
      .setVolume(value)
      .then((s) => {
        if (seq === volumeSeq) playerStore.update(s);
      })
      .catch((e) => noticeStore.show(String(e)));
  }

  function onVolume(e: Event) {
    const value = Number((e.currentTarget as HTMLInputElement).value);
    volumeDraft = value;
    if (ps.muted) {
      playerApi.setMuted(false).then((s) => playerStore.update(s)).catch((e) => noticeStore.show(String(e)));
    }
    if (!volumeTimer) {
      volumeTimer = setTimeout(() => {
        volumeTimer = null;
        if (volumeDraft !== null) commitVolume(volumeDraft);
      }, 70);
    }
  }

  function onVolumeCommit() {
    if (volumeTimer) {
      clearTimeout(volumeTimer);
      volumeTimer = null;
    }
    const value = volumeDraft;
    if (value === null) return;
    commitVolume(value);
    if (volumeSettleTimer) clearTimeout(volumeSettleTimer);
    volumeSettleTimer = setTimeout(() => {
      volumeSettleTimer = null;
      volumeDraft = null;
    }, 600);
  }

  let favTimer: ReturnType<typeof setTimeout> | null = null;

  onDestroy(() => {
    if (volumeTimer) clearTimeout(volumeTimer);
    if (volumeSettleTimer) clearTimeout(volumeSettleTimer);
    if (volumeHideTimer) clearTimeout(volumeHideTimer);
    if (barToastTimer) clearTimeout(barToastTimer);
    if (favTimer) clearTimeout(favTimer);
  });

  // ---- 音量浮层 ----
  let showVolume = $state(false);
  let volumeHideTimer: ReturnType<typeof setTimeout> | null = null;

  function openVolume() {
    if (volumeHideTimer) {
      clearTimeout(volumeHideTimer);
      volumeHideTimer = null;
    }
    showVolume = true;
  }

  function scheduleHideVolume() {
    if (volumeHideTimer) clearTimeout(volumeHideTimer);
    volumeHideTimer = setTimeout(() => {
      volumeHideTimer = null;
      showVolume = false;
    }, 420);
  }

  function toggleMute() {
    volumeDraft = null;
    if (volumeSettleTimer) {
      clearTimeout(volumeSettleTimer);
      volumeSettleTimer = null;
    }
    playerApi.setMuted(!ps.muted).then((s) => playerStore.update(s)).catch((e) => noticeStore.show(String(e)));
  }

  function cycleMode() {
    const order: PlayMode[] = ['listLoop', 'sequential', 'singleLoop', 'shuffle'];
    const idx = order.indexOf(ps.mode);
    const nextMode = order[(idx + 1) % order.length];
    playerApi.setMode(nextMode).then((s) => playerStore.update(s)).catch((e) => noticeStore.show(String(e)));
  }

  const ModeIcon = $derived(
    ps.mode === 'shuffle'
      ? Shuffle
      : ps.mode === 'singleLoop'
        ? Repeat1
        : ps.mode === 'sequential'
          ? ArrowRightLeft
          : Repeat,
  );
  const modeTitle = $derived(
    ps.mode === 'shuffle'
      ? '随机播放'
      : ps.mode === 'singleLoop'
        ? '单曲循环'
        : ps.mode === 'sequential'
          ? '顺序播放'
          : '列表循环',
  );

  const VolumeIcon = $derived(
    ps.muted || ps.volume === 0 ? VolumeX : ps.volume < 45 ? Volume1 : Volume2,
  );

  // ---- 收藏 / 加入歌单 / 一键导出 ----
  let isFav = $state(false);
  let favBusy = $state(false);
  let favDone = $state(false);
  let favLookupSeq = 0;
  let exporting = $state(false);
  let pickerSongs = $state<Song[] | null>(null);
  let barToast = $state<{ kind: 'ok' | 'err'; text: string } | null>(null);
  let barToastTimer: ReturnType<typeof setTimeout> | null = null;

  function notify(kind: 'ok' | 'err', text: string) {
    barToast = { kind, text };
    if (barToastTimer) clearTimeout(barToastTimer);
    barToastTimer = setTimeout(() => (barToast = null), 3200);
  }

  async function currentSong(): Promise<Song | null> {
    try {
      return await playerApi.getCurrentSong();
    } catch {
      return null;
    }
  }

  function providerDisplayName(providerId?: string | null): string {
    if (providerId === 'netease') return '网易云音乐';
    if (providerId === 'kugou') return '酷狗音乐';
    return '对应云音乐';
  }

  $effect(() => {
    const id = ps.currentSongId;
    const seq = ++favLookupSeq;
    if (id === null || id <= 0) {
      isFav = false;
      return;
    }
    void (async () => {
      try {
        const song = await playerApi.getCurrentSong();
        if (seq !== favLookupSeq) return;
        if (!song || song.sourceType !== 'local') {
          isFav = false;
          return;
        }
        const liked = await manageApi.isFavorite(id);
        if (seq === favLookupSeq) isFav = liked;
      } catch {
        if (seq === favLookupSeq) isFav = false;
      }
    })();
  });

  async function addFavorite() {
    if (favBusy) return;
    const song = await currentSong();
    if (!song) {
      notify('err', '当前没有可收藏的歌曲');
      return;
    }
    if (song.sourceType === 'remote') {
      const platform = providerDisplayName(song.providerId);
      notify('err', `云端歌曲请在${platform}客户端收藏；可用右侧按钮「加入歌单」保存到本地`);
      return;
    }
    favBusy = true;
    try {
      if (isFav) {
        await manageApi.removeFavorite(song.id);
        isFav = false;
        favDone = false;
        notify('ok', `已取消本地收藏：${song.title}`);
      } else {
        const res = await manageApi.favoriteSongs([song]);
        isFav = true;
        if (res.added > 0) {
          favDone = true;
          if (favTimer) clearTimeout(favTimer);
          favTimer = setTimeout(() => {
            favDone = false;
            favTimer = null;
          }, 1600);
          notify('ok', `已收藏：${song.title}`);
        } else {
          notify('ok', `已在收藏中：${song.title}`);
        }
      }
    } catch (e) {
      notify('err', `收藏操作失败：${String(e)}`);
    } finally {
      favBusy = false;
    }
  }

  async function addCurrentToPlaylist() {
    const song = await currentSong();
    if (!song) {
      notify('err', '当前没有可加入歌单的歌曲');
      return;
    }
    pickerSongs = [song];
  }

  async function exportCurrentBundle() {
    if (exporting || ps.currentSongId === null) return;
    exporting = true;
    try {
      await exportBundleWithNotice({ songId: ps.currentSongId }, ps.currentSongTitle, true);
    } finally {
      exporting = false;
    }
  }

  // ---- 播放队列弹窗（托盘入口兜底） ----
  let showQueue = $state(false);
  let queue = $state<Song[]>([]);
  let queueLoading = $state(false);

  const QUEUE_ROW_H = 42;
  const QUEUE_OVERSCAN = 6;
  let queueListEl: HTMLDivElement | null = $state(null);
  let queueScrollTop = $state(0);
  let queueViewportH = $state(480);

  function onQueueScroll() {
    if (!queueListEl) return;
    queueScrollTop = queueListEl.scrollTop;
    queueViewportH = queueListEl.clientHeight || 480;
  }

  const visibleQueue = $derived.by(() => {
    if (queue.length === 0) return [] as { song: Song; i: number }[];
    const first = Math.max(0, Math.floor(queueScrollTop / QUEUE_ROW_H) - QUEUE_OVERSCAN);
    const last = Math.min(
      queue.length,
      Math.ceil((queueScrollTop + queueViewportH) / QUEUE_ROW_H) + QUEUE_OVERSCAN,
    );
    const out: { song: Song; i: number }[] = [];
    for (let i = first; i < last; i++) out.push({ song: queue[i], i });
    return out;
  });

  async function refreshQueue() {
    queueLoading = true;
    try {
      queue = await playerApi.getQueue();
    } catch {
      queue = [];
    } finally {
      queueLoading = false;
    }
  }

  function toggleQueue() {
    if (ontogglequeue) {
      ontogglequeue();
      return;
    }
    showQueue = !showQueue;
    if (showQueue) void refreshQueue();
  }

  function onWindowKey(e: KeyboardEvent) {
    if (e.key === 'Escape' && showQueue) showQueue = false;
  }

  let seenQueueSignal = 0;
  $effect(() => {
    if (queueSignal > seenQueueSignal) {
      seenQueueSignal = queueSignal;
      showQueue = true;
      void refreshQueue();
    }
  });

  function playQueueIndex(index: number) {
    playerApi.playIndex(index).then((s) => playerStore.update(s)).catch((e) => noticeStore.show(String(e)));
  }

  async function queueRemove(index: number) {
    try {
      playerStore.update(await playerApi.queueRemove(index));
      await refreshQueue();
    } catch (e) {
      console.error(e);
    }
  }

  async function queueMove(index: number, delta: number) {
    const target = index + delta;
    if (target < 0 || target >= queue.length) return;
    try {
      playerStore.update(await playerApi.queueMove(index, target));
      await refreshQueue();
    } catch (e) {
      console.error(e);
    }
  }

  async function queueClear() {
    try {
      playerStore.update(await playerApi.queueClear());
      await refreshQueue();
    } catch (e) {
      console.error(e);
    }
  }

  $effect(() => {
    void ps.queueLen;
    if (showQueue) void refreshQueue();
  });

  $effect(() => {
    void visualStore.load(ps.currentSongId ?? null);
  });

  const ambience = $derived(visualStore.current);
</script>

<svelte:window onkeydown={onWindowKey} />

<footer class="player-bar">
  <!-- 独立裁剪层：让氛围光带严格贴合圆角 Dock，同时不影响向上弹出的音量/队列浮层 -->
  {#if ambience && visualStore.backdrop}
    <div class="ambience-clip" aria-hidden="true">
      <div
        class="ambience"
        style="background: radial-gradient(48% 150% at 10% 50%, {ambience.primary}66 0%, transparent 65%), linear-gradient(90deg, {ambience.background} 0%, {ambience.secondary}88 55%, {ambience.background} 100%)"
      ></div>
      <div
        class="ambience-bar"
        style="background: linear-gradient(90deg, transparent 5%, {ambience.accent} 35%, {ambience.primary} 65%, transparent 95%)"
      ></div>
    </div>
  {/if}

  {#if showQueue}
    <div class="queue-panel" role="dialog" aria-label="播放队列">
      <div class="queue-head">
        <span class="queue-title">播放队列</span>
        <span class="chip">{queue.length} 首</span>
        {#if queue.length > 0}
          <button class="btn ghost sm" onclick={queueClear}>清空</button>
        {/if}
        <button
          class="icon-btn tiny"
          onclick={() => (showQueue = false)}
          title="关闭队列"
          aria-label="关闭队列"
        >
          <X size={15} />
        </button>
      </div>
      <div class="queue-list" role="list" bind:this={queueListEl} onscroll={onQueueScroll}>
        {#if queueLoading && queue.length === 0}
          <div class="queue-empty"><Loader2 size={15} class="rm-spin" /> 加载中…</div>
        {:else if queue.length === 0}
          <div class="queue-empty">队列为空，先播放一首歌吧</div>
        {:else}
          <div class="queue-virtual" style="height:{queue.length * QUEUE_ROW_H}px">
            {#each visibleQueue as { song, i } (song.id + '-' + i)}
              <div
                class="queue-item"
                class:active={song.id === ps.currentSongId}
                role="listitem"
                style="top:{i * QUEUE_ROW_H}px"
              >
                <button
                  class="q-play"
                  onclick={() => playQueueIndex(i)}
                  aria-label={`播放 ${song.title}`}
                >
                  <span class="q-index" aria-hidden="true">{song.id === ps.currentSongId ? '▶' : i + 1}</span>
                  <span class="q-title truncate">{song.title}</span>
                  <span class="q-artist truncate">{song.artist || '—'}</span>
                  <span class="q-time">{formatDuration(song.duration)}</span>
                </button>
                <span class="q-actions">
                  <button
                    class="q-btn"
                    onclick={() => queueMove(i, -1)}
                    title="上移"
                    aria-label={`上移 ${song.title}`}
                    disabled={i === 0}>↑</button
                  >
                  <button
                    class="q-btn"
                    onclick={() => queueMove(i, 1)}
                    title="下移"
                    aria-label={`下移 ${song.title}`}
                    disabled={i === queue.length - 1}>↓</button
                  >
                  <button
                    class="q-btn"
                    onclick={() => queueRemove(i)}
                    title="移出队列"
                    aria-label={`把 ${song.title} 移出队列`}>×</button
                  >
                </span>
              </div>
            {/each}
          </div>
        {/if}
      </div>
    </div>
  {/if}

  <!-- 左：当前曲目（点击封面即可展开沉浸播放详情） -->
  <div class="track">
    <button
      type="button"
      class="cover-btn"
      onclick={() => onLyrics?.()}
      title={lyricsActive ? '收起沉浸播放页' : '展开沉浸播放页与歌词'}
      aria-label={lyricsActive ? '收起沉浸播放页' : '展开沉浸播放页与歌词'}
    >
      <div class="cover track-cover">
        {#if coverUrl}
          <img src={coverUrl} alt="专辑封面" decoding="async" />
        {:else}
          <Music2 size={20} strokeWidth={1.6} />
        {/if}
      </div>
      <span class="cover-expand" aria-hidden="true"><Maximize2 size={14} /></span>
    </button>

    <div class="track-text">
      <p class="track-title truncate" title={ps.currentSongTitle}>
        {ps.currentSongTitle || '暂无播放'}
      </p>
      <p class="track-artist truncate">
        {ps.currentSongArtist || '从音乐库挑选一首开启聆听'}
      </p>
    </div>

    <div class="track-ops">
      <button
        class="icon-btn fav-btn"
        class:is-active={isFav || favDone}
        onclick={addFavorite}
        disabled={ps.currentSongId === null || favBusy}
        title={isFav ? '取消本地收藏' : '添加到本地收藏'}
        aria-label={isFav ? '取消本地收藏' : '添加到本地收藏'}
      >
        {#if favDone}<Check size={16} />{:else}<Heart size={16} fill={isFav ? 'currentColor' : 'none'} />{/if}
      </button>
      <button
        class="icon-btn"
        onclick={addCurrentToPlaylist}
        disabled={ps.currentSongId === null}
        title="收藏到歌单"
        aria-label="收藏到歌单"
      >
        <ListMusic size={16} />
      </button>
      <button
        class="icon-btn"
        onclick={() => void exportCurrentBundle()}
        disabled={ps.currentSongId === null || exporting}
        title="一键导出当前歌曲 MP3 与歌词"
        aria-label="一键导出当前歌曲 MP3 与歌词"
      >
        {#if exporting}<Loader2 size={15} class="rm-spin" />{:else}<Download size={16} />{/if}
      </button>
    </div>
  </div>

  <!-- 中：播放控制与进度条 -->
  <div class="center">
    <div class="controls">
      <button
        class="icon-btn ctrl-mode"
        class:is-active={ps.mode === 'shuffle' || ps.mode === 'singleLoop'}
        onclick={cycleMode}
        title={modeTitle}
        aria-label={modeTitle}
      >
        <ModeIcon size={16} />
      </button>
      <button class="icon-btn" onclick={prev} title="上一首" aria-label="上一首">
        <SkipBack size={18} fill="currentColor" />
      </button>
      <button
        class="play-btn"
        class:is-playing={ps.playing}
        onclick={togglePlay}
        title={ps.playing ? '暂停' : '播放'}
        aria-label={ps.playing ? '暂停' : '播放'}
      >
        <span class="play-ico" class:on={!ps.playing}>
          <Play size={18} fill="currentColor" style="margin-left:2px" />
        </span>
        <span class="play-ico" class:on={ps.playing}>
          <Pause size={18} fill="currentColor" />
        </span>
      </button>
      <button class="icon-btn" onclick={next} title="下一首" aria-label="下一首">
        <SkipForward size={18} fill="currentColor" />
      </button>
      <button
        class="icon-btn ctrl-mode"
        onclick={toggleQueue}
        class:is-active={showQueue || queueOpen}
        title={queueOpen ? '收起播放队列' : '播放队列'}
        aria-label={queueOpen ? '收起播放队列' : '播放队列'}
      >
        <ListMusic size={16} />
      </button>
    </div>

    <div class="progress-row">
      <span class="time t-num">{formatDuration(displaySec)}</span>
      <div
        class="bar"
        class:dragging
        bind:this={barEl}
        role="slider"
        tabindex="0"
        aria-label="播放进度"
        aria-valuemin="0"
        aria-valuemax={Math.round(durationSec)}
        aria-valuenow={Math.round(displaySec)}
        aria-valuetext={formatDuration(displaySec)}
        onpointerdown={onBarDown}
        onpointermove={onBarMove}
        onpointerup={onBarUp}
        onpointercancel={onBarUp}
        onpointerleave={onBarLeave}
        onkeydown={onBarKey}
      >
        <div class="bar-track">
          <div class="bar-fill" style="width:{progressPct}%"></div>
          <div class="bar-thumb" style="left:{progressPct}%"></div>
          {#if hoverSec !== null && !dragging}
            <div class="bar-hover" style="left:{hoverX}px"></div>
          {/if}
        </div>
        {#if dragging}
          <div class="bar-tip" style="left:{progressPct}%">{formatDuration(dragSec)}</div>
        {:else if hoverSec !== null}
          <div class="bar-tip" style="left:{hoverX}px">{formatDuration(hoverSec)}</div>
        {/if}
      </div>
      <span class="time t-num">{formatDuration(durationSec)}</span>
    </div>
  </div>

  <!-- 右：歌词详情 & 音量 -->
  <div class="aux">
    {#if ps.sampleRate > 0}
      <span class="quality-pill t-num">{(ps.sampleRate / 1000).toFixed(1)}kHz</span>
    {/if}
    {#if lyricsStore.desktopVisible && lyricsStore.desktop.clickThrough}
      <button
        class="icon-btn is-active"
        onclick={() =>
          void lyricsStore
            .setDesktopClickThrough(false)
            .catch((e) => noticeStore.show(String(e)))}
        title="桌面歌词处于鼠标穿透状态，点击立即解锁交互（Ctrl+Alt+Shift+L）"
        aria-label="解锁桌面歌词鼠标穿透"
      >
        <MousePointerClick size={15} />
      </button>
    {/if}
    <button
      class="icon-btn"
      class:is-active={lyricsStore.desktopVisible}
      onclick={() =>
        void lyricsStore.toggleDesktop().catch((e) => noticeStore.show(String(e)))}
      title={lyricsStore.desktopVisible ? '隐藏桌面悬浮歌词（Ctrl+Alt+L）' : '打开桌面悬浮歌词（Ctrl+Alt+L）'}
      aria-label="桌面悬浮歌词"
    >
      <PictureInPicture2 size={16} />
    </button>
    <button
      class="lyrics-pill"
      class:is-active={lyricsActive}
      onclick={() => onLyrics?.()}
      title="歌词与沉浸播放详情"
      aria-label="歌词与播放详情"
    >
      <Mic2 size={15} />
      <span>词</span>
    </button>
    <div
      class="volume"
      role="group"
      aria-label="音量"
      onmouseenter={openVolume}
      onmouseleave={scheduleHideVolume}
      onfocusin={openVolume}
      onfocusout={scheduleHideVolume}
    >
      <button
        class="icon-btn"
        onclick={toggleMute}
        title={ps.muted ? '取消静音' : '静音'}
        aria-label={ps.muted ? '取消静音' : '静音'}
      >
        <VolumeIcon size={17} />
      </button>
      {#if showVolume}
        <div class="volume-pop">
          <input
            type="range"
            min="0"
            max="100"
            step="1"
            value={displayVolume}
            style="--vol-pct:{displayVolume}%"
            oninput={onVolume}
            onchange={onVolumeCommit}
            aria-label="音量"
            aria-valuetext={`${displayVolume}%`}
          />
          <span class="volume-num t-num">{displayVolume}%</span>
        </div>
      {/if}
    </div>
  </div>
</footer>

{#if pickerSongs}
  <PlaylistPicker
    songs={pickerSongs}
    onclose={() => (pickerSongs = null)}
    ondone={(text, ok) => notify(ok ? 'ok' : 'err', text)}
  />
{/if}

{#if barToast}
  <div class="bar-toast" class:err={barToast.kind === 'err'} role="status">{barToast.text}</div>
{/if}

<style>
  .bar-toast {
    position: fixed;
    left: 50%;
    bottom: calc(var(--player-h) + 22px);
    transform: translateX(-50%);
    z-index: 58;
    padding: 8px 15px;
    border-radius: var(--r-full);
    font-size: 12px;
    font-weight: 550;
    background: var(--panel-elevated);
    border: 1px solid var(--border);
    color: var(--text);
    box-shadow: var(--rim), var(--shadow-md);
    animation: toast-in var(--t-base) var(--ease);
  }
  .bar-toast.err {
    background: var(--danger-soft);
    border-color: var(--danger-border);
    color: var(--danger-text);
  }

  /* 悬浮 Studio Dock */
  .player-bar {
    position: relative;
    flex-shrink: 0;
    height: var(--player-h);
    margin: var(--shell-gap);
    display: grid;
    grid-template-columns: minmax(0, 30fr) minmax(0, 42fr) minmax(0, 28fr);
    align-items: center;
    gap: 18px;
    padding: 0 18px;
    border-radius: var(--r-lg);
    background: var(--dock-bg);
    border: 1px solid var(--border-soft);
    box-shadow: var(--rim), var(--dock-shadow);
    z-index: 30;
  }
  .ambience-clip {
    position: absolute;
    inset: 0;
    border-radius: inherit;
    overflow: hidden;
    pointer-events: none;
    z-index: 0;
  }
  .player-bar > :not(.ambience-clip) {
    position: relative;
    z-index: 1;
  }
  .ambience {
    position: absolute;
    inset: 0;
    opacity: 0.42;
    transition: background 700ms var(--ease);
  }
  :global([data-theme='light']) .ambience {
    opacity: 0.14;
  }
  .ambience-bar {
    position: absolute;
    top: 0;
    left: 0;
    right: 0;
    height: 2px;
    opacity: 0.85;
    transition: background 700ms var(--ease);
  }

  /* ---------- 左 ---------- */
  .track {
    display: flex;
    align-items: center;
    gap: 12px;
    min-width: 0;
  }
  .cover-btn {
    position: relative;
    padding: 0;
    border: none;
    background: transparent;
    border-radius: var(--r-md);
    cursor: pointer;
    flex-shrink: 0;
    transition: transform var(--t-fast) var(--ease);
  }
  .cover-btn:hover {
    transform: translateY(-1px);
  }
  .track-cover {
    width: 54px;
    height: 54px;
    border-radius: var(--r-md);
    box-shadow: 0 6px 18px -6px rgba(0, 0, 0, 0.42), inset 0 0 0 1px var(--border-soft);
  }
  .cover-expand {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    border-radius: var(--r-md);
    background: rgba(10, 12, 18, 0.56);
    color: #ffffff;
    opacity: 0;
    transition: opacity var(--t-fast) var(--ease);
  }
  .cover-btn:hover .cover-expand,
  .cover-btn:focus-visible .cover-expand {
    opacity: 1;
  }
  .track-text {
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 3px;
  }
  .track-title {
    margin: 0;
    font-size: 13.5px;
    font-weight: 650;
    line-height: 1.25;
  }
  .track-artist {
    margin: 0;
    font-size: 12px;
    color: var(--text-muted);
  }
  .track-ops {
    display: flex;
    align-items: center;
    gap: 2px;
    margin-left: 4px;
    flex-shrink: 0;
  }

  /* ---------- 中 ---------- */
  .center {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 5px;
    min-width: 0;
  }
  .controls {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .play-btn {
    position: relative;
    display: grid;
    place-items: center;
    width: 40px;
    height: 40px;
    border: none;
    border-radius: 50%;
    background: linear-gradient(135deg, var(--accent) 0%, var(--accent-2) 100%);
    color: var(--accent-contrast);
    cursor: pointer;
    box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.28), 0 6px 18px -6px var(--accent-glow);
    transition: transform 160ms var(--ease-spring), filter var(--t-fast) var(--ease),
      box-shadow var(--t-base) var(--ease);
  }
  .play-btn.is-playing {
    box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.32), 0 0 22px -2px var(--accent-glow);
  }
  .play-btn:hover:not(:disabled) {
    filter: brightness(1.08);
    transform: scale(1.07);
  }
  .play-btn:active:not(:disabled) {
    transform: scale(0.92);
  }
  .play-ico {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    opacity: 0;
    transform: scale(0.55) rotate(-65deg);
    transition: opacity 170ms var(--ease), transform 220ms var(--ease-spring);
    pointer-events: none;
  }
  .play-ico.on {
    opacity: 1;
    transform: scale(1) rotate(0deg);
  }
  .ctrl-mode {
    color: var(--text-faint);
  }

  .progress-row {
    display: flex;
    align-items: center;
    gap: 10px;
    width: 100%;
    max-width: 560px;
  }
  .time {
    font-size: 11px;
    color: var(--text-faint);
    min-width: 34px;
  }
  .time:last-child {
    text-align: right;
  }

  .bar {
    position: relative;
    flex: 1;
    height: 16px;
    display: flex;
    align-items: center;
    cursor: pointer;
    outline: none;
  }
  .bar:focus-visible .bar-track {
    box-shadow: 0 0 0 2px var(--accent-soft);
  }
  .bar-track {
    position: relative;
    width: 100%;
    height: 4px;
    border-radius: var(--r-full);
    background: color-mix(in srgb, var(--text-faint) 24%, transparent);
    transition: height var(--t-fast) var(--ease);
  }
  .bar:hover .bar-track,
  .bar.dragging .bar-track,
  .bar:focus-visible .bar-track {
    height: 6px;
  }
  .bar-fill {
    position: absolute;
    inset: 0 auto 0 0;
    border-radius: var(--r-full);
    background: linear-gradient(90deg, var(--accent) 0%, var(--accent-2) 100%);
  }
  .bar-thumb {
    position: absolute;
    top: 50%;
    width: 0;
    height: 0;
    border-radius: 50%;
    background: #ffffff;
    border: 2px solid var(--accent);
    box-shadow: 0 2px 8px rgba(0, 0, 0, 0.35);
    transform: translate(-50%, -50%);
    transition: width var(--t-fast) var(--ease), height var(--t-fast) var(--ease);
  }
  .bar:hover .bar-thumb,
  .bar.dragging .bar-thumb,
  .bar:focus-visible .bar-thumb {
    width: 13px;
    height: 13px;
  }
  .bar-hover {
    position: absolute;
    top: -2px;
    bottom: -2px;
    width: 2px;
    border-radius: 1px;
    background: var(--text-muted);
    opacity: 0.7;
  }
  .bar-tip {
    position: absolute;
    bottom: 18px;
    transform: translateX(-50%);
    padding: 3px 7px;
    border-radius: var(--r-xs);
    background: var(--panel-elevated);
    border: 1px solid var(--border);
    box-shadow: var(--shadow-sm);
    color: var(--text);
    font-size: 10.5px;
    font-weight: 600;
    font-variant-numeric: tabular-nums;
    pointer-events: none;
    white-space: nowrap;
  }

  /* ---------- 右 ---------- */
  .aux {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: 8px;
  }
  .quality-pill {
    display: inline-flex;
    align-items: center;
    height: 22px;
    padding: 0 8px;
    border-radius: var(--r-full);
    border: 1px solid var(--border-soft);
    background: var(--panel-hover);
    color: var(--text-faint);
    font-size: 10px;
    font-weight: 650;
    letter-spacing: 0.04em;
  }
  .lyrics-pill {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    height: 32px;
    padding: 0 11px;
    border: 1px solid var(--border-soft);
    border-radius: var(--r-full);
    background: var(--panel-hover);
    color: var(--text-muted);
    font-size: 12px;
    font-weight: 600;
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease),
      border-color var(--t-fast) var(--ease);
  }
  .lyrics-pill:hover {
    background: var(--selected);
    color: var(--text);
  }
  .lyrics-pill.is-active {
    background: var(--accent-soft);
    border-color: var(--accent-border);
    color: var(--accent);
  }
  .volume {
    position: relative;
    display: flex;
    align-items: center;
  }
  .volume-pop {
    position: absolute;
    bottom: calc(100% + 12px);
    right: 0;
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 10px 14px;
    border: 1px solid var(--border);
    border-radius: var(--r-full);
    background: var(--panel-elevated);
    box-shadow: var(--rim), var(--shadow-lg);
    animation: menu-in 150ms var(--ease);
    z-index: 45;
  }
  .volume-num {
    min-width: 30px;
    font-size: 11px;
    font-weight: 600;
    color: var(--text-muted);
    text-align: right;
  }
  .volume input[type='range'] {
    -webkit-appearance: none;
    appearance: none;
    width: 108px;
    height: 16px;
    background: transparent;
    cursor: pointer;
  }
  .volume input[type='range']::-webkit-slider-runnable-track {
    height: 4px;
    border-radius: var(--r-full);
    background: linear-gradient(
      to right,
      var(--accent) 0%,
      var(--accent-2) var(--vol-pct, 80%),
      var(--border) var(--vol-pct, 80%),
      var(--border) 100%
    );
  }
  .volume input[type='range']::-webkit-slider-thumb {
    -webkit-appearance: none;
    appearance: none;
    width: 13px;
    height: 13px;
    margin-top: -4.5px;
    border-radius: 50%;
    background: #ffffff;
    border: 2px solid var(--accent);
    box-shadow: 0 2px 6px rgba(0, 0, 0, 0.3);
    transition: transform var(--t-fast) var(--ease);
  }
  .volume input[type='range']:hover::-webkit-slider-thumb {
    transform: scale(1.16);
  }

  /* ---------- 托盘兜底队列面板 ---------- */
  .queue-panel {
    position: absolute;
    right: 12px;
    bottom: calc(100% + 12px);
    width: 390px;
    max-height: 56vh;
    display: flex;
    flex-direction: column;
    border-radius: var(--r-lg);
    border: 1px solid var(--border);
    background: var(--panel-elevated);
    box-shadow: var(--rim), var(--shadow-lg);
    overflow: hidden;
    z-index: 40;
    animation: menu-in var(--t-page) var(--ease);
  }
  .queue-head {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 11px 14px;
    border-bottom: 1px solid var(--divider);
  }
  .queue-title {
    font-size: 13.5px;
    font-weight: 650;
  }
  .queue-head .chip {
    margin-right: auto;
  }
  .queue-list {
    overflow-y: auto;
    padding: 6px;
  }
  .queue-empty {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 6px;
    padding: 28px;
    font-size: 12px;
    color: var(--text-muted);
  }
  .queue-virtual {
    position: relative;
  }
  .queue-item {
    position: absolute;
    left: 0;
    right: 0;
    height: 42px;
    display: grid;
    grid-template-columns: minmax(0, 1fr) 56px;
    align-items: center;
    gap: 8px;
    padding: 0 8px;
    border-radius: var(--r-sm);
    font-size: 12px;
  }
  .q-play {
    display: grid;
    grid-template-columns: 22px minmax(0, 1fr) 88px 42px;
    align-items: center;
    gap: 8px;
    min-width: 0;
    padding: 0;
    border: none;
    background: transparent;
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
  }
  .queue-item:hover {
    background: var(--panel-hover);
  }
  .queue-item.active {
    color: var(--accent);
    background: var(--accent-soft);
  }
  .q-index {
    color: var(--text-faint);
    text-align: center;
    font-size: 11px;
  }
  .q-artist,
  .q-time {
    color: var(--text-faint);
    font-size: 11px;
  }
  .q-time {
    text-align: right;
    font-variant-numeric: tabular-nums;
  }
  .q-actions {
    display: flex;
    justify-content: flex-end;
    gap: 2px;
    opacity: 0;
  }
  .queue-item:hover .q-actions,
  .queue-item:focus-within .q-actions {
    opacity: 1;
  }
  .q-btn {
    width: 18px;
    height: 18px;
    display: grid;
    place-items: center;
    border: none;
    border-radius: var(--r-xs);
    background: transparent;
    color: var(--text-muted);
    font-size: 11px;
    cursor: pointer;
  }
  .q-btn:hover:not(:disabled) {
    background: var(--panel-hover);
    color: var(--text);
  }
  .q-btn:disabled {
    opacity: 0.25;
    cursor: default;
  }

  @media (max-width: 1180px) {
    .player-bar {
      gap: 12px;
      padding: 0 14px;
    }
    .quality-pill {
      display: none;
    }
  }
  @media (max-width: 1020px) {
    .lyrics-pill span {
      display: none;
    }
    .lyrics-pill {
      padding: 0 9px;
    }
    .ctrl-mode:first-child {
      display: none;
    }
  }
  @media (max-width: 860px) {
    .player-bar {
      grid-template-columns: minmax(0, 28fr) minmax(0, 46fr) minmax(0, 26fr);
      gap: 10px;
      padding: 0 12px;
    }
    .track-ops {
      display: none;
    }
    .track-cover {
      width: 44px;
      height: 44px;
    }
    .aux {
      gap: 5px;
    }
  }
  @media (max-width: 680px) {
    .player-bar {
      grid-template-columns: minmax(0, 1.05fr) minmax(0, 1.55fr) auto;
      gap: 8px;
      padding: 0 10px;
    }
    .track {
      gap: 8px;
    }
    .track-cover {
      width: 38px;
      height: 38px;
    }
    .track-title {
      font-size: 12.5px;
    }
    .track-artist {
      font-size: 11px;
    }
    .controls {
      gap: 4px;
    }
    .play-btn {
      width: 34px;
      height: 34px;
    }
    .ctrl-mode {
      display: none;
    }
    .time {
      font-size: 10px;
      min-width: 28px;
    }
    .progress-row {
      gap: 6px;
    }
    .lyrics-pill {
      height: 28px;
      padding: 0 7px;
    }
    .aux {
      gap: 3px;
    }
  }
  @media (max-width: 560px) {
    .player-bar {
      grid-template-columns: minmax(0, 1fr) minmax(136px, 1.3fr) auto;
      gap: 6px;
      padding: 0 8px;
    }
    .track-artist,
    .time {
      display: none;
    }
    .queue-panel {
      width: min(360px, calc(100vw - 20px));
      right: 6px;
    }
  }
</style>
