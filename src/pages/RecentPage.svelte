<script lang="ts">
  import { Play, Trash2 } from '@lucide/svelte';
  import { manageApi } from '../services/manage';
  import { mediaApi } from '../services/media';
  import { playerApi } from '../services/player';
  import { playerStore } from '../stores/player.svelte';
  import { noticeStore } from '../stores/notice.svelte';
  import SongList from '../components/music/SongList.svelte';
  import type { Song } from '../types/music';

  interface Props {
    kind: 'played' | 'added';
  }
  let { kind }: Props = $props();

  let songs = $state<Song[]>([]);
  let loading = $state(true);
  let errorMsg = $state<string | null>(null);

  function withTimeout<T>(p: Promise<T>, ms: number, message: string): Promise<T> {
    return Promise.race([
      p,
      new Promise<T>((_, reject) => setTimeout(() => reject(new Error(message)), ms)),
    ]);
  }

  async function load() {
    loading = true;
    errorMsg = null;
    try {
      const data =
        kind === 'played'
          ? await withTimeout(manageApi.recentlyPlayed(100), 8000, '读取播放历史超时，请重试')
          : await withTimeout(manageApi.recentlyAdded(100), 8000, '读取最近添加超时，请重试');
      songs = Array.isArray(data) ? data : [];
      void hydrateCovers();
    } catch (e) {
      errorMsg = e instanceof Error ? e.message : String(e);
      songs = [];
    } finally {
      loading = false;
    }
  }

  async function hydrateCovers() {
    const remoteIds = songs
      .filter((s) => s.sourceType === 'remote' && s.remoteId)
      .map((s) => s.remoteId as string);
    if (remoteIds.length === 0) return;
    const map = await mediaApi
      .remoteCoverPaths(remoteIds)
      .catch(() => ({}) as Record<string, string>);
    if (!map || Object.keys(map).length === 0) return;
    songs = songs.map((s) => {
      const path = s.remoteId ? map[s.remoteId] : undefined;
      return path ? { ...s, coverPath: path } : s;
    });
    void mediaApi.prefetchRemoteCovers(120).catch(() => 0);
  }

  let autoRefreshedFor = $state<number | null>(null);

  // 边听边看：后端播放满 5 秒才写历史，这里在 6 秒后静默补一次
  $effect(() => {
    if (kind !== 'played') return;
    const id = playerStore.state.currentSongId;
    const pos = playerStore.state.positionMs;
    if (id === null || id === undefined) return;
    if (pos < 6_000 || autoRefreshedFor === id) return;
    autoRefreshedFor = id;
    setTimeout(() => void silentReload(), 400);
  });

  async function silentReload() {
    const data = await manageApi.recentlyPlayed(100).catch(() => null);
    if (!data) return;
    songs = data;
    errorMsg = null;
    void hydrateCovers();
  }

  async function clearHistory() {
    if (!confirm('确定清空全部播放历史？')) return;
    await playerApi.clearRecentPlays();
    await load();
  }

  function isRemote(song: Song) {
    return song.sourceType === 'remote' && !!song.remoteId;
  }

  async function playOne(song: Song) {
    try {
      if (isRemote(song)) await playerApi.playRemote(song.remoteId!);
      else await playerApi.playSong(song.id);
    } catch (e) {
      noticeStore.show(String(e));
    }
  }

  async function queueOne(song: Song) {
    try {
      if (isRemote(song)) await playerApi.queueAddRemote([song.remoteId!]);
      else await playerApi.queueAddLocal([song.id]);
    } catch (e) {
      noticeStore.show(String(e));
    }
  }

  async function playAll() {
    const first = songs.find((s) => !isRemote(s)) ?? songs[0];
    if (!first) return;
    if (isRemote(first)) {
      const ids = songs.filter(isRemote).map((s) => s.remoteId!);
      await playerApi.playRemoteIds(ids, first.remoteId ?? undefined);
    } else {
      await playerApi.playLocalIds(songs.filter((s) => !isRemote(s)).map((s) => s.id));
    }
  }

  // App 去掉了 {#key currentPage}：同组件换 kind 不再重挂载，
  // 必须自己响应 kind 变化重新加载（$effect 初始化时也会跑一次，等价 onMount）。
  $effect(() => {
    void kind;
    void load();
  });
</script>

<div class="page">
  <div class="page-head">
    <div class="page-head-left">
      <p class="page-desc">
        {#if kind === 'played'}
          共 {songs.length} 首 · 播放满 5 秒才会记入历史
        {:else}
          共 {songs.length} 首 · 按入库时间倒序
        {/if}
      </p>
    </div>
    <div class="page-actions">
      {#if kind === 'played' && songs.length > 0}
        <button class="btn" onclick={clearHistory}><Trash2 size={14} /> 清空历史</button>
      {/if}
      {#if songs.length > 0}
        <button class="btn primary" onclick={playAll}><Play size={14} fill="currentColor" /> 播放全部</button>
      {/if}
    </div>
  </div>

  {#if errorMsg}
    <div class="error-banner">
      <span>{errorMsg}</span>
      <button onclick={() => (errorMsg = null)} aria-label="关闭">×</button>
    </div>
  {/if}

  <SongList
    {songs}
    {loading}
    emptyText={kind === 'played' ? '还没有播放记录' : '还没有扫描到歌曲'}
    emptyDesc={kind === 'played'
      ? '开始播放喜欢的音乐，最近播放的歌曲会显示在这里。'
      : '到「本地音乐」添加目录并扫描后，新入库的歌曲会出现在这里。'}
    onplay={playOne}
    onqueue={queueOne}
  />
</div>
