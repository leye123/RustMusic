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
    loadingLocal = true;
    localError = null;
    try {
      const page = await libraryApi.querySongs(keyword, 100, 0);
      localSongs = page.songs;
      localTotal = page.total;
    } catch (e) {
      localError = messageOf(e);
      localSongs = [];
    } finally {
      loadingLocal = false;
    }
  }

  async function searchCloud(keyword: string) {
    loadingCloud = true;
    cloudError = null;
    try {
      cloudTracks = await providerApi.searchSongs(keyword, 40);
    } catch (e) {
      cloudError = messageOf(e);
      cloudTracks = [];
    } finally {
      loadingCloud = false;
    }
  }

  $effect(() => {
    const keyword = query.trim();
    if (!keyword) {
      localSongs = [];
      cloudTracks = [];
      localTotal = 0;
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
  <div class="page-head">
    <div class="page-head-left">
      <h2 class="page-title">搜索结果</h2>
      <p class="page-desc">
        {#if query.trim()}
          “{query.trim()}” · 本地 {localTotal} 首 · 酷狗 {cloudTracks.length} 首
        {:else}
          在顶部搜索框输入歌曲、歌手或专辑
        {/if}
      </p>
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
        songs={cloudTracks.map(toCloudSong)}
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
