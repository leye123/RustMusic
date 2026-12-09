<script lang="ts">
  import { onMount } from 'svelte';
  import { ListMusic, Plus, Trash2, Pencil, ArrowUp, ArrowDown, Play, X, Check, ListPlus } from '@lucide/svelte';
  import { manageApi, type Playlist } from '../services/manage';
  import { libraryApi } from '../services/library';
  import { playerApi } from '../services/player';
  import { formatDuration, type Song } from '../types/music';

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

  const selected = $derived(playlists.find((p) => p.id === selectedId));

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
    if (selectedId === id) selectedId = null;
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

  onMount(async () => {
    await loadPlaylists();
    if (selectedId !== null) await loadSongs();
  });
</script>

<div class="playlists-page">
  {#if errorMsg}
    <div class="error">{errorMsg} <button onclick={() => (errorMsg = '')}><X size={13} /></button></div>
  {/if}

  <div class="layout">
    <!-- 歌单侧栏 -->
    <aside class="sidebar">
      <div class="sidebar-head">
        <span><ListMusic size={16} /> 我的歌单</span>
        <button class="icon-btn" onclick={() => (showCreate = !showCreate)} title="新建歌单" aria-label="新建歌单"><Plus size={16} /></button>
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
        <div class="content-head">
          <div class="heading"><h2>{selected.name}</h2><span class="count">{songs.length} 首</span></div>
          <div class="actions">
            <button class="btn" onclick={openAddSongs}><Plus size={14} /> 添加歌曲</button>
            <button class="btn" onclick={queueAll}><ListPlus size={14} /> 加入队列</button>
            <button class="btn primary" onclick={playAll}><Play size={14} fill="currentColor" /> 播放</button>
          </div>
        </div>
        {#if songs.length > 0}
          <div class="song-manage-list">
            <div class="manage-header"><span>歌曲</span><span>艺术家</span><span>时长</span><span>操作</span></div>
            {#each songs as song, i (song.id)}
              <div class="manage-row">
                <span class="m-title">
                  {song.title}
                  {#if song.sourceType === 'remote'}
                    <span class="src-badge remote">{sourceLabel(song)}</span>
                  {/if}
                </span>
                <span class="m-muted">{song.artist || '—'}</span>
                <span class="m-muted">{formatDuration(song.duration)}</span>
                <span class="m-actions">
                  <button class="icon-btn tiny" onclick={() => move(i, -1)} title="上移"><ArrowUp size={13} /></button>
                  <button class="icon-btn tiny" onclick={() => move(i, 1)} title="下移"><ArrowDown size={13} /></button>
                  <button class="icon-btn tiny" onclick={() => playFrom(song.id)} title="从这首开始播放"><Play size={13} /></button>
                  <button class="icon-btn tiny" onclick={() => playerApi.queueAddLocal([song.id])} title="加入播放队列"><ListPlus size={13} /></button>
                  <button class="icon-btn tiny" onclick={() => removeSong(song.id)} title="移除"><X size={13} /></button>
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
</div>

<style>
  .playlists-page { display: flex; flex-direction: column; gap: 12px; max-width: 1100px; margin: 0 auto; height: 100%; }
  .error { display: flex; align-items: center; justify-content: space-between; padding: 8px 12px; border-radius: 8px; background: #fee2e2; color: #991b1b; font-size: 12px; }
  .layout { display: grid; grid-template-columns: 240px 1fr; gap: 16px; min-height: 0; flex: 1; }
  .sidebar { border: 1px solid var(--border); border-radius: 14px; background: var(--panel); padding: 12px; display: flex; flex-direction: column; min-height: 0; }
  .sidebar-head { display: flex; align-items: center; justify-content: space-between; font-weight: 600; font-size: 13px; padding-bottom: 10px; }
  .sidebar-head span { display: flex; align-items: center; gap: 6px; }
  .create-row { display: flex; gap: 6px; margin-bottom: 10px; }
  .create-row input { flex: 1; min-width: 0; padding: 6px 8px; font-size: 12px; border: 1px solid var(--border); border-radius: 6px; background: var(--bg); color: var(--text); }
  .playlist-list { flex: 1; overflow-y: auto; display: flex; flex-direction: column; gap: 2px; }
  .playlist-item { display: flex; align-items: center; gap: 6px; padding: 8px; border-radius: 8px; font-size: 13px; }
  /* 选中歌单做成真按钮：之前是 div[role=button] 里塞 button 和 input，嵌套交互元素不成立，
     重命名时输入框还被包在按钮角色里，键盘用户根本没法正常打字。 */
  .pl-select { display: flex; align-items: center; gap: 6px; flex: 1; min-width: 0; padding: 0; border: none; background: transparent; color: inherit; font: inherit; text-align: left; cursor: pointer; }
  .playlist-item:hover { background: var(--panel-hover); }
  .playlist-item.active { background: var(--accent-soft); color: var(--accent); font-weight: 600; }
  .playlist-item input { min-width: 0; flex: 1; font-size: 12px; padding: 4px; border: 1px solid var(--accent); border-radius: 4px; background: var(--bg); color: var(--text); }
  .pl-name { flex: 1; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .pl-count { font-size: 11px; color: var(--text-muted); }
  .empty-hint { font-size: 12px; color: var(--text-muted); padding: 10px; }
  .content { display: flex; flex-direction: column; gap: 12px; min-height: 0; }
  .content-head { display: flex; align-items: center; justify-content: space-between; }
  .heading { display: flex; align-items: center; gap: 10px; }
  .heading h2 { margin: 0; font-size: 17px; }
  .count { font-size: 12px; color: var(--text-muted); }
  .actions { display: flex; gap: 8px; }
  .song-manage-list { border: 1px solid var(--border); border-radius: 12px; overflow: hidden; background: var(--panel); }
  .manage-header, .manage-row { display: grid; grid-template-columns: 2fr 1.2fr 70px 130px; align-items: center; gap: 10px; padding: 0 14px; }
  .manage-header { height: 36px; font-size: 11px; color: var(--text-muted); background: var(--panel-hover); border-bottom: 1px solid var(--border); }
  .manage-row { height: 42px; font-size: 12px; border-bottom: 1px solid var(--border); }
  .manage-row:last-child { border-bottom: none; }
  .manage-row:hover { background: var(--panel-hover); }
  .m-title { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-weight: 500; }
  .m-muted { color: var(--text-muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .m-actions { display: flex; gap: 2px; justify-content: flex-end; }
  .content-empty { display: grid; place-items: center; min-height: 200px; color: var(--text-muted); font-size: 13px; border: 1px dashed var(--border); border-radius: 12px; }
  .modal-backdrop { position: fixed; inset: 0; background: rgba(0,0,0,0.4); display: grid; place-items: center; z-index: 50; }
  .modal { width: 520px; max-height: 70vh; display: flex; flex-direction: column; background: var(--panel); border: 1px solid var(--border); border-radius: 14px; padding: 18px; }
  .modal-head { display: flex; align-items: center; justify-content: space-between; margin-bottom: 12px; }
  .modal-head h3 { margin: 0; font-size: 16px; }
  .source-tabs { display: flex; gap: 6px; margin-bottom: 10px; }
  .source-tabs button { padding: 5px 12px; font-size: 12px; border-radius: 7px; border: 1px solid var(--border); background: var(--panel); color: var(--text-muted); cursor: pointer; }
  .source-tabs button.active { background: var(--accent-soft); color: var(--accent); border-color: var(--accent); font-weight: 600; }
  .src-badge { flex: none; padding: 1px 6px; border-radius: 999px; font-size: 10px; background: var(--panel-hover); color: var(--text-muted); margin-left: 6px; }
  .src-badge.remote { background: var(--accent-soft); color: var(--accent); }
  .modal-list { flex: 1; overflow-y: auto; display: flex; flex-direction: column; gap: 2px; }
  .pick-row { display: flex; align-items: center; gap: 10px; padding: 7px 8px; border-radius: 6px; font-size: 12px; cursor: pointer; }
  .pick-row:hover { background: var(--panel-hover); }
  .pick-row .m-title { flex: 1; }
  .modal-foot { display: flex; align-items: center; justify-content: flex-end; gap: 10px; margin-top: 14px; font-size: 12px; color: var(--text-muted); }
  .modal-foot span { margin-right: auto; }
</style>
