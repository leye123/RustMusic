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

  function handleRowClick(e: MouseEvent) {
    if (!selectable || !onselect) return;
    const target = e.target as HTMLElement | null;
    if (target?.closest('button, input, a')) return;
    onselect(song);
  }

  function handleRowKeydown(e: KeyboardEvent) {
    if (!selectable || !onselect) return;
    if (e.key === ' ' || e.key === 'Enter') {
      const target = e.target as HTMLElement | null;
      if (target?.closest('button, input, a')) return;
      e.preventDefault();
      onselect(song);
    }
  }
</script>

<div
  class="song-row"
  class:is-current={isCurrent}
  class:is-selectable={selectable}
  class:is-selected={selectable && selected}
  role="row"
  aria-rowindex={rowIndex}
  aria-current={isCurrent ? 'true' : undefined}
  onclick={handleRowClick}
  onkeydown={handleRowKeydown}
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
      <div class="song-title-line">
        <span class="song-title" title={song.title}>{song.title}</span>
        {#if song.sourceType === 'remote' && song.feeType === 'vip'}
          <span
            class="fee-tag vip"
            title={song.providerId === 'netease'
              ? '网易云黑胶 VIP 专享曲目'
              : song.providerId === 'kugou'
                ? '酷狗 VIP 专享曲目'
                : '平台 VIP 专享曲目'}
          >VIP</span>
        {:else if song.sourceType === 'remote' && song.feeType === 'paid'}
          <span class="fee-tag paid" title="数字专辑或单曲单独付费">付费</span>
        {:else if song.sourceType === 'remote' && song.feeType === 'free'}
          <span class="fee-tag free" title="免费可播（标准音质免费）">免费</span>
        {:else if song.sourceType === 'remote' && song.feeType === 'unavailable'}
          <span class="fee-tag unavail" title="暂无版权或已下架">无版权</span>
        {/if}
      </div>
      <div class="song-sub" class:only-narrow={song.sourceType !== 'remote'}>
        {#if song.artist}
          <span class="sub-artist-inline">{song.artist}</span>
        {/if}
        {#if song.sourceType === 'remote'}
          <span class="sub-provider">
            {song.providerId === 'netease'
              ? '网易云音乐'
              : song.providerId === 'kugou'
                ? '酷狗音乐'
                : (song.providerId ?? '云端音乐')}
          </span>
        {/if}
      </div>
    </div>
  </div>

  <span class="song-cell col-artist" role="cell" title={song.artist}>{song.artist || '—'}</span>
  {#if showAlbum}
    <span class="song-cell col-album" role="cell" title={song.album}>{song.album || '—'}</span>
  {/if}
  <span class="song-duration col-duration" role="cell">{formatDuration(song.duration)}</span>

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
  :global(.song-row.is-selectable) {
    cursor: pointer;
  }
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
    flex: 1;
  }
  .song-title-line {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
  }
  .fee-tag {
    flex-shrink: 0;
    display: inline-flex;
    align-items: center;
    height: 17px;
    padding: 0 5px;
    border-radius: 4px;
    font-size: 9.5px;
    font-weight: 700;
    letter-spacing: 0.03em;
    line-height: 1;
  }
  .fee-tag.vip {
    background: var(--warning-soft);
    border: 1px solid var(--warning-border);
    color: var(--warning-text);
  }
  .fee-tag.paid {
    background: var(--danger-soft);
    border: 1px solid var(--danger-border);
    color: var(--danger-text);
  }
  .fee-tag.free {
    background: var(--success-soft);
    border: 1px solid var(--success-border);
    color: var(--success-text);
  }
  .fee-tag.unavail {
    background: var(--panel-hover);
    border: 1px solid var(--border);
    color: var(--text-faint);
  }
</style>
