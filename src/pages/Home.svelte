<script lang="ts">
  import { onMount } from 'svelte';
  import {
    Play, Heart, ListMusic, ArrowRight, Sparkles, Loader2, Disc3, Library, Music2, Shuffle,
  } from '@lucide/svelte';
  import MediaTile from '../components/music/MediaTile.svelte';
  import CoverImage from '../components/music/CoverImage.svelte';
  import { formatDuration } from '../types/music';
  import { playerApi } from '../services/player';
  import { manageApi } from '../services/manage';
  import { noticeStore } from '../stores/notice.svelte';
  import { playerStore } from '../stores/player.svelte';
  import { mediaApi } from '../services/media';
  import type { Song } from '../types/music';

  interface Props {
    onnavigate: (id: string) => void;
    onopenNowPlaying?: () => void;
    onopenCloudShuffle?: () => void;
  }
  let { onnavigate, onopenNowPlaying, onopenCloudShuffle }: Props = $props();

  const ps = $derived(playerStore.state);
  const currentSongId = $derived(ps.currentSongId);
  const currentCover = $derived(playerStore.currentCover);

  let recent = $state<Song[]>([]);
  let added = $state<Song[]>([]);
  let favorites = $state<Song[]>([]);
  let loading = $state(true);

  const greeting = (() => {
    const h = new Date().getHours();
    if (h < 6) return '夜深了';
    if (h < 12) return '早上好';
    if (h < 18) return '下午好';
    return '晚上好';
  })();

  // 焦点展示曲目：优先当前播放，其次最近听过，再次最近添加
  const spotlightSong = $derived(recent[0] ?? added[0] ?? null);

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
      playerApi.playRemote(song.remoteId, song.providerId).catch((e) => noticeStore.show(String(e)));
    } else if (song.id > 0) {
      playerApi.playSong(song.id).catch((e) => noticeStore.show(String(e)));
    }
  }

  function playAll(list: Song[]) {
    const locals = list.filter((s) => s.sourceType === 'local' && s.id > 0).map((s) => s.id);
    if (locals.length > 0) {
      playerApi.playLocalIds(locals).catch(console.error);
      return;
    }
    const firstRemote = list.find((s) => s.sourceType === 'remote' && s.remoteId);
    if (firstRemote) {
      const pid = firstRemote.providerId || 'kugou';
      const remotes = list
        .filter((s) => s.sourceType === 'remote' && s.remoteId && (s.providerId || 'kugou') === pid)
        .map((s) => s.remoteId!);
      if (remotes.length > 0) {
        playerApi.playRemoteIds(remotes, remotes[0], pid).catch(console.error);
      }
    }
  }

  onMount(load);
</script>

<div class="page home">
  <!-- 顶部 Bento 视觉主舞台 -->
  <section class="hero-bento">
    <div class="hero-main">
      <span class="hero-kicker">RUSTMUSIC STUDIO</span>
      <h2 class="hero-title">{greeting}，开启你的音乐时刻</h2>
      <p class="hero-sub">
        {#if loading}
          正在读取本地与云端音乐库…
        {:else}
          最近听过 {recent.length} 首 · 最近入库 {added.length} 首 · 本地收藏 {favorites.length} 首
        {/if}
      </p>
      <div class="hero-cta">
        {#if recent.length > 0}
          <button class="btn primary" onclick={() => playAll(recent)}>
            <Play size={14} fill="currentColor" /> 继续聆听
          </button>
        {:else if added.length > 0}
          <button class="btn primary" onclick={() => playAll(added)}>
            <Play size={14} fill="currentColor" /> 播放最近添加
          </button>
        {:else}
          <button class="btn primary" onclick={() => onnavigate('local')}>
            <Library size={14} /> 导入本地音乐
          </button>
        {/if}
        {#if onopenCloudShuffle}
          <button class="btn shuffle-cta" onclick={() => onopenCloudShuffle?.()}>
            <Shuffle size={14} /> 云端随机播放
          </button>
        {/if}
        <button class="btn" onclick={() => onnavigate('local')}>
          浏览音乐库
        </button>
      </div>
    </div>

    <!-- 右侧 Spotlight 聚焦卡 -->
    {#if ps.currentSongTitle}
      <button type="button" class="spotlight" onclick={() => onopenNowPlaying?.()}>
        <div class="spot-cover">
          {#if currentCover}
            <img src={currentCover} alt="" decoding="async" />
          {:else}
            <Disc3 size={28} strokeWidth={1.4} />
          {/if}
        </div>
        <div class="spot-body">
          <span class="spot-tag" class:playing={ps.playing}>
            <span class="spot-dot"></span>
            {ps.playing ? '正在播放' : '上次暂停'}
          </span>
          <p class="spot-title truncate">{ps.currentSongTitle}</p>
          <p class="spot-artist truncate">{ps.currentSongArtist || '未知艺术家'}</p>
          <span class="spot-hint">进入沉浸播放页 <ArrowRight size={12} /></span>
        </div>
      </button>
    {:else if spotlightSong}
      <button type="button" class="spotlight" onclick={() => play(spotlightSong)}>
        <div class="spot-cover">
          <CoverImage
            path={spotlightSong.coverPath}
            url={spotlightSong.coverUrl}
            size={0}
            radius="var(--r-md)"
          />
        </div>
        <div class="spot-body">
          <span class="spot-tag">快速续播</span>
          <p class="spot-title truncate">{spotlightSong.title}</p>
          <p class="spot-artist truncate">{spotlightSong.artist || '未知艺术家'}</p>
          <span class="spot-hint"><Play size={12} fill="currentColor" /> 立即播放</span>
        </div>
      </button>
    {:else}
      <button type="button" class="spotlight empty" onclick={() => onnavigate('local')}>
        <div class="spot-cover"><Music2 size={26} strokeWidth={1.4} /></div>
        <div class="spot-body">
          <span class="spot-tag">准备就绪</span>
          <p class="spot-title">还没有曲目</p>
          <p class="spot-artist">添加本地文件夹或连接酷狗账号</p>
          <span class="spot-hint">去配置音乐目录 <ArrowRight size={12} /></span>
        </div>
      </button>
    {/if}
  </section>

  <!-- 快捷入口 Bento 三联卡 -->
  <section class="quick">
    <button class="quick-card tone-indigo" onclick={() => onnavigate('recent')}>
      <span class="quick-icon"><Sparkles size={18} /></span>
      <span class="quick-text">
        <span class="quick-title">继续听</span>
        <span class="quick-sub">{recent.length > 0 ? `${recent.length} 首最近播放` : '还没有播放记录'}</span>
      </span>
      <span class="quick-arrow"><ArrowRight size={15} /></span>
    </button>
    <button class="quick-card tone-rose" onclick={() => onnavigate('favorites')}>
      <span class="quick-icon"><Heart size={18} /></span>
      <span class="quick-text">
        <span class="quick-title">我的收藏</span>
        <span class="quick-sub">{favorites.length > 0 ? `${favorites.length} 首精选曲目` : '还没有收藏歌曲'}</span>
      </span>
      <span class="quick-arrow"><ArrowRight size={15} /></span>
    </button>
    <button class="quick-card tone-teal" onclick={() => onnavigate('playlists')}>
      <span class="quick-icon"><ListMusic size={18} /></span>
      <span class="quick-text">
        <span class="quick-title">我的歌单</span>
        <span class="quick-sub">按心情整理你的音乐</span>
      </span>
      <span class="quick-arrow"><ArrowRight size={15} /></span>
    </button>
  </section>

  <!-- 最近播放（唱片墙） -->
  <section>
    <div class="section-head">
      <span class="section-title">最近播放</span>
      {#if recent.length > 0}<span class="chip">{recent.length}</span>{/if}
      <div class="section-actions">
        {#if recent.length > 0}
          <button class="btn ghost sm" onclick={() => playAll(recent)}><Play size={13} fill="currentColor" /> 全部播放</button>
        {/if}
        <button class="btn ghost sm" onclick={() => onnavigate('recent')}>查看全部</button>
      </div>
    </div>
    {#if loading}
      <div class="loading-state"><Loader2 size={15} class="rm-spin" /> 加载中…</div>
    {:else if recent.length === 0}
      <div class="empty-state">
        <span class="empty-title">还没有播放记录</span>
        <span class="empty-desc">播放一首歌，最近听过的专辑封面会陈列在这里。</span>
      </div>
    {:else}
      <div class="rail">
        {#each recent as song (song.sourceType + '-' + (song.remoteId ?? song.id))}
          <MediaTile {song} onplay={play} />
        {/each}
      </div>
    {/if}
  </section>

  <!-- 最近添加（双列现代卡片矩阵） -->
  <section>
    <div class="section-head">
      <span class="section-title">最近添加</span>
      {#if added.length > 0}<span class="chip">{added.length}</span>{/if}
      <div class="section-actions">
        {#if added.length > 0}
          <button class="btn ghost sm" onclick={() => playAll(added)}><Play size={13} fill="currentColor" /> 全部播放</button>
        {/if}
        <button class="btn ghost sm" onclick={() => onnavigate('new')}>查看全部</button>
      </div>
    </div>
    {#if loading}
      <div class="loading-state"><Loader2 size={15} class="rm-spin" /> 加载中…</div>
    {:else if added.length === 0}
      <div class="empty-state">
        <span class="empty-title">音乐库还是空的</span>
        <span class="empty-desc">到「本地音乐」添加一个目录并扫描，歌曲会自动入库。</span>
        <button class="btn primary" onclick={() => onnavigate('local')}>去添加音乐目录</button>
      </div>
    {:else}
      <div class="added-grid">
        {#each added as song (song.sourceType + '-' + (song.remoteId ?? song.id))}
          {@const isCurrent = song.id === currentSongId}
          <button
            class="added-card"
            class:is-current={isCurrent}
            onclick={() => play(song)}
            type="button"
          >
            <div class="added-cover">
              <CoverImage path={song.coverPath} url={song.coverUrl} size={46} radius="var(--r-sm)" />
              <span class="added-play" aria-hidden="true">
                {#if isCurrent}
                  <span class="equalizer" class:paused={!ps.playing}>
                    <span></span><span></span><span></span>
                  </span>
                {:else}
                  <Play size={14} fill="currentColor" />
                {/if}
              </span>
            </div>
            <div class="added-info">
              <span class="added-title truncate">{song.title}</span>
              <span class="added-artist truncate">{song.artist || '未知艺术家'}</span>
            </div>
            <span class="added-time t-num">{formatDuration(song.duration)}</span>
          </button>
        {/each}
      </div>
    {/if}
  </section>
</div>

<style>
  .home {
    gap: 24px;
  }

  /* 顶部 Bento 主舞台 */
  .hero-bento {
    display: grid;
    grid-template-columns: minmax(0, 1.55fr) minmax(270px, 1fr);
    gap: 14px;
  }
  .hero-main {
    position: relative;
    padding: 24px 26px;
    border-radius: var(--r-xl);
    border: 1px solid var(--border-soft);
    background:
      radial-gradient(95% 145% at 0% 0%, var(--accent-soft-2) 0%, transparent 58%),
      radial-gradient(70% 110% at 100% 100%, var(--teal-soft) 0%, transparent 62%),
      linear-gradient(180deg, var(--panel-2) 0%, var(--panel) 100%);
    box-shadow: var(--rim), var(--card-shadow);
    display: flex;
    flex-direction: column;
    justify-content: center;
  }
  .hero-kicker {
    font-size: 10px;
    font-weight: 750;
    letter-spacing: 0.14em;
    color: var(--accent);
  }
  .hero-title {
    margin: 8px 0 0;
    font-size: var(--fs-display);
    font-weight: 750;
    letter-spacing: -0.03em;
    line-height: 1.18;
  }
  .hero-sub {
    margin: 8px 0 0;
    font-size: 12.5px;
    color: var(--text-muted);
    font-variant-numeric: tabular-nums;
  }
  .hero-cta {
    display: flex;
    align-items: center;
    gap: 10px;
    margin-top: 18px;
    flex-wrap: wrap;
  }
  .shuffle-cta {
    border-color: var(--accent-border);
    background: var(--accent-soft);
    color: var(--accent);
  }
  .shuffle-cta:hover {
    background: var(--accent-soft-2);
    border-color: var(--accent);
  }

  /* 右侧 Spotlight 聚焦卡 */
  .spotlight {
    display: flex;
    align-items: center;
    gap: 16px;
    padding: 18px 20px;
    border-radius: var(--r-xl);
    border: 1px solid var(--border-soft);
    background:
      radial-gradient(100% 130% at 100% 0%, var(--rose-soft) 0%, transparent 62%),
      linear-gradient(180deg, var(--panel-2) 0%, var(--panel) 100%);
    box-shadow: var(--rim), var(--card-shadow);
    color: var(--text);
    text-align: left;
    cursor: pointer;
    min-width: 0;
    transition: transform var(--t-base) var(--ease), border-color var(--t-base) var(--ease),
      box-shadow var(--t-base) var(--ease);
  }
  .spotlight:hover {
    transform: translateY(-2px);
    border-color: var(--border);
    box-shadow: var(--rim), var(--card-shadow-hover);
  }
  .spotlight:active {
    transform: scale(0.985);
  }
  .spot-cover {
    width: 96px;
    height: 96px;
    flex-shrink: 0;
    border-radius: var(--r-md);
    overflow: hidden;
    display: grid;
    place-items: center;
    background: var(--panel-hover);
    color: var(--text-faint);
    border: 1px solid var(--border-soft);
    box-shadow: 0 12px 26px -10px rgba(0, 0, 0, 0.45);
  }
  .spot-cover img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    display: block;
  }
  .spot-body {
    min-width: 0;
    flex: 1;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .spot-tag {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    font-size: 10.5px;
    font-weight: 700;
    letter-spacing: 0.06em;
    color: var(--text-faint);
  }
  .spot-tag.playing {
    color: var(--accent);
  }
  .spot-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: currentColor;
  }
  .spot-title {
    margin: 2px 0 0;
    font-size: 16px;
    font-weight: 700;
    letter-spacing: -0.015em;
    line-height: 1.25;
  }
  .spot-artist {
    margin: 0;
    font-size: 12.5px;
    color: var(--text-muted);
  }
  .spot-hint {
    margin-top: 8px;
    display: inline-flex;
    align-items: center;
    gap: 5px;
    font-size: 11.5px;
    font-weight: 600;
    color: var(--accent);
  }

  /* 快捷入口三联 Bento 卡 */
  .quick {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 14px;
  }
  .quick-card {
    display: flex;
    align-items: center;
    gap: 14px;
    padding: 15px 16px;
    border: 1px solid var(--border-soft);
    border-radius: var(--r-lg);
    background: var(--panel);
    box-shadow: var(--rim), var(--card-shadow);
    color: var(--text);
    text-align: left;
    cursor: pointer;
    transition: transform var(--t-base) var(--ease), border-color var(--t-base) var(--ease),
      box-shadow var(--t-base) var(--ease);
  }
  .quick-card:hover {
    transform: translateY(-2px);
    border-color: var(--border);
    box-shadow: var(--rim), var(--card-shadow-hover);
  }
  .quick-card:active {
    transform: scale(0.985);
  }
  .quick-card.tone-indigo {
    background: radial-gradient(80% 140% at 0% 0%, var(--accent-soft) 0%, transparent 65%), var(--panel);
  }
  .quick-card.tone-rose {
    background: radial-gradient(80% 140% at 0% 0%, var(--rose-soft) 0%, transparent 65%), var(--panel);
  }
  .quick-card.tone-teal {
    background: radial-gradient(80% 140% at 0% 0%, var(--teal-soft) 0%, transparent 65%), var(--panel);
  }
  .quick-icon {
    display: grid;
    place-items: center;
    width: 42px;
    height: 42px;
    border-radius: var(--r-md);
    flex-shrink: 0;
  }
  .tone-indigo .quick-icon {
    background: var(--accent-soft);
    color: var(--accent);
  }
  .tone-rose .quick-icon {
    background: var(--rose-soft);
    color: var(--rose);
  }
  .tone-teal .quick-icon {
    background: var(--teal-soft);
    color: var(--teal);
  }
  .quick-text {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }
  .quick-title {
    font-size: 14px;
    font-weight: 650;
  }
  .quick-sub {
    font-size: 12px;
    color: var(--text-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .quick-arrow {
    margin-left: auto;
    color: var(--text-faint);
    transition: transform var(--t-base) var(--ease), color var(--t-base) var(--ease);
  }
  .quick-card:hover .quick-arrow {
    color: var(--text);
    transform: translateX(3px);
  }

  /* 最近添加：双列卡片网格 */
  .added-grid {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 10px;
  }
  .added-card {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 9px 12px;
    border-radius: var(--r-md);
    border: 1px solid var(--border-soft);
    background: var(--panel);
    box-shadow: var(--rim);
    color: var(--text);
    text-align: left;
    cursor: pointer;
    min-width: 0;
    transition: background var(--t-fast) var(--ease), border-color var(--t-fast) var(--ease),
      transform var(--t-fast) var(--ease);
  }
  .added-card:hover {
    background: var(--panel-hover);
    border-color: var(--border);
  }
  .added-card:active {
    transform: scale(0.99);
  }
  .added-card.is-current {
    background: var(--accent-soft);
    border-color: var(--accent-border);
  }
  .added-card.is-current .added-title {
    color: var(--accent);
    font-weight: 650;
  }
  .added-cover {
    position: relative;
    flex-shrink: 0;
  }
  .added-play {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    border-radius: var(--r-sm);
    background: rgba(10, 12, 18, 0.56);
    color: #ffffff;
    opacity: 0;
    transition: opacity var(--t-fast) var(--ease);
  }
  .added-card:hover .added-play,
  .added-card.is-current .added-play {
    opacity: 1;
  }
  .added-info {
    min-width: 0;
    flex: 1;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .added-title {
    font-size: 13.5px;
    font-weight: 600;
  }
  .added-artist {
    font-size: 12px;
    color: var(--text-muted);
  }
  .added-time {
    font-size: 11.5px;
    color: var(--text-faint);
    flex-shrink: 0;
  }

  @media (max-width: 960px) {
    .hero-bento {
      grid-template-columns: 1fr;
    }
    .quick {
      grid-template-columns: 1fr;
    }
    .added-grid {
      grid-template-columns: 1fr;
    }
  }
</style>
