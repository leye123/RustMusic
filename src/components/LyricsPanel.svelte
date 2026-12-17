<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import {
    X, Music2, Disc3, Play, Pause, SkipBack, SkipForward, Heart, Check,
    Shuffle, Repeat, Repeat1, ArrowRightLeft, Sparkles,
  } from '@lucide/svelte';
  import AlbumBackdrop from './AlbumBackdrop.svelte';
  import { visualStore, QUALITY_LABEL } from '../stores/visual.svelte';
  import { mediaApi } from '../services/media';

  import AudioVisualizer from './visualizer/AudioVisualizer.svelte';
  import type { SpectrumMode } from '../types/visualizer';
  import { playerApi } from '../services/player';
  import { manageApi } from '../services/manage';
  import { playerStore } from '../stores/player.svelte';
  import { formatDuration, type Lyrics, type PlayMode } from '../types/music';

  interface Props {
    onclose: () => void;
  }
  let { onclose }: Props = $props();

  const ps = $derived(playerStore.state);
  const cover = $derived(playerStore.currentCover);
  const ambience = $derived(visualStore.current);

  /// 艺术模式（沉浸封面）与歌词模式（分栏同步歌词）
  let mode = $state<'art' | 'lyrics'>('art');

  const VIZ_MODES: { id: SpectrumMode; label: string }[] = [
    { id: 'bars', label: '柱状' },
    { id: 'circular', label: '环形' },
    { id: 'fluid', label: '流体' },
    { id: 'bands', label: '多频段' },
  ];
  let vizMode = $state<SpectrumMode>('bars');

  onMount(() => {
    const saved = localStorage.getItem('rustmusic-spectrum-mode');
    if (saved && VIZ_MODES.some((m) => m.id === saved)) {
      vizMode = saved as SpectrumMode;
    }
  });

  function setVizMode(m: SpectrumMode) {
    vizMode = m;
    localStorage.setItem('rustmusic-spectrum-mode', m);
  }

  let lyrics = $state<Lyrics | null>(null);
  let loadedFor = $state<number | null>(null);
  let lyricsSeq = 0;
  let offsetAdjust = $state(0);
  const totalOffset = $derived((lyrics?.offsetMs ?? 0) - offsetAdjust);
  let scroller: HTMLDivElement | null = $state(null);
  const lineEls: (HTMLButtonElement | undefined)[] = [];
  let lastScrolledIndex = -2;

  // ---- 交互式进度条 ----
  let barEl: HTMLDivElement | null = $state(null);
  let dragging = $state(false);
  let dragSec = $state(0);
  let seekSeq = 0;
  let pendingSeek = $state<number | null>(null);

  const durationSec = $derived(Math.max(ps.durationMs / 1000, 0));
  const positionSec = $derived(dragging ? dragSec : (pendingSeek ?? Math.max(ps.positionMs / 1000, 0)));
  const displaySec = $derived(durationSec > 0 ? Math.min(positionSec, durationSec) : positionSec);
  const progressPct = $derived(durationSec > 0 ? Math.min(100, (positionSec / durationSec) * 100) : 0);

  function ratioAt(clientX: number): number {
    if (!barEl) return 0;
    const rect = barEl.getBoundingClientRect();
    return Math.min(1, Math.max(0, (clientX - rect.left) / rect.width));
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
      .catch(() => {
        if (seq === seekSeq) pendingSeek = null;
      });
  }
  function onBarDown(e: PointerEvent) {
    if (durationSec <= 0) return;
    dragging = true;
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    dragSec = ratioAt(e.clientX) * durationSec;
  }
  function onBarMove(e: PointerEvent) {
    if (!dragging || durationSec <= 0) return;
    dragSec = ratioAt(e.clientX) * durationSec;
  }
  function onBarUp(e: PointerEvent) {
    if (!dragging) return;
    dragging = false;
    commitSeek(ratioAt(e.clientX) * durationSec);
  }

  const activeIndex = $derived.by(() => {
    const lines = lyrics?.lines;
    if (!lines || lines.length === 0) return -1;
    const t = ps.positionMs + totalOffset;
    // 二分查找当前歌词行（O(log n)），减少 4Hz 状态更新时的遍历开销
    let lo = 0;
    let hi = lines.length - 1;
    let ans = -1;
    while (lo <= hi) {
      const mid = (lo + hi) >>> 1;
      if (lines[mid].timeMs <= t) {
        ans = mid;
        lo = mid + 1;
      } else {
        hi = mid - 1;
      }
    }
    return ans;
  });

  $effect(() => {
    const id = ps.currentSongId ?? null;
    if (id !== null && visualStore.current === null && visualStore.backdrop) {
      void visualStore.load(id);
    }
  });

  let visibleTick = $state(0);
  $effect(() => {
    void visibleTick;
    const id = ps.currentSongId;
    if (id === loadedFor) return;
    if (typeof document !== 'undefined' && document.hidden) return;
    loadedFor = id;
    const seq = ++lyricsSeq;
    if (id === null || id === undefined) {
      lyrics = null;
      return;
    }
    mediaApi
      .getLyrics(id)
      .then((l) => {
        if (seq === lyricsSeq) {
          lineEls.length = 0;
          lastScrolledIndex = -2;
          lyrics = l;
        }
      })
      .catch(() => {
        if (seq === lyricsSeq) {
          lineEls.length = 0;
          lastScrolledIndex = -2;
          lyrics = null;
        }
      });
  });

  $effect(() => {
    const onVis = () => {
      if (!document.hidden) visibleTick += 1;
    };
    document.addEventListener('visibilitychange', onVis);
    return () => document.removeEventListener('visibilitychange', onVis);
  });

  // 3D 封面倾斜
  const artTilt = $derived(visualStore.quality === 'high');
  let tiltX = $state(0);
  let tiltY = $state(0);
  $effect(() => {
    if (!artTilt) {
      tiltX = 0;
      tiltY = 0;
    }
  });
  function onArtMove(e: MouseEvent) {
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    tiltY = ((e.clientX - r.left) / r.width - 0.5) * 12;
    tiltX = -((e.clientY - r.top) / r.height - 0.5) * 12;
  }
  function onArtLeave() {
    tiltX = 0;
    tiltY = 0;
  }

  // 当前歌词自动居中：直接使用缓存元素引用，跳过重复滚动与 DOM 查询
  $effect(() => {
    const idx = activeIndex;
    const box = scroller;
    if (!box || mode !== 'lyrics') {
      lastScrolledIndex = -2;
      return;
    }
    if (idx < 0 || idx === lastScrolledIndex) return;
    lastScrolledIndex = idx;
    const el = lineEls[idx];
    if (el) {
      const top = el.offsetTop - box.clientHeight / 2 + el.clientHeight / 2;
      box.scrollTo({ top, behavior: 'smooth' });
    }
  });

  $effect(() => {
    const id = ps.currentSongId;
    offsetAdjust = 0;
    if (id === null || id === undefined) return;
    mediaApi
      .getLyricOffset(id)
      .then((v) => {
        if (ps.currentSongId === id) offsetAdjust = v;
      })
      .catch(() => {});
  });

  function nudgeOffset(delta: number) {
    const id = ps.currentSongId;
    offsetAdjust = Math.max(-30_000, Math.min(30_000, offsetAdjust + delta));
    if (id === null || id === undefined) return;
    mediaApi.setLyricOffset(id, offsetAdjust).catch(() => {});
  }

  function resetOffset() {
    const id = ps.currentSongId;
    offsetAdjust = 0;
    if (id === null || id === undefined) return;
    mediaApi.setLyricOffset(id, 0).catch(() => {});
  }

  function seekTo(index: number) {
    if (!lyrics) return;
    const t = Math.max(0, lyrics.lines[index].timeMs - totalOffset);
    playerApi.seek(t / 1000).catch(console.error);
  }

  function togglePlay() {
    playerApi[ps.playing ? 'pause' : 'play']()
      .then((s) => playerStore.update(s))
      .catch(console.error);
  }
  function prev() {
    playerApi.previous().then((s) => playerStore.update(s)).catch(console.error);
  }
  function next() {
    playerApi.next().then((s) => playerStore.update(s)).catch(console.error);
  }

  function cycleMode() {
    const order: PlayMode[] = ['listLoop', 'sequential', 'singleLoop', 'shuffle'];
    const idx = order.indexOf(ps.mode);
    playerApi
      .setMode(order[(idx + 1) % order.length])
      .then((s) => playerStore.update(s))
      .catch(console.error);
  }

  const ModeIcon = $derived(
    ps.mode === 'shuffle' ? Shuffle
      : ps.mode === 'singleLoop' ? Repeat1
      : ps.mode === 'sequential' ? ArrowRightLeft
      : Repeat,
  );
  const modeTitle = $derived(
    ps.mode === 'shuffle' ? '随机播放'
      : ps.mode === 'singleLoop' ? '单曲循环'
      : ps.mode === 'sequential' ? '顺序播放'
      : '列表循环',
  );

  let favDone = $state(false);
  let favTimer: ReturnType<typeof setTimeout> | null = null;
  let songSeq = 0;

  onDestroy(() => {
    if (favTimer) clearTimeout(favTimer);
    lyrics = null;
    currentSong = null;
    lineEls.length = 0;
  });

  let currentSong = $state<{ localPath: string | null; sourceType: string } | null>(null);
  $effect(() => {
    const id = ps.currentSongId;
    const seq = ++songSeq;
    if (id === null || id === undefined) {
      currentSong = null;
      return;
    }
    playerApi
      .getCurrentSong()
      .then((s) => {
        if (seq === songSeq) currentSong = s;
      })
      .catch(() => {
        if (seq === songSeq) currentSong = null;
      });
  });

  const specLabels = $derived.by(() => {
    const out: string[] = [];
    if (ps.sampleRate > 0) out.push(`${(ps.sampleRate / 1000).toFixed(1)} kHz`);
    if (ps.bitsPerSample > 0) out.push(`${ps.bitsPerSample}-bit`);
    return out;
  });

  const formatLabel = $derived.by(() => {
    const p = currentSong?.localPath;
    if (!p) return null;
    const ext = p.split('.').pop()?.toUpperCase() ?? '';
    return ['FLAC', 'MP3', 'WAV', 'AAC', 'M4A', 'OGG', 'OPUS'].includes(ext) ? ext : null;
  });

  async function addFavorite() {
    if (ps.currentSongId === null) return;
    const song = await playerApi.getCurrentSong().catch(() => null);
    if (!song || song.sourceType === 'remote') return;
    try {
      const res = await manageApi.favoriteSongs([song]);
      if (res.added > 0) {
        favDone = true;
        if (favTimer) clearTimeout(favTimer);
        favTimer = setTimeout(() => {
          favDone = false;
          favTimer = null;
        }, 1600);
      }
    } catch (e) {
      console.error(e);
    }
  }
</script>

<svelte:window onkeydown={(e) => { if (e.key === 'Escape') onclose(); }} />

<div class="stage" style={ambience ? `--halo:${ambience.primary};--halo-2:${ambience.accent}` : ''}>
  <AlbumBackdrop />

  <!-- 全幅沉浸布局：无黑框囚笼，画布与氛围融为一体 -->
  <div class="immersive">
    <!-- 顶栏：状态 + 音频规格 + 视图切换 + 关闭 -->
    <header class="stage-head">
      <div class="head-left">
        <span class="live-pill" class:playing={ps.playing}>
          <span class="live-dot"></span>
          {ps.playing ? 'NOW PLAYING' : 'PAUSED'}
        </span>
        {#if formatLabel}
          <span class="spec-pill">{formatLabel}</span>
        {/if}
        {#each specLabels as s (s)}
          <span class="spec-pill t-num">{s}</span>
        {/each}
      </div>

      <div class="modes" role="tablist" aria-label="显示模式">
        <button
          role="tab"
          aria-selected={mode === 'art'}
          class:active={mode === 'art'}
          onclick={() => (mode = 'art')}
        >沉浸封面</button>
        <button
          role="tab"
          aria-selected={mode === 'lyrics'}
          class:active={mode === 'lyrics'}
          onclick={() => (mode = 'lyrics')}
        >同步歌词</button>
      </div>

      <div class="head-right">
        <button
          class="vinyl-btn"
          class:active={visualStore.vinyl}
          onclick={() => visualStore.setVinyl(!visualStore.vinyl)}
          title="切换黑胶旋转样式"
          aria-label="切换黑胶旋转样式"
        >
          <Disc3 size={15} />
        </button>
        <button class="close-btn" onclick={onclose} title="收起播放详情（Esc）" aria-label="收起播放详情">
          <X size={16} />
        </button>
      </div>
    </header>

    <!-- 主体：沉浸封面 / 双栏同步歌词 -->
    <div class="stage-body" class:is-lyrics={mode === 'lyrics'}>
      {#if mode === 'art'}
        <div class="art-slot">
          <div
            class="artwork"
            class:vinyl={visualStore.vinyl}
            class:playing={ps.playing}
            role="img"
            aria-label={ps.currentSongTitle ? `${ps.currentSongTitle} 的专辑封面` : '专辑封面'}
            onmousemove={artTilt ? onArtMove : null}
            onmouseleave={artTilt ? onArtLeave : null}
            style={artTilt && (tiltX !== 0 || tiltY !== 0)
              ? `transform: perspective(900px) rotateX(${tiltX}deg) rotateY(${tiltY}deg)`
              : ''}
          >
            {#if cover}
              <img src={cover} alt="专辑封面" />
            {:else}
              <Music2 size={64} strokeWidth={1.2} />
            {/if}
          </div>
        </div>

        <div class="meta">
          <h1 class="song-title">{ps.currentSongTitle || '暂无播放'}</h1>
          <p class="song-artist">{ps.currentSongArtist || '从音乐库挑选一首歌开始'}</p>
          <div class="badges">
            <span class="glass-chip">{modeTitle}</span>
            {#if ps.queueLen > 0}<span class="glass-chip t-num">队列 {ps.queueLen} 首</span>{/if}
            {#if favDone}<span class="glass-chip fav"><Heart size={11} fill="currentColor" /> 已收藏</span>{/if}
          </div>

          <!-- 沉浸频谱仪表台 -->
          <div class="viz-dock">
            <div class="viz-head">
              <span class="viz-title"><Sparkles size={12} /> LIVE SPECTRUM</span>
              <div class="viz-modes" role="tablist" aria-label="频谱模式">
                {#each VIZ_MODES as m (m.id)}
                  <button
                    role="tab"
                    aria-selected={vizMode === m.id}
                    class:active={vizMode === m.id}
                    onclick={() => setVizMode(m.id)}
                  >{m.label}</button>
                {/each}
              </div>
              <button
                class="quality"
                title="视觉性能：{QUALITY_LABEL[visualStore.quality]}（点击切换 高清 / 均衡 / 省电）"
                aria-label="视觉性能：{QUALITY_LABEL[visualStore.quality]}，点击切换"
                onclick={() => visualStore.cycleQuality()}
              >{QUALITY_LABEL[visualStore.quality]}</button>
            </div>
            <AudioVisualizer mode={vizMode} height={64} />
          </div>
        </div>
      {:else}
        <!-- 歌词模式：宽屏左侧展示迷你封面与曲目锚点，右侧全高同步歌词 -->
        <aside class="lyrics-side">
          <div class="side-art" class:vinyl={visualStore.vinyl}>
            {#if cover}
              <img src={cover} alt="专辑封面" />
            {:else}
              <Music2 size={44} strokeWidth={1.3} />
            {/if}
          </div>
          <h2 class="side-title">{ps.currentSongTitle || '暂无播放'}</h2>
          <p class="side-artist">{ps.currentSongArtist || '—'}</p>
        </aside>

        <div class="lyrics-col">
          <div class="lyrics" bind:this={scroller}>
            {#if !lyrics || lyrics.lines.length === 0}
              <div class="lyrics-empty">
                <Disc3 size={34} strokeWidth={1.3} />
                <p class="empty-title">暂无同步歌词</p>
                <p class="empty-desc">本地歌曲会自动读取同名 .lrc；酷狗歌曲播放时自动在线获取并缓存。</p>
              </div>
            {:else}
              <div class="lyric-tools">
                <button type="button" onclick={() => nudgeOffset(-500)} title="歌词提前 0.5 秒">−0.5s</button>
                <span class="lyric-offset-value" class:adjusted={offsetAdjust !== 0}>
                  {offsetAdjust === 0
                    ? '时间轴同步'
                    : offsetAdjust > 0
                      ? `延后 ${(offsetAdjust / 1000).toFixed(1)}s`
                      : `提前 ${(-offsetAdjust / 1000).toFixed(1)}s`}
                </span>
                <button type="button" onclick={() => nudgeOffset(500)} title="歌词延后 0.5 秒">+0.5s</button>
                {#if offsetAdjust !== 0}
                  <button type="button" class="lyric-reset" onclick={resetOffset} title="恢复与 LRC 一致的原始时间轴">归零</button>
                {/if}
              </div>
              <div class="lyric-lines">
                {#each lyrics.lines as line, i (i)}
                  <button
                    type="button"
                    bind:this={lineEls[i]}
                    class="lyric-line"
                    class:active={i === activeIndex}
                    class:past={i < activeIndex}
                    aria-current={i === activeIndex ? 'true' : undefined}
                    onclick={() => seekTo(i)}
                  >
                    {line.text || '♪'}
                  </button>
                {/each}
              </div>
            {/if}
          </div>
        </div>
      {/if}
    </div>

    <!-- 底部交互进度条与控制栏 -->
    <footer class="stage-foot">
      <div class="progress">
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
          onpointerdown={onBarDown}
          onpointermove={onBarMove}
          onpointerup={onBarUp}
          onpointercancel={onBarUp}
        >
          <div class="bar-track">
            <div class="bar-fill" style="width:{progressPct}%"></div>
            <div class="bar-knob" style="left:{progressPct}%"></div>
          </div>
        </div>
        <span class="time t-num">{formatDuration(durationSec)}</span>
      </div>

      <div class="controls">
        <button class="ctl-btn" onclick={cycleMode} title={modeTitle} aria-label={modeTitle}>
          <ModeIcon size={17} />
        </button>
        <button class="ctl-btn" onclick={prev} title="上一首" aria-label="上一首">
          <SkipBack size={19} fill="currentColor" />
        </button>
        <button class="play-btn" onclick={togglePlay} title={ps.playing ? '暂停' : '播放'} aria-label={ps.playing ? '暂停' : '播放'}>
          <span class="play-ico" class:on={!ps.playing}><Play size={21} fill="currentColor" style="margin-left:2px" /></span>
          <span class="play-ico" class:on={ps.playing}><Pause size={21} fill="currentColor" /></span>
        </button>
        <button class="ctl-btn" onclick={next} title="下一首" aria-label="下一首">
          <SkipForward size={19} fill="currentColor" />
        </button>
        <button
          class="ctl-btn"
          class:is-active={favDone}
          onclick={addFavorite}
          disabled={ps.currentSongId === null}
          title={favDone ? '已加入收藏' : '添加到收藏'}
          aria-label="添加到收藏"
        >
          {#if favDone}<Check size={17} />{:else}<Heart size={17} />{/if}
        </button>
      </div>
    </footer>
  </div>
</div>

<style>
  .stage {
    position: relative;
    height: 100%;
    overflow: hidden;
    color: #ffffff;
  }

  .immersive {
    position: relative;
    z-index: 1;
    height: 100%;
    display: flex;
    flex-direction: column;
    max-width: 1180px;
    margin: 0 auto;
    padding: 18px 36px 22px;
  }

  /* 顶栏 */
  .stage-head {
    display: grid;
    grid-template-columns: 1fr auto 1fr;
    align-items: center;
    gap: 12px;
    flex-shrink: 0;
  }
  .head-left {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
    min-width: 0;
  }
  .live-pill {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: 26px;
    padding: 0 11px;
    border-radius: var(--r-full);
    background: rgba(255, 255, 255, 0.08);
    border: 1px solid rgba(255, 255, 255, 0.12);
    font-size: 10px;
    font-weight: 700;
    letter-spacing: 0.12em;
    color: rgba(255, 255, 255, 0.72);
  }
  .live-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: rgba(255, 255, 255, 0.45);
  }
  .live-pill.playing .live-dot {
    background: #34d399;
    box-shadow: 0 0 10px #34d399;
  }
  .spec-pill {
    display: inline-flex;
    align-items: center;
    height: 24px;
    padding: 0 9px;
    border-radius: var(--r-full);
    background: rgba(255, 255, 255, 0.06);
    border: 1px solid rgba(255, 255, 255, 0.1);
    font-size: 10.5px;
    font-weight: 600;
    color: rgba(255, 255, 255, 0.65);
  }

  .modes {
    display: inline-flex;
    gap: 3px;
    padding: 3px;
    border-radius: var(--r-full);
    background: rgba(255, 255, 255, 0.08);
    border: 1px solid rgba(255, 255, 255, 0.1);
  }
  .modes button {
    height: 28px;
    padding: 0 16px;
    border: none;
    border-radius: var(--r-full);
    background: transparent;
    color: rgba(255, 255, 255, 0.62);
    font-size: 12px;
    font-weight: 600;
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease);
  }
  .modes button:hover:not(.active) {
    color: #ffffff;
  }
  .modes button.active {
    background: rgba(255, 255, 255, 0.2);
    color: #ffffff;
  }

  .head-right {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: 8px;
  }
  .vinyl-btn,
  .close-btn {
    display: grid;
    place-items: center;
    width: 34px;
    height: 34px;
    border-radius: 50%;
    border: 1px solid rgba(255, 255, 255, 0.14);
    background: rgba(255, 255, 255, 0.08);
    color: rgba(255, 255, 255, 0.78);
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease),
      border-color var(--t-fast) var(--ease);
  }
  .vinyl-btn:hover,
  .close-btn:hover {
    background: rgba(255, 255, 255, 0.18);
    color: #ffffff;
  }
  .vinyl-btn.active {
    background: rgba(255, 255, 255, 0.22);
    border-color: rgba(255, 255, 255, 0.35);
    color: #ffffff;
  }

  /* 主体：艺术封面模式 */
  .stage-body {
    flex: 1;
    min-height: 0;
    display: grid;
    grid-template-columns: minmax(0, 0.92fr) minmax(0, 1.08fr);
    align-items: center;
    gap: 48px;
    padding: 20px 8px;
  }

  .art-slot {
    align-self: stretch;
    justify-self: stretch;
    min-width: 0;
    min-height: 0;
    display: grid;
    place-items: center;
    container-type: size;
  }
  .artwork {
    width: min(100%, 400px, 100cqh);
    aspect-ratio: 1;
    min-width: 0;
    min-height: 0;
    display: grid;
    place-items: center;
    border-radius: 22px;
    overflow: hidden;
    background: rgba(255, 255, 255, 0.06);
    border: 1px solid rgba(255, 255, 255, 0.14);
    color: rgba(255, 255, 255, 0.45);
    box-shadow:
      0 18px 38px -10px rgba(0, 0, 0, 0.58),
      0 0 32px -10px color-mix(in srgb, var(--halo, #7c75ff) 42%, transparent);
    transition: transform 220ms var(--ease);
  }
  .artwork img {
    width: 100%;
    height: 100%;
    object-fit: contain;
    display: block;
  }
  .artwork.vinyl {
    border-radius: 50%;
    animation: vinyl-spin 22s linear infinite;
  }
  .artwork.vinyl:not(.playing) {
    animation-play-state: paused;
  }
  @keyframes vinyl-spin {
    to {
      transform: rotate(360deg);
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .artwork.vinyl {
      animation: none;
    }
  }

  .meta {
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 14px;
  }
  .song-title {
    margin: 0;
    font-size: clamp(28px, 3.6vw, 44px);
    font-weight: 750;
    letter-spacing: -0.03em;
    line-height: 1.12;
    color: #ffffff;
    overflow-wrap: anywhere;
  }
  .song-artist {
    margin: 0;
    font-size: 16.5px;
    font-weight: 500;
    color: rgba(255, 255, 255, 0.72);
  }
  .badges {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
  }
  .glass-chip {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    padding: 4px 12px;
    border-radius: var(--r-full);
    background: rgba(255, 255, 255, 0.08);
    border: 1px solid rgba(255, 255, 255, 0.12);
    font-size: 11.5px;
    font-weight: 550;
    color: rgba(255, 255, 255, 0.78);
  }
  .glass-chip.fav {
    background: rgba(251, 113, 133, 0.18);
    border-color: rgba(251, 113, 133, 0.35);
    color: #fda4af;
  }

  /* 频谱仪表台 */
  .viz-dock {
    margin-top: 8px;
    padding: 12px 14px 10px;
    border-radius: 16px;
    background: rgba(10, 12, 18, 0.42);
    border: 1px solid rgba(255, 255, 255, 0.1);
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .viz-head {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }
  .viz-title {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    font-size: 10px;
    font-weight: 700;
    letter-spacing: 0.12em;
    color: rgba(255, 255, 255, 0.5);
  }
  .viz-modes {
    margin-left: auto;
    display: flex;
    gap: 2px;
    padding: 2px;
    border-radius: var(--r-full);
    background: rgba(255, 255, 255, 0.06);
  }
  .viz-modes button {
    padding: 3px 10px;
    border: none;
    border-radius: var(--r-full);
    background: transparent;
    color: rgba(255, 255, 255, 0.55);
    font-size: 10.5px;
    font-weight: 600;
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease);
  }
  .viz-modes button.active {
    background: rgba(255, 255, 255, 0.18);
    color: #ffffff;
  }
  .quality {
    padding: 3px 10px;
    border: 1px solid rgba(255, 255, 255, 0.14);
    border-radius: var(--r-full);
    background: transparent;
    color: rgba(255, 255, 255, 0.6);
    font-size: 10.5px;
    font-weight: 600;
    cursor: pointer;
    transition: border-color var(--t-fast) var(--ease), color var(--t-fast) var(--ease);
  }
  .quality:hover {
    border-color: rgba(255, 255, 255, 0.32);
    color: #ffffff;
  }

  /* 歌词模式：双栏电影级排版 */
  .stage-body.is-lyrics {
    grid-template-columns: 270px minmax(0, 1fr);
    gap: 40px;
    padding: 16px 8px 8px;
  }
  .lyrics-side {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 10px;
    min-width: 0;
  }
  .side-art {
    width: 100%;
    max-width: 248px;
    aspect-ratio: 1;
    border-radius: 18px;
    overflow: hidden;
    display: grid;
    place-items: center;
    background: rgba(255, 255, 255, 0.06);
    border: 1px solid rgba(255, 255, 255, 0.14);
    color: rgba(255, 255, 255, 0.45);
    box-shadow: 0 16px 34px -10px rgba(0, 0, 0, 0.55);
  }
  .side-art.vinyl {
    border-radius: 50%;
  }
  .side-art img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    display: block;
  }
  .side-title {
    margin: 6px 0 0;
    font-size: 20px;
    font-weight: 700;
    letter-spacing: -0.02em;
    line-height: 1.25;
    color: #ffffff;
    overflow-wrap: anywhere;
  }
  .side-artist {
    margin: 0;
    font-size: 13.5px;
    color: rgba(255, 255, 255, 0.66);
  }

  .lyrics-col {
    position: relative;
    height: 100%;
    min-height: 0;
    contain: layout style;
  }
  .lyrics {
    height: 100%;
    overflow-y: auto;
    padding: 8px 20px 28px;
  }
  .lyric-lines {
    display: flex;
    flex-direction: column;
    gap: 18px;
    padding: 36% 0;
  }
  .lyric-line {
    display: block;
    width: 100%;
    max-width: 90%;
    border: none;
    background: transparent;
    font: inherit;
    text-align: left;
    font-size: 21px;
    font-weight: 600;
    line-height: 1.5;
    color: rgba(255, 255, 255, 0.84);
    cursor: pointer;
    border-radius: var(--r-sm);
    padding: 3px 10px;
    opacity: 0.36;
    transform-origin: left center;
    /* 跳过视口外歌词行的光栅化与 GPU 瓦片分配，显著降低长歌词内存占用 */
    content-visibility: auto;
    contain-intrinsic-size: auto 38px;
    /* 固定 font-size，改用合成器 scale 高亮：零重排、避免 Skia 字形图集双尺寸膨胀 */
  }
  .lyric-line:hover {
    color: #ffffff;
    opacity: 0.84;
  }
  .lyric-line.past {
    opacity: 0.24;
  }
  .lyric-line.active {
    color: #ffffff;
    letter-spacing: -0.015em;
    opacity: 1;
    transform: scale(1.1);
  }

  .lyrics-empty {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 10px;
    height: 100%;
    color: rgba(255, 255, 255, 0.52);
    text-align: center;
  }
  .empty-title {
    margin: 0;
    font-size: 16px;
    font-weight: 650;
    color: rgba(255, 255, 255, 0.85);
  }
  .empty-desc {
    margin: 0;
    max-width: 340px;
    font-size: 12.5px;
    line-height: 1.7;
  }

  .lyric-tools {
    position: sticky;
    top: 0;
    z-index: 2;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    margin-bottom: 12px;
    padding: 4px 10px;
    border-radius: var(--r-full);
    background: rgba(12, 14, 20, 0.64);
    border: 1px solid rgba(255, 255, 255, 0.12);
    font-size: 11px;
    color: rgba(255, 255, 255, 0.65);
  }
  .lyric-tools button {
    padding: 2px 9px;
    border: 1px solid rgba(255, 255, 255, 0.14);
    border-radius: var(--r-full);
    background: transparent;
    color: rgba(255, 255, 255, 0.78);
    font-size: 10.5px;
    cursor: pointer;
  }
  .lyric-tools button:hover {
    border-color: rgba(255, 255, 255, 0.35);
    color: #ffffff;
  }
  .lyric-offset-value {
    min-width: 64px;
    text-align: center;
    font-variant-numeric: tabular-nums;
  }
  .lyric-offset-value.adjusted {
    color: #ffffff;
    font-weight: 600;
  }

  /* 底部控制 */
  .stage-foot {
    display: flex;
    flex-direction: column;
    gap: 12px;
    flex-shrink: 0;
    padding: 6px 8px 0;
  }
  .progress {
    display: flex;
    align-items: center;
    gap: 12px;
  }
  .time {
    min-width: 38px;
    font-size: 11px;
    color: rgba(255, 255, 255, 0.56);
  }
  .time:last-child {
    text-align: right;
  }
  .bar {
    flex: 1;
    height: 18px;
    display: flex;
    align-items: center;
    cursor: pointer;
    outline: none;
  }
  .bar-track {
    position: relative;
    width: 100%;
    height: 4px;
    border-radius: var(--r-full);
    background: rgba(255, 255, 255, 0.18);
    transition: height var(--t-fast) var(--ease);
  }
  .bar:hover .bar-track,
  .bar.dragging .bar-track {
    height: 6px;
  }
  .bar-fill {
    position: absolute;
    inset: 0 auto 0 0;
    border-radius: var(--r-full);
    background: #ffffff;
  }
  .bar-knob {
    position: absolute;
    top: 50%;
    width: 0;
    height: 0;
    border-radius: 50%;
    background: #ffffff;
    box-shadow: 0 2px 10px rgba(0, 0, 0, 0.5);
    transform: translate(-50%, -50%);
    transition: width var(--t-fast) var(--ease), height var(--t-fast) var(--ease);
  }
  .bar:hover .bar-knob,
  .bar.dragging .bar-knob {
    width: 13px;
    height: 13px;
  }

  .controls {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 18px;
  }
  .ctl-btn {
    display: grid;
    place-items: center;
    width: 40px;
    height: 40px;
    border-radius: 50%;
    border: 1px solid rgba(255, 255, 255, 0.12);
    background: rgba(255, 255, 255, 0.06);
    color: rgba(255, 255, 255, 0.78);
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease),
      transform var(--t-fast) var(--ease);
  }
  .ctl-btn:hover:not(:disabled) {
    background: rgba(255, 255, 255, 0.16);
    color: #ffffff;
  }
  .ctl-btn:active:not(:disabled) {
    transform: scale(0.92);
  }
  .ctl-btn:disabled {
    opacity: 0.35;
    cursor: default;
  }
  .ctl-btn.is-active {
    background: rgba(251, 113, 133, 0.2);
    border-color: rgba(251, 113, 133, 0.45);
    color: #fda4af;
  }
  .play-btn {
    position: relative;
    display: grid;
    place-items: center;
    width: 56px;
    height: 56px;
    border: none;
    border-radius: 50%;
    background: #ffffff;
    color: #10131b;
    cursor: pointer;
    box-shadow: 0 12px 30px rgba(0, 0, 0, 0.45);
    transition: transform 150ms var(--ease-spring), box-shadow var(--t-base) var(--ease);
  }
  .play-btn:hover {
    transform: scale(1.07);
    box-shadow: 0 14px 36px rgba(0, 0, 0, 0.55);
  }
  .play-btn:active {
    transform: scale(0.93);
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

  @media (max-width: 900px) {
    .immersive {
      padding: 14px 20px 18px;
    }
    .stage-body {
      grid-template-columns: 1fr;
      gap: 20px;
      justify-items: center;
    }
    .stage-body.is-lyrics {
      grid-template-columns: 1fr;
    }
    .lyrics-side {
      display: none;
    }
    .lyric-line {
      text-align: center;
      max-width: 100%;
      transform-origin: center center;
    }
    .art-slot {
      align-self: center;
      width: min(68%, 260px);
      height: clamp(140px, 26vh, 260px);
      container-type: size;
    }
    .artwork {
      width: min(100%, 100cqh);
    }
    .meta {
      align-items: center;
      text-align: center;
      width: 100%;
    }
    .viz-dock {
      width: 100%;
    }
  }
</style>
