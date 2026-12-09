<script lang="ts">
  import { Play, ListPlus, MoreHorizontal } from '@lucide/svelte';
  import CoverImage from './CoverImage.svelte';
  import { formatDuration, type Song } from '../../types/music';

  interface Props {
    song: Song;
    index: number;
    /// aria-rowindex（表头占第 1 行，歌曲从第 2 行起）
    rowIndex?: number;
    isCurrent?: boolean;
    isPlaying?: boolean;
    selectable?: boolean;
    selected?: boolean;
    showAlbum?: boolean;
    onplay?: (song: Song) => void;
    onqueue?: (song: Song) => void;
    onselect?: (song: Song) => void;
    onmenu?: (song: Song, e: MouseEvent) => void;
  }

  let {
    song,
    index,
    rowIndex,
    isCurrent = false,
    isPlaying = false,
    selectable = false,
    selected = false,
    showAlbum = true,
    onplay,
    onqueue,
    onselect,
    onmenu,
  }: Props = $props();
</script>

<div
  class="song-row"
  class:is-current={isCurrent}
  class:is-selected={selectable && selected}
  role="row"
  aria-rowindex={rowIndex}
  aria-current={isCurrent ? 'true' : undefined}
  ondblclick={() => onplay?.(song)}
  oncontextmenu={(e) => {
    e.preventDefault();
    onmenu?.(song, e);
  }}
  tabindex="-1"
>
  {#if selectable}
    <span class="col-check" role="cell">
      <input
        type="checkbox"
        checked={selected}
        onchange={() => onselect?.(song)}
        aria-label={`选择 ${song.title}`}
      />
    </span>
  {/if}

  <span class="song-index" role="cell">
    {#if isCurrent}
      <span class="equalizer" class:paused={!isPlaying}>
        <span></span><span></span><span></span>
      </span>
    {:else}
      <span class="idx">{index + 1}</span>
      <button class="play-hint" onclick={() => onplay?.(song)} title="播放" aria-label={`播放 ${song.title}`}>
        <Play size={12} fill="currentColor" />
      </button>
    {/if}
  </span>

  <div class="song-main" role="cell">
    <CoverImage path={song.coverPath} url={song.coverUrl} size={42} />
    <div class="song-main-text">
      <div class="song-title" title={song.title}>{song.title}</div>
      {#if song.sourceType === 'remote'}
        <div class="song-sub">
          {song.providerId === 'kugou' ? '酷狗音乐' : (song.providerId ?? '云端音乐')}
        </div>
      {/if}
    </div>
  </div>

  <span class="song-cell col-artist" role="cell" title={song.artist}>{song.artist || '—'}</span>
  {#if showAlbum}
    <span class="song-cell col-album" role="cell" title={song.album}>{song.album || '—'}</span>
  {/if}
  <span class="song-duration" role="cell">{formatDuration(song.duration)}</span>

  <div class="song-actions" role="cell">
    <button class="icon-btn" onclick={() => onplay?.(song)} title="播放" aria-label={`播放 ${song.title}`}>
      <Play size={15} fill="currentColor" />
    </button>
    {#if onqueue}
      <button
        class="icon-btn"
        onclick={() => onqueue?.(song)}
        title="加入播放队列"
        aria-label={`加入播放队列：${song.title}`}
      >
        <ListPlus size={15} />
      </button>
    {/if}
    {#if onmenu}
      <button
        class="icon-btn"
        onclick={(e) => onmenu?.(song, e)}
        title="更多操作"
        aria-label={`更多操作：${song.title}`}
      >
        <MoreHorizontal size={16} />
      </button>
    {/if}
  </div>
</div>

<style>
  /* 行样式在 app.css 全局定义，这里用 :global 覆盖选中态 */
  :global(.song-row.is-selected),
  :global(.song-row.is-selected:hover) {
    background: var(--accent-soft);
  }
  .col-check {
    display: grid;
    place-items: center;
  }
  .col-check input {
    width: 14px;
    height: 14px;
    accent-color: var(--accent);
    cursor: pointer;
  }
  .song-main-text {
    min-width: 0;
  }
</style>
