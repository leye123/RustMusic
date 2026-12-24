<script lang="ts">
  import { onMount } from 'svelte';
  import {
    ListMusic, Plus, Trash2, Pencil, ArrowUp, ArrowDown, Play, X, Check, ListPlus,
    ListChecks, CheckCheck, FolderPlus, Info, Shuffle, Download,
  } from '@lucide/svelte';
  import { manageApi, type Playlist } from '../services/manage';
  import { libraryApi } from '../services/library';
  import { playerApi } from '../services/player';
  import { exportSongByKind } from '../services/export';
  import { playerStore } from '../stores/player.svelte';
  import CoverImage from '../components/music/CoverImage.svelte';
  import PlaylistPicker from '../components/music/PlaylistPicker.svelte';
  import { formatDuration, type Song } from '../types/music';

  interface Props {
    onopenCloudShuffle?: () => void;
  }
  let { onopenCloudShuffle }: Props = $props();

  const currentSongId = $derived(playerStore.state.currentSongId);

  let playlists = $state<Playlist[]>([]);
  let selectedId = $state<number | null>(null);
  let songs = $state<Song[]>([]);
  let showCreate = $state(false);
  let newName = $state('');
  let renamingId = $state<number | null>(null);
  let renameValue = $state('');
  let showAddSongs = $state(false);
  let allSongs = $state<Song[]>([]);
  /// 添加歌曲弹窗的数据来源：本地音乐库 / 我的收藏（含已保存的云端歌曲）
  let addSource = $state<'library' | 'favorites'>('library');
  let favoriteSongs = $state<Song[]>([]);
  let favoritesLoaded = false;
  let selectedSongIds = $state<Set<number>>(new Set());
  let errorMsg = $state('');
  let notice = $state<{ kind: 'ok' | 'err'; text: string } | null>(null);

  // ---- 歌单歌曲多选模式 ----
  let selectMode = $state(false);
  let batchIds = $state<Set<number>>(new Set());
  let lastCheckedIndex = $state<number | null>(null);
  let pickerSongs = $state<Song[] | null>(null);

  const selected = $derived(playlists.find((p) => p.id === selectedId));
  const totalSec = $derived(
    songs.reduce((acc, s) => acc + (s.duration > 10000 ? s.duration / 1000 : s.duration), 0),
  );
  const selectedBatchSongs = $derived(songs.filter((s) => batchIds.has(s.id)));
  const allBatchSelected = $derived(songs.length > 0 && selectedBatchSongs.length === songs.length);

  function notify(kind: 'ok' | 'err', text: string) {
    notice = { kind, text };
  }

  function clearBatch() {
    batchIds = new Set();
    lastCheckedIndex = null;
  }

  function toggleSelectMode() {
    selectMode = !selectMode;
    clearBatch();
  }

  function toggleBatchRow(index: number, songId: number, shiftKey = false) {
    const next = new Set(batchIds);
    if (shiftKey && lastCheckedIndex !== null) {
      const from = Math.min(lastCheckedIndex, index);
      const to = Math.max(lastCheckedIndex, index);
      for (let i = from; i <= to; i++) {
        next.add(songs[i].id);
      }
    } else {
      if (next.has(songId)) next.delete(songId);
      else next.add(songId);
      lastCheckedIndex = index;
    }
    batchIds = next;
  }

  function toggleSelectAllBatch() {
    if (allBatchSelected) {
      clearBatch();
    } else {
      batchIds = new Set(songs.map((s) => s.id));
      lastCheckedIndex = null;
    }
  }

  function invertBatch() {
    const next = new Set<number>();
    for (const s of songs) {
      if (!batchIds.has(s.id)) next.add(s.id);
    }
    batchIds = next;
    lastCheckedIndex = null;
  }

  async function playBatch() {
    const list = selectedBatchSongs;
    if (list.length === 0) return;
    try {
      await playerApi.playLocalIds(list.map((s) => s.id));
      notify('ok', `已开始播放选中的 ${list.length} 首歌曲`);
    } catch (e) {
      errorMsg = String(e);
    }
  }

  async function queueBatch() {
    const list = selectedBatchSongs;
    if (list.length === 0) return;
    try {
      await playerApi.queueAddLocal(list.map((s) => s.id));
      notify('ok', `已将选中的 ${list.length} 首加入播放队列`);
    } catch (e) {
      errorMsg = String(e);
    }
  }

  function addBatchToPlaylist() {
    const list = selectedBatchSongs;
    if (list.length === 0) return;
    pickerSongs = list;
  }

  async function removeBatch() {
    if (selectedId === null) return;
    const ids = selectedBatchSongs.map((s) => s.id);
    if (ids.length === 0) return;
    try {
      const removed = await manageApi.removeFromPlaylist(selectedId, ids);
      clearBatch();
      await Promise.all([loadSongs(), loadPlaylists()]);
      if (songs.length === 0) selectMode = false;
      notify('ok', `已从当前歌单移出 ${removed} 首歌曲`);
    } catch (e) {
      errorMsg = String(e);
    }
  }

  async function loadPlaylists() {
    playlists = await manageApi.listPlaylists();
    if (selectedId === null && playlists.length > 0) {
      selectedId = playlists[0].id;
    }
  }

  async function loadSongs() {
    if (selectedId === null) { songs = []; return; }
    songs = await manageApi.playlistSongs(selectedId);
  }

  async function selectPlaylist(id: number) {
    selectedId = id;
    selectMode = false;
    clearBatch();
    await loadSongs();
  }

  async function create() {
    const name = newName.trim();
    if (!name) return;
    try {
      const id = await manageApi.createPlaylist(name);
      newName = '';
      showCreate = false;
      await loadPlaylists();
      await selectPlaylist(id);
    } catch (e) { errorMsg = String(e); }
  }

  async function remove(id: number) {
    if (!confirm('确定删除该歌单？')) return;
    await manageApi.deletePlaylist(id);
    if (selectedId === id) {
      selectedId = null;
      selectMode = false;
      clearBatch();
    }
    await loadPlaylists();
    if (selectedId !== null) await loadSongs(); else songs = [];
  }

  async function commitRename(id: number) {
    const name = renameValue.trim();
    if (name) await manageApi.renamePlaylist(id, name);
    renamingId = null;
    await loadPlaylists();
  }

  async function openAddSongs() {
    allSongs = await libraryApi.querySongs(null, 500, 0).then((p) => p.songs);
    addSource = 'library';
    favoritesLoaded = false;
    favoriteSongs = [];
    selectedSongIds = new Set();
    showAddSongs = true;
  }

  /// 切换添加来源；收藏里包含已保存到本地的云端歌曲（带平台标识）
  async function switchAddSource(source: 'library' | 'favorites') {
    addSource = source;
    if (source === 'favorites' && !favoritesLoaded) {
      favoriteSongs = await manageApi.getFavorites('local').catch(() => [] as Song[]);
      favoritesLoaded = true;
    }
  }

  const pickSongs = $derived(addSource === 'library' ? allSongs : favoriteSongs);
  const sourceLabel = (song: Song) =>
    song.sourceType === 'remote'
      ? song.providerId === 'kugou'
        ? '酷狗'
        : (song.providerId ?? '云端')
      : '本地';

  function toggleSelectSong(id: number) {
    const next = new Set(selectedSongIds);
    if (next.has(id)) next.delete(id); else next.add(id);
    selectedSongIds = next;
  }

  async function confirmAdd() {
    if (selectedId === null || selectedSongIds.size === 0) return;
    await manageApi.addToPlaylist(selectedId, [...selectedSongIds]);
    showAddSongs = false;
    await Promise.all([loadSongs(), loadPlaylists()]);
  }

  async function removeSong(songId: number) {
    if (selectedId === null) return;
    await manageApi.removeFromPlaylist(selectedId, [songId]);
    if (batchIds.has(songId)) {
      const next = new Set(batchIds);
      next.delete(songId);
      batchIds = next;
    }
    await Promise.all([loadSongs(), loadPlaylists()]);
  }

  async function move(index: number, delta: number) {
    if (selectedId === null) return;
    const target = index + delta;
    if (target < 0 || target >= songs.length) return;
    await manageApi.moveInPlaylist(selectedId, songs[index].id, target);
    await loadSongs();
  }

  /** 播放整个歌单：按歌单顺序入队（而不是拿本地全库当队列） */
  async function playAll() {
    if (selectedId === null || songs.length === 0) return;
    try {
      await playerApi.playPlaylist(selectedId);
    } catch (e) { errorMsg = String(e); }
  }

  async function queueAll() {
    if (selectedId === null || songs.length === 0) return;
    try {
      await playerApi.queueAddLocal(songs.map((s) => s.id));
      errorMsg = '';
    } catch (e) { errorMsg = String(e); }
  }

  async function playFrom(songId: number) {
    if (selectedId === null) return;
    try {
      await playerApi.playPlaylist(selectedId, songId);
    } catch (e) { errorMsg = String(e); }
  }

  onMount(() => {
    void (async () => {
      await loadPlaylists();
      if (selectedId !== null) await loadSongs();
    })();
    const onChanged = () => {
      void (async () => {
        await loadPlaylists();
        if (selectedId !== null) await loadSongs();
      })();
    };
    window.addEventListener('rustmusic:playlists-changed', onChanged);
    return () => window.removeEventListener('rustmusic:playlists-changed', onChanged);
  });
</script>

<svelte:window
  onkeydown={(e) => {
    if (e.key === 'Escape') {
      if (pickerSongs) pickerSongs = null;
      else if (showAddSongs) showAddSongs = false;
      else if (renamingId !== null) renamingId = null;
      else if (selectMode) toggleSelectMode();
    }
  }}
/>

<div class="page playlists-page">
  {#if errorMsg}
    <div class="error">
      <span>{errorMsg}</span>
      <button class="icon-btn tiny" onclick={() => (errorMsg = '')} title="关闭" aria-label="关闭"><X size={13} /></button>
    </div>
  {/if}
  {#if notice}
    <div class="notice" class:err={notice.kind === 'err'}>
      <Info size={14} />
      <span>{notice.text}</span>
      <button class="icon-btn tiny" onclick={() => (notice = null)} title="关闭" aria-label="关闭"><X size={13} /></button>
    </div>
  {/if}

  <div class="layout">
    <!-- 歌单侧栏 -->
    <aside class="sidebar">
      <div class="sidebar-head">
        <span><ListMusic size={16} /> 我的歌单</span>
        <div class="sidebar-head-ops">
          {#if onopenCloudShuffle}
            <button
              class="icon-btn"
              onclick={() => onopenCloudShuffle?.()}
              title="跨平台云端随机生成歌单"
              aria-label="跨平台云端随机生成歌单"
            >
              <Shuffle size={15} />
            </button>
          {/if}
          <button class="icon-btn" onclick={() => (showCreate = !showCreate)} title="新建歌单" aria-label="新建歌单"><Plus size={16} /></button>
        </div>
      </div>
      {#if showCreate}
        <div class="create-row">
          <input bind:value={newName} placeholder="歌单名称" aria-label="新歌单名称" onkeydown={(e) => e.key === 'Enter' && create()} />
          <button class="icon-btn" onclick={create} title="确认" aria-label="确认新建歌单"><Check size={15} /></button>
        </div>
      {/if}
      <div class="playlist-list">
        {#each playlists as pl (pl.id)}
          <div class="playlist-item" class:active={selectedId === pl.id}>
            {#if renamingId === pl.id}
              <input
                bind:value={renameValue}
                aria-label="重命名歌单"
                onkeydown={(e) => { if (e.key === 'Enter') commitRename(pl.id); }}
              />
            {:else}
              <button
                class="pl-select"
                onclick={() => selectPlaylist(pl.id)}
                aria-current={selectedId === pl.id ? 'true' : undefined}
              >
                <span class="pl-name">{pl.name}</span>
                <span class="pl-count">{pl.songCount}</span>
              </button>
              <button
                class="icon-btn tiny"
                onclick={() => { renamingId = pl.id; renameValue = pl.name; }}
                title="重命名"
                aria-label={`重命名 ${pl.name}`}
              ><Pencil size={12} /></button>
              <button
                class="icon-btn tiny"
                onclick={() => remove(pl.id)}
                title="删除"
                aria-label={`删除 ${pl.name}`}
              ><Trash2 size={12} /></button>
            {/if}
          </div>
        {/each}
        {#if playlists.length === 0}
          <p class="empty-hint">还没有歌单，点击 + 创建</p>
        {/if}
      </div>
    </aside>

    <!-- 歌单内容 -->
    <section class="content">
      {#if selected}
        <div class="playlist-hero">
          <div class="pl-art">
            {#if songs[0]?.coverPath || songs[0]?.coverUrl}
              <CoverImage path={songs[0].coverPath} url={songs[0].coverUrl} size={86} radius="var(--r-md)" />
            {:else}
              <ListMusic size={34} strokeWidth={1.6} />
            {/if}
          </div>
          <div class="pl-meta">
            <span class="pl-kicker">PLAYLIST</span>
            <h2>{selected.name}</h2>
            <p class="pl-stats t-num">
              {songs.length} 首歌曲{#if totalSec > 0} · 总时长 {formatDuration(totalSec)}{/if}
            </p>
            <div class="actions">
              <button class="btn primary" onclick={playAll} disabled={songs.length === 0}><Play size={14} fill="currentColor" /> 播放全部</button>
              <button class="btn" onclick={queueAll} disabled={songs.length === 0}><ListPlus size={14} /> 加入队列</button>
              <button class="btn" onclick={openAddSongs}><Plus size={14} /> 添加歌曲</button>
              <button
                class="btn"
                class:active-toggle={selectMode}
                onclick={toggleSelectMode}
                disabled={songs.length === 0}
              >
                <ListChecks size={14} /> {selectMode ? '退出多选' : '批量选择'}
              </button>
            </div>
          </div>
        </div>
        {#if songs.length > 0}
          {#if selectMode}
            <div class="batch-bar">
              <span class="batch-count t-num">已选 <strong>{selectedBatchSongs.length}</strong> / {songs.length} 首</span>
              <button class="btn compact" onclick={toggleSelectAllBatch}>
                <CheckCheck size={13} /> {allBatchSelected ? '取消全选' : '全选'}
              </button>
              <button class="btn compact" onclick={invertBatch}>反选</button>
              {#if selectedBatchSongs.length > 0}
                <button class="btn compact" onclick={clearBatch}>清空</button>
              {/if}
              <span class="batch-sep"></span>
              <button class="btn primary compact" onclick={playBatch} disabled={selectedBatchSongs.length === 0}>
                <Play size={13} fill="currentColor" /> 播放选中
              </button>
              <button class="btn compact" onclick={queueBatch} disabled={selectedBatchSongs.length === 0}>
                <ListPlus size={13} /> 加入队列
              </button>
              <button class="btn compact" onclick={addBatchToPlaylist} disabled={selectedBatchSongs.length === 0}>
                <FolderPlus size={13} /> 加入其他歌单
              </button>
              <button class="btn danger compact" onclick={removeBatch} disabled={selectedBatchSongs.length === 0}>
                <Trash2 size={13} /> 移出歌单
              </button>
            </div>
          {/if}
          <div class="song-manage-list" class:selecting={selectMode}>
            <div class="manage-header">
              {#if selectMode}
                <span class="m-check">
                  <input
                    type="checkbox"
                    checked={allBatchSelected}
                    onchange={toggleSelectAllBatch}
                    aria-label="全选歌单歌曲"
                  />
                </span>
              {/if}
              <span>歌曲</span><span>艺术家</span><span>时长</span><span>操作</span>
            </div>
            {#each songs as song, i (song.id)}
              <div
                class="manage-row"
                class:is-current={song.id === currentSongId}
                class:is-selected={selectMode && batchIds.has(song.id)}
                class:is-selectable={selectMode}
                role="row"
                tabindex={selectMode ? 0 : -1}
                onclick={(e) => {
                  if (!selectMode) return;
                  const target = e.target as HTMLElement | null;
                  if (target?.closest('button, input, a')) return;
                  toggleBatchRow(i, song.id, e.shiftKey);
                }}
                onkeydown={(e) => {
                  if (!selectMode) return;
                  if (e.key === ' ' || e.key === 'Enter') {
                    const target = e.target as HTMLElement | null;
                    if (target?.closest('button, input, a')) return;
                    e.preventDefault();
                    toggleBatchRow(i, song.id, e.shiftKey);
                  }
                }}
                ondblclick={() => { if (!selectMode) playFrom(song.id); }}
              >
                {#if selectMode}
                  <span class="m-check">
                    <input
                      type="checkbox"
                      checked={batchIds.has(song.id)}
                      onclick={(e) => {
                        e.stopPropagation();
                        toggleBatchRow(i, song.id, e.shiftKey);
                      }}
                      aria-label={`选择 ${song.title}`}
                    />
                  </span>
                {/if}
                <span class="m-song" title={song.title}>
                  <CoverImage path={song.coverPath} url={song.coverUrl} size={36} radius="var(--r-xs)" />
                  <span class="m-title">
                    {song.title}
                    {#if song.sourceType === 'remote'}
                      <span class="src-badge remote">{sourceLabel(song)}</span>
                    {/if}
                  </span>
                </span>
                <span class="m-muted" title={song.artist}>{song.artist || '—'}</span>
                <span class="m-muted t-num">{formatDuration(song.duration)}</span>
                <span class="m-actions">
                  <button class="icon-btn tiny" onclick={() => move(i, -1)} disabled={i === 0} title="上移" aria-label={`上移 ${song.title}`}><ArrowUp size={13} /></button>
                  <button class="icon-btn tiny" onclick={() => move(i, 1)} disabled={i === songs.length - 1} title="下移" aria-label={`下移 ${song.title}`}><ArrowDown size={13} /></button>
                  <button class="icon-btn tiny" onclick={() => playFrom(song.id)} title="从这首开始播放" aria-label={`播放 ${song.title}`}><Play size={13} /></button>
                  <button class="icon-btn tiny" onclick={() => playerApi.queueAddLocal([song.id])} title="加入播放队列" aria-label={`加入队列 ${song.title}`}><ListPlus size={13} /></button>
                  <button class="icon-btn tiny" onclick={() => (pickerSongs = [song])} title="加入其他歌单" aria-label={`加入其他歌单 ${song.title}`}><FolderPlus size={13} /></button>
                  <button class="icon-btn tiny" onclick={() => void exportSongByKind(song, 'bundle')} title="一键导出 MP3 与歌词" aria-label={`导出 ${song.title} MP3 与歌词`}><Download size={13} /></button>
                  <button class="icon-btn tiny" onclick={() => removeSong(song.id)} title="移除" aria-label={`移除 ${song.title}`}><X size={13} /></button>
                </span>
              </div>
            {/each}
          </div>
        {:else}
          <div class="content-empty">歌单为空，点击「添加歌曲」从本地音乐库或收藏中添加。</div>
        {/if}
      {:else}
        <div class="content-empty">请从左侧选择或创建一个歌单。</div>
      {/if}
    </section>
  </div>

  <!-- 添加歌曲弹窗 -->
  {#if showAddSongs}
    <div
      class="modal-backdrop"
      onclick={(e) => { if (e.target === e.currentTarget) showAddSongs = false; }}
      onkeydown={(e) => { if (e.key === 'Escape') showAddSongs = false; }}
      role="presentation"
    >
      <div class="modal" role="dialog" aria-label="添加歌曲">
        <div class="modal-head">
          <h3>添加歌曲</h3>
          <button class="icon-btn" onclick={() => (showAddSongs = false)}><X size={16} /></button>
        </div>
        <div class="source-tabs">
          <button class:active={addSource === 'library'} onclick={() => switchAddSource('library')}>
            本地音乐
          </button>
          <button class:active={addSource === 'favorites'} onclick={() => switchAddSource('favorites')}>
            我的收藏
          </button>
        </div>
        <div class="modal-list">
          {#each pickSongs as song (song.id)}
            <label class="pick-row">
              <input type="checkbox" checked={selectedSongIds.has(song.id)} onchange={() => toggleSelectSong(song.id)} />
              <span class="m-title">{song.title}</span>
              <span class="m-muted">{song.artist || '—'}</span>
              <span class="src-badge" class:remote={song.sourceType === 'remote'}>{sourceLabel(song)}</span>
            </label>
          {/each}
          {#if pickSongs.length === 0}
            <p class="empty-hint">
              {addSource === 'library'
                ? '本地音乐库还没有歌曲'
                : '还没有收藏的歌曲；可在「我的收藏 → 酷狗」把云端歌曲存到本地'}
            </p>
          {/if}
        </div>
        <div class="modal-foot">
          <span>已选 {selectedSongIds.size} 首</span>
          <button class="btn" onclick={() => (showAddSongs = false)}>取消</button>
          <button class="btn primary" onclick={confirmAdd} disabled={selectedSongIds.size === 0}>添加</button>
        </div>
      </div>
    </div>
  {/if}

  {#if pickerSongs}
    <PlaylistPicker
      songs={pickerSongs}
      onclose={() => (pickerSongs = null)}
      ondone={(text, ok) => {
        notify(ok ? 'ok' : 'err', text);
        if (ok) void Promise.all([loadPlaylists(), loadSongs()]);
      }}
    />
  {/if}
</div>

<style>
  .playlists-page {
    gap: 14px;
    height: 100%;
  }
  .layout {
    display: grid;
    grid-template-columns: 248px minmax(0, 1fr);
    gap: 18px;
    min-height: 0;
    flex: 1;
  }
  .sidebar {
    border: 1px solid var(--border-soft);
    border-radius: var(--r-lg);
    background: var(--panel);
    box-shadow: var(--edge-highlight), var(--card-shadow);
    padding: 14px;
    display: flex;
    flex-direction: column;
    min-height: 0;
  }
  .sidebar-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    font-weight: 600;
    font-size: 13.5px;
    padding-bottom: 10px;
    border-bottom: 1px solid var(--divider);
    margin-bottom: 8px;
  }
  .sidebar-head span {
    display: flex;
    align-items: center;
    gap: 7px;
  }
  .sidebar-head-ops {
    display: flex;
    align-items: center;
    gap: 4px;
  }
  .create-row {
    display: flex;
    gap: 6px;
    margin-bottom: 10px;
  }
  .create-row input {
    flex: 1;
    min-width: 0;
    height: 32px;
    padding: 0 9px;
    font-size: 12.5px;
    border: 1px solid var(--border);
    border-radius: var(--r-sm);
    background: var(--input-bg);
    color: var(--text);
    outline: none;
  }
  .create-row input:focus {
    border-color: var(--accent);
    box-shadow: var(--focus-ring);
  }
  .playlist-list {
    flex: 1;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .playlist-item {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 7px 8px;
    border-radius: var(--r-sm);
    font-size: 13px;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease);
  }
  .pl-select {
    display: flex;
    align-items: center;
    gap: 6px;
    flex: 1;
    min-width: 0;
    padding: 0;
    border: none;
    background: transparent;
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
  }
  .playlist-item:hover {
    background: var(--panel-hover);
  }
  .playlist-item.active {
    background: var(--accent-soft);
    color: var(--accent);
    font-weight: 600;
  }
  .playlist-item input {
    min-width: 0;
    flex: 1;
    font-size: 12px;
    padding: 4px 6px;
    border: 1px solid var(--accent);
    border-radius: var(--r-xs);
    background: var(--input-bg);
    color: var(--text);
    outline: none;
  }
  .pl-name {
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .pl-count {
    font-size: 11px;
    color: var(--text-faint);
    font-variant-numeric: tabular-nums;
  }
  .empty-hint {
    font-size: 12px;
    color: var(--text-muted);
    padding: 12px 8px;
    text-align: center;
  }
  .content {
    display: flex;
    flex-direction: column;
    gap: 14px;
    min-height: 0;
    min-width: 0;
  }
  .playlist-hero {
    display: flex;
    align-items: center;
    gap: 18px;
    padding: 18px 22px;
    border-radius: var(--r-xl);
    border: 1px solid var(--border-soft);
    background:
      radial-gradient(95% 150% at 0% 0%, var(--accent-soft-2) 0%, transparent 60%),
      linear-gradient(180deg, var(--panel-2) 0%, var(--panel) 100%);
    box-shadow: var(--rim), var(--card-shadow);
    flex-wrap: wrap;
  }
  .pl-art {
    width: 86px;
    height: 86px;
    flex-shrink: 0;
    border-radius: var(--r-md);
    display: grid;
    place-items: center;
    background: linear-gradient(135deg, var(--accent-soft-2), var(--teal-soft));
    color: var(--accent);
    border: 1px solid var(--border-soft);
    box-shadow: 0 12px 28px -10px rgba(0, 0, 0, 0.35);
    overflow: hidden;
  }
  .pl-meta {
    min-width: 0;
    flex: 1;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .pl-kicker {
    font-size: 10px;
    font-weight: 750;
    letter-spacing: 0.14em;
    color: var(--accent);
  }
  .pl-meta h2 {
    margin: 0;
    font-size: 22px;
    font-weight: 750;
    letter-spacing: -0.02em;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .pl-stats {
    margin: 0 0 8px;
    font-size: 12px;
    color: var(--text-muted);
  }
  .notice {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 9px 13px;
    border-radius: var(--r-md);
    border: 1px solid var(--accent-border);
    font-size: 12.5px;
    background: var(--accent-soft);
    color: var(--accent);
  }
  .notice.err {
    border-color: var(--danger-border);
    background: var(--danger-soft);
    color: var(--danger-text);
  }
  .notice .icon-btn {
    margin-left: auto;
  }
  .actions {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
  }
  .btn.active-toggle {
    border-color: var(--accent-border);
    background: var(--accent-soft);
    color: var(--accent);
  }
  .batch-bar {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
    padding: 10px 14px;
    border-radius: var(--r-md);
    border: 1px solid var(--accent-border);
    background: color-mix(in srgb, var(--accent-soft) 55%, var(--panel));
  }
  .batch-count {
    font-size: 12.5px;
    color: var(--text-muted);
    margin-right: 4px;
  }
  .batch-count strong {
    color: var(--accent);
    font-weight: 700;
  }
  .batch-sep {
    width: 1px;
    height: 18px;
    background: var(--border);
    margin: 0 2px;
  }
  .btn.compact {
    height: 30px;
    padding: 0 10px;
    font-size: 12px;
  }
  .btn.danger {
    color: var(--danger-text);
    border-color: var(--danger-border);
    background: var(--danger-soft);
  }
  .btn.danger:hover:not(:disabled) {
    background: color-mix(in srgb, var(--danger-soft) 80%, var(--danger));
  }
  .m-song {
    display: flex;
    align-items: center;
    gap: 10px;
    min-width: 0;
  }
  .m-check {
    display: grid;
    place-items: center;
  }
  .m-check input[type='checkbox'] {
    width: 14px;
    height: 14px;
    accent-color: var(--accent);
    cursor: pointer;
  }
  .song-manage-list {
    border: 1px solid var(--border-soft);
    border-radius: var(--r-lg);
    overflow: hidden;
    background: var(--panel);
    box-shadow: var(--rim), var(--card-shadow);
  }
  .manage-header,
  .manage-row {
    display: grid;
    grid-template-columns: minmax(0, 2.2fr) minmax(0, 1.2fr) 64px 168px;
    align-items: center;
    gap: 10px;
    padding: 0 14px;
  }
  .song-manage-list.selecting .manage-header,
  .song-manage-list.selecting .manage-row {
    grid-template-columns: 26px minmax(0, 2.2fr) minmax(0, 1.2fr) 64px 168px;
  }
  .manage-header {
    height: 36px;
    font-size: 11px;
    font-weight: 600;
    letter-spacing: 0.05em;
    color: var(--text-faint);
    background: var(--panel-hover);
    border-bottom: 1px solid var(--divider);
  }
  .manage-row {
    height: 54px;
    font-size: 13px;
    border-bottom: 1px solid var(--divider);
    transition: background var(--t-fast) var(--ease);
  }
  .manage-row.is-selectable {
    cursor: pointer;
  }
  .manage-row:last-child {
    border-bottom: none;
  }
  .manage-row:hover {
    background: var(--panel-hover);
  }
  .manage-row.is-current {
    background: var(--accent-soft);
  }
  .manage-row.is-selected,
  .manage-row.is-selected:hover {
    background: var(--accent-soft);
  }
  .manage-row.is-current .m-title {
    color: var(--accent);
    font-weight: 600;
  }
  .m-title {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-weight: 500;
  }
  .m-muted {
    color: var(--text-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .m-actions {
    display: flex;
    gap: 2px;
    justify-content: flex-end;
  }
  .content-empty {
    display: grid;
    place-items: center;
    min-height: 220px;
    color: var(--text-muted);
    font-size: 13px;
    border: 1px dashed var(--border);
    border-radius: var(--r-lg);
    background: color-mix(in srgb, var(--panel) 90%, var(--panel-hover));
  }
  .modal-backdrop {
    position: fixed;
    inset: 0;
    background: rgba(0, 0, 0, 0.48);
    display: grid;
    place-items: center;
    z-index: 60;
    animation: modal-fade var(--t-fast) var(--ease);
  }
  .modal {
    width: min(540px, calc(100vw - 32px));
    max-height: 72vh;
    display: flex;
    flex-direction: column;
    background: var(--panel);
    border: 1px solid var(--border);
    border-radius: var(--r-lg);
    box-shadow: var(--shadow-lg);
    padding: 18px 20px;
    animation: modal-pop var(--t-base) var(--ease);
  }
  .modal-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    margin-bottom: 12px;
  }
  .modal-head h3 {
    margin: 0;
    font-size: 15.5px;
    font-weight: 600;
  }
  .source-tabs {
    display: inline-flex;
    gap: 4px;
    padding: 3px;
    border-radius: var(--r-full);
    background: var(--panel-hover);
    border: 1px solid var(--border-soft);
    width: fit-content;
    margin-bottom: 12px;
  }
  .source-tabs button {
    padding: 5px 14px;
    font-size: 12px;
    font-weight: 500;
    border-radius: var(--r-full);
    border: none;
    background: transparent;
    color: var(--text-muted);
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease);
  }
  .source-tabs button.active {
    background: var(--panel);
    color: var(--text);
    font-weight: 600;
    box-shadow: var(--shadow-sm);
  }
  .src-badge {
    flex: none;
    padding: 1px 7px;
    border-radius: var(--r-full);
    font-size: 10.5px;
    background: var(--panel-hover);
    color: var(--text-muted);
    margin-left: 6px;
  }
  .src-badge.remote {
    background: var(--accent-soft);
    color: var(--accent);
  }
  .modal-list {
    flex: 1;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .pick-row {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 8px 10px;
    border-radius: var(--r-sm);
    font-size: 12.5px;
    cursor: pointer;
    transition: background var(--t-fast) var(--ease);
  }
  .pick-row input[type='checkbox'] {
    accent-color: var(--accent);
    width: 14px;
    height: 14px;
    cursor: pointer;
  }
  .pick-row:hover {
    background: var(--panel-hover);
  }
  .pick-row .m-title {
    flex: 1;
  }
  .modal-foot {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: 10px;
    margin-top: 14px;
    padding-top: 12px;
    border-top: 1px solid var(--divider);
    font-size: 12px;
    color: var(--text-muted);
    font-variant-numeric: tabular-nums;
  }
  .modal-foot span {
    margin-right: auto;
  }
  @media (max-width: 860px) {
    .layout {
      grid-template-columns: 1fr;
    }
  }
</style>
