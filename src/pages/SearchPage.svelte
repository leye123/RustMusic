<script lang="ts">
  import { Music2, Cloud, Loader2, Play, ListPlus, Search } from '@lucide/svelte';
  import { libraryApi } from '../services/library';
  import { providerApi, type RemoteTrack } from '../services/provider';
  import { playerApi } from '../services/player';
  import SongList from '../components/music/SongList.svelte';
  import type { Song } from '../types/music';

  interface Props {
    query: string;
  }
  let { query }: Props = $props();

  let localSongs = $state<Song[]>([]);
  let cloudTracks = $state<RemoteTrack[]>([]);
  let localTotal = $state(0);
  let loadingLocal = $state(false);
  let loadingCloud = $state(false);
  let localError = $state<string | null>(null);
  let cloudError = $state<string | null>(null);
  let localSearchSeq = 0;
  let cloudSearchSeq = 0;

  // 派生数组缓存：避免模板更新时反复重建整份云端列表
  const cloudSongs = $derived(cloudTracks.map(toCloudSong));

  function toCloudSong(t: RemoteTrack, index: number): Song {
    return {
      id: -2_000_000 - index,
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

  function messageOf(e: unknown): string {
    return e && typeof e === 'object' ? ((e as { message?: string }).message ?? String(e)) : String(e);
  }

  async function searchLocal(keyword: string) {
    const seq = ++localSearchSeq;
    loadingLocal = true;
    localError = null;
    try {
      const page = await libraryApi.querySongs(keyword, 100, 0);
      if (seq !== localSearchSeq) return;
      localSongs = page.songs;
      localTotal = page.total;
    } catch (e) {
      if (seq !== localSearchSeq) return;
      localError = messageOf(e);
      localSongs = [];
    } finally {
      if (seq === localSearchSeq) loadingLocal = false;
    }
  }

  async function searchCloud(keyword: string) {
    const seq = ++cloudSearchSeq;
    loadingCloud = true;
    cloudError = null;
    try {
      const res = await providerApi.searchSongs(keyword, 40);
      if (seq !== cloudSearchSeq) return;
      cloudTracks = res;
    } catch (e) {
      if (seq !== cloudSearchSeq) return;
      cloudError = messageOf(e);
      cloudTracks = [];
    } finally {
      if (seq === cloudSearchSeq) loadingCloud = false;
    }
  }

  $effect(() => {
    const keyword = query.trim();
    if (!keyword) {
      localSearchSeq += 1;
      cloudSearchSeq += 1;
      localSongs = [];
      cloudTracks = [];
      localTotal = 0;
      loadingLocal = false;
      loadingCloud = false;
      return;
    }
    void searchLocal(keyword);
    void searchCloud(keyword);
  });

  async function playLocal(song: Song) {
    try {
      await playerApi.playSong(song.id);
    } catch (e) {
      localError = messageOf(e);
    }
  }

  async function queueLocal(song: Song) {
    try {
      await playerApi.queueAddLocal([song.id]);
    } catch (e) {
      localError = messageOf(e);
    }
  }

  async function playLocalAll() {
    const ids = localSongs.map((s) => s.id);
    if (ids.length === 0) return;
    try {
      await playerApi.playLocalIds(ids);
    } catch (e) {
      localError = messageOf(e);
    }
  }

  async function queueLocalAll() {
    const ids = localSongs.map((s) => s.id);
    if (ids.length === 0) return;
    try {
      await playerApi.queueAddLocal(ids);
    } catch (e) {
      localError = messageOf(e);
    }
  }

  async function playCloud(t: RemoteTrack) {
    try {
      await playerApi.playRemote(t.remoteId);
    } catch (e) {
      cloudError = messageOf(e);
    }
  }

  async function queueCloud(t: RemoteTrack) {
    try {
      await playerApi.queueAddRemote([t.remoteId]);
    } catch (e) {
      cloudError = messageOf(e);
    }
  }

  async function playCloudAll() {
    const ids = cloudTracks.map((t) => t.remoteId);
    if (ids.length === 0) return;
    try {
      await playerApi.playRemoteIds(ids, ids[0]);
    } catch (e) {
      cloudError = messageOf(e);
    }
  }

  async function queueCloudAll() {
    const ids = cloudTracks.map((t) => t.remoteId);
    if (ids.length === 0) return;
    try {
      await playerApi.queueAddRemote(ids);
    } catch (e) {
      cloudError = messageOf(e);
    }
  }
</script>

<div class="page">
  <div class="search-hero">
    <div class="search-emblem"><Search size={20} /></div>
    <div class="search-copy">
      {#if query.trim()}
        <span class="search-kicker">SEARCH RESULTS</span>
        <h2 class="search-title">“{query.trim()}”</h2>
        <p class="page-desc t-num">本地 {localTotal} 首 · 酷狗 {cloudTracks.length} 首</p>
      {:else}
        <span class="search-kicker">UNIFIED SEARCH</span>
        <h2 class="search-title">全局音乐搜索</h2>
        <p class="page-desc">在顶部搜索框输入歌名、歌手或专辑，同时检索本地库与酷狗曲库</p>
      {/if}
    </div>
  </div>

  {#if !query.trim()}
    <div class="empty-state">
      <Search size={26} strokeWidth={1.5} />
      <span class="empty-title">输入关键词开始搜索</span>
      <span class="empty-desc">同时搜索本地音乐库与酷狗曲库，结果可以直接播放或加入队列。</span>
    </div>
  {:else}
    <section>
      <div class="section-head">
        <Music2 size={16} class="t-muted" />
        <span class="section-title">本地音乐</span>
        <span class="chip">{localTotal}</span>
        <div class="section-actions">
          {#if localSongs.length > 0}
            <button class="btn ghost sm" onclick={queueLocalAll}><ListPlus size={13} /> 全部入队</button>
            <button class="btn sm" onclick={playLocalAll}><Play size={13} fill="currentColor" /> 播放全部</button>
          {/if}
        </div>
      </div>
      {#if localError}
        <div class="error-banner"><span>{localError}</span></div>
      {/if}
      <SongList
        songs={localSongs}
        loading={loadingLocal}
        emptyText={loadingLocal ? '搜索中…' : '本地音乐库没有匹配结果'}
        maxHeight="min(46vh, 420px)"
        onplay={playLocal}
        onqueue={queueLocal}
      />
    </section>

    <section>
      <div class="section-head">
        <Cloud size={16} class="t-muted" />
        <span class="section-title">酷狗音乐</span>
        <span class="chip">{cloudTracks.length}</span>
        <div class="section-actions">
          {#if loadingCloud}<Loader2 size={14} class="rm-spin t-muted" />{/if}
          {#if cloudTracks.length > 0}
            <button class="btn ghost sm" onclick={queueCloudAll}><ListPlus size={13} /> 全部入队</button>
            <button class="btn sm" onclick={playCloudAll}><Play size={13} fill="currentColor" /> 播放全部</button>
          {/if}
        </div>
      </div>
      {#if cloudError}
        <div class="error-banner"><span>{cloudError}</span></div>
      {/if}
      <SongList
        songs={cloudSongs}
        loading={loadingCloud}
        emptyText={loadingCloud ? '搜索中…' : '酷狗曲库没有匹配结果'}
        maxHeight="min(46vh, 420px)"
        onplay={(song) => {
          const t = cloudTracks.find((x) => x.remoteId === song.remoteId);
          if (t) playCloud(t);
        }}
        onqueue={(song) => {
          const t = cloudTracks.find((x) => x.remoteId === song.remoteId);
          if (t) queueCloud(t);
        }}
      />
    </section>
  {/if}
</div>

<style>
  .search-hero {
    display: flex;
    align-items: center;
    gap: 16px;
    padding: 18px 22px;
    border-radius: var(--r-xl);
    border: 1px solid var(--border-soft);
    background:
      radial-gradient(90% 160% at 0% 0%, var(--accent-soft-2) 0%, transparent 62%),
      linear-gradient(180deg, var(--panel-2) 0%, var(--panel) 100%);
    box-shadow: var(--rim), var(--card-shadow);
  }
  .search-emblem {
    width: 48px;
    height: 48px;
    border-radius: var(--r-lg);
    display: grid;
    place-items: center;
    background: linear-gradient(135deg, var(--accent) 0%, var(--accent-2) 100%);
    color: #ffffff;
    box-shadow: 0 10px 24px -10px var(--accent-glow);
    flex-shrink: 0;
  }
  .search-copy {
    min-width: 0;
  }
  .search-kicker {
    font-size: 10px;
    font-weight: 750;
    letter-spacing: 0.14em;
    color: var(--accent);
  }
  .search-title {
    margin: 2px 0 0;
    font-size: 20px;
    font-weight: 750;
    letter-spacing: -0.02em;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
</style>
