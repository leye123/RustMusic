<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import {
    Play, Pause, SkipBack, SkipForward, Volume2, Volume1, VolumeX,
    Repeat, Repeat1, Shuffle, ArrowRightLeft, ListMusic, Mic2, X, Loader2, Heart, Check,
  } from '@lucide/svelte';
  import { convertFileSrc } from '@tauri-apps/api/core';
  import { playerApi } from '../services/player';
  import { noticeStore } from '../stores/notice.svelte';
  import { mediaApi } from '../services/media';
  import { manageApi } from '../services/manage';
  import PlaylistPicker from './music/PlaylistPicker.svelte';
  import { playerStore } from '../stores/player.svelte';
  import { visualStore } from '../stores/visual.svelte';
  import { formatDuration, type PlayMode, type Song } from '../types/music';

  interface Props {
    onLyrics?: () => void;
    lyricsActive?: boolean;
    /// 托盘"播放队列"发来的打开计数（每次 +1 打开一次面板）
    queueSignal?: number;
    /// 右侧常驻队列面板是否展开
    queueOpen?: boolean;
    /// 切换右侧队列面板（与顶栏按钮共用同一个入口）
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

  // ---- 封面 ----
  let coverUrl = $state<string | null>(null);
  let coverFor = $state<number | null>(null);
  /// 重新可见时递增，让封面 effect 重跑（隐藏期间不拉封面）
  let visibleTick = $state(0);

  onMount(() => {
    const onVis = () => {
      if (!document.hidden) visibleTick += 1;
    };
    document.addEventListener('visibilitychange', onVis);
    return () => document.removeEventListener('visibilitychange', onVis);
  });

  $effect(() => {
    void visibleTick;
    const id = ps.currentSongId;
    if (id === coverFor) return;
    // 窗口隐藏时不拉封面：长时间后台播放会切很多歌，每次都读文件+解码毫无意义。
    // 不写 coverFor，重新可见时 visibleTick 变化会让这里重跑并补上当前封面。
    if (typeof document !== 'undefined' && document.hidden) return;
    coverFor = id;
    if (id === null || id === undefined) {
      coverUrl = null;
      return;
    }
    mediaApi
      .getCurrentCover()
      .then((p) => (coverUrl = p ? convertFileSrc(p) : null))
      .catch(() => (coverUrl = null));
  });

  // ---- 进度条（点击跳转 + 拖动 + 悬停提示）----
  let barEl: HTMLDivElement | null = $state(null);
  let dragging = $state(false);
  let dragSec = $state(0);
  let hoverSec = $state<number | null>(null);
  let hoverX = $state(0);

  // 松手后到后端真正跳到位之间，后端 250ms 事件推来的仍是旧位置；
  // 没有这层预览保持，进度条会在 seek 完成前「回弹」。
  let seekSeq = 0;
  let pendingSeek = $state<number | null>(null);

  const positionSec = $derived(
    dragging ? dragSec : (pendingSeek ?? ps.positionMs / 1000),
  );
  /// 显示用秒数：时间文本不能超过总时长。
  /// 元数据时长偏短（VBR MP3 / 带尾部静音）时，后端位置会超过总时长，
  /// 进度条因为钳到 100% 而不动，时间文本却一直往上涨——看着像"时间不更新只会累加"。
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

  /// 提交最终目标时间：只发一次 IPC；序号丢弃过期响应，失败时恢复真实播放位置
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
  // 滑块必须"本地优先"：后端每 250ms 广播一次播放状态，命令还在队列里时广播值仍是旧的，
  // 若直接受控渲染，拖动过程中 thumb 会被拽回原位，看起来就是"改了又变回去"。
  let volumeDraft = $state<number | null>(null);
  let volumeTimer: ReturnType<typeof setTimeout> | null = null;
  let volumeSettleTimer: ReturnType<typeof setTimeout> | null = null;
  let volumeSeq = 0;

  const displayVolume = $derived(volumeDraft ?? (ps.muted ? 0 : ps.volume));

  /** 下发音量：只采纳"最后一次请求"的响应，避免并发 IPC 响应乱序把新值覆盖成旧值 */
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
    // 拖音量时若处于静音，自动解除静音（否则推上去也没声音）
    if (ps.muted) {
      playerApi.setMuted(false).then((s) => playerStore.update(s)).catch((e) => noticeStore.show(String(e)));
    }
    // 节流：拖动过程中最多每 70ms 发一次，松手时再补最终值
    if (!volumeTimer) {
      volumeTimer = setTimeout(() => {
        volumeTimer = null;
        if (volumeDraft !== null) commitVolume(volumeDraft);
      }, 70);
    }
  }

  /** 松手 / 键盘调整结束：立即提交最终值，并短暂锁定本地显示等后端对齐 */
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

  onDestroy(() => {
    if (volumeTimer) clearTimeout(volumeTimer);
    if (volumeSettleTimer) clearTimeout(volumeSettleTimer);
    if (barToastTimer) clearTimeout(barToastTimer);
  });

  // ---- 音量浮层：点图标展开，鼠标离开后延迟收起 ----
  let showVolume = $state(false);
  let volumeHideTimer: ReturnType<typeof setTimeout> | null = null;

  function openVolume() {
    if (volumeHideTimer) {
      clearTimeout(volumeHideTimer);
      volumeHideTimer = null;
    }
    showVolume = true;
  }

  /// 延迟收起：鼠标从图标移到浮层（或反向）时会短暂离开，立即收起会让面板闪烁
  function scheduleHideVolume() {
    if (volumeHideTimer) clearTimeout(volumeHideTimer);
    volumeHideTimer = setTimeout(() => {
      volumeHideTimer = null;
      showVolume = false;
    }, 420);
  }

  function toggleMute() {
    // 静音/取消静音立即接管显示，不要被拖动后的本地音量残留挡住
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

  // ---- 收藏 / 加入歌单 ----
  let favDone = $state(false);
  let pickerSongs = $state<Song[] | null>(null);
  let barToast = $state<{ kind: 'ok' | 'err'; text: string } | null>(null);
  let barToastTimer: ReturnType<typeof setTimeout> | null = null;

  function notify(kind: 'ok' | 'err', text: string) {
    barToast = { kind, text };
    if (barToastTimer) clearTimeout(barToastTimer);
    barToastTimer = setTimeout(() => (barToast = null), 3200);
  }

  /// 播放状态里只有 id/标题，这里取完整 Song（含 sourceType / remoteId）
  async function currentSong(): Promise<Song | null> {
    try {
      return await playerApi.getCurrentSong();
    } catch {
      return null;
    }
  }

  async function addFavorite() {
    const song = await currentSong();
    if (!song) {
      notify('err', '当前没有可收藏的歌曲');
      return;
    }
    // 本地收藏只收录本地歌曲；云端歌曲的收藏状态由平台同步维护，不做假成功
    if (song.sourceType === 'remote') {
      notify('err', '云端歌曲请在酷狗客户端收藏；可用右侧按钮「收藏到歌单」');
      return;
    }
    try {
      const res = await manageApi.favoriteSongs([song]);
      if (res.added > 0) {
        favDone = true;
        setTimeout(() => (favDone = false), 1600);
        notify('ok', `已收藏：${song.title}`);
      } else if (res.skipped > 0) {
        notify('ok', `已在收藏中：${song.title}`);
      } else {
        notify('err', `收藏失败：${song.title}`);
      }
    } catch (e) {
      notify('err', `收藏失败：${String(e)}`);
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

  // ---- 播放队列 ----
  let showQueue = $state(false);
  let queue = $state<Song[]>([]);
  let queueLoading = $state(false);

  // 虚拟滚动：「播放全部」会把整库（可达 10000 首）塞进队列，
  // 全量渲染会让面板卡死。固定行高 + 只渲染可见窗口。
  const QUEUE_ROW_H = 40;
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

  /// 队列入口统一走右侧常驻面板：之前这里开的是另一个弹窗，
  /// 用户在顶栏关掉侧栏后再点这个按钮，弹出的是不起眼的小窗，看起来像「没反应」。
  function toggleQueue() {
    if (ontogglequeue) {
      ontogglequeue();
      return;
    }
    showQueue = !showQueue;
    if (showQueue) void refreshQueue();
  }

  /// Esc 关闭队列面板。面板不是模态的，所以只处理这一个键，不拦截其他按键。
  function onWindowKey(e: KeyboardEvent) {
    if (e.key === 'Escape' && showQueue) showQueue = false;
  }

  // 托盘菜单选择"播放队列"：直接展开面板并刷新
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

  // 专辑氛围：底部播放器也要有（需求：播放详情页和底部播放器附近使用动态氛围背景）。
  // 这样即使不打开播放详情页，也能直接看到切换歌曲带来的色彩变化。
  $effect(() => {
    void visualStore.load(ps.currentSongId ?? null);
  });

  const ambience = $derived(visualStore.current);
</script>

<svelte:window onkeydown={onWindowKey} />

<footer class="player-bar">
  <!-- 氛围层：颜色跟随当前专辑封面，纯装饰、不参与交互 -->
  {#if ambience && visualStore.backdrop}
    <div
      class="ambience"
      aria-hidden="true"
      style="background: linear-gradient(90deg, {ambience.background} 0%, {ambience.secondary} 55%, {ambience.background} 100%)"
    ></div>
    <!-- 顶部彩色光带：颜色跟随专辑强调色，让「氛围」在深色栏上也一眼可见 -->
    <div
      class="ambience-bar"
      aria-hidden="true"
      style="background: linear-gradient(90deg, transparent, {ambience.accent}, transparent)"
    ></div>
  {/if}
  {#if showQueue}
    <div class="queue-panel" role="dialog" aria-label="播放队列">
      <div class="queue-head">
        <span class="queue-title">播放队列</span>
        <span class="queue-count">{queue.length} 首</span>
        {#if queue.length > 0}
          <button class="btn ghost sm" onclick={queueClear}>清空</button>
        {/if}
        <button
          class="icon-btn"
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

  <!-- 左：当前歌曲 -->
  <div class="track">
    <div class="cover track-cover">
      {#if coverUrl}
        <img src={coverUrl} alt="专辑封面" />
      {/if}
    </div>
    <div class="track-text">
      <p class="track-title truncate" title={ps.currentSongTitle}>
        {ps.currentSongTitle || '暂无播放'}
      </p>
      <p class="track-artist truncate">
        {ps.currentSongArtist || '从音乐库选择一首歌开始'}
      </p>
    </div>
    <button
      class="icon-btn fav-btn"
      class:is-active={favDone}
      onclick={addFavorite}
      disabled={ps.currentSongId === null}
      title={favDone ? '已加入收藏' : '添加到收藏'}
      aria-label="添加到收藏"
    >
      {#if favDone}<Check size={16} />{:else}<Heart size={16} />{/if}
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
  </div>

  <!-- 中：播放控制 -->
  <div class="center">
    <div class="controls">
      <button class="icon-btn ctrl-mode" onclick={cycleMode} title={modeTitle} aria-label={modeTitle}>
        <ModeIcon size={17} />
      </button>
      <button class="icon-btn" onclick={prev} title="上一首" aria-label="上一首">
        <SkipBack size={19} fill="currentColor" />
      </button>
      <button
        class="play-btn"
        onclick={togglePlay}
        title={ps.playing ? '暂停' : '播放'}
        aria-label={ps.playing ? '暂停' : '播放'}
      >
        <!-- 两个图标叠放做交叉淡入：{#if} 直接替换 DOM 无法过渡，会生硬跳变 -->
        <span class="play-ico" class:on={!ps.playing}>
          <Play size={19} fill="currentColor" />
        </span>
        <span class="play-ico" class:on={ps.playing}>
          <Pause size={19} fill="currentColor" />
        </span>
      </button>
      <button class="icon-btn" onclick={next} title="下一首" aria-label="下一首">
        <SkipForward size={19} fill="currentColor" />
      </button>
      <button
        class="icon-btn ctrl-mode"
        onclick={toggleQueue}
        class:is-active={showQueue || queueOpen}
        title={queueOpen ? '收起播放队列' : '播放队列'}
        aria-label={queueOpen ? '收起播放队列' : '播放队列'}
      >
        <ListMusic size={17} />
      </button>
    </div>

    <div class="progress-row">
      <span class="time t-num">{formatDuration(displaySec)}</span>
      <div
        class="bar"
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

  <!-- 右：辅助控制 -->
  <div class="aux">
    <button
      class="icon-btn"
      class:is-active={lyricsActive}
      onclick={() => onLyrics?.()}
      title="歌词与播放详情"
      aria-label="歌词与播放详情"
    >
      <Mic2 size={18} />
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
        <VolumeIcon size={18} />
      </button>
      {#if showVolume}
        <div class="volume-pop">
          <input
            type="range"
            min="0"
            max="100"
            step="1"
            value={displayVolume}
            oninput={onVolume}
            onchange={onVolumeCommit}
            aria-label="音量"
            aria-valuetext={`${displayVolume}%`}
          />
          <span class="volume-num t-num">{displayVolume}</span>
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
    bottom: calc(var(--player-h) + 14px);
    transform: translateX(-50%);
    z-index: 58;
    padding: 8px 14px;
    border-radius: 999px;
    font-size: 12px;
    background: var(--panel);
    border: 1px solid var(--border);
    color: var(--text);
    box-shadow: 0 10px 26px rgba(0, 0, 0, 0.18);
  }
  .bar-toast.err { border-color: #fca5a5; color: #b91c1c; }
  .player-bar {
    position: relative;
    flex-shrink: 0;
    height: var(--player-h);
    display: grid;
    grid-template-columns: minmax(0, 28fr) minmax(0, 44fr) minmax(0, 28fr);
    align-items: center;
    gap: 20px;
    padding: 0 22px;
    background: var(--sidebar);
    border-top: 1px solid var(--divider);
    box-shadow: 0 -22px 44px -40px rgba(0, 0, 0, 0.9);
    /* 建立层叠上下文：向上展开的音量浮层/队列弹窗要压住内容区 */
    z-index: 30;
    /*
     * 这里**不能**写 overflow: hidden：音量和队列都是向上展开的浮层，
     * 一旦裁剪就会整个被砍掉（实测：调音量的面板被播放界面挡住）。
     * 氛围层用 inset:0 定位，本来就不会溢出，不需要裁剪兜底。
     */
  }
  /* 氛围层是背景色块：内容必须显式抬起，否则绝对定位层会盖在文字上面，
     浅色主题下深色氛围 + 深色文字会直接糊成一片 */
  .player-bar > :not(.ambience):not(.ambience-bar) {
    position: relative;
    z-index: 1;
  }
  /* 浅色主题下氛围只留一点点，保证深色文字的对比度 */
  :global([data-theme='light']) .ambience {
    opacity: 0.14;
  }
  .ambience {
    position: absolute;
    inset: 0;
    border-radius: 0;
    opacity: 0.62;
    transition: background 600ms var(--ease);
    pointer-events: none;
  }
  .ambience-bar {
    position: absolute;
    top: 0;
    left: 0;
    right: 0;
    height: 2px;
    opacity: 0.9;
    transition: background 600ms var(--ease);
    pointer-events: none;
  }
  .track,
  .center,
  .aux {
    position: relative;
    z-index: 1;
  }

  /* ---------- 左 ---------- */
  .track {
    display: flex;
    align-items: center;
    gap: 12px;
    min-width: 0;
  }
  .track-cover {
    width: 58px;
    height: 58px;
    border-radius: var(--r-sm);
    font-size: 0;
  }
  .track-text {
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 3px;
  }
  .track-title {
    margin: 0;
    font-size: 14px;
    font-weight: 600;
    line-height: 1.25;
  }
  .track-artist {
    margin: 0;
    font-size: 12px;
    color: var(--text-muted);
  }
  .fav-btn {
    flex-shrink: 0;
  }

  /* ---------- 中 ---------- */
  .center {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 6px;
    min-width: 0;
  }
  .controls {
    display: flex;
    align-items: center;
    gap: 10px;
  }
  .play-btn {
    position: relative;
    display: grid;
    place-items: center;
    width: 44px;
    height: 44px;
    border: none;
    border-radius: 50%;
    background: var(--accent);
    color: var(--accent-contrast);
    cursor: pointer;
    /* 悬停放大、按下缩小：短时长 + 有回弹感的曲线，反馈要跟手 */
    transition: transform 140ms cubic-bezier(0.2, 0.8, 0.2, 1),
      background var(--t-base) var(--ease), box-shadow var(--t-base) var(--ease);
  }
  .play-btn:hover:not(:disabled) {
    background: var(--accent-hover);
    transform: scale(1.07);
    box-shadow: 0 6px 18px rgba(0, 0, 0, 0.32);
  }
  .play-btn:active:not(:disabled) {
    transform: scale(0.93);
  }
  /* 图标交叉淡入 + 轻微旋转，避免 {#if} 造成的生硬跳变 */
  .play-ico {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    opacity: 0;
    transform: scale(0.55) rotate(-70deg);
    transition: opacity 170ms var(--ease), transform 220ms cubic-bezier(0.2, 0.8, 0.2, 1);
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
    min-width: 36px;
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
    background: var(--border);
    transition: height var(--t-fast) var(--ease);
  }
  .bar:hover .bar-track,
  .bar:focus-visible .bar-track {
    height: 6px;
  }
  .bar-fill {
    position: absolute;
    inset: 0 auto 0 0;
    border-radius: var(--r-full);
    background: var(--accent);
  }
  .bar-thumb {
    position: absolute;
    top: 50%;
    width: 0;
    height: 0;
    border-radius: 50%;
    background: var(--text);
    transform: translate(-50%, -50%);
    transition: width var(--t-fast) var(--ease), height var(--t-fast) var(--ease);
  }
  .bar:hover .bar-thumb,
  .bar:focus-visible .bar-thumb {
    width: 11px;
    height: 11px;
  }
  .bar-hover {
    position: absolute;
    top: -2px;
    bottom: -2px;
    width: 2px;
    border-radius: 1px;
    background: var(--text-faint);
    opacity: 0.7;
  }
  .bar-tip {
    position: absolute;
    bottom: 16px;
    transform: translateX(-50%);
    padding: 2px 6px;
    border-radius: var(--r-xs);
    background: var(--panel);
    border: 1px solid var(--border);
    color: var(--text);
    font-size: 10.5px;
    font-variant-numeric: tabular-nums;
    pointer-events: none;
    white-space: nowrap;
  }

  /* ---------- 右 ---------- */
  .aux {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: 6px;
  }
  .volume {
    position: relative;
    display: flex;
    align-items: center;
  }
  /* 点图标展开的浮层：平时不占宽度，播放器右侧更简洁 */
  .volume-pop {
    position: absolute;
    bottom: calc(100% + 10px);
    right: 0;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 10px 12px;
    border: 1px solid var(--border);
    border-radius: var(--r-md);
    background: var(--panel);
    box-shadow: var(--shadow-md);
    animation: menu-in 160ms var(--ease);
    z-index: 45;
  }
  .volume-num {
    min-width: 22px;
    font-size: 11px;
    color: var(--text-muted);
    text-align: right;
  }
  @media (prefers-reduced-motion: reduce) {
    .volume-pop {
      animation: none;
    }
  }
  .volume input[type='range'] {
    -webkit-appearance: none;
    appearance: none;
    width: 100px;
    height: 14px;
    background: transparent;
    cursor: pointer;
  }
  .volume input[type='range']::-webkit-slider-runnable-track {
    height: 4px;
    border-radius: var(--r-full);
    background: var(--border);
  }
  .volume input[type='range']::-webkit-slider-thumb {
    -webkit-appearance: none;
    appearance: none;
    width: 11px;
    height: 11px;
    margin-top: -3.5px;
    border-radius: 50%;
    background: var(--text);
  }

  /* ---------- 队列面板 ---------- */
  .queue-panel {
    position: absolute;
    right: 18px;
    bottom: calc(100% + 10px);
    width: 380px;
    max-height: 56vh;
    display: flex;
    flex-direction: column;
    border-radius: var(--r-lg);
    border: 1px solid var(--border);
    background: var(--panel);
    box-shadow: 0 18px 44px rgba(0, 0, 0, 0.32);
    overflow: hidden;
    z-index: 40;
    animation: menu-in var(--t-page) var(--ease);
  }
  .queue-head {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 10px 12px;
    border-bottom: 1px solid var(--border-soft);
  }
  .queue-title {
    font-size: 13px;
    font-weight: 600;
  }
  .queue-count {
    font-size: 11px;
    color: var(--text-faint);
    margin-right: auto;
  }
  .queue-list {
    overflow-y: auto;
    padding: 4px;
  }
  .queue-empty {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 6px;
    padding: 26px;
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
    height: 40px;
    display: grid;
    grid-template-columns: minmax(0, 1fr) 56px;
    align-items: center;
    gap: 8px;
    padding: 0 8px;
    border-radius: var(--r-sm);
    font-size: 12px;
  }
  /* 整行可点的区域做成真按钮：之前是 div[role=button] 里再塞三个 button，
     嵌套交互元素对读屏和键盘都不成立，Esc/空格也无法触发。 */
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
  /* 键盘聚焦时也要显示：否则键盘用户看不到自己正停在哪个操作上 */
  .queue-item:hover .q-actions,
  .queue-item:focus-within .q-actions {
    opacity: 1;
  }
  .q-btn {
    width: 17px;
    height: 17px;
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

  /* ---------- 窄窗口 ---------- */
  @media (max-width: 1180px) {
    .player-bar {
      gap: 12px;
      padding: 0 16px;
    }
  }
  @media (max-width: 1060px) {
    .volume {
      display: none;
    }
    .ctrl-mode:first-child {
      display: none;
    }
  }
</style>
