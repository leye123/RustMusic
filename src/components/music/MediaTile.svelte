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
    gap: 8px;
    padding: 0;
    border: none;
    background: transparent;
    text-align: left;
    cursor: pointer;
    min-width: 0;
  }
  /* 尺寸、背景与图片填充统一交给 CoverImage（size=0 填充父容器并锁定 1:1） */
  .art {
    position: relative;
    border-radius: var(--r-lg);
    overflow: hidden;
    /* 悬停时轻微上浮 + 3D 倾斜（角度由内联 transform 提供，这里只做过渡） */
    transition: transform 200ms var(--ease), box-shadow 200ms var(--ease);
    /*
     * 这里刻意不写 will-change：首页一屏十几张 tile，常驻 will-change 会让每张
     * 都单独提升成合成层（各自一张 GPU 纹理），而这些变换只在鼠标悬停时才发生。
     * 悬停时才提示浏览器，滚动/静止时保持普通图层。
     */
  }
  .tile:hover .art {
    will-change: transform;
  }
  .tile:hover .art {
    box-shadow: 0 18px 40px rgba(0, 0, 0, 0.44);
  }
  /* 悬停时封面轻微放大：配合上浮与 3D 倾斜，给出「被拿起来」的手感 */
  .tile:hover :global(.cover img) {
    transform: scale(1.06);
  }
  @media (prefers-reduced-motion: reduce) {
    .tile:hover :global(.cover img) {
      transform: none;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .art {
      transition: none;
    }
  }
  .play-overlay {
    position: absolute;
    right: 8px;
    bottom: 8px;
    display: grid;
    place-items: center;
    width: 30px;
    height: 30px;
    border-radius: 50%;
    background: var(--accent);
    color: var(--accent-contrast);
    opacity: 0;
    transform: translateY(4px);
    transition: opacity var(--t-base) var(--ease), transform var(--t-base) var(--ease);
    box-shadow: 0 6px 16px rgba(0, 0, 0, 0.3);
  }
  .tile:hover .play-overlay {
    opacity: 1;
    transform: translateY(0);
  }
  .text {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }
  .name {
    font-size: 13px;
    font-weight: 550;
    color: var(--text);
  }
  .sub {
    font-size: 11.5px;
    color: var(--text-muted);
  }
  .truncate {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
</style>
