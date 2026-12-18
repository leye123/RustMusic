<script lang="ts">
  import { onDestroy } from 'svelte';
  import { Play, Trash2, History, Clock3 } from '@lucide/svelte';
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
  let loadSeq = 0;
  let silentTimer: ReturnType<typeof setTimeout> | null = null;

  function withTimeout<T>(p: Promise<T>, ms: number, message: string): Promise<T> {
    let timer: ReturnType<typeof setTimeout> | null = null;
    const timeout = new Promise<T>((_, reject) => {
      timer = setTimeout(() => reject(new Error(message)), ms);
    });
    return Promise.race([p, timeout]).finally(() => {
      if (timer) clearTimeout(timer);
    });
  }

  async function load() {
    const seq = ++loadSeq;
    loading = true;
    errorMsg = null;
    try {
      const data =
        kind === 'played'
          ? await withTimeout(manageApi.recentlyPlayed(100), 8000, '读取播放历史超时，请重试')
          : await withTimeout(manageApi.recentlyAdded(100), 8000, '读取最近添加超时，请重试');
      if (seq !== loadSeq) return;
      songs = Array.isArray(data) ? data : [];
      void hydrateCovers(seq);
    } catch (e) {
      if (seq !== loadSeq) return;
      errorMsg = e instanceof Error ? e.message : String(e);
      songs = [];
    } finally {
      if (seq === loadSeq) loading = false;
    }
  }

  async function hydrateCovers(seq: number) {
    const remoteIds = songs
      .filter((s) => s.sourceType === 'remote' && s.remoteId)
      .map((s) => s.remoteId as string);
    if (remoteIds.length === 0) return;
    const map = await mediaApi
      .remoteCoverPaths(remoteIds)
      .catch(() => ({}) as Record<string, string>);
    if (seq !== loadSeq || !map || Object.keys(map).length === 0) return;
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
    if (silentTimer) clearTimeout(silentTimer);
    silentTimer = setTimeout(() => {
      silentTimer = null;
      void silentReload();
    }, 400);
  });

  async function silentReload() {
    const seq = ++loadSeq;
    const data = await manageApi.recentlyPlayed(100).catch(() => null);
    if (!data || seq !== loadSeq) return;
    songs = data;
    errorMsg = null;
    void hydrateCovers(seq);
  }

  onDestroy(() => {
    loadSeq += 1;
    if (silentTimer) clearTimeout(silentTimer);
  });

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
      if (isRemote(song)) await playerApi.playRemote(song.remoteId!, song.providerId);
      else await playerApi.playSong(song.id);
    } catch (e) {
      noticeStore.show(String(e));
    }
  }

  async function queueOne(song: Song) {
    try {
      if (isRemote(song)) await playerApi.queueAddRemote([song.remoteId!], song.providerId);
      else await playerApi.queueAddLocal([song.id]);
    } catch (e) {
      noticeStore.show(String(e));
    }
  }

  async function playAll() {
    const first = songs.find((s) => !isRemote(s)) ?? songs[0];
    if (!first) return;
    if (isRemote(first)) {
      const pid = first.providerId || 'kugou';
      const ids = songs
        .filter((s) => isRemote(s) && (s.providerId || 'kugou') === pid)
        .map((s) => s.remoteId!);
      await playerApi.playRemoteIds(ids, first.remoteId ?? undefined, pid);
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
  <div class="recent-hero" class:is-added={kind === 'added'}>
    <div class="recent-emblem">
      {#if kind === 'played'}<History size={22} />{:else}<Clock3 size={22} />{/if}
    </div>
    <div class="recent-copy">
      <span class="recent-kicker">{kind === 'played' ? 'RECENTLY PLAYED' : 'NEWLY ADDED'}</span>
      <h2 class="recent-title">{kind === 'played' ? '最近播放' : '最近添加'}</h2>
      <p class="page-desc t-num">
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

<style>
  .recent-hero {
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
    flex-wrap: wrap;
  }
  .recent-hero.is-added {
    background:
      radial-gradient(90% 160% at 0% 0%, var(--teal-soft) 0%, transparent 62%),
      linear-gradient(180deg, var(--panel-2) 0%, var(--panel) 100%);
  }
  .recent-emblem {
    width: 50px;
    height: 50px;
    border-radius: var(--r-lg);
    display: grid;
    place-items: center;
    background: linear-gradient(135deg, var(--accent) 0%, var(--accent-2) 100%);
    color: #ffffff;
    box-shadow: 0 10px 24px -10px var(--accent-glow);
    flex-shrink: 0;
  }
  .recent-hero.is-added .recent-emblem {
    background: linear-gradient(135deg, #0ea5e9 0%, #38bdf8 100%);
    box-shadow: 0 10px 24px -10px rgba(14, 165, 233, 0.55);
  }
  .recent-copy {
    min-width: 0;
    margin-right: auto;
  }
  .recent-kicker {
    font-size: 10px;
    font-weight: 750;
    letter-spacing: 0.14em;
    color: var(--accent);
  }
  .recent-hero.is-added .recent-kicker {
    color: var(--teal);
  }
  .recent-title {
    margin: 2px 0 0;
    font-size: 20px;
    font-weight: 750;
    letter-spacing: -0.02em;
  }
</style>
