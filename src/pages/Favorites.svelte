<script lang="ts">
  import { onMount } from 'svelte';
  import {
    Heart, HeartOff, Play, Shuffle, RefreshCw, Loader2, Cloud, ListMusic, Search, X, Info,
    ChevronRight, ListPlus, ListChecks, CheckCheck,
  } from '@lucide/svelte';
  import SongList from '../components/music/SongList.svelte';
  import PlaylistPicker from '../components/music/PlaylistPicker.svelte';
  import { manageApi } from '../services/manage';
  import { playerApi } from '../services/player';
  import { mediaApi } from '../services/media';
  import {
    providerApi,
    type RemoteTrack,
    type RemotePlaylist,
    type AuthorizationStatus,
  } from '../services/provider';
  import type { Song } from '../types/music';

  interface Props {
    onnavigate?: (id: string) => void;
  }
  let { onnavigate }: Props = $props();

  /// 收藏类型只有两种：本地 / 云平台；云平台下支持酷狗音乐与网易云音乐切换。
  type Tab = 'local' | 'cloud';
  type CloudProviderId = 'kugou' | 'netease';
  let tab = $state<Tab>('local');
  let cloudProvider = $state<CloudProviderId>('kugou');
  const cloudProviderLabel = $derived(cloudProvider === 'netease' ? '网易云音乐' : '酷狗音乐');

  let localSongs = $state<Song[]>([]);
  let cloudSongs = $state<Song[]>([]);
  let loadingLocal = $state(true);
  let loadingCloud = $state(false);
  let query = $state('');
  let notice = $state<{ kind: 'ok' | 'err'; text: string } | null>(null);
  let pickerSongs = $state<Song[] | null>(null);

  // ---- 本地收藏多选 ----
  let localSelectMode = $state(false);
  let localSelectedIds = $state<Set<number>>(new Set());

  // ---- 云平台状态 ----
  let status = $state<AuthorizationStatus>('disconnected');
  let lastSyncAt = $state<number | null>(null);
  let syncing = $state(false);

  type CloudFeeFilter = 'all' | 'free' | 'vip' | 'paid';
  let cloudFeeFilter = $state<CloudFeeFilter>('all');

  /// 云端歌单分组：每个歌单独立维护加载与多选状态，歌曲按歌单归属展示
  interface CloudGroup {
    remoteId: string;
    name: string;
    trackCount: number;
    open: boolean;
    loading: boolean;
    loaded: boolean;
    tracks: Song[];
    selectMode: boolean;
    selectedIds: Set<number>;
  }
  let groups = $state<CloudGroup[]>([]);
  let favOpen = $state(true);
  let favSelectMode = $state(false);
  let favSelectedIds = $state<Set<number>>(new Set());

  /// 正在取消的歌曲，防止快速重复点击
  const removing = new Set<number>();
  /// 列表重载序号：只接受最后一次查询结果，避免旧响应覆盖新状态
  let localSeq = 0;

  const filteredLocal = $derived.by(() => {
    const q = query.trim().toLowerCase();
    if (!q) return localSongs;
    return localSongs.filter((s) =>
      `${s.title} ${s.artist} ${s.album}`.toLowerCase().includes(q),
    );
  });

  const selectedLocalSongs = $derived(
    filteredLocal.filter((s) => localSelectedIds.has(s.id)),
  );

  function filterCloud(list: Song[]): Song[] {
    if (cloudFeeFilter === 'all') return list;
    return list.filter((s) => s.feeType === cloudFeeFilter);
  }

  const filteredCloudFav = $derived(filterCloud(cloudSongs));
  const selectedCloudFavSongs = $derived(
    filteredCloudFav.filter((s) => favSelectedIds.has(s.id)),
  );
  const needsFeeResync = $derived(
    status === 'connected' && cloudSongs.length > 0 && cloudSongs.every((s) => !s.feeType),
  );

  function notify(kind: 'ok' | 'err', text: string) {
    notice = { kind, text };
  }

  // ---- 数据加载 ----

  async function loadLocal() {
    loadingLocal = true;
    const seq = ++localSeq;
    try {
      const list = await manageApi.getFavorites('local');
      if (seq === localSeq) localSongs = list;
    } catch (e) {
      notify('err', `读取本地收藏失败：${String(e)}`);
    } finally {
      if (seq === localSeq) loadingLocal = false;
    }
  }

  /// 只刷新账号状态与最近同步时间（开销小）
  async function refreshCloudMeta(pid: CloudProviderId = cloudProvider) {
    const nextStatus = await providerApi
      .getStatus(pid)
      .catch(() => 'disconnected' as AuthorizationStatus);
    const history = await providerApi.syncHistory(pid).catch(() => []);
    if (pid !== cloudProvider) return;
    status = nextStatus;
    lastSyncAt = history.find((h) => h.finishedAt)?.finishedAt ?? null;
    if (status !== 'connected') {
      cloudSongs = [];
      groups = [];
    }
  }

  async function loadCloud(pid: CloudProviderId = cloudProvider) {
    loadingCloud = true;
    try {
      await refreshCloudMeta(pid);
      if (pid !== cloudProvider || status !== 'connected') return;

      const [tracks, playlists] = await Promise.all([
        providerApi.remoteFavorites(pid).catch(() => [] as RemoteTrack[]),
        providerApi.remotePlaylists(pid).catch(() => [] as RemotePlaylist[]),
      ]);
      if (pid !== cloudProvider) return;
      cloudSongs = dedupe(tracks.map(mapRemote));
      groups = playlists.map(toGroup);
      await hydrateCloudCovers();
    } catch (e) {
      notify('err', `读取云平台收藏失败：${String(e)}`);
    } finally {
      if (pid === cloudProvider) loadingCloud = false;
    }
  }

  function switchCloudProvider(pid: CloudProviderId) {
    if (pid === cloudProvider) return;
    cloudProvider = pid;
    cloudSongs = [];
    groups = [];
    favSelectMode = false;
    favSelectedIds = new Set();
    void loadCloud(pid);
  }

  /// 一个云端歌单 = 一个分组；用 remote_id 做 key，同名歌单不会被合并
  function toGroup(p: RemotePlaylist): CloudGroup {
    return {
      remoteId: p.remoteId,
      name: p.name,
      trackCount: p.trackCount,
      open: false,
      loading: false,
      loaded: false,
      tracks: [],
      selectMode: false,
      selectedIds: new Set(),
    };
  }

  /// 展开时才拉歌曲：按歌单自身的 remote_id 取映射，不会混入其他歌单
  async function loadGroup(g: CloudGroup) {
    if (g.loaded || g.loading) return;
    const pid = cloudProvider;
    g.loading = true;
    try {
      const tracks = await providerApi.remotePlaylistTracks(pid, g.remoteId);
      g.tracks = dedupe(tracks.map(mapRemote));
      await hydrateCovers(g.tracks, (next) => (g.tracks = next));
      g.loaded = true;
    } catch (e) {
      notify('err', `读取歌单「${g.name}」失败：${String(e)}`);
    } finally {
      g.loading = false;
    }
  }

  async function toggleGroup(g: CloudGroup) {
    g.open = !g.open;
    if (g.open) await loadGroup(g);
  }

  /// 映射云端歌曲：id 使用与后端播放一致的负数，避免与本地 id 冲突
  function mapRemote(t: RemoteTrack): Song {
    return {
      id: -1_000_000 - t.id,
      title: t.title,
      artist: t.artist,
      album: t.album,
      duration: t.duration,
      coverPath: null,
      coverUrl: t.coverUrl,
      sourceType: 'remote',
      providerId: t.providerId,
      remoteId: t.remoteId,
      feeType: t.feeType ?? null,
      localPath: null,
      fileMtime: null,
      fileSize: null,
      createdAt: t.addedAt ?? t.syncedAt,
    };
  }

  /// 同一首歌可能以不同 hash 出现，按标题+歌手+时长合并（只在同一歌单内去重）
  function dedupe(list: Song[]): Song[] {
    const norm = (raw: string) => raw.toLowerCase().replace(/[\s()（）[\]]/g, '');
    const out: Song[] = [];
    const index = new Map<string, number[]>();
    for (const song of list) {
      const key = `${norm(song.title)}|${norm(song.artist ?? '')}`;
      const bucket = index.get(key) ?? [];
      const hit = bucket.find((i) => Math.abs(out[i].duration - song.duration) <= 3);
      if (hit !== undefined) {
        if (!out[hit].album && song.album) out[hit] = song;
        continue;
      }
      bucket.push(out.length);
      index.set(key, bucket);
      out.push(song);
    }
    return out;
  }

  async function hydrateCloudCovers() {
    await hydrateCovers(cloudSongs, (next) => (cloudSongs = next));
  }

  async function hydrateCovers(list: Song[], apply: (next: Song[]) => void) {
    const ids = list.map((s) => s.remoteId).filter((id): id is string => !!id);
    if (ids.length === 0) return;
    const map = await mediaApi
      .remoteCoverPaths(ids, false, cloudProvider)
      .catch(() => ({}) as Record<string, string>);
    if (Object.keys(map).length === 0) return;
    apply(
      list.map((s) => {
        const path = s.remoteId ? map[s.remoteId] : undefined;
        return path && !s.coverPath ? { ...s, coverPath: path } : s;
      }),
    );
  }

  // ---- 本地收藏操作 ----

  async function removeLocalFavorite(song: Song) {
    if (song.sourceType !== 'local') {
      notify('err', '云端收藏请到酷狗客户端取消');
      return;
    }
    if (removing.has(song.id)) return;
    removing.add(song.id);

    const snapshot = localSongs;
    localSongs = localSongs.filter((s) => s.id !== song.id); // 立即移除
    try {
      const removed = await manageApi.removeFavorite(song.id);
      // 1 行=成功删除；0 行=本来就没有（幂等），两种都应与数据库保持一致
      notify('ok', removed > 0 ? `已从本地收藏移除：${song.title}` : `该歌曲已不在收藏中`);
      await loadLocal();
    } catch (e) {
      localSongs = snapshot; // 失败回滚，不做假成功
      notify('err', `取消收藏失败：${String(e)}`);
    } finally {
      removing.delete(song.id);
    }
  }

  async function playLocal(shuffle = false) {
    let list = filteredLocal;
    if (shuffle) list = [...list].sort(() => Math.random() - 0.5);
    if (list.length === 0) {
      notify('err', '本地收藏为空');
      return;
    }
    try {
      await playerApi.playLocalIds(list.map((s) => s.id));
    } catch (e) {
      notify('err', `播放失败：${String(e)}`);
    }
  }

  function addLocalToPlaylist() {
    if (filteredLocal.length === 0) {
      notify('err', '本地收藏为空');
      return;
    }
    pickerSongs = filteredLocal;
  }

  function toggleLocalSelectMode() {
    localSelectMode = !localSelectMode;
    localSelectedIds = new Set();
  }

  function toggleLocalSong(song: Song) {
    const next = new Set(localSelectedIds);
    if (next.has(song.id)) next.delete(song.id);
    else next.add(song.id);
    localSelectedIds = next;
  }

  function selectAllLocal() {
    if (selectedLocalSongs.length === filteredLocal.length && filteredLocal.length > 0) {
      localSelectedIds = new Set();
    } else {
      localSelectedIds = new Set(filteredLocal.map((s) => s.id));
    }
  }

  function invertLocal() {
    const next = new Set<number>();
    for (const s of filteredLocal) {
      if (!localSelectedIds.has(s.id)) next.add(s.id);
    }
    localSelectedIds = next;
  }

  async function playSelectedLocal() {
    const list = selectedLocalSongs;
    if (list.length === 0) return;
    try {
      await playerApi.playLocalIds(list.map((s) => s.id));
      notify('ok', `已开始播放选中的 ${list.length} 首歌曲`);
    } catch (e) {
      notify('err', `播放失败：${String(e)}`);
    }
  }

  async function queueSelectedLocal() {
    const list = selectedLocalSongs;
    if (list.length === 0) return;
    try {
      await playerApi.queueAddLocal(list.map((s) => s.id));
      notify('ok', `已将选中的 ${list.length} 首加入播放队列`);
    } catch (e) {
      notify('err', `加入队列失败：${String(e)}`);
    }
  }

  function pickSelectedLocal() {
    const list = selectedLocalSongs;
    if (list.length === 0) return;
    pickerSongs = list;
  }

  async function unfavoriteSelectedLocal() {
    const list = selectedLocalSongs;
    if (list.length === 0) return;
    let removed = 0;
    try {
      for (const s of list) {
        removed += await manageApi.removeFavorite(s.id);
      }
      localSelectedIds = new Set();
      await loadLocal();
      if (localSongs.length === 0) localSelectMode = false;
      notify('ok', `已取消收藏 ${removed} 首歌曲`);
    } catch (e) {
      notify('err', `批量取消收藏失败：${String(e)}`);
    }
  }

  // ---- 云平台「我喜欢」& 云歌单多选 ----

  function toggleFavSelectMode() {
    favSelectMode = !favSelectMode;
    favSelectedIds = new Set();
    if (favSelectMode) favOpen = true;
  }

  function toggleFavSong(song: Song) {
    const next = new Set(favSelectedIds);
    if (next.has(song.id)) next.delete(song.id);
    else next.add(song.id);
    favSelectedIds = next;
  }

  function selectAllFav() {
    if (selectedCloudFavSongs.length === filteredCloudFav.length && filteredCloudFav.length > 0) {
      favSelectedIds = new Set();
    } else {
      favSelectedIds = new Set(filteredCloudFav.map((s) => s.id));
    }
  }

  function invertFav() {
    const next = new Set<number>();
    for (const s of filteredCloudFav) {
      if (!favSelectedIds.has(s.id)) next.add(s.id);
    }
    favSelectedIds = next;
  }

  function visibleGroupTracks(g: CloudGroup): Song[] {
    return filterCloud(g.tracks);
  }

  function selectedGroupTracks(g: CloudGroup): Song[] {
    return visibleGroupTracks(g).filter((s) => g.selectedIds.has(s.id));
  }

  async function toggleGroupSelectMode(g: CloudGroup) {
    if (g.selectMode) {
      g.selectMode = false;
      g.selectedIds = new Set();
      return;
    }
    g.selectMode = true;
    g.selectedIds = new Set();
    g.open = true;
    if (!g.loaded) await loadGroup(g);
  }

  function toggleGroupSong(g: CloudGroup, song: Song) {
    const next = new Set(g.selectedIds);
    if (next.has(song.id)) next.delete(song.id);
    else next.add(song.id);
    g.selectedIds = next;
  }

  function selectAllGroup(g: CloudGroup) {
    const visible = visibleGroupTracks(g);
    const sel = selectedGroupTracks(g);
    if (visible.length > 0 && sel.length === visible.length) {
      g.selectedIds = new Set();
    } else {
      g.selectedIds = new Set(visible.map((s) => s.id));
    }
  }

  function invertGroup(g: CloudGroup) {
    const next = new Set<number>();
    for (const s of visibleGroupTracks(g)) {
      if (!g.selectedIds.has(s.id)) next.add(s.id);
    }
    g.selectedIds = next;
  }

  // ---- 云平台操作 ----

  async function syncCloud() {
    syncing = true;
    const pid = cloudProvider;
    try {
      const rep = pid === 'netease' ? await providerApi.syncNetease() : await providerApi.syncKugou();
      await loadCloud(pid);
      notify(
        'ok',
        `同步完成：${groups.length} 个云歌单 + ${cloudSongs.length} 首「我喜欢」（新增 ${rep.added} · 更新 ${rep.updated}）`,
      );
    } catch (e) {
      notify('err', `同步失败：${String(e)}`);
    } finally {
      syncing = false;
    }
  }

  /// 歌单操作不要求先展开：需要曲目时按需拉取，拉不到就不做假动作
  async function ensureTracks(g: CloudGroup): Promise<Song[] | null> {
    if (!g.loaded) await loadGroup(g);
    if (!g.loaded) return null;
    const list = filterCloud(g.tracks);
    if (list.length === 0) {
      notify(
        'err',
        cloudFeeFilter === 'all'
          ? `歌单「${g.name}」没有可用的歌曲`
          : `当前筛选条件下，歌单「${g.name}」没有匹配歌曲`,
      );
      return null;
    }
    return list;
  }

  async function playCloudGroup(g: CloudGroup) {
    const tracks = await ensureTracks(g);
    if (tracks) await playGroup(tracks, g.name);
  }

  async function queueCloudGroup(g: CloudGroup) {
    const tracks = await ensureTracks(g);
    if (tracks) await queueGroup(tracks, g.name);
  }

  async function pickCloudGroup(g: CloudGroup) {
    const tracks = await ensureTracks(g);
    if (tracks) pickGroup(tracks, g.name);
  }

  /// 播放一组云端歌曲（歌单或「我喜欢」）；遇到 VIP 歌曲由播放引擎自动顺延跳过至歌单结束
  async function playGroup(list: Song[], label: string, shuffle = false, startRemoteId?: string) {
    const ordered = shuffle ? [...list].sort(() => Math.random() - 0.5) : list;
    const ids = ordered.map((s) => s.remoteId).filter((id): id is string => !!id);
    if (ids.length === 0) {
      notify('err', `「${label}」没有可播放的歌曲`);
      return;
    }
    try {
      await playerApi.playRemoteIds(ids, startRemoteId ?? ids[0], cloudProvider);
      if (!startRemoteId) {
        notify('ok', `已加入播放队列：${label}（${ids.length} 首）`);
      }
    } catch (e) {
      notify('err', `播放失败：${String(e)}`);
    }
  }

  async function queueGroup(list: Song[], label: string) {
    const ids = list.map((s) => s.remoteId).filter((id): id is string => !!id);
    if (ids.length === 0) return;
    try {
      await playerApi.queueAddRemote(ids, cloudProvider);
      notify('ok', `已加入播放队列：${label}（${ids.length} 首）`);
    } catch (e) {
      notify('err', `加入队列失败：${String(e)}`);
    }
  }

  function pickGroup(list: Song[], label: string) {
    if (list.length === 0) {
      notify('err', `「${label}」没有可加入歌单的歌曲`);
      return;
    }
    pickerSongs = list;
  }

  function playCloudSongInList(list: Song[], song: Song, label: string) {
    if (!song.remoteId) return;
    if (list.length > 1) {
      void playGroup(list, label, false, song.remoteId);
    } else {
      playerApi
        .playRemote(song.remoteId, song.providerId ?? cloudProvider)
        .catch((e) => notify('err', `播放失败：${String(e)}`));
    }
  }

  function formatTime(ts: number | null): string {
    if (!ts) return '从未同步';
    return new Date(ts * 1000).toLocaleString();
  }

  onMount(async () => {
    const [, kgStatus, neStatus] = await Promise.all([
      loadLocal(),
      providerApi.getStatus('kugou').catch(() => 'disconnected' as AuthorizationStatus),
      providerApi.getStatus('netease').catch(() => 'disconnected' as AuthorizationStatus),
    ]);
    if (kgStatus !== 'connected' && neStatus === 'connected') {
      cloudProvider = 'netease';
    }
    await loadCloud(cloudProvider);
  });

  $effect(() => {
    // 切到云平台分类：列表为空才重新拉取，否则只刷新账号状态与同步时间
    if (tab !== 'cloud') return;
    if (cloudSongs.length === 0 && groups.length === 0 && !loadingCloud) {
      void loadCloud();
    } else {
      void refreshCloudMeta();
    }
  });
</script>

<div class="page favorites-page">
  <div class="fav-hero">
    <div class="fav-emblem"><Heart size={24} fill="currentColor" /></div>
    <div class="fav-copy">
      <span class="fav-kicker">COLLECTION</span>
      <h2 class="fav-title">我的收藏</h2>
      <p class="fav-sub t-num">
        本地收藏 {localSongs.length} 首 · 云端收藏 {status === 'connected' ? cloudSongs.length : 0} 首
      </p>
    </div>
    <div class="seg-tabs" role="tablist">
      <button
        class:active={tab === 'local'}
        role="tab"
        aria-selected={tab === 'local'}
        onclick={() => (tab = 'local')}
      >
        本地收藏 <span class="n t-num">{localSongs.length}</span>
      </button>
      <button
        class:active={tab === 'cloud'}
        role="tab"
        aria-selected={tab === 'cloud'}
        onclick={() => (tab = 'cloud')}
      >
        云平台收藏 <span class="n t-num">{status === 'connected' ? cloudSongs.length : 0}</span>
      </button>
    </div>
  </div>

  {#if notice}
    <div class="notice" class:err={notice.kind === 'err'}>
      <Info size={14} />
      <span>{notice.text}</span>
      <button class="icon-btn" onclick={() => (notice = null)} title="关闭"><X size={13} /></button>
    </div>
  {/if}

  {#if tab === 'local'}
    <div class="actions">
      <button class="btn primary" onclick={() => playLocal(false)} disabled={filteredLocal.length === 0}>
        <Play size={14} fill="currentColor" /> 播放全部
      </button>
      <button class="btn" onclick={() => playLocal(true)} disabled={filteredLocal.length === 0}>
        <Shuffle size={14} /> 随机播放
      </button>
      <button class="btn" onclick={addLocalToPlaylist} disabled={filteredLocal.length === 0}>
        <ListMusic size={14} /> 添加到歌单
      </button>
      <button
        class="btn"
        class:active-toggle={localSelectMode}
        onclick={toggleLocalSelectMode}
        disabled={filteredLocal.length === 0}
      >
        <ListChecks size={14} /> {localSelectMode ? '退出多选' : '批量选择'}
      </button>
      <div class="search search-box-field">
        <Search size={14} />
        <input type="text" placeholder="搜索收藏歌曲" bind:value={query} />
        {#if query}
          <button class="icon-btn tiny" onclick={() => (query = '')} title="清除" aria-label="清除搜索"><X size={13} /></button>
        {/if}
      </div>
    </div>

    {#if localSelectMode}
      <div class="batch-bar">
        <span class="batch-count t-num">已选 <strong>{selectedLocalSongs.length}</strong> / {filteredLocal.length} 首</span>
        <button class="btn compact" onclick={selectAllLocal}>
          <CheckCheck size={13} /> {selectedLocalSongs.length === filteredLocal.length && filteredLocal.length > 0 ? '取消全选' : '全选'}
        </button>
        <button class="btn compact" onclick={invertLocal}>反选</button>
        {#if selectedLocalSongs.length > 0}
          <button class="btn compact" onclick={() => (localSelectedIds = new Set())}>清空</button>
        {/if}
        <span class="batch-sep"></span>
        <button class="btn primary compact" onclick={playSelectedLocal} disabled={selectedLocalSongs.length === 0}>
          <Play size={13} fill="currentColor" /> 播放选中
        </button>
        <button class="btn compact" onclick={queueSelectedLocal} disabled={selectedLocalSongs.length === 0}>
          <ListPlus size={13} /> 加入队列
        </button>
        <button class="btn compact" onclick={pickSelectedLocal} disabled={selectedLocalSongs.length === 0}>
          <ListMusic size={13} /> 加入歌单
        </button>
        <button class="btn danger compact" onclick={unfavoriteSelectedLocal} disabled={selectedLocalSongs.length === 0}>
          <HeartOff size={13} /> 取消收藏
        </button>
      </div>
    {/if}

    <SongList
      songs={filteredLocal}
      loading={loadingLocal}
      selectable={localSelectMode}
      selected={localSelectedIds}
      onselect={toggleLocalSong}
      emptyText={query ? '没有匹配的收藏歌曲' : '还没有收藏的本地歌曲'}
      emptyDesc={query ? '' : '在歌曲列表右键「添加到收藏」即可加入这里'}
      onplay={(song) => playerApi.playSong(song.id).catch((e) => notify('err', String(e)))}
      onqueue={(song) => playerApi.queueAddLocal([song.id]).catch((e) => notify('err', String(e)))}
      onunfavorite={removeLocalFavorite}
      hideAddFavorite
    />
  {:else}
    <section class="platform">
      <div class="platform-head">
        <div class="seg-tabs" role="tablist" aria-label="切换云音乐平台">
          <button
            class:active={cloudProvider === 'kugou'}
            role="tab"
            aria-selected={cloudProvider === 'kugou'}
            onclick={() => switchCloudProvider('kugou')}
          >
            酷狗音乐
          </button>
          <button
            class:active={cloudProvider === 'netease'}
            role="tab"
            aria-selected={cloudProvider === 'netease'}
            onclick={() => switchCloudProvider('netease')}
          >
            网易云音乐
          </button>
        </div>
        <span class="status" class:ok={status === 'connected'}>
          {status === 'connected' ? '已连接' : status === 'expired' ? '登录已过期' : '未连接'}
        </span>
        {#if status === 'connected'}
          <span class="muted">{cloudSongs.length} 首我喜欢 · {groups.length} 个歌单</span>
        {/if}
        <span class="muted">最近同步：{formatTime(lastSyncAt)}</span>
        {#if status === 'connected'}
          <button class="btn" onclick={syncCloud} disabled={syncing}>
            {#if syncing}<Loader2 size={13} class="rm-spin" />{:else}<RefreshCw size={13} />{/if}
            {syncing ? '同步中…' : '同步收藏'}
          </button>
        {:else}
          <button class="btn" onclick={() => onnavigate?.(cloudProvider)}>去连接</button>
        {/if}
      </div>

      {#if status !== 'connected'}
        <div class="empty-platform">
          <Cloud size={24} />
          <p class="t">尚未连接{cloudProviderLabel}</p>
          <p class="muted">扫码连接{cloudProviderLabel}账号后，可以同步该账号收藏的歌曲与歌单。</p>
        </div>
      {:else if loadingCloud && groups.length === 0 && cloudSongs.length === 0}
        <div class="loading"><Loader2 size={14} class="rm-spin" /> 读取云端数据…</div>
      {:else}
        <div class="cloud-filter-bar">
          <div class="fee-tabs" role="tablist" aria-label="按曲目权益筛选">
            <button class:active={cloudFeeFilter === 'all'} onclick={() => (cloudFeeFilter = 'all')}>全部</button>
            <button class:active={cloudFeeFilter === 'free'} onclick={() => (cloudFeeFilter = 'free')}>免费</button>
            <button class:active={cloudFeeFilter === 'vip'} onclick={() => (cloudFeeFilter = 'vip')}>VIP</button>
            <button class:active={cloudFeeFilter === 'paid'} onclick={() => (cloudFeeFilter = 'paid')}>付费</button>
          </div>
          {#if needsFeeResync}
            <span class="muted">提示：点击上方「同步收藏」即可更新已有曲目的 VIP / 免费标识</span>
          {/if}
        </div>

        <!-- 我喜欢：云端收藏歌曲，和云歌单并列，不合并 -->
        <div class="group">
          <div class="group-head">
            <button
              class="group-toggle"
              aria-expanded={favOpen}
              onclick={() => (favOpen = !favOpen)}
            >
              <ChevronRight size={15} class={favOpen ? 'chev open' : 'chev'} />
              <Heart size={15} />
              <span class="group-name">我喜欢</span>
            </button>
            <button class="mini" onclick={() => playGroup(filteredCloudFav, '我喜欢')} disabled={filteredCloudFav.length === 0}>
              <Play size={12} fill="currentColor" /> 播放
            </button>
            <button class="mini" onclick={() => queueGroup(filteredCloudFav, '我喜欢')} disabled={filteredCloudFav.length === 0}>
              <ListPlus size={12} /> 入队
            </button>
            <button class="mini" onclick={() => pickGroup(filteredCloudFav, '我喜欢')} disabled={filteredCloudFav.length === 0}>
              <ListMusic size={12} /> 存到歌单
            </button>
            <button
              class="mini"
              class:active={favSelectMode}
              onclick={toggleFavSelectMode}
              disabled={cloudSongs.length === 0}
              title="勾选多首歌曲后播放或加入歌单"
            >
              <ListChecks size={12} /> {favSelectMode ? '完成' : '多选'}
            </button>
            <span class="group-count">
              {#if cloudFeeFilter !== 'all'}{filteredCloudFav.length} / {/if}{cloudSongs.length} 首
            </span>
          </div>
          {#if favOpen}
            {#if favSelectMode && filteredCloudFav.length > 0}
              <div class="batch-bar compact-bar">
                <span class="batch-count t-num">已选 <strong>{selectedCloudFavSongs.length}</strong> / {filteredCloudFav.length} 首</span>
                <button class="btn compact" onclick={selectAllFav}>
                  <CheckCheck size={13} /> {selectedCloudFavSongs.length === filteredCloudFav.length ? '取消全选' : '全选'}
                </button>
                <button class="btn compact" onclick={invertFav}>反选</button>
                {#if selectedCloudFavSongs.length > 0}
                  <button class="btn compact" onclick={() => (favSelectedIds = new Set())}>清空</button>
                {/if}
                <span class="batch-sep"></span>
                <button class="btn primary compact" onclick={() => playGroup(selectedCloudFavSongs, '我喜欢（已选）')} disabled={selectedCloudFavSongs.length === 0}>
                  <Play size={13} fill="currentColor" /> 播放选中
                </button>
                <button class="btn compact" onclick={() => queueGroup(selectedCloudFavSongs, '我喜欢（已选）')} disabled={selectedCloudFavSongs.length === 0}>
                  <ListPlus size={13} /> 加入队列
                </button>
                <button class="btn compact" onclick={() => pickGroup(selectedCloudFavSongs, '我喜欢（已选）')} disabled={selectedCloudFavSongs.length === 0}>
                  <ListMusic size={13} /> 加入歌单
                </button>
              </div>
            {/if}
            <SongList
              songs={filteredCloudFav}
              loading={loadingCloud}
              selectable={favSelectMode}
              selected={favSelectedIds}
              onselect={toggleFavSong}
              emptyText={cloudFeeFilter !== 'all' && cloudSongs.length > 0 ? '当前筛选条件下没有匹配歌曲' : '「我喜欢」还没有歌曲'}
              emptyDesc={cloudFeeFilter !== 'all' && cloudSongs.length > 0 ? '可切换筛选条件或点击「同步收藏」刷新曲目权益标识' : `点击上方「同步收藏」从${cloudProviderLabel}拉取`}
              onplay={(song) => playCloudSongInList(filteredCloudFav, song, '我喜欢')}
              onqueue={(song) => song.remoteId && playerApi.queueAddRemote([song.remoteId], cloudProvider)}
              hideAddFavorite
            />
          {/if}
        </div>

        <!-- 云歌单：一个歌单一个分组，按各自 remote_id 取曲目 -->
        {#each groups as g (g.remoteId)}
          {@const visibleTracks = visibleGroupTracks(g)}
          {@const chosenTracks = selectedGroupTracks(g)}
          <div class="group">
            <div class="group-head">
              <button
                class="group-toggle"
                aria-expanded={g.open}
                onclick={() => toggleGroup(g)}
              >
                <ChevronRight size={15} class={g.open ? 'chev open' : 'chev'} />
                <ListMusic size={15} />
                <span class="group-name" title={g.name}>{g.name}</span>
              </button>
              <button
                class="mini"
                onclick={() => playCloudGroup(g)}
                disabled={g.loading || g.trackCount === 0}
                title="无需展开，直接播放该歌单"
              >
                <Play size={12} fill="currentColor" /> 播放
              </button>
              <button
                class="mini"
                onclick={() => queueCloudGroup(g)}
                disabled={g.loading || g.trackCount === 0}
                title="无需展开，直接加入播放队列"
              >
                <ListPlus size={12} /> 入队
              </button>
              <button
                class="mini"
                onclick={() => pickCloudGroup(g)}
                disabled={g.loading || g.trackCount === 0}
                title="无需展开，直接选择本地歌单加入"
              >
                <ListMusic size={12} /> 存到歌单
              </button>
              <button
                class="mini"
                class:active={g.selectMode}
                onclick={() => toggleGroupSelectMode(g)}
                disabled={g.loading || g.trackCount === 0}
                title="勾选该歌单中的多首歌曲后播放或加入歌单"
              >
                <ListChecks size={12} /> {g.selectMode ? '完成' : '多选'}
              </button>
              <span class="group-count">
                {#if g.loaded && cloudFeeFilter !== 'all'}{visibleTracks.length} / {/if}{g.trackCount} 首
              </span>
              {#if g.loading}<Loader2 size={13} class="rm-spin" />{/if}
            </div>
            {#if g.open}
              {#if g.loading}
                <div class="loading small"><Loader2 size={13} class="rm-spin" /> 读取歌单…</div>
              {:else if g.tracks.length === 0}
                <div class="group-empty">
                  {#if g.trackCount > 0}
                    歌单显示 {g.trackCount} 首，但本地没有取到映射歌曲（可能同步中断），请重新同步。
                  {:else}
                    该歌单暂无歌曲。
                  {/if}
                </div>
              {:else}
                {#if g.tracks.length < g.trackCount}
                  <p class="muted mismatch">
                    歌单显示 {g.trackCount} 首，本地已映射 {g.tracks.length} 首（部分曲目可能已失效，可重新同步）
                  </p>
                {/if}
                {#if g.selectMode && visibleTracks.length > 0}
                  <div class="batch-bar compact-bar">
                    <span class="batch-count t-num">已选 <strong>{chosenTracks.length}</strong> / {visibleTracks.length} 首</span>
                    <button class="btn compact" onclick={() => selectAllGroup(g)}>
                      <CheckCheck size={13} /> {chosenTracks.length === visibleTracks.length ? '取消全选' : '全选'}
                    </button>
                    <button class="btn compact" onclick={() => invertGroup(g)}>反选</button>
                    {#if chosenTracks.length > 0}
                      <button class="btn compact" onclick={() => (g.selectedIds = new Set())}>清空</button>
                    {/if}
                    <span class="batch-sep"></span>
                    <button class="btn primary compact" onclick={() => playGroup(chosenTracks, `${g.name}（已选）`)} disabled={chosenTracks.length === 0}>
                      <Play size={13} fill="currentColor" /> 播放选中
                    </button>
                    <button class="btn compact" onclick={() => queueGroup(chosenTracks, `${g.name}（已选）`)} disabled={chosenTracks.length === 0}>
                      <ListPlus size={13} /> 加入队列
                    </button>
                    <button class="btn compact" onclick={() => pickGroup(chosenTracks, `${g.name}（已选）`)} disabled={chosenTracks.length === 0}>
                      <ListMusic size={13} /> 加入歌单
                    </button>
                  </div>
                {/if}
                <SongList
                  songs={visibleTracks}
                  selectable={g.selectMode}
                  selected={g.selectedIds}
                  onselect={(song) => toggleGroupSong(g, song)}
                  emptyText={cloudFeeFilter !== 'all' ? '当前筛选条件下该歌单没有匹配歌曲' : '该歌单暂无歌曲'}
                  onplay={(song) => playCloudSongInList(visibleTracks, song, g.name)}
                  onqueue={(song) => song.remoteId && playerApi.queueAddRemote([song.remoteId], cloudProvider)}
                  hideAddFavorite
                />
              {/if}
            {/if}
          </div>
        {/each}

        {#if groups.length === 0}
          <div class="group-empty">云端还没有歌单；同步后会按{cloudProviderLabel}歌单逐个出现。</div>
        {/if}

        <p class="muted tip">云端收藏为只读同步；取消收藏请到对应官方客户端操作。</p>
      {/if}
    </section>
  {/if}
</div>

{#if pickerSongs}
  <PlaylistPicker
    songs={pickerSongs}
    onclose={() => (pickerSongs = null)}
    ondone={(text, ok) => notify(ok ? 'ok' : 'err', text)}
  />
{/if}

<style>
  .favorites-page {
    gap: 18px;
  }
  .fav-hero {
    display: flex;
    align-items: center;
    gap: 16px;
    padding: 18px 22px;
    border-radius: var(--r-xl);
    border: 1px solid var(--border-soft);
    background:
      radial-gradient(90% 160% at 0% 0%, var(--rose-soft) 0%, transparent 62%),
      linear-gradient(180deg, var(--panel-2) 0%, var(--panel) 100%);
    box-shadow: var(--rim), var(--card-shadow);
    flex-wrap: wrap;
  }
  .fav-emblem {
    width: 54px;
    height: 54px;
    border-radius: var(--r-lg);
    display: grid;
    place-items: center;
    background: linear-gradient(135deg, #f43f5e 0%, #fb7185 100%);
    color: #ffffff;
    box-shadow: 0 10px 24px -10px rgba(244, 63, 94, 0.65);
    flex-shrink: 0;
  }
  .fav-copy {
    min-width: 0;
    margin-right: auto;
  }
  .fav-kicker {
    font-size: 10px;
    font-weight: 750;
    letter-spacing: 0.14em;
    color: var(--rose);
  }
  .fav-title {
    margin: 2px 0 0;
    font-size: 20px;
    font-weight: 750;
    letter-spacing: -0.02em;
  }
  .fav-sub {
    margin: 3px 0 0;
    font-size: 12px;
    color: var(--text-muted);
  }
  .seg-tabs .n {
    font-size: 11px;
    opacity: 0.72;
  }
  .actions {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }
  .search {
    width: 220px;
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
  .platform {
    display: flex;
    flex-direction: column;
    gap: 12px;
    padding: 16px 18px;
    border: 1px solid var(--border-soft);
    border-radius: var(--r-lg);
    background: var(--panel);
    box-shadow: var(--edge-highlight), var(--card-shadow);
  }
  .platform-head {
    display: flex;
    align-items: center;
    gap: 10px;
    flex-wrap: wrap;
  }
  .status {
    font-size: 11px;
    font-weight: 500;
    padding: 2px 9px;
    border-radius: var(--r-full);
    background: var(--panel-hover);
    color: var(--text-muted);
  }
  .status.ok {
    background: var(--success-soft);
    color: var(--success-text);
  }
  .muted {
    color: var(--text-muted);
    font-size: 12px;
  }
  .tip {
    margin: 2px 0 0;
  }
  .empty-platform {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 6px;
    padding: 36px 16px;
    border-radius: var(--r-md);
    border: 1px dashed var(--border);
    color: var(--text-muted);
  }
  .empty-platform .t {
    margin: 4px 0 0;
    font-size: 13.5px;
    font-weight: 600;
    color: var(--text);
  }
  .empty-platform .muted {
    margin: 0;
  }
  .loading {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 18px;
    justify-content: center;
    color: var(--text-muted);
    font-size: 12px;
  }
  .loading.small {
    padding: 12px;
  }
  .group {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .group-head {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
    padding: 10px 13px;
    border-radius: var(--r-md);
    background: var(--bg);
    border: 1px solid var(--border-soft);
    font-size: 12.5px;
    transition: border-color var(--t-fast) var(--ease), background var(--t-fast) var(--ease);
  }
  .group-head:hover {
    border-color: var(--border);
  }
  .group-toggle {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    padding: 0;
    border: none;
    background: transparent;
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
  }
  .group-name {
    font-weight: 600;
    max-width: 360px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .group-count {
    margin-left: auto;
    color: var(--text-muted);
    font-size: 11.5px;
    font-variant-numeric: tabular-nums;
  }
  .group-toggle :global(.chev) {
    transition: transform var(--t-fast) var(--ease);
    color: var(--text-muted);
  }
  .group-toggle :global(.chev.open) {
    transform: rotate(90deg);
  }
  .mini {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 4px 9px;
    font-size: 11.5px;
    font-weight: 500;
    border-radius: var(--r-xs);
    border: 1px solid var(--border-soft);
    background: var(--panel);
    color: var(--text-muted);
    cursor: pointer;
    transition: border-color var(--t-fast) var(--ease), color var(--t-fast) var(--ease),
      background var(--t-fast) var(--ease);
  }
  .mini:hover:not(:disabled),
  .mini.active {
    border-color: var(--accent-border);
    background: var(--accent-soft);
    color: var(--accent);
  }
  .mini:disabled {
    opacity: 0.42;
    cursor: not-allowed;
  }
  .btn.active-toggle {
    border-color: var(--accent-border);
    background: var(--accent-soft);
    color: var(--accent);
  }
  .cloud-filter-bar {
    display: flex;
    align-items: center;
    gap: 12px;
    flex-wrap: wrap;
  }
  .fee-tabs {
    display: inline-flex;
    gap: 3px;
    padding: 3px;
    border-radius: var(--r-full);
    background: var(--bg);
    border: 1px solid var(--border-soft);
  }
  .fee-tabs button {
    padding: 4px 12px;
    font-size: 11.5px;
    font-weight: 500;
    border-radius: var(--r-full);
    border: none;
    background: transparent;
    color: var(--text-muted);
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease);
  }
  .fee-tabs button.active {
    background: var(--accent);
    color: var(--accent-contrast);
    font-weight: 600;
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
  .batch-bar.compact-bar {
    padding: 8px 12px;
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
  .group-empty {
    padding: 16px;
    border: 1px dashed var(--border);
    border-radius: var(--r-md);
    font-size: 12px;
    color: var(--text-muted);
    text-align: center;
  }
  .mismatch {
    margin: 2px 0 0;
  }
</style>
