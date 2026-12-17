<script lang="ts">
  import { Play } from '@lucide/svelte';
  import { convertFileSrc } from '@tauri-apps/api/core';
  import { mediaApi } from '../../services/media';
  import CoverImage from './CoverImage.svelte';
  import { visualStore } from '../../stores/visual.svelte';
  import type { Song } from '../../types/music';

  interface Props {
    song: Song;
    onplay?: (song: Song) => void;
    caption?: string;
  }
  let { song, onplay, caption = '' }: Props = $props();

  let fetched = $state<string | null>(null);

  // 3D 倾斜：悬停时跟随鼠标，用 CSS Transform，不持续计算。
  // 性能档位不是「高清」时不挂这个效果：3D 变换会给每个 tile 单独开合成层。
  const artTilt = $derived(visualStore.quality === 'high');
  let tiltX = $state(0);
  let tiltY = $state(0);

  function onArtMove(e: MouseEvent) {
    const el = (e.currentTarget as HTMLElement).getBoundingClientRect();
    tiltY = ((e.clientX - el.left) / el.width - 0.5) * 10;
    tiltX = -((e.clientY - el.top) / el.height - 0.5) * 10;
  }
  function onArtLeave() {
    tiltX = 0;
    tiltY = 0;
  }

  $effect(() => {
    // 已有封面地址时不发请求；本地歌曲没有直链，按需取封面缓存（后端带缓存）
    if (song.coverPath || song.coverUrl) return;
    if (song.sourceType !== 'local' || song.id <= 0) return;
    let alive = true;
    fetched = null;
    mediaApi
      .getCover(song.id)
      .then((p) => {
        if (alive) fetched = p ? convertFileSrc(p) : null;
      })
      .catch(() => {
        if (alive) fetched = null;
      });
    return () => {
      alive = false;
    };
  });
</script>

<button class="tile" onclick={() => onplay?.(song)} title={song.title} type="button">
  <div
    class="art"
    role="img"
    aria-label={song.title ? `${song.title} 的专辑封面` : '专辑封面'}
    style={artTilt
      ? `transform: perspective(700px) rotateX(${tiltX}deg) rotateY(${tiltY}deg)`
      : ''}
    onmousemove={artTilt ? onArtMove : null}
    onmouseleave={artTilt ? onArtLeave : null}
  >
    <CoverImage path={song.coverPath} url={song.coverUrl ?? fetched} size={0} radius="var(--r-lg)" />
    <span class="play-overlay"><Play size={16} fill="currentColor" /></span>
  </div>
  <div class="text">
    <span class="name truncate">{song.title}</span>
    <span class="sub truncate">{caption || song.artist || '未知艺术家'}</span>
  </div>
</button>

<style>
  .tile {
    display: flex;
    flex-direction: column;
    gap: 9px;
    padding: 0;
    border: none;
    background: transparent;
    text-align: left;
    cursor: pointer;
    min-width: 0;
  }
  .art {
    position: relative;
    border-radius: var(--r-lg);
    overflow: hidden;
    border: 1px solid var(--border-soft);
    box-shadow: var(--card-shadow);
    transition: transform 220ms var(--ease), box-shadow 220ms var(--ease);
  }
  .tile:hover .art {
    will-change: transform;
    box-shadow: var(--card-shadow-hover);
  }
  .tile:hover :global(.cover img) {
    transform: scale(1.06);
  }
  @media (prefers-reduced-motion: reduce) {
    .tile:hover :global(.cover img) {
      transform: none;
    }
    .art {
      transition: none;
    }
  }
  .play-overlay {
    position: absolute;
    right: 10px;
    bottom: 10px;
    display: grid;
    place-items: center;
    width: 36px;
    height: 36px;
    border-radius: 50%;
    background: linear-gradient(135deg, var(--accent) 0%, var(--accent-2) 100%);
    color: var(--accent-contrast);
    opacity: 0;
    transform: translateY(6px) scale(0.92);
    transition: opacity var(--t-base) var(--ease), transform 220ms var(--ease-spring);
    box-shadow: 0 8px 20px rgba(0, 0, 0, 0.42);
  }
  .tile:hover .play-overlay,
  .tile:focus-visible .play-overlay {
    opacity: 1;
    transform: translateY(0) scale(1);
  }
  .text {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
    padding: 0 2px;
  }
  .name {
    font-size: 13.5px;
    font-weight: 600;
    color: var(--text);
  }
  .sub {
    font-size: 12px;
    color: var(--text-muted);
  }
  .truncate {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
</style>
