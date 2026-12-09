<script lang="ts">
  import { onMount } from 'svelte';
  import {
    Heart, Play, Shuffle, RefreshCw, Loader2, Cloud, ListMusic, Search, X, Info,
    ChevronRight, ListPlus,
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

  /// 收藏类型只有两种：本地 / 云平台。酷狗是云平台里的来源，不与之平级。
  type Tab = 'local' | 'cloud';
  let tab = $state<Tab>('local');

  let localSongs = $state<Song[]>([]);
  let cloudSongs = $state<Song[]>([]);
  let loadingLocal = $state(true);
  let loadingCloud = $state(false);
  let query = $state('');
  let notice = $state<{ kind: 'ok' | 'err'; text: string } | null>(null);
  let pickerSongs = $state<Song[] | null>(null);

  // ---- 云平台状态 ----
  let status = $state<AuthorizationStatus>('disconnected');
  let lastSyncAt = $state<number | null>(null);
  let syncing = $state(false);

  /// 云端歌单分组：每个歌单独立维护加载状态，歌曲按歌单归属展示
  interface CloudGroup {
    remoteId: string;
    name: string;
    trackCount: number;
    open: boolean;
    loading: boolean;
    loaded: boolean;
    tracks: Song[];
  }
  let groups = $state<CloudGroup[]>([]);
  let favOpen = $state(true);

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
  async function refreshCloudMeta() {
    status = await providerApi
      .getStatus('kugou')
      .catch(() => 'disconnected' as AuthorizationStatus);
    const history = await providerApi.syncHistory('kugou').catch(() => []);
    lastSyncAt = history.find((h) => h.finishedAt)?.finishedAt ?? null;
    if (status !== 'connected') {
      cloudSongs = [];
      groups = [];
    }
  }

  async function loadCloud() {
    loadingCloud = true;
    try {
      await refreshCloudMeta();
      if (status !== 'connected') return;

      const [tracks, playlists] = await Promise.all([
        providerApi.remoteFavorites('kugou').catch(() => [] as RemoteTrack[]),
        providerApi.remotePlaylists('kugou').catch(() => [] as RemotePlaylist[]),
      ]);
      cloudSongs = dedupe(tracks.map(mapRemote));
      groups = playlists.map(toGroup);
      await hydrateCloudCovers();
    } catch (e) {
      notify('err', `读取云平台收藏失败：${String(e)}`);
    } finally {
      loadingCloud = false;
    }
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
    };
  }

  /// 展开时才拉歌曲：按歌单自身的 remote_id 取映射，不会混入其他歌单
  async function loadGroup(g: CloudGroup) {
    if (g.loaded || g.loading) return;
    g.loading = true;
    try {
      const tracks = await providerApi.remotePlaylistTracks('kugou', g.remoteId);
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
      .remoteCoverPaths(ids)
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

  // ---- 云平台操作 ----

  async function syncCloud() {
    syncing = true;
    try {
      const rep = await providerApi.syncKugou();
      await loadCloud();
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
    if (g.tracks.length === 0) {
      notify('err', `歌单「${g.name}」没有可用的歌曲`);
      return null;
    }
    return g.tracks;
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

  /// 播放一组云端歌曲（歌单或「我喜欢」）
  async function playGroup(list: Song[], label: string, shuffle = false) {
    const ordered = shuffle ? [...list].sort(() => Math.random() - 0.5) : list;
    const ids = ordered.map((s) => s.remoteId).filter((id): id is string => !!id);
    if (ids.length === 0) {
      notify('err', `「${label}」没有可播放的歌曲`);
      return;
    }
    try {
      await playerApi.playRemoteIds(ids);
      notify('ok', `已加入播放队列：${label}（${ids.length} 首）`);
    } catch (e) {
      notify('err', `播放失败：${String(e)}`);
    }
  }

  async function queueGroup(list: Song[], label: string) {
    const ids = list.map((s) => s.remoteId).filter((id): id is string => !!id);
    if (ids.length === 0) return;
    try {
      await playerApi.queueAddRemote(ids);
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

  function playCloudSong(song: Song) {
    if (!song.remoteId) return;
    playerApi.playRemote(song.remoteId).catch((e) => notify('err', `播放失败：${String(e)}`));
  }

  function formatTime(ts: number | null): string {
    if (!ts) return '从未同步';
    return new Date(ts * 1000).toLocaleString();
  }

  onMount(async () => {
    await Promise.all([loadLocal(), loadCloud()]);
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

<div class="favorites-page">
  <div class="toolbar">
    <div class="heading">
      <Heart size={18} />
      <span>我的收藏</span>
    </div>
    <div class="tabs" role="tablist">
      <button
        class:active={tab === 'local'}
        role="tab"
        aria-selected={tab === 'local'}
        onclick={() => (tab = 'local')}
      >
        本地收藏 <span class="n">{localSongs.length}</span>
      </button>
      <button
        class:active={tab === 'cloud'}
        role="tab"
        aria-selected={tab === 'cloud'}
        onclick={() => (tab = 'cloud')}
      >
        云平台收藏 <span class="n">{status === 'connected' ? cloudSongs.length : 0}</span>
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
      <div class="search">
        <Search size={14} />
        <input type="text" placeholder="搜索收藏歌曲" bind:value={query} />
        {#if query}
          <button class="icon-btn" onclick={() => (query = '')} title="清除"><X size={13} /></button>
        {/if}
      </div>
    </div>

    <SongList
      songs={filteredLocal}
      loading={loadingLocal}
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
        <Cloud size={16} />
        <span class="platform-name">酷狗音乐</span>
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
          <button class="btn" onclick={() => onnavigate?.('kugou')}>去连接</button>
        {/if}
      </div>

      {#if status !== 'connected'}
        <div class="empty-platform">
          <Cloud size={24} />
          <p class="t">尚未连接音乐平台</p>
          <p class="muted">连接酷狗账号后，可以同步该账号收藏的歌曲与歌单。</p>
        </div>
      {:else if loadingCloud && groups.length === 0 && cloudSongs.length === 0}
        <div class="loading"><Loader2 size={14} class="rm-spin" /> 读取云端数据…</div>
      {:else}
        <!-- 我喜欢：云端收藏歌曲，和云歌单并列，不合并 -->
        <div class="group">
          <div
            class="group-head"
            role="button"
            tabindex="0"
            aria-expanded={favOpen}
            onclick={() => (favOpen = !favOpen)}
            onkeydown={(e) => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); favOpen = !favOpen; } }}
          >
            <ChevronRight size={15} class={favOpen ? 'chev open' : 'chev'} />
            <Heart size={15} />
            <span class="group-name">我喜欢</span>
            <button class="mini" onclick={(e) => { e.stopPropagation(); playGroup(cloudSongs, '我喜欢'); }} disabled={cloudSongs.length === 0}>
              <Play size={12} fill="currentColor" /> 播放
            </button>
            <button class="mini" onclick={(e) => { e.stopPropagation(); queueGroup(cloudSongs, '我喜欢'); }} disabled={cloudSongs.length === 0}>
              <ListPlus size={12} /> 入队
            </button>
            <button class="mini" onclick={(e) => { e.stopPropagation(); pickGroup(cloudSongs, '我喜欢'); }} disabled={cloudSongs.length === 0}>
              <ListMusic size={12} /> 存到歌单
            </button>
            <span class="group-count">{cloudSongs.length} 首</span>
          </div>
          {#if favOpen}
            <SongList
              songs={cloudSongs}
              loading={loadingCloud}
              emptyText="「我喜欢」还没有歌曲"
              emptyDesc="点击上方「同步收藏」从酷狗拉取"
              onplay={playCloudSong}
              onqueue={(song) => song.remoteId && playerApi.queueAddRemote([song.remoteId])}
              hideAddFavorite
            />
          {/if}
        </div>

        <!-- 云歌单：一个歌单一个分组，按各自 remote_id 取曲目 -->
        {#each groups as g (g.remoteId)}
          <div class="group">
            <div
              class="group-head"
              role="button"
              tabindex="0"
              aria-expanded={g.open}
              onclick={() => toggleGroup(g)}
              onkeydown={(e) => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); toggleGroup(g); } }}
            >
              <ChevronRight size={15} class={g.open ? 'chev open' : 'chev'} />
              <ListMusic size={15} />
              <span class="group-name" title={g.name}>{g.name}</span>
              <button
                class="mini"
                onclick={(e) => { e.stopPropagation(); playCloudGroup(g); }}
                disabled={g.loading || g.trackCount === 0}
                title="无需展开，直接播放该歌单"
              >
                <Play size={12} fill="currentColor" /> 播放
              </button>
              <button
                class="mini"
                onclick={(e) => { e.stopPropagation(); queueCloudGroup(g); }}
                disabled={g.loading || g.trackCount === 0}
                title="无需展开，直接加入播放队列"
              >
                <ListPlus size={12} /> 入队
              </button>
              <button
                class="mini"
                onclick={(e) => { e.stopPropagation(); pickCloudGroup(g); }}
                disabled={g.loading || g.trackCount === 0}
                title="无需展开，直接选择本地歌单加入"
              >
                <ListMusic size={12} /> 存到歌单
              </button>
              <span class="group-count">{g.trackCount} 首</span>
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
                <SongList
                  songs={g.tracks}
                  emptyText="该歌单暂无歌曲"
                  onplay={playCloudSong}
                  onqueue={(song) => song.remoteId && playerApi.queueAddRemote([song.remoteId])}
                  hideAddFavorite
                />
              {/if}
            {/if}
          </div>
        {/each}

        {#if groups.length === 0}
          <div class="group-empty">云端还没有歌单；同步后会按酷狗歌单逐个出现。</div>
        {/if}

        <p class="muted tip">云端收藏为只读同步；取消收藏请到酷狗客户端操作。</p>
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
  .favorites-page { display: flex; flex-direction: column; gap: 12px; max-width: 1100px; margin: 0 auto; }
  .toolbar { display: flex; align-items: center; justify-content: space-between; gap: 12px; flex-wrap: wrap; }
  .heading { display: flex; align-items: center; gap: 8px; font-weight: 600; font-size: 14px; }
  .tabs { display: flex; border: 1px solid var(--border); border-radius: 9px; overflow: hidden; }
  .tabs button { display: inline-flex; align-items: center; gap: 6px; padding: 7px 14px; font-size: 12.5px; border: none; background: var(--panel); color: var(--text-muted); cursor: pointer; }
  .tabs button.active { background: var(--accent-soft); color: var(--accent); font-weight: 600; }
  .tabs .n { font-size: 11px; opacity: 0.75; }
  .actions { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
  .search { display: flex; align-items: center; gap: 6px; padding: 5px 9px; border: 1px solid var(--border); border-radius: 8px; background: var(--panel); color: var(--text-muted); }
  .search input { border: none; background: transparent; outline: none; color: var(--text); font-size: 12px; width: 180px; }
  .notice { display: flex; align-items: center; gap: 8px; padding: 8px 12px; border-radius: 9px; font-size: 12px; background: var(--accent-soft); color: var(--accent); }
  .notice.err { background: #fee2e2; color: #991b1b; }
  .notice .icon-btn { margin-left: auto; }
  :global([data-theme='dark']) .notice.err { background: #451e1e; color: #fca5a5; }
  .platform { display: flex; flex-direction: column; gap: 10px; padding: 14px; border: 1px solid var(--border); border-radius: 12px; background: var(--panel); }
  .platform-head { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; }
  .platform-name { font-weight: 600; font-size: 13.5px; }
  .status { font-size: 11px; padding: 1px 8px; border-radius: 999px; background: var(--panel-hover); color: var(--text-muted); }
  .status.ok { background: var(--accent-soft); color: var(--accent); }
  .muted { color: var(--text-muted); font-size: 11.5px; }
  .tip { margin: 2px 0 0; }
  .empty-platform { display: flex; flex-direction: column; align-items: center; gap: 4px; padding: 34px 12px; color: var(--text-muted); }
  .empty-platform .t { margin: 6px 0 0; font-size: 13px; color: var(--text); }
  .empty-platform .muted { margin: 0; }
  .loading { display: flex; align-items: center; gap: 6px; padding: 18px; justify-content: center; color: var(--text-muted); font-size: 12px; }
  .loading.small { padding: 10px; }
  .group { display: flex; flex-direction: column; gap: 8px; }
  .group-head { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; padding: 9px 12px; border-radius: 10px; background: var(--bg); border: 1px solid var(--border); font-size: 12.5px; cursor: pointer; }
  .group-name { font-weight: 600; max-width: 360px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .group-count { margin-left: auto; color: var(--text-muted); font-size: 11px; }
  .group-head :global(.chev) { transition: transform 0.15s; color: var(--text-muted); }
  .group-head :global(.chev.open) { transform: rotate(90deg); }
  .mini { display: inline-flex; align-items: center; gap: 3px; padding: 3px 8px; font-size: 11px; border-radius: 6px; border: 1px solid var(--border); background: var(--panel); color: var(--text); cursor: pointer; }
  .mini:hover:not(:disabled) { border-color: var(--accent); color: var(--accent); }
  .mini:disabled { opacity: 0.45; cursor: not-allowed; }
  .group-empty { padding: 14px; border: 1px dashed var(--border); border-radius: 10px; font-size: 12px; color: var(--text-muted); }
  .mismatch { margin: 2px 0 0; }
</style>
