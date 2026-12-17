<script lang="ts">
  import { onMount, onDestroy } from 'svelte';
  import {
    FolderPlus, RefreshCw, Search, Trash2, Folder, LoaderCircle, X, Music2,
    ListChecks, Play, CheckCheck, ListPlus, Heart, ListMusic as ListMusicIcon,
    Disc3, User, ChevronDown,
  } from '@lucide/svelte';
  import { convertFileSrc } from '@tauri-apps/api/core';
  import { libraryApi } from '../services/library';
  import { mediaApi } from '../services/media';
  import { playerApi } from '../services/player';
  import SongList from '../components/music/SongList.svelte';
  import PlaylistPicker from '../components/music/PlaylistPicker.svelte';
  import { manageApi } from '../services/manage';
  import type {
    AlbumSummary, ArtistSummary, MusicDirectory, ScanProgress, ScanResult, Song
  } from '../types/music';

  let directories = $state<MusicDirectory[]>([]);
  let songs = $state<Song[]>([]);
  let total = $state(0);
  let query = $state('');
  let newPath = $state('');
  let loading = $state(true);
  let scanning = $state(false);
  let scanProgress = $state<ScanProgress | null>(null);
  let scanSummary = $state<ScanResult | null>(null);
  let dirsExpanded = $state<boolean | null>(null);
  let errorMsg = $state('');
  const showDirs = $derived(dirsExpanded ?? (directories.length === 0 || scanning || !!scanSummary));
  let page = $state(0);
  const pageSize = 50;
  let selectMode = $state(false);
  let selectedIds = $state<Set<number>>(new Set());
  /// 批量操作反馈（收藏/加入歌单）
  let notice = $state<{ kind: 'ok' | 'err'; text: string } | null>(null);
  let pickerSongs = $state<Song[] | null>(null);
  /// 待删除的歌曲（null = 没有打开确认框）
  let deleteTargets = $state<Song[] | null>(null);
  let deleting = $state(false);
  let deleteError = $state<string | null>(null);
  let searchTimer: ReturnType<typeof setTimeout> | null = null;
  let loadSeq = 0;
  let albumSeq = 0;

  // ---- 视图切换：歌曲 / 专辑 / 艺术家 ----
  type View = 'songs' | 'albums' | 'artists';
  let view = $state<View>('songs');
  let albums = $state<AlbumSummary[]>([]);
  let artists = $state<ArtistSummary[]>([]);
  let viewQuery = $state('');
  let albumsLoading = $state(false);
  /// 当前列表是不是被"某张专辑/某个艺术家"筛过
  let filter = $state<{ kind: 'album' | 'artist'; label: string; artist?: string } | null>(null);

  const filteredAlbums = $derived.by(() => {
    const q = viewQuery.trim().toLowerCase();
    if (!q) return albums;
    return albums.filter(
      (a) => a.album.toLowerCase().includes(q) || a.artist.toLowerCase().includes(q),
    );
  });
  const filteredArtists = $derived.by(() => {
    const q = viewQuery.trim().toLowerCase();
    if (!q) return artists;
    return artists.filter((a) => a.artist.toLowerCase().includes(q));
  });

  async function loadAlbums() {
    const seq = ++albumSeq;
    albumsLoading = true;
    try {
      const list = await libraryApi.listAlbums();
      if (seq !== albumSeq) return;
      albums = list;
      void hydrateAlbumCovers(seq);
    } catch (e) {
      if (seq === albumSeq) errorMsg = String(e);
    } finally {
      if (seq === albumSeq) albumsLoading = false;
    }
  }

  async function loadArtists() {
    albumsLoading = true;
    try {
      artists = await libraryApi.listArtists();
    } catch (e) {
      errorMsg = String(e);
    } finally {
      albumsLoading = false;
    }
  }

  /// 没有数据库封面的专辑：用该专辑第一首歌现场提取，最多 4 并发并批量刷新视图
  async function hydrateAlbumCovers(seq: number) {
    const targets = albums.filter((a) => !a.coverPath).slice(0, 48);
    if (targets.length === 0) return;
    let cursor = 0;
    const found = new Map<string, string>();
    let flushTimer: ReturnType<typeof setTimeout> | null = null;

    const flush = () => {
      flushTimer = null;
      if (seq !== albumSeq || found.size === 0) return;
      const patch = new Map(found);
      found.clear();
      albums = albums.map((a) => {
        const p = patch.get(`${a.album}::${a.artist}`);
        return p && !a.coverPath ? { ...a, coverPath: p } : a;
      });
    };

    const workers = Array.from({ length: 4 }, async () => {
      while (cursor < targets.length && seq === albumSeq) {
        const item = targets[cursor++];
        try {
          const path = await mediaApi.getCover(item.firstSongId);
          if (path && seq === albumSeq) {
            found.set(`${item.album}::${item.artist}`, path);
            if (!flushTimer) flushTimer = setTimeout(flush, 80);
          }
        } catch {
          /* 没封面就显示占位 */
        }
      }
    });
    await Promise.all(workers);
    if (flushTimer) clearTimeout(flushTimer);
    flush();
  }

  function switchView(next: View) {
    view = next;
    viewQuery = '';
    if (next === 'songs') {
      if (filter) {
        filter = null;
        page = 0;
        loadSongs();
      }
      return;
    }
    if (next === 'albums' && albums.length === 0) void loadAlbums();
    if (next === 'artists' && artists.length === 0) void loadArtists();
  }

  function openAlbum(item: AlbumSummary) {
    filter = { kind: 'album', label: item.album, artist: item.artist };
    view = 'songs';
    page = 0;
    loadSongs();
  }

  function openArtist(item: ArtistSummary) {
    filter = { kind: 'artist', label: item.artist };
    view = 'songs';
    page = 0;
    loadSongs();
  }

  function clearFilter() {
    filter = null;
    page = 0;
    loadSongs();
  }

  async function loadDirectories() {
    try {
      directories = await libraryApi.listDirectories();
    } catch (e) {
      errorMsg = String(e);
    }
  }

  async function loadSongs() {
    const seq = ++loadSeq;
    loading = true;
    try {
      let nextSongs: Song[];
      let nextTotal: number;
      if (filter) {
        // 专辑/艺术家详情：一次取全，不分页（单张专辑通常十几首）
        const list =
          filter.kind === 'album'
            ? await libraryApi.songsInAlbum(filter.label, filter.artist ?? '')
            : await libraryApi.songsByArtist(filter.label);
        nextSongs = list;
        nextTotal = list.length;
      } else {
        const q = query.trim() || null;
        const pageData = await libraryApi.querySongs(q, pageSize, page * pageSize);
        nextSongs = pageData.songs;
        nextTotal = pageData.total;
      }
      if (seq !== loadSeq) return;
      songs = nextSongs;
      total = nextTotal;
      // 翻页/搜索后清空选择，保证「已选 N 首」与批量操作范围一致
      selectedIds = new Set();
      // 后台提取封面缩略图（不阻塞列表）
      void hydrateCovers(songs, seq);
    } catch (e) {
      if (seq === loadSeq) errorMsg = String(e);
    } finally {
      if (seq === loadSeq) loading = false;
    }
  }

  /**
   * 后台补齐当前页的封面（按批次合并更新，避免单页 50 首歌触发 50 次整表克隆）。
   */
  async function hydrateCovers(list: Song[], seq: number) {
    const remoteIds = Array.from(
      new Set(
        list
          .filter((s) => !s.coverPath && s.sourceType === 'remote' && s.remoteId)
          .map((s) => s.remoteId as string),
      ),
    );
    if (remoteIds.length > 0) {
      const map = await mediaApi
        .remoteCoverPaths(remoteIds, true)
        .catch(() => ({}) as Record<string, string>);
      if (seq !== loadSeq) return;
      if (map && Object.keys(map).length > 0) {
        songs = songs.map((s) => {
          const path = s.remoteId ? map[s.remoteId] : undefined;
          return path && !s.coverPath ? { ...s, coverPath: path } : s;
        });
      }
    }

    // 本地歌曲：从音频文件提取内嵌封面，最多 4 个并发 + 80ms 合并刷新
    const targets = list.filter((s) => !s.coverPath && s.sourceType === 'local');
    if (targets.length === 0) return;
    let cursor = 0;
    const found = new Map<number, string>();
    let flushTimer: ReturnType<typeof setTimeout> | null = null;

    const flush = () => {
      flushTimer = null;
      if (seq !== loadSeq || found.size === 0) return;
      const patch = new Map(found);
      found.clear();
      songs = songs.map((s) => {
        const p = patch.get(s.id);
        return p && !s.coverPath ? { ...s, coverPath: p } : s;
      });
    };

    const workers = Array.from({ length: 4 }, async () => {
      while (cursor < targets.length && seq === loadSeq) {
        const song = targets[cursor++];
        try {
          const path = await mediaApi.getCover(song.id);
          if (path && seq === loadSeq) {
            found.set(song.id, path);
            if (!flushTimer) flushTimer = setTimeout(flush, 80);
          }
        } catch {
          /* 无封面：保持占位图标 */
        }
      }
    });
    await Promise.all(workers);
    if (flushTimer) clearTimeout(flushTimer);
    flush();
  }

  /// 当前页选中的歌曲对象（跨页会随分页清空，避免误操作）
  function selectedSongs(): Song[] {
    return songs.filter((s) => selectedIds.has(s.id));
  }

  function openDelete(list: Song[]) {
    if (list.length === 0) return;
    deleteError = null;
    deleteTargets = list;
  }

  /// 从音乐库移除：alsoFiles=true 时连磁盘文件一起删（后端还会校验路径是否在音乐目录内）
  async function confirmDelete(alsoFiles: boolean) {
    const targets = deleteTargets;
    if (!targets || targets.length === 0) return;
    deleting = true;
    deleteError = null;
    try {
      const res = await libraryApi.deleteSongs(
        targets.map((s) => s.id),
        alsoFiles,
      );
      deleteTargets = null;
      selectedIds = new Set();
      albums = [];
      artists = [];
      await loadSongs();
      const parts = [`已移除 ${res.removed} 首`];
      if (alsoFiles) parts.push(`删除文件 ${res.filesDeleted} 个`);
      if (res.failed.length > 0) parts.push(`${res.failed.length} 个文件未删除`);
      notice = { kind: res.failed.length > 0 ? 'err' : 'ok', text: parts.join('，') };
    } catch (e) {
      deleteError = String(e);
    } finally {
      deleting = false;
    }
  }

  async function favoriteSelected() {
    const list = selectedSongs();
    if (list.length === 0) {
      notice = { kind: 'err', text: '请先勾选要收藏的歌曲' };
      return;
    }
    try {
      const res = await manageApi.favoriteSongs(list);
      const skipped = res.skipped > 0 ? `，跳过 ${res.skipped} 首重复` : '';
      notice = {
        kind: 'ok',
        text: `已收藏 ${res.added} 首${skipped}`,
      };
    } catch (e) {
      notice = { kind: 'err', text: `收藏失败：${String(e)}` };
    }
  }

  function addSelectedToPlaylist() {
    const list = selectedSongs();
    if (list.length === 0) {
      notice = { kind: 'err', text: '请先勾选要加入歌单的歌曲' };
      return;
    }
    pickerSongs = list;
  }

  async function addDirectory() {
    const path = newPath.trim();
    if (!path) return;
    try {
      await libraryApi.addDirectory(path);
      newPath = '';
      errorMsg = '';
      await loadDirectories();
    } catch (e) {
      errorMsg = String(e);
    }
  }

  async function removeDirectory(path: string) {
    try {
      await libraryApi.removeDirectory(path);
      await loadDirectories();
    } catch (e) {
      errorMsg = String(e);
    }
  }

  async function startScan() {
    if (scanning) return;
    scanning = true;
    scanSummary = null;
    scanProgress = null;
    errorMsg = '';
    try {
      const result = await libraryApi.scan();
      scanSummary = result;
      await Promise.all([loadSongs(), loadDirectories()]);
    } catch (e) {
      errorMsg = String(e);
    } finally {
      scanning = false;
    }
  }

  async function cancelScan() {
    try {
      await libraryApi.cancelScan();
    } catch (e) {
      errorMsg = String(e);
    }
  }

  function onQueryInput() {
    if (searchTimer) clearTimeout(searchTimer);
    searchTimer = setTimeout(() => {
      page = 0;
      loadSongs();
    }, 250);
  }

  function toggleSelectMode() {
    selectMode = !selectMode;
    selectedIds = new Set();
  }

  function toggleSelect(id: number) {
    const next = new Set(selectedIds);
    if (next.has(id)) next.delete(id); else next.add(id);
    selectedIds = next;
  }

  function selectAllPage() {
    selectedIds = new Set(songs.map((s) => s.id));
  }

  async function queueSelected() {
    const ids = [...selectedIds];
    if (ids.length === 0) return;
    try {
      await playerApi.queueAddLocal(ids);
      errorMsg = '';
    } catch (e) {
      errorMsg = String(e);
    }
  }

  async function playSelected() {
    const ids = [...selectedIds];
    if (ids.length === 0) return;
    try {
      await playerApi.playLocalIds(ids);
    } catch (e) {
      errorMsg = String(e);
    }
  }

  function nextPage() {
    if ((page + 1) * pageSize < total) {
      page += 1;
      loadSongs();
    }
  }

  function prevPage() {
    if (page > 0) {
      page -= 1;
      loadSongs();
    }
  }

  onMount(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    let unlistenChanged: (() => void) | null = null;

    libraryApi
      .onScanProgress((p) => {
        if (!disposed) scanProgress = p;
      })
      .then((un) => {
        if (disposed) un();
        else unlisten = un;
      })
      .catch(() => {});

    // 目录监听触发的自动扫描完成后刷新当前视图
    libraryApi
      .onChange(() => {
        if (disposed) return;
        albums = [];
        artists = [];
        if (view === 'albums') void loadAlbums();
        if (view === 'artists') void loadArtists();
        void loadSongs();
      })
      .then((un) => {
        if (disposed) un();
        else unlistenChanged = un;
      })
      .catch(() => {});

    void Promise.all([loadDirectories(), loadSongs()]);

    return () => {
      disposed = true;
      unlisten?.();
      unlistenChanged?.();
    };
  });

  onDestroy(() => {
    loadSeq += 1;
    albumSeq += 1;
    if (searchTimer) clearTimeout(searchTimer);
  });
</script>

<svelte:window onkeydown={(e) => { if (e.key === 'Escape' && deleteTargets && !deleting) deleteTargets = null; }} />

<div class="page local-music">
  <!-- 顶部集成命令栏：视图切换 + 曲库统计 + 目录管理开关 + 快速扫描 -->
  <div class="lib-bar">
    <div class="seg-tabs" role="tablist" aria-label="本地音乐视图">
      <button role="tab" aria-selected={view === 'songs'} class:active={view === 'songs'} onclick={() => switchView('songs')}>歌曲</button>
      <button role="tab" aria-selected={view === 'albums'} class:active={view === 'albums'} onclick={() => switchView('albums')}>专辑</button>
      <button role="tab" aria-selected={view === 'artists'} class:active={view === 'artists'} onclick={() => switchView('artists')}>艺术家</button>
    </div>

    <span class="chip t-num">共 {total} 首</span>

    <div class="lib-bar-right">
      <button
        class="btn"
        class:active={showDirs}
        onclick={() => (dirsExpanded = !showDirs)}
        aria-expanded={showDirs}
      >
        <Folder size={14} />
        音乐目录 ({directories.length})
        <ChevronDown size={14} class={showDirs ? 'dir-chev open' : 'dir-chev'} />
      </button>
      <button class="btn primary" onclick={startScan} disabled={scanning}>
        {#if scanning}<LoaderCircle size={14} class="spin" />{:else}<RefreshCw size={14} />{/if}
        {scanning ? '扫描中' : '扫描音乐'}
      </button>
      {#if scanning}
        <button class="btn" onclick={cancelScan}><X size={14} /> 取消</button>
      {/if}
    </div>
  </div>

  {#if errorMsg}
    <div class="error-banner">
      <span>{errorMsg}</span>
      <button class="icon-btn" onclick={() => (errorMsg = '')} title="关闭"><X size={15} /></button>
    </div>
  {/if}

  {#if notice}
    <div class="notice-banner" class:err={notice.kind === 'err'}>
      <span>{notice.text}</span>
      <button class="icon-btn" onclick={() => (notice = null)} title="关闭"><X size={15} /></button>
    </div>
  {/if}

  <!-- 可折叠目录管理抽屉：无目录或扫描中自动展开，平时收起让音乐库首屏直达 -->
  {#if showDirs}
    <section class="card dir-card">
      <div class="card-title">
        <span class="title-ico"><Folder size={15} /></span>
        <span>音乐目录管理</span>
        <span class="count-badge">{directories.length}</span>
      </div>

      <div class="add-row">
        <input
          class="field"
          type="text"
          placeholder="输入音乐文件夹路径，例如 D:\Music"
          bind:value={newPath}
          onkeydown={(e) => e.key === 'Enter' && addDirectory()}
        />
        <button class="btn" onclick={addDirectory} disabled={!newPath.trim()}>
          <FolderPlus size={15} /> 添加目录
        </button>
      </div>

      {#if directories.length === 0}
        <p class="hint">尚未添加音乐目录。添加后将自动扫描其中的音频文件（MP3/FLAC/WAV/AAC/M4A/OGG/OPUS/APE）。</p>
      {:else}
        <div class="dir-list">
          {#each directories as dir (dir.id)}
            <div class="dir-item">
              <Folder size={14} class="muted" />
              <span class="dir-path">{dir.path}</span>
              <button class="icon-btn tiny" onclick={() => removeDirectory(dir.path)} title="移除目录">
                <Trash2 size={14} />
              </button>
            </div>
          {/each}
        </div>
      {/if}

      {#if scanProgress && (scanning || scanProgress.finished)}
        <div class="scan-progress">
          <div class="progress-bar">
            <div class="progress-fill" style={`width:${scanProgress.found > 0 ? 100 : 0}%`}></div>
          </div>
          <div class="progress-text">
            已扫描 {scanProgress.scanned} · 新增 {scanProgress.added} · 更新 {scanProgress.updated}
            · 跳过 {scanProgress.skipped}{#if scanProgress.currentPath && scanning} · {scanProgress.currentPath}{/if}
          </div>
        </div>
      {/if}

      {#if scanSummary}
        <div class="scan-summary">
          扫描完成：新增 {scanSummary.added} · 更新 {scanSummary.updated} · 删除 {scanSummary.removed}
          · 跳过 {scanSummary.skipped} · 错误 {scanSummary.errors}{#if scanSummary.cancelled} · 已取消{/if}
        </div>
      {/if}
    </section>
  {/if}

  {#if view === 'songs'}
  <!-- 歌曲列表 -->
  <section class="songs-section">
    <div class="list-toolbar">
      <div class="list-title">
        {#if filter?.kind === 'album'}<Disc3 size={17} />{:else if filter?.kind === 'artist'}<User size={17} />{:else}<Music2 size={17} />{/if}
        <span>{filter ? filter.label : '全部歌曲'}</span>
        <span class="count-badge">{total}</span>
      </div>
      {#if filter}
        <button class="btn" onclick={clearFilter}><X size={14} /> 返回全部歌曲</button>
      {/if}
      {#if selectMode}
        <div class="select-actions">
          <span class="muted">已选 {selectedIds.size} 首</span>
          <button class="btn" onclick={selectAllPage}><CheckCheck size={14} /> 全选本页</button>
          <button class="btn" onclick={() => (selectedIds = new Set())}>清空</button>
          <button class="btn" onclick={favoriteSelected} disabled={selectedIds.size === 0}>
            <Heart size={14} /> 收藏
          </button>
          <button class="btn" onclick={addSelectedToPlaylist} disabled={selectedIds.size === 0}>
            <ListMusicIcon size={14} /> 加入歌单
          </button>
          <button class="btn" onclick={queueSelected} disabled={selectedIds.size === 0}>
            <ListPlus size={14} /> 加入队列
          </button>
          <button class="btn" onclick={() => openDelete(selectedSongs())} disabled={selectedIds.size === 0}>
            <Trash2 size={14} /> 从音乐库移除
          </button>
          <button class="btn primary" onclick={playSelected} disabled={selectedIds.size === 0}>
            <Play size={14} fill="currentColor" /> 播放选中
          </button>
        </div>
      {/if}
      <button class="btn" class:active={selectMode} onclick={toggleSelectMode}>
        <ListChecks size={14} /> {selectMode ? '退出多选' : '批量选择'}
      </button>
      {#if !filter}
      <div class="search-box search-box-field">
        <Search size={15} />
        <input
          type="text"
          placeholder="搜索歌曲、艺术家、专辑"
          bind:value={query}
          oninput={onQueryInput}
        />
        {#if query}
          <button class="icon-btn tiny" onclick={() => { query = ''; page = 0; loadSongs(); }} title="清除" aria-label="清除搜索">
            <X size={13} />
          </button>
        {/if}
      </div>
      {/if}
    </div>

    <SongList
      {songs}
      {loading}
      selectable={selectMode}
      selected={selectedIds}
      onselect={(song) => toggleSelect(song.id)}
      emptyText={query ? '没有匹配的歌曲' : '还没有歌曲，请先添加目录并扫描'}
      onplay={(song) => playerApi.playSong(song.id).catch((e) => (errorMsg = String(e)))}
      onqueue={(song) => playerApi.queueAddLocal([song.id]).catch((e) => (errorMsg = String(e)))}
      onremove={(song) => openDelete([song])}
    />

    {#if !filter && total > pageSize}
      <div class="pagination">
        <button class="btn" onclick={prevPage} disabled={page === 0}>上一页</button>
        <span>第 {page + 1} / {Math.ceil(total / pageSize)} 页</span>
        <button class="btn" onclick={nextPage} disabled={(page + 1) * pageSize >= total}>下一页</button>
      </div>
    {/if}
  </section>

  {:else if view === 'albums'}
  <section class="songs-section">
    <div class="list-toolbar">
      <div class="list-title">
        <Disc3 size={17} />
        <span>专辑</span>
        <span class="count-badge">{filteredAlbums.length}</span>
      </div>
      <div class="search-box search-box-field">
        <Search size={15} />
        <input type="text" placeholder="搜索专辑或艺术家" bind:value={viewQuery} />
      </div>
    </div>
    {#if albumsLoading}
      <p class="muted">加载中…</p>
    {:else if filteredAlbums.length === 0}
      <div class="empty-hint">还没有带专辑信息的本地歌曲。补齐标签后重新扫描即可。</div>
    {:else}
      <div class="album-grid">
        {#each filteredAlbums as item (item.album + '::' + item.artist)}
          <button class="album-card" onclick={() => openAlbum(item)} title={item.album + ' · ' + item.artist}>
            <div class="album-cover">
              {#if item.coverPath}
                <img src={convertFileSrc(item.coverPath)} alt="" loading="lazy" />
              {:else}
                <Disc3 size={24} strokeWidth={1.4} />
              {/if}
            </div>
            <div class="album-name">{item.album}</div>
            <div class="album-meta">{item.artist || '未知艺术家'} · {item.songCount} 首</div>
          </button>
        {/each}
      </div>
    {/if}
  </section>

  {:else}
  <section class="songs-section">
    <div class="list-toolbar">
      <div class="list-title">
        <User size={17} />
        <span>艺术家</span>
        <span class="count-badge">{filteredArtists.length}</span>
      </div>
      <div class="search-box search-box-field">
        <Search size={15} />
        <input type="text" placeholder="搜索艺术家" bind:value={viewQuery} />
      </div>
    </div>
    {#if albumsLoading}
      <p class="muted">加载中…</p>
    {:else if filteredArtists.length === 0}
      <div class="empty-hint">还没有带艺术家信息的本地歌曲。</div>
    {:else}
      <div class="artist-list">
        {#each filteredArtists as item (item.artist)}
          <button class="artist-row" onclick={() => openArtist(item)}>
            <span class="artist-avatar">{item.artist.slice(0, 1).toUpperCase()}</span>
            <span class="artist-name">{item.artist}</span>
            <span class="artist-meta">{item.songCount} 首 · {item.albumCount} 张专辑</span>
          </button>
        {/each}
      </div>
    {/if}
  </section>
  {/if}
</div>

{#if deleteTargets}
  <div
    class="modal-backdrop"
    onclick={(e) => { if (e.target === e.currentTarget && !deleting) deleteTargets = null; }}
    role="presentation"
  >
    <div class="modal" role="dialog" aria-modal="true" aria-label="从音乐库移除歌曲">
      <h3>从音乐库移除 {deleteTargets.length} 首歌？</h3>
      <p class="muted">
        「仅移除记录」只清掉音乐库里的条目，磁盘文件原样保留；
        「同时删除文件」会把源文件一并删除（不进回收站，不可恢复）。
      </p>
      {#if deleteTargets.length === 1}
        <p class="muted target">{deleteTargets[0].title} · {deleteTargets[0].artist || '未知艺术家'}</p>
      {/if}
      {#if deleteError}
        <p class="err">{deleteError}</p>
      {/if}
      <div class="modal-actions">
        <button class="btn" onclick={() => (deleteTargets = null)} disabled={deleting}>取消</button>
        <button class="btn" onclick={() => confirmDelete(false)} disabled={deleting}>仅移除记录</button>
        <button class="btn danger" onclick={() => confirmDelete(true)} disabled={deleting}>同时删除文件</button>
      </div>
    </div>
  </div>
{/if}

{#if pickerSongs}
  <PlaylistPicker
    songs={pickerSongs}
    onclose={() => (pickerSongs = null)}
    ondone={(text, ok) => (notice = { kind: ok ? 'ok' : 'err', text })}
  />
{/if}

<style>
  .local-music {
    gap: 18px;
  }
  .lib-bar {
    display: flex;
    align-items: center;
    gap: 12px;
    flex-wrap: wrap;
  }
  .lib-bar-right {
    margin-left: auto;
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }
  .lib-bar :global(.dir-chev) {
    transition: transform var(--t-fast) var(--ease);
  }
  .lib-bar :global(.dir-chev.open) {
    transform: rotate(180deg);
  }
  .title-ico {
    display: grid;
    place-items: center;
    width: 28px;
    height: 28px;
    border-radius: var(--r-sm);
    background: var(--accent-soft);
    color: var(--accent);
  }
  .dir-card {
    animation: page-in var(--t-base) var(--ease);
  }

  /* 删除确认弹窗 */
  .modal-backdrop {
    position: fixed;
    inset: 0;
    z-index: 60;
    display: grid;
    place-items: center;
    background: rgba(0, 0, 0, 0.48);
    animation: modal-fade var(--t-fast) var(--ease);
  }
  .modal {
    width: min(440px, calc(100vw - 36px));
    padding: 20px 22px;
    background: var(--panel);
    border: 1px solid var(--border);
    border-radius: var(--r-lg);
    box-shadow: var(--shadow-lg);
    animation: modal-pop var(--t-base) var(--ease);
  }
  .modal h3 {
    margin: 0 0 10px;
    font-size: 15px;
    font-weight: 600;
    color: var(--text);
  }
  .modal .muted {
    margin: 0 0 10px;
    font-size: 12.5px;
    line-height: 1.6;
    color: var(--text-muted);
  }
  .modal .muted.target {
    color: var(--text);
    font-weight: 600;
  }
  .modal .err {
    margin: 0 0 10px;
    padding: 8px 10px;
    border-radius: var(--r-sm);
    background: var(--danger-soft);
    border: 1px solid var(--danger-border);
    font-size: 12px;
    color: var(--danger-text);
  }
  .modal-actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    flex-wrap: wrap;
    margin-top: 16px;
  }

  /* 专辑网格 */
  .album-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(154px, 1fr));
    gap: 18px;
    padding: 4px 0 8px;
  }
  .album-card {
    display: flex;
    flex-direction: column;
    gap: 7px;
    padding: 0;
    border: none;
    background: transparent;
    text-align: left;
    cursor: pointer;
    min-width: 0;
  }
  .album-cover {
    aspect-ratio: 1 / 1;
    width: 100%;
    border-radius: var(--r-lg);
    overflow: hidden;
    display: grid;
    place-items: center;
    background: var(--panel-hover);
    border: 1px solid var(--border-soft);
    color: var(--text-muted);
    transition: transform var(--t-base) var(--ease), box-shadow var(--t-base) var(--ease);
  }
  .album-card:hover .album-cover {
    transform: translateY(-2px);
    box-shadow: var(--card-shadow-hover);
  }
  .album-cover img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    display: block;
    transition: transform 280ms var(--ease);
  }
  .album-card:hover .album-cover img {
    transform: scale(1.04);
  }
  .album-name {
    font-size: 13px;
    font-weight: 600;
    color: var(--text);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .album-meta {
    font-size: 11.5px;
    color: var(--text-muted);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  /* 艺术家卡片矩阵 */
  .artist-list {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(250px, 1fr));
    gap: 10px;
  }
  .artist-row {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 12px 14px;
    border-radius: var(--r-md);
    border: 1px solid var(--border-soft);
    background: var(--panel);
    box-shadow: var(--rim), var(--card-shadow);
    text-align: left;
    cursor: pointer;
    color: var(--text);
    transition: background var(--t-fast) var(--ease), border-color var(--t-fast) var(--ease),
      transform var(--t-fast) var(--ease);
  }
  .artist-row:hover {
    background: var(--panel-hover);
    border-color: var(--border);
    transform: translateY(-1px);
  }
  .artist-avatar {
    width: 40px;
    height: 40px;
    border-radius: 50%;
    display: grid;
    place-items: center;
    background: linear-gradient(135deg, var(--accent-soft-2), var(--teal-soft));
    color: var(--accent);
    font-size: 15px;
    font-weight: 700;
    flex-shrink: 0;
  }
  .artist-name {
    flex: 1;
    font-size: 13.5px;
    font-weight: 500;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .artist-meta {
    font-size: 12px;
    color: var(--text-muted);
    font-variant-numeric: tabular-nums;
  }
  .empty-hint {
    padding: 36px 16px;
    border-radius: var(--r-lg);
    border: 1px dashed var(--border);
    color: var(--text-muted);
    font-size: 12.5px;
    text-align: center;
  }
  .notice-banner {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 9px 14px;
    border-radius: var(--r-md);
    border: 1px solid var(--accent-border);
    font-size: 12.5px;
    background: var(--accent-soft);
    color: var(--accent);
  }
  .notice-banner.err {
    border-color: var(--danger-border);
    background: var(--danger-soft);
    color: var(--danger-text);
  }
  .card-title,
  .list-title {
    display: flex;
    align-items: center;
    gap: 8px;
    font-weight: 600;
    font-size: 14px;
  }
  .count-badge {
    background: var(--panel-hover);
    color: var(--text-muted);
    border-radius: var(--r-full);
    padding: 1px 8px;
    font-size: 11px;
    font-weight: 500;
    font-variant-numeric: tabular-nums;
  }
  .add-row {
    display: flex;
    gap: 8px;
    margin: 14px 0;
    flex-wrap: wrap;
    align-items: center;
  }
  .add-row .field {
    flex: 1;
    min-width: 220px;
    height: 34px;
  }
  .select-actions {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 12px;
    flex-wrap: wrap;
  }
  .select-actions .muted {
    color: var(--text-muted);
    font-variant-numeric: tabular-nums;
  }
  .hint {
    font-size: 12px;
    color: var(--text-muted);
    margin: 8px 0 0;
    line-height: 1.6;
  }
  .dir-list {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .dir-item {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 6px 10px;
    border-radius: var(--r-sm);
    font-size: 13px;
    transition: background var(--t-fast) var(--ease);
  }
  .dir-item:hover {
    background: var(--panel-hover);
  }
  .dir-path {
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  :global(.muted) {
    color: var(--text-muted);
  }
  .scan-progress {
    margin-top: 12px;
  }
  .progress-bar {
    height: 5px;
    border-radius: var(--r-full);
    background: var(--border);
    overflow: hidden;
  }
  .progress-fill {
    height: 100%;
    background: var(--accent);
    transition: width 200ms var(--ease);
  }
  .progress-text {
    margin-top: 6px;
    font-size: 11.5px;
    color: var(--text-muted);
    font-variant-numeric: tabular-nums;
  }
  .scan-summary {
    margin-top: 10px;
    padding: 9px 12px;
    border-radius: var(--r-sm);
    background: var(--panel-hover);
    font-size: 12px;
    color: var(--text-muted);
    font-variant-numeric: tabular-nums;
  }
  .songs-section {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .list-toolbar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-wrap: wrap;
  }
  .search-box {
    min-width: 220px;
    max-width: 280px;
  }
  .pagination {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 14px;
    padding-top: 4px;
    font-size: 12.5px;
    color: var(--text-muted);
    font-variant-numeric: tabular-nums;
  }
  :global(.spin) {
    animation: rm-spin 0.9s linear infinite;
  }
</style>
