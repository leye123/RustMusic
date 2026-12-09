<script lang="ts">
  import { onMount } from 'svelte';
  import { Play, Heart, ListMusic, ArrowRight, Sparkles } from '@lucide/svelte';
  import MediaTile from '../components/music/MediaTile.svelte';
  import { playerApi } from '../services/player';
  import { manageApi } from '../services/manage';
  import { mediaApi } from '../services/media';
  import type { Song } from '../types/music';

  interface Props {
    onnavigate: (id: string) => void;
  }
  let { onnavigate }: Props = $props();

  let recent = $state<Song[]>([]);
  let added = $state<Song[]>([]);
  let favorites = $state<Song[]>([]);
  let loading = $state(true);

  async function load() {
    loading = true;
    try {
      const [r, a, f] = await Promise.all([
        playerApi.recentlyPlayed(12).catch(() => [] as Song[]),
        manageApi.recentlyAdded(12).catch(() => [] as Song[]),
        manageApi.getFavorites('local').catch(() => [] as Song[]),
      ]);
      recent = r;
      added = a;
      favorites = f.slice(0, 12);
      void hydrateCovers();
    } finally {
      loading = false;
    }
  }

  /// 云端歌曲的封面不在 Song 里直接返回，需要按 remote_id 换本地缓存路径；
  /// 未缓存的只补一次有界下载，失败就保持默认占位图。
  async function hydrateCovers() {
    const ids = Array.from(
      new Set(
        [...recent, ...added, ...favorites]
          .filter((s) => s.sourceType === 'remote' && s.remoteId && !s.coverPath)
          .map((s) => s.remoteId as string),
      ),
    );
    if (ids.length === 0) return;
    const map = await mediaApi
      .remoteCoverPaths(ids, true)
      .catch(() => ({}) as Record<string, string>);
    if (!map || Object.keys(map).length === 0) return;
    const withCover = (list: Song[]) =>
      list.map((s) => {
        const path = s.remoteId ? map[s.remoteId] : undefined;
        return path && !s.coverPath ? { ...s, coverPath: path } : s;
      });
    recent = withCover(recent);
    added = withCover(added);
    favorites = withCover(favorites);
  }

  function play(song: Song) {
    if (song.sourceType === 'remote' && song.remoteId) {
      playerApi.playRemote(song.remoteId).catch(console.error);
    } else if (song.id > 0) {
      playerApi.playSong(song.id).catch(console.error);
    }
  }

  function playAll(list: Song[]) {
    const locals = list.filter((s) => s.sourceType === 'local' && s.id > 0).map((s) => s.id);
    const remotes = list.filter((s) => s.sourceType === 'remote' && s.remoteId).map((s) => s.remoteId!);
    if (locals.length > 0) {
      playerApi.playLocalIds(locals).catch(console.error);
      return;
    }
    if (remotes.length > 0) {
      playerApi.playRemoteIds(remotes).catch(console.error);
    }
  }

  onMount(load);
</script>

<div class="page">

  <!-- 快捷入口 -->
  <section class="quick">
    <button class="quick-card" onclick={() => onnavigate('recent')}>
      <span class="quick-icon"><Sparkles size={17} /></span>
      <span class="quick-text">
        <span class="quick-title">继续听</span>
        <span class="quick-sub">{recent.length > 0 ? '最近播放的歌曲' : '还没有播放记录'}</span>
      </span>
      <span class="quick-arrow"><ArrowRight size={15} /></span>
    </button>
    <button class="quick-card" onclick={() => onnavigate('favorites')}>
      <span class="quick-icon"><Heart size={17} /></span>
      <span class="quick-text">
        <span class="quick-title">我的收藏</span>
        <span class="quick-sub">{favorites.length > 0 ? `${favorites.length} 首收藏` : '还没有收藏歌曲'}</span>
      </span>
      <span class="quick-arrow"><ArrowRight size={15} /></span>
    </button>
    <button class="quick-card" onclick={() => onnavigate('playlists')}>
      <span class="quick-icon"><ListMusic size={17} /></span>
      <span class="quick-text">
        <span class="quick-title">我的歌单</span>
        <span class="quick-sub">整理你的音乐</span>
      </span>
      <span class="quick-arrow"><ArrowRight size={15} /></span>
    </button>
  </section>

  <!-- 最近播放 -->
  <section>
    <div class="section-head">
      <span class="section-title">最近播放</span>
      <div class="section-actions">
        {#if recent.length > 0}
          <button class="btn ghost sm" onclick={() => playAll(recent)}><Play size={13} fill="currentColor" /> 全部播放</button>
        {/if}
        <button class="btn ghost sm" onclick={() => onnavigate('recent')}>查看全部</button>
      </div>
    </div>
    {#if loading}
      <div class="loading-state">加载中…</div>
    {:else if recent.length === 0}
      <div class="empty-state">
        <span class="empty-title">还没有播放记录</span>
        <span class="empty-desc">播放一首歌，最近听过的内容会出现在这里。</span>
      </div>
    {:else}
      <div class="rail">
        {#each recent as song (song.sourceType + '-' + (song.remoteId ?? song.id))}
          <MediaTile {song} onplay={play} />
        {/each}
      </div>
    {/if}
  </section>

  <!-- 最近添加 -->
  <section>
    <div class="section-head">
      <span class="section-title">最近添加</span>
      <div class="section-actions">
        {#if added.length > 0}
          <button class="btn ghost sm" onclick={() => playAll(added)}><Play size={13} fill="currentColor" /> 全部播放</button>
        {/if}
        <button class="btn ghost sm" onclick={() => onnavigate('new')}>查看全部</button>
      </div>
    </div>
    {#if loading}
      <div class="loading-state">加载中…</div>
    {:else if added.length === 0}
      <div class="empty-state">
        <span class="empty-title">音乐库还是空的</span>
        <span class="empty-desc">到「本地音乐」添加一个目录并扫描，歌曲会自动入库。</span>
        <button class="btn primary" onclick={() => onnavigate('local')}>去添加音乐目录</button>
      </div>
    {:else}
      <div class="rail">
        {#each added as song (song.sourceType + '-' + (song.remoteId ?? song.id))}
          <MediaTile {song} onplay={play} />
        {/each}
      </div>
    {/if}
  </section>

  <!-- 我的收藏 -->
  <section>
    <div class="section-head">
      <span class="section-title">我的收藏</span>
      <div class="section-actions">
        <button class="btn ghost sm" onclick={() => onnavigate('favorites')}>查看全部</button>
      </div>
    </div>
    {#if loading}
      <div class="loading-state">加载中…</div>
    {:else if favorites.length === 0}
      <div class="empty-state">
        <span class="empty-title">还没有收藏</span>
        <span class="empty-desc">在歌曲上右键或点收藏按钮，就会出现在这里。</span>
      </div>
    {:else}
      <div class="rail">
        {#each favorites as song (song.sourceType + '-' + (song.remoteId ?? song.id))}
          <MediaTile {song} onplay={play} />
        {/each}
      </div>
    {/if}
  </section>
</div>

<style>
  .quick {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(220px, 1fr));
    gap: 14px;
  }
  .quick-card {
    display: flex;
    align-items: center;
    gap: 14px;
    padding: 16px;
    border: 1px solid var(--border-soft);
    border-radius: var(--r-xl);
    background: linear-gradient(180deg, var(--panel-2) 0%, var(--panel) 100%);
    color: var(--text);
    text-align: left;
    cursor: pointer;
    transition: transform var(--t-base) var(--ease), border-color var(--t-base) var(--ease),
      box-shadow var(--t-base) var(--ease);
  }
  .quick-card:hover {
    transform: translateY(-2px);
    border-color: var(--accent);
    box-shadow: 0 12px 28px rgba(0, 0, 0, 0.16);
  }
  .quick-icon {
    display: grid;
    place-items: center;
    width: 40px;
    height: 40px;
    border-radius: var(--r-lg);
    background: var(--accent-soft);
    color: var(--accent);
    flex-shrink: 0;
  }
  .quick-text {
    display: flex;
    flex-direction: column;
    gap: 3px;
    min-width: 0;
  }
  .quick-title {
    font-size: 14px;
    font-weight: 600;
  }
  .quick-sub {
    font-size: 12px;
    color: var(--text-muted);
  }
  .quick-arrow {
    margin-left: auto;
    color: var(--text-faint);
    transition: transform var(--t-base) var(--ease), color var(--t-base) var(--ease);
  }
  .quick-card:hover .quick-arrow {
    color: var(--accent);
    transform: translateX(3px);
  }
</style>
