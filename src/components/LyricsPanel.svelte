<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import {
    X, Music2, Disc3, Play, Pause, SkipBack, SkipForward, Heart, Check,
    Shuffle, Repeat, Repeat1, ArrowRightLeft,
  } from '@lucide/svelte';
  import { convertFileSrc } from '@tauri-apps/api/core';
  import AlbumBackdrop from './AlbumBackdrop.svelte';
  import { visualStore } from '../stores/visual.svelte';
  import { mediaApi } from '../services/media';
  import { visualApi } from '../services/visual';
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

  /// 艺术模式（大封面）与歌词模式（全屏歌词）
  let mode = $state<'art' | 'lyrics'>('art');

  // ---- 频谱模式（可独立切换，持久化） ----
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
  let cover = $state<string | null>(null);
  let coverFor = $state<number | null>(null);
  let scroller: HTMLDivElement | null = $state(null);

  const positionSec = $derived(Math.max(ps.positionMs / 1000, 0));
  const durationSec = $derived(Math.max(ps.durationMs / 1000, 0));
  const progressPct = $derived(durationSec > 0 ? Math.min(100, (positionSec / durationSec) * 100) : 0);

  const activeIndex = $derived.by(() => {
    if (!lyrics || lyrics.lines.length === 0) return -1;
    const t = ps.positionMs + lyrics.offsetMs;
    let idx = -1;
    for (let i = 0; i < lyrics.lines.length; i++) {
      if (lyrics.lines[i].timeMs <= t) idx = i;
      else break;
    }
    return idx;
  });

  // 专辑氛围：驱动动态背景与 3D 封面（store 内部有切歌竞态保护）
  $effect(() => {
    void visualStore.load(ps.currentSongId ?? null);
  });

  $effect(() => {
    const id = ps.currentSongId;
    if (id === loadedFor) return;
    loadedFor = id;
    if (id === null || id === undefined) {
      lyrics = null;
      return;
    }
    mediaApi
      .getLyrics(id)
      .then((l) => (lyrics = l))
      .catch(() => (lyrics = null));
  });

  $effect(() => {
    const id = ps.currentSongId;
    if (id === coverFor) return;
    coverFor = id;
    if (id === null || id === undefined) {
      cover = null;
      return;
    }
    mediaApi
      .getCurrentCover()
      .then((p) => (cover = p ? convertFileSrc(p) : null))
      .catch(() => (cover = null));
  });

  // 3D 封面：鼠标悬停轻微倾斜（CSS Transform，默认不持续计算）
  let tiltX = $state(0);
  let tiltY = $state(0);
  function onArtMove(e: MouseEvent) {
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    tiltY = ((e.clientX - r.left) / r.width - 0.5) * 12;
    tiltX = -((e.clientY - r.top) / r.height - 0.5) * 12;
  }
  function onArtLeave() {
    tiltX = 0;
    tiltY = 0;
  }

  // 当前歌词自动居中
  $effect(() => {
    void activeIndex;
    if (!scroller) return;
    const el = scroller.querySelector<HTMLElement>('.lyric-line.active');
    if (el) {
      const top = el.offsetTop - scroller.clientHeight / 2 + el.clientHeight / 2;
      scroller.scrollTo({ top, behavior: 'smooth' });
    }
  });

  function seekTo(index: number) {
    if (!lyrics) return;
    const t = Math.max(0, lyrics.lines[index].timeMs - lyrics.offsetMs);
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

  // 当前歌曲完整信息：收藏与规格标签都需要（播放状态里只有 id/标题）
  let currentSong = $state<{ localPath: string | null; sourceType: string } | null>(null);
  $effect(() => {
    const id = ps.currentSongId;
    if (id === null || id === undefined) {
      currentSong = null;
      return;
    }
    playerApi
      .getCurrentSong()
      .then((s) => (currentSong = s))
      .catch(() => (currentSong = null));
  });

  // ---- 波形进度条 ----
  let wave = $state<number[]>([]);
  let waveFor = $state<number | null>(null);
  let waveCanvas: HTMLCanvasElement | null = $state(null);

  $effect(() => {
    const id = ps.currentSongId;
    if (id === null || id === undefined) {
      wave = [];
      waveFor = null;
      return;
    }
    if (id === waveFor) return;
    waveFor = id;
    wave = [];
    visualApi
      .getWaveform(id)
      .then((w) => {
        if (waveFor === id) wave = w;
      })
      .catch(() => {
        if (waveFor === id) wave = [];
      });
  });

  // 实时电平：驱动波形随音乐起伏。
  //
  // **刻意不用 $state**：电平每秒更新 30 次，一旦进入 Svelte 响应式，
  // 整个组件就会每帧重渲染，而卡片带 backdrop-filter: blur(36px)，
  // 每次重渲染都要重新合成一次——表现就是整页闪烁（实测反馈）。
  // 这里用普通变量 + rAF 直接驱动 canvas 绘制，完全绕过 Svelte 更新。
  let level = 0;
  let levelRaf = 0;
  let lastLevelAt = 0;

  function tickLevel(ts: number) {
    levelRaf = requestAnimationFrame(tickLevel);
    if (ts - lastLevelAt < 33) return;
    lastLevelAt = ts;
    if (!ps.playing) {
      level = 0;
      drawWave(progressPct, 0);
      return;
    }
    visualApi
      .getAudioLevel()
      .then((v) => {
        // 平滑一下：RMS 逐帧跳变很剧烈，直接赋值会让柱子抖得不自然
        level = level * 0.5 + Math.max(0, Math.min(1, v)) * 0.5;
        drawWave(progressPct, level);
      })
      .catch(() => {});
  }

  $effect(() => {
    levelRaf = requestAnimationFrame(tickLevel);
    return () => cancelAnimationFrame(levelRaf);
  });

  onDestroy(() => cancelAnimationFrame(levelRaf));

  /// 绘制波形：柱子高度随实时电平起伏（有韵律地跳动），已播放部分高亮。
  /// 没有波形数据时 canvas 保持空，由下方的细线进度条兜底。
  function drawWave(pct: number, energy: number) {
    const c = waveCanvas;
    if (!c) return;
    const ctx = c.getContext('2d');
    if (!ctx) return;
    const dpr = window.devicePixelRatio || 1;
    const w = c.clientWidth;
    const h = c.clientHeight;
    if (!w || !h) return;
    if (c.width !== Math.round(w * dpr) || c.height !== Math.round(h * dpr)) {
      c.width = Math.round(w * dpr);
      c.height = Math.round(h * dpr);
    }
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, w, h);
    const n = wave.length;
    if (n === 0) return;
    const gap = 1;
    const bw = Math.max(1, (w - gap * (n - 1)) / n);
    const playedX = (Math.max(0, Math.min(100, pct)) / 100) * w;
    // 能量增益：静音时 0.55（保留轮廓），高潮时最高 1.35，但不会超出画布高度
    const boost = 0.55 + Math.min(1, energy * 3.2) * 0.8;
    for (let i = 0; i < n; i++) {
      const base = Math.max(0.05, Math.min(1, wave[i] ?? 0));
      const bh = Math.min(h, base * h * boost);
      const x = i * (bw + gap);
      ctx.fillStyle = x <= playedX ? 'rgba(255,255,255,0.92)' : 'rgba(255,255,255,0.2)';
      ctx.fillRect(x, (h - bh) / 2, bw, bh);
    }
  }

  // 只在这两种低频变化时重绘：波形数据加载完成、播放进度更新（250ms 一次）。
  // 高频的电平由 tickLevel 自己驱动，不经过这里。
  $effect(() => {
    void wave;
    void progressPct;
    drawWave(progressPct, level);
  });

  /// 音频规格：采样率与位深由后端从解码器读出（0 表示未知，不显示）。
  const specLabels = $derived.by(() => {
    const out: string[] = [];
    if (ps.sampleRate > 0) out.push(`${(ps.sampleRate / 1000).toFixed(1)} kHz`);
    if (ps.bitsPerSample > 0) out.push(`${ps.bitsPerSample}-bit`);
    return out;
  });

  /// 音频格式：从文件扩展名推断。真实解码格式需要后端额外暴露，这里不假装精确。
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
        setTimeout(() => (favDone = false), 1600);
      }
    } catch (e) {
      console.error(e);
    }
  }
</script>

<div class="stage">
  <AlbumBackdrop />

  <button class="close" onclick={onclose} title="收起播放详情" aria-label="收起播放详情">
    <X size={17} />
  </button>

  <div class="card">
    <!-- 顶部：播放状态 + 模式切换 -->
    <header class="card-head">
      <span class="status">{ps.playing ? 'PLAYING' : 'PAUSED'}</span>
      <div class="modes" role="tablist" aria-label="显示模式">
        <button
          role="tab"
          aria-selected={mode === 'art'}
          class:active={mode === 'art'}
          onclick={() => (mode = 'art')}
        >ART</button>
        <button
          role="tab"
          aria-selected={mode === 'lyrics'}
          class:active={mode === 'lyrics'}
          onclick={() => (mode = 'lyrics')}
        >LYRICS</button>
      </div>
    </header>

    <!-- 主体：艺术模式 / 歌词模式 -->
    <div class="card-body" class:is-lyrics={mode === 'lyrics'}>
      {#if mode === 'art'}
        <div
          class="artwork"
          class:vinyl={visualStore.vinyl}
          role="img"
          aria-label={ps.currentSongTitle ? `${ps.currentSongTitle} 的专辑封面` : '专辑封面'}
          onmousemove={onArtMove}
          onmouseleave={onArtLeave}
          style="transform: perspective(900px) rotateX({tiltX}deg) rotateY({tiltY}deg)"
        >
          {#if cover}
            <img src={cover} alt="专辑封面" />
          {:else}
            <Music2 size={56} strokeWidth={1.2} />
          {/if}
        </div>
        <div class="meta">
          <h1 class="song-title">{ps.currentSongTitle || '暂无播放'}</h1>
          <p class="song-artist">{ps.currentSongArtist || '—'}</p>
          <div class="badges">
            <span class="chip">{modeTitle}</span>
            {#if ps.queueLen > 0}<span class="chip">队列 {ps.queueLen} 首</span>{/if}
          </div>
        </div>
      {:else}
        <div class="lyrics" bind:this={scroller}>
          {#if !lyrics || lyrics.lines.length === 0}
            <div class="lyrics-empty">
              <Disc3 size={30} strokeWidth={1.3} />
              <p class="empty-title">暂无歌词</p>
              <p class="empty-desc">本地歌曲会读取同名 .lrc；酷狗歌曲在播放时在线获取并缓存。</p>
            </div>
          {:else}
            <div class="lyric-lines">
              {#each lyrics.lines as line, i (i)}
                <button
                  type="button"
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
      {/if}
    </div>

    <!-- 底部：频谱 + 控制 + 进度 -->
    <footer class="card-foot">
      {#if mode === 'art'}
        <div class="viz-head">
          <span class="viz-title">实时频谱</span>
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
        </div>
        <AudioVisualizer mode={vizMode} height={54} />
      {/if}
      <div class="controls">
        <button class="icon-btn" onclick={cycleMode} title={modeTitle} aria-label={modeTitle}>
          <ModeIcon size={17} />
        </button>
        <button class="icon-btn" onclick={prev} title="上一首" aria-label="上一首">
          <SkipBack size={18} fill="currentColor" />
        </button>
        <button class="play-btn" onclick={togglePlay} title={ps.playing ? '暂停' : '播放'} aria-label={ps.playing ? '暂停' : '播放'}>
          <span class="play-ico" class:on={!ps.playing}><Play size={20} fill="currentColor" /></span>
          <span class="play-ico" class:on={ps.playing}><Pause size={20} fill="currentColor" /></span>
        </button>
        <button class="icon-btn" onclick={next} title="下一首" aria-label="下一首">
          <SkipForward size={18} fill="currentColor" />
        </button>
        <button class="icon-btn fav" class:is-active={favDone} onclick={addFavorite} disabled={ps.currentSongId === null} title={favDone ? '已加入收藏' : '添加到收藏'} aria-label="添加到收藏">
          {#if favDone}<Check size={17} />{:else}<Heart size={17} />{/if}
        </button>
      </div>

      <div class="progress">
        <span class="time t-num">{formatDuration(positionSec)}</span>
        <div class="wave-wrap">
          {#if wave.length > 0}
            <canvas class="wave" bind:this={waveCanvas} aria-hidden="true"></canvas>
          {/if}
          <div
            class="bar"
            role="progressbar"
            aria-label="播放进度"
            aria-valuemin="0"
            aria-valuemax={Math.round(durationSec)}
            aria-valuenow={Math.round(positionSec)}
          >
            <div class="bar-fill" style="width:{progressPct}%"></div>
          </div>
        </div>
        <span class="time t-num">{formatDuration(durationSec)}</span>
      </div>

      <!-- 规格标签（对齐参考图底部右侧那一排小标签） -->
      <div class="specs">
        <span class="spec"><Heart size={11} /> {favDone ? '已收藏' : '收藏'}</span>
        {#if formatLabel}<span class="spec">{formatLabel}</span>{/if}
        {#each specLabels as s (s)}<span class="spec">{s}</span>{/each}
        <span class="spec">队列 {ps.queueLen}</span>
        <span class="spec">{modeTitle}</span>
      </div>
    </footer>
  </div>
</div>

<style>
  /* 整页：动态氛围背景 + 居中卡片（对齐参考图的双层结构） */
  .stage {
    position: relative;
    height: 100%;
    display: grid;
    place-items: center;
    padding: 24px;
    overflow: hidden;
  }

  .close {
    position: absolute;
    top: 18px;
    right: 20px;
    z-index: 3;
    display: grid;
    place-items: center;
    width: 34px;
    height: 34px;
    border: 1px solid rgba(255, 255, 255, 0.1);
    border-radius: 50%;
    background: rgba(20, 22, 28, 0.6);
    color: var(--text-muted);
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease);
  }
  .close:hover {
    background: rgba(40, 44, 54, 0.9);
    color: var(--text);
  }

  .card {
    position: relative;
    z-index: 1;
    display: flex;
    flex-direction: column;
    width: min(1040px, 100%);
    height: min(680px, 100%);
    border: 1px solid rgba(255, 255, 255, 0.09);
    border-radius: 22px;
    /*
     * 这里**刻意不用 backdrop-filter**：卡片内部有每帧重绘的波形 canvas，
     * 而 backdrop-filter 会让浏览器在内部内容变化时重新采集并模糊背后画面，
     * 结果是整个播放页持续闪烁（实测反馈）。改用较实的半透明底 + 边框，
     * 视觉上几乎无差别，但没有每帧重新合成的成本。
     */
    background: rgba(15, 17, 22, 0.94);
    box-shadow: 0 40px 100px rgba(0, 0, 0, 0.55);
    overflow: hidden;
  }

  .card-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 16px 22px 0;
  }
  .status {
    font-size: 10.5px;
    font-weight: 600;
    letter-spacing: 0.14em;
    color: var(--text-faint);
  }
  .modes {
    display: flex;
    gap: 4px;
    padding: 3px;
    border-radius: var(--r-full);
    background: rgba(255, 255, 255, 0.05);
  }
  .modes button {
    padding: 5px 14px;
    border: none;
    border-radius: var(--r-full);
    background: transparent;
    color: var(--text-faint);
    font-size: 10.5px;
    font-weight: 600;
    letter-spacing: 0.1em;
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease);
  }
  .modes button.active {
    background: rgba(255, 255, 255, 0.12);
    color: var(--text);
  }

  .card-body {
    flex: 1;
    min-height: 0;
    display: grid;
    grid-template-columns: minmax(0, 0.85fr) minmax(0, 1fr);
    align-items: center;
    gap: 44px;
    padding: 28px 44px;
  }
  .card-body.is-lyrics {
    grid-template-columns: 1fr;
    padding: 12px 0 0;
  }

  .artwork {
    width: 100%;
    aspect-ratio: 1;
    max-height: 100%;
    display: grid;
    place-items: center;
    border-radius: 16px;
    overflow: hidden;
    background: rgba(255, 255, 255, 0.04);
    color: var(--text-faint);
    box-shadow: 0 28px 64px rgba(0, 0, 0, 0.6);
    transition: transform 220ms var(--ease), box-shadow 220ms var(--ease);
  }
  .artwork img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    display: block;
  }
  .artwork.vinyl {
    border-radius: 50%;
    animation: vinyl-spin 20s linear infinite;
  }
  @keyframes vinyl-spin {
    to { transform: rotate(360deg); }
  }
  @media (prefers-reduced-motion: reduce) {
    .artwork.vinyl { animation: none; }
  }

  .meta {
    min-width: 0;
  }
  .song-title {
    margin: 0;
    font-size: 40px;
    font-weight: 700;
    letter-spacing: -0.025em;
    line-height: 1.1;
    color: #fff;
    overflow-wrap: anywhere;
  }
  .song-artist {
    margin: 14px 0 0;
    font-size: 16px;
    color: rgba(255, 255, 255, 0.66);
  }
  .badges {
    display: flex;
    gap: 8px;
    margin-top: 20px;
    flex-wrap: wrap;
  }
  .chip {
    padding: 5px 12px;
    border: 1px solid rgba(255, 255, 255, 0.1);
    border-radius: var(--r-full);
    font-size: 11px;
    color: rgba(255, 255, 255, 0.6);
  }

  .lyrics {
    height: 100%;
    overflow-y: auto;
    padding: 8px 40px 24px;
    mask-image: linear-gradient(to bottom, transparent, #000 10%, #000 88%, transparent);
  }
  .lyric-lines {
    display: flex;
    flex-direction: column;
    gap: 16px;
    padding: 40% 0;
  }
  .lyric-line {
    display: block;
    width: 100%;
    border: none;
    background: transparent;
    font: inherit;
    text-align: center;
    font-size: 17px;
    line-height: 1.55;
    color: rgba(255, 255, 255, 0.75);
    cursor: pointer;
    border-radius: var(--r-sm);
    padding: 2px 8px;
    opacity: 0.42;
    filter: blur(0.3px);
    transition: color var(--t-base) var(--ease), font-size var(--t-base) var(--ease),
      opacity var(--t-base) var(--ease), filter var(--t-base) var(--ease);
  }
  .lyric-line:hover {
    color: #fff;
    opacity: 0.8;
    filter: none;
  }
  .lyric-line.past {
    opacity: 0.26;
  }
  .lyric-line.active {
    color: #fff;
    font-size: 24px;
    font-weight: 650;
    opacity: 1;
    filter: none;
  }

  .lyrics-empty {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 10px;
    height: 100%;
    color: rgba(255, 255, 255, 0.5);
    text-align: center;
  }
  .empty-title {
    margin: 0;
    font-size: 15px;
    font-weight: 600;
    color: rgba(255, 255, 255, 0.8);
  }
  .empty-desc {
    margin: 0;
    max-width: 320px;
    font-size: 12px;
    line-height: 1.7;
  }

  .card-foot {
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding: 0 44px 20px;
  }
  .viz-head {
    display: flex;
    align-items: center;
    gap: 10px;
  }
  .viz-title {
    font-size: 10px;
    font-weight: 600;
    letter-spacing: 0.12em;
    text-transform: uppercase;
    color: rgba(255, 255, 255, 0.42);
  }
  .viz-modes {
    margin-left: auto;
    display: flex;
    gap: 2px;
    padding: 2px;
    border-radius: var(--r-full);
    background: rgba(255, 255, 255, 0.05);
  }
  .viz-modes button {
    padding: 3px 10px;
    border: none;
    border-radius: var(--r-full);
    background: transparent;
    color: rgba(255, 255, 255, 0.5);
    font-size: 10.5px;
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease);
  }
  .viz-modes button.active {
    background: rgba(255, 255, 255, 0.14);
    color: #fff;
  }
  .controls {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 16px;
  }
  .controls :global(.icon-btn) {
    width: 38px;
    height: 38px;
    border-radius: 50%;
    border: 1px solid rgba(255, 255, 255, 0.1);
    color: rgba(255, 255, 255, 0.7);
  }
  .controls :global(.icon-btn:hover) {
    background: rgba(255, 255, 255, 0.09);
    color: #fff;
  }
  .controls :global(.icon-btn.is-active) {
    color: var(--accent);
    border-color: var(--accent);
  }
  .play-btn {
    position: relative;
    display: grid;
    place-items: center;
    width: 54px;
    height: 54px;
    border: none;
    border-radius: 50%;
    background: #fff;
    color: #14161c;
    cursor: pointer;
    transition: transform 140ms cubic-bezier(0.2, 0.8, 0.2, 1), box-shadow var(--t-base) var(--ease);
  }
  .play-btn:hover {
    transform: scale(1.07);
    box-shadow: 0 8px 24px rgba(0, 0, 0, 0.45);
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
    transform: scale(0.55) rotate(-70deg);
    transition: opacity 170ms var(--ease), transform 220ms cubic-bezier(0.2, 0.8, 0.2, 1);
    pointer-events: none;
  }
  .play-ico.on {
    opacity: 1;
    transform: scale(1) rotate(0deg);
  }

  .progress {
    display: flex;
    align-items: center;
    gap: 12px;
  }
  .time {
    min-width: 38px;
    font-size: 11px;
    color: rgba(255, 255, 255, 0.5);
  }
  .time:last-child {
    text-align: right;
  }
  /* 波形在上、细线进度条在下；没有波形数据时只剩细线 */
  .wave-wrap {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 5px;
  }
  .wave {
    width: 100%;
    height: 42px;
    display: block;
  }
  .bar {
    width: 100%;
    height: 3px;
    border-radius: var(--r-full);
    background: rgba(255, 255, 255, 0.14);
    overflow: hidden;
  }
  .bar-fill {
    height: 100%;
    border-radius: var(--r-full);
    background: #fff;
    transition: width 250ms linear;
  }

  .specs {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 4px;
  }
  .spec {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 3px 9px;
    border: 1px solid rgba(255, 255, 255, 0.09);
    border-radius: var(--r-full);
    font-size: 10px;
    font-weight: 600;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: rgba(255, 255, 255, 0.45);
  }

  /* 窄窗口：改为上下堆叠，保证封面与信息都不被压扁 */
  @media (max-width: 860px) {
    .card-body {
      grid-template-columns: 1fr;
      gap: 20px;
      padding: 20px 24px;
      justify-items: center;
    }
    .artwork {
      width: min(260px, 60%);
    }
    .meta {
      text-align: center;
    }
    .song-title {
      font-size: 28px;
    }
    .card-foot {
      padding: 0 24px 16px;
    }
  }
</style>
