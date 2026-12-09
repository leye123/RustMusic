<script lang="ts">
  import { Play } from '@lucide/svelte';
  import { convertFileSrc } from '@tauri-apps/api/core';
  import { mediaApi } from '../../services/media';
  import CoverImage from './CoverImage.svelte';
  import type { Song } from '../../types/music';

  interface Props {
    song: Song;
    onplay?: (song: Song) => void;
    caption?: string;
  }
  let { song, onplay, caption = '' }: Props = $props();

  let fetched = $state<string | null>(null);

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
  <div class="art">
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
    transition: transform var(--t-base) var(--ease);
  }
  .tile:hover .art {
    transform: translateY(-2px);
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
