<script lang="ts">
  import { X, Music2, Disc3 } from '@lucide/svelte';
  import AlbumBackdrop from './AlbumBackdrop.svelte';
  import { visualStore } from '../stores/visual.svelte';
  import { convertFileSrc } from '@tauri-apps/api/core';
  import { mediaApi } from '../services/media';
  import { playerApi } from '../services/player';
  import { playerStore } from '../stores/player.svelte';
  import type { Lyrics } from '../types/music';

  interface Props {
    onclose: () => void;
  }
  let { onclose }: Props = $props();

  const ps = $derived(playerStore.state);
  let lyrics = $state<Lyrics | null>(null);
  let loadedFor = $state<number | null>(null);
  let cover = $state<string | null>(null);
  let coverFor = $state<number | null>(null);
  let scroller: HTMLDivElement | null = $state(null);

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

  // 专辑氛围：驱动动态背景与 3D 封面（store 内部做了切歌竞态保护）
  $effect(() => {
    void visualStore.load(ps.currentSongId ?? null);
  });

  // 3D 封面：鼠标悬停时轻微倾斜（CSS Transform，默认不持续计算）
  let tiltX = $state(0);
  let tiltY = $state(0);

  function onArtMove(e: MouseEvent) {
    const el = e.currentTarget as HTMLElement;
    const r = el.getBoundingClientRect();
    // 归一化到 -1..1，再限制最大倾斜 6 度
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
</script>

<div class="now-playing">
  <AlbumBackdrop />
  <button class="close" onclick={onclose} title="收起播放详情" aria-label="收起播放详情">
    <X size={18} />
  </button>

  <div class="stage">
    <!-- 3D 封面：悬停轻微倾斜；黑胶模式下缓慢旋转（可独立关闭） -->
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
        <Music2 size={56} strokeWidth={1.3} />
      {/if}
    </div>

    <div class="meta">
      <h2 class="song-title">{ps.currentSongTitle || '暂无播放'}</h2>
      <p class="song-artist">{ps.currentSongArtist || '—'}</p>
      <div class="badges">
        <span class="chip">{ps.mode === 'shuffle' ? '随机播放' : ps.mode === 'singleLoop' ? '单曲循环' : ps.mode === 'sequential' ? '顺序播放' : '列表循环'}</span>
        {#if ps.queueLen > 0}<span class="chip">队列 {ps.queueLen} 首</span>{/if}
      </div>
    </div>
  </div>

  <div class="lyrics" bind:this={scroller}>
    {#if !lyrics || lyrics.lines.length === 0}
      <div class="lyrics-empty">
        <Disc3 size={28} strokeWidth={1.4} />
        <p class="empty-title">暂无歌词</p>
        <p class="empty-desc">
          本地歌曲会自动读取同名 .lrc 文件；酷狗歌曲会在播放时在线获取并缓存。
        </p>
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
</div>

<style>
  .now-playing {
    position: relative;
    display: grid;
    grid-template-columns: minmax(0, 46%) minmax(0, 54%);
    gap: 40px;
    height: 100%;
    padding: 28px 40px 8px;
    max-width: 1180px;
    margin: 0 auto;
  }

  .close {
    position: absolute;
    top: 18px;
    right: 22px;
    display: grid;
    place-items: center;
    width: 34px;
    height: 34px;
    border: none;
    border-radius: var(--r-sm);
    background: transparent;
    color: var(--text-muted);
    cursor: pointer;
    z-index: 2;
  }
  .close:hover {
    background: var(--panel-hover);
    color: var(--text);
  }

  .stage {
    display: flex;
    flex-direction: column;
    justify-content: center;
    gap: 22px;
    min-width: 0;
  }
  .artwork {
    width: min(380px, 100%);
    aspect-ratio: 1;
    transition: transform 220ms var(--ease), box-shadow 220ms var(--ease);
    /* 播放时的柔和光晕，颜色跟随专辑主色 */
    box-shadow: 0 24px 60px rgba(0, 0, 0, 0.45), 0 0 0 1px rgba(255, 255, 255, 0.06);
  }
  /* 黑胶模式：封面缓慢旋转，可独立关闭（需求：默认不要一直转） */
  .artwork.vinyl {
    border-radius: 50%;
    animation: vinyl-spin 20s linear infinite;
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
  .artwork img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    display: block;
  }
  .meta {
    min-width: 0;
  }
  .song-title {
    margin: 0;
    font-size: 24px;
    font-weight: 650;
    letter-spacing: -0.015em;
    line-height: 1.25;
  }
  .song-artist {
    margin: 8px 0 0;
    font-size: 13px;
    color: var(--text-muted);
  }
  .badges {
    display: flex;
    gap: 8px;
    margin-top: 14px;
  }

  .lyrics {
    height: 100%;
    overflow-y: auto;
    padding: 60px 8px 120px;
    mask-image: linear-gradient(to bottom, transparent, #000 12%, #000 82%, transparent);
  }
  .lyric-lines {
    display: flex;
    flex-direction: column;
    gap: 18px;
  }
  /* 歌词行是真按钮：div[role=button] 只响应 Enter，空格键无法跳转，
     读屏也不会把它当控件。改成 button 后 Enter/空格/角色都免费拿到。 */
  .lyric-line {
    display: block;
    width: 100%;
    border: none;
    background: transparent;
    font: inherit;
    text-align: left;
    font-size: 15px;
    line-height: 1.6;
    color: var(--text-muted);
    cursor: pointer;
    border-radius: var(--r-sm);
    padding: 2px 8px;
    transition: color var(--t-base) var(--ease), font-size var(--t-base) var(--ease);
  }
  .lyric-line:hover {
    color: var(--text);
  }
  .lyric-line.past {
    opacity: 0.5;
  }
  .lyric-line.active {
    color: var(--accent);
    font-size: 18px;
    font-weight: 600;
  }

  .lyrics-empty {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 10px;
    height: 100%;
    text-align: center;
    color: var(--text-muted);
  }
  .lyrics-empty .empty-title {
    margin: 0;
    font-size: 15px;
    font-weight: 600;
    color: var(--text);
  }
  .lyrics-empty .empty-desc {
    margin: 0;
    max-width: 320px;
    font-size: 12px;
    line-height: 1.7;
  }

  @media (max-width: 1100px) {
    .now-playing {
      grid-template-columns: minmax(0, 1fr);
      gap: 20px;
      padding: 20px 24px 8px;
    }
    .stage {
      flex-direction: row;
      align-items: center;
      gap: 18px;
    }
    .artwork {
      width: 160px;
      border-radius: var(--r-lg);
      box-shadow: none;
    }
    .song-title {
      font-size: 19px;
    }
    .lyrics {
      padding: 10px 4px 40px;
    }
  }
</style>
