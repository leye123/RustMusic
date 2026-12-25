<script lang="ts">
  import { onDestroy } from 'svelte';
  import {
    Music2, Loader2, Play, ListPlus, Heart, HeartOff, ListMusic, Trash2, Download, FileText, FolderDown,
  } from '@lucide/svelte';
  import SongRow from './SongRow.svelte';
  import SongContextMenu, { type MenuItem } from './SongContextMenu.svelte';
  import PlaylistPicker from './PlaylistPicker.svelte';
  import { playerStore } from '../../stores/player.svelte';
  import { manageApi } from '../../services/manage';
  import { exportSongByKind } from '../../services/export';
  import type { Song } from '../../types/music';

  interface Props {
    songs: Song[];
    loading?: boolean;
    emptyText?: string;
    emptyDesc?: string;
    selectable?: boolean;
    selected?: Set<number>;
    showAlbum?: boolean;
    maxHeight?: string;
    /// 列表的可访问名称（屏幕阅读器读表格时用）
    ariaLabel?: string;
    onplay?: (song: Song) => void;
    onqueue?: (song: Song) => void;
    onselect?: (song: Song) => void;
    onfavorite?: (song: Song) => void;
    onunfavorite?: (song: Song) => void;
    /// 提供时在右键菜单里出现「从音乐库移除」；具体怎么删由页面决定（会弹确认框）
    onremove?: (song: Song) => void;
    /// 收藏列表里不需要再显示「添加到收藏」
    hideAddFavorite?: boolean;
  }

  let {
    songs,
    loading = false,
    emptyText = '暂无歌曲',
    emptyDesc = '',
    selectable = false,
    selected,
    showAlbum = true,
    maxHeight = '',
    ariaLabel = '歌曲列表',
    onplay,
    onqueue,
    onselect,
    onfavorite,
    onunfavorite,
    onremove,
    hideAddFavorite = false,
  }: Props = $props();

  const ROW = 60;
  /// 超过这个数量才启用虚拟滚动（小列表直接渲染，交互更简单）
  const VIRTUAL_THRESHOLD = 80;
  const OVERSCAN = 6;

  let scrollTop = $state(0);
  let viewportH = $state(0);

  const useVirtual = $derived(songs.length > VIRTUAL_THRESHOLD);
  const start = $derived(useVirtual ? Math.max(0, Math.floor(scrollTop / ROW) - OVERSCAN) : 0);
  const end = $derived(
    useVirtual
      ? Math.min(songs.length, Math.ceil((scrollTop + Math.max(viewportH, 480)) / ROW) + OVERSCAN)
      : songs.length,
  );
  const visible = $derived(songs.slice(start, end));

  const cols = $derived(
    (selectable ? '26px ' : '') +
      '30px minmax(180px, 2.6fr) minmax(90px, 1.1fr) ' +
      (showAlbum ? 'minmax(90px, 1.2fr) ' : '') +
      '58px 86px',
  );
  // 窄窗口隐藏专辑列时同步收拢网格轨道，避免右侧出现空白列
  const colsCompact = $derived(
    (selectable ? '26px ' : '') + '30px minmax(180px, 2.6fr) minmax(90px, 1.1fr) 58px 86px',
  );
  // 中窄窗口（<= 820px）隐藏独立艺术家列（艺术家自动折入歌曲副标题）
  const colsNarrow = $derived(
    (selectable ? '24px ' : '') + '28px minmax(120px, 1fr) 52px 72px',
  );
  // 极窄窗口（<= 600px）隐藏时长列，确保歌名与操作按钮不拥挤
  const colsXs = $derived(
    (selectable ? '24px ' : '') + '24px minmax(110px, 1fr) 64px',
  );

  const ps = $derived(playerStore.state);

  function rowKey(song: Song): string {
    // 带上 id：搜索页给云端结果合成的是 `-2_000_000 - index`，
    // 只用 remoteId 做 key 时，云端返回重复曲目会让 keyed each 直接抛错。
    return song.sourceType === 'remote' ? `r-${song.remoteId}-${song.id}` : `l-${song.id}`;
  }

  // ---- 右键菜单 ----
  let menu = $state<{ song: Song; x: number; y: number } | null>(null);
  /// 需要加入歌单的歌曲（单首右键或批量操作都会走这个弹窗）
  let pickerSongs = $state<Song[] | null>(null);

  // ---- 轻量反馈：收藏/入歌单的结果直接显示在列表底部，避免各页面重复实现 ----
  let toast = $state<{ kind: 'ok' | 'err'; text: string } | null>(null);
  let toastTimer: ReturnType<typeof setTimeout> | null = null;

  function notify(kind: 'ok' | 'err', text: string) {
    toast = { kind, text };
    if (toastTimer) clearTimeout(toastTimer);
    toastTimer = setTimeout(() => (toast = null), 3500);
  }

  onDestroy(() => {
    if (toastTimer) clearTimeout(toastTimer);
  });

  /// 暴露给批量操作：页面可以复用同一个歌单选择器
  export function addSongsToPlaylist(list: Song[]) {
    pickerSongs = list;
  }

  function openMenu(song: Song, e: MouseEvent) {
    menu = { song, x: e.clientX, y: e.clientY };
  }

  async function addFavorite(song: Song) {
    if (onfavorite) {
      onfavorite(song);
      return;
    }
    try {
      const res = await manageApi.favoriteSongs([song]);
      if (res.added > 0) {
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

  const menuItems = $derived.by<MenuItem[]>(() => {
    const song = menu?.song;
    if (!song) return [];
    const items: MenuItem[] = [];
    if (onplay) {
      items.push({ id: 'play', label: '播放', icon: Play, run: () => onplay(song) });
    }
    if (onqueue) {
      items.push({ id: 'queue', label: '添加到播放队列', icon: ListPlus, run: () => onqueue(song) });
    }
    // 本地收藏只收录本地歌曲；云端歌曲的收藏由平台同步管理（只读）
    if (!hideAddFavorite && (song.sourceType === 'local' || !!onfavorite)) {
      items.push({ id: 'fav', label: '添加到收藏', icon: Heart, run: () => addFavorite(song) });
    }
    items.push({
      id: 'playlist',
      label: '加入歌单…',
      icon: ListMusic,
      run: () => (pickerSongs = [song]),
    });
    items.push({
      id: 'export-bundle',
      label: '一键导出 MP3 + 歌词',
      icon: FolderDown,
      run: () => { void exportSongByKind(song, 'bundle'); },
    });
    items.push({
      id: 'export-mp3',
      label: '导出 MP3',
      icon: Download,
      run: () => { void exportSongByKind(song, 'audio'); },
    });
    items.push({
      id: 'export-lyrics',
      label: '导出歌词 (.lrc)',
      icon: FileText,
      run: () => { void exportSongByKind(song, 'lyrics'); },
    });
    if (onunfavorite) {
      items.push({
        id: 'unfav',
        label: '取消收藏',
        icon: HeartOff,
        danger: true,
        run: () => onunfavorite(song),
      });
    }
    if (onremove) {
      items.push({
        id: 'remove',
        label: '从音乐库移除…',
        icon: Trash2,
        danger: true,
        run: () => onremove(song),
      });
    }
    return items;
  });
</script>

<div
  class="songs"
  style="--cols:{cols};--cols-compact:{colsCompact};--cols-narrow:{colsNarrow};--cols-xs:{colsXs}"
  role={songs.length > 0 ? 'table' : undefined}
  aria-label={songs.length > 0 ? ariaLabel : undefined}
  aria-rowcount={songs.length > 0 ? songs.length + 1 : undefined}
>
  {#if loading}
    <div class="loading-state"><Loader2 size={15} class="rm-spin" /> 加载中…</div>
  {:else if songs.length === 0}
    <div class="empty-state">
      <Music2 size={26} strokeWidth={1.5} />
      <span class="empty-title">{emptyText}</span>
      {#if emptyDesc}<span class="empty-desc">{emptyDesc}</span>{/if}
    </div>
  {:else}
    <div class="songs-head" role="row">
      {#if selectable}<span role="columnheader"><span class="sr-only">选择</span></span>{/if}
      <span role="columnheader"><span class="sr-only">序号</span></span>
      <span role="columnheader">歌曲</span>
      <span class="col-artist" role="columnheader">艺术家</span>
      {#if showAlbum}<span class="col-album" role="columnheader">专辑</span>{/if}
      <span class="col-duration" role="columnheader" style="text-align:right">时长</span>
      <span role="columnheader"><span class="sr-only">操作</span></span>
    </div>

    {#if useVirtual}
      <div
        class="songs-scroll"
        role="rowgroup"
        style="--songs-h:{maxHeight || 'calc(100vh - 336px)'}"
        onscroll={(e) => (scrollTop = e.currentTarget.scrollTop)}
        bind:clientHeight={viewportH}
      >
        <div style="height:{start * ROW}px" aria-hidden="true"></div>
        {#each visible as song, i (rowKey(song))}
          <SongRow
            {song}
            index={start + i}
            rowIndex={start + i + 2}
            isCurrent={ps.currentSongId === song.id}
            isPlaying={ps.playing}
            {selectable}
            selected={selected?.has(song.id) ?? false}
            {showAlbum}
            {onplay}
            {onqueue}
            {onselect}
            onmenu={openMenu}
          />
        {/each}
        <div style="height:{Math.max(0, (songs.length - end) * ROW)}px" aria-hidden="true"></div>
      </div>
    {:else}
      {#each songs as song, i (rowKey(song))}
        <SongRow
          {song}
          index={i}
          rowIndex={i + 2}
          isCurrent={ps.currentSongId === song.id}
          isPlaying={ps.playing}
          {selectable}
          selected={selected?.has(song.id) ?? false}
          {showAlbum}
          {onplay}
          {onqueue}
          {onselect}
          onmenu={openMenu}
        />
      {/each}
    {/if}
  {/if}
</div>

{#if menu && menuItems.length > 0}
  <SongContextMenu x={menu.x} y={menu.y} items={menuItems} onclose={() => (menu = null)} />
{/if}

{#if pickerSongs}
  <PlaylistPicker
    songs={pickerSongs}
    onclose={() => (pickerSongs = null)}
    ondone={(text, ok) => notify(ok ? 'ok' : 'err', text)}
  />
{/if}

{#if toast}
  <div class="list-toast" class:err={toast.kind === 'err'} role="status">{toast.text}</div>
{/if}

<style>
  .list-toast {
    position: fixed;
    left: 50%;
    bottom: calc(var(--player-h) + 18px);
    transform: translateX(-50%);
    z-index: 55;
    padding: 8px 14px;
    border-radius: var(--r-full);
    font-size: 12px;
    font-weight: 500;
    background: var(--panel);
    border: 1px solid var(--border);
    color: var(--text);
    box-shadow: var(--shadow-md);
    animation: toast-in var(--t-base) var(--ease);
  }
  .list-toast.err {
    background: var(--danger-soft);
    border-color: var(--danger-border);
    color: var(--danger-text);
  }
  .songs-scroll {
    height: var(--songs-h);
    overflow-y: auto;
    overflow-x: hidden;
    /* 虚拟滚动时行高必须固定，避免测量误差累积 */
    contain: strict;
  }
</style>
