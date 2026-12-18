<script lang="ts">
  import { onMount } from 'svelte';
  import { listen } from '@tauri-apps/api/event';
  import {
    Disc3,
    ShieldAlert,
    Info,
    RefreshCw,
    PlugZap,
    ListChecks,
    Heart,
    Search,
    Loader2,
    ListPlus,
    Play,
    SlidersHorizontal,
  } from '@lucide/svelte';
  import LoginPanel from '../components/LoginPanel.svelte';
  import SongList from '../components/music/SongList.svelte';
  import { playerApi } from '../services/player';
  import { manageApi } from '../services/manage';
  import { systemApi } from '../services/system';
  import type { Song } from '../types/music';
  import {
    providerApi,
    type ProviderSummary,
    type AuthorizationStatus,
    type SyncReport,
    type RemoteTrack,
    type RemotePlaylist,
  } from '../services/provider';
  import { CAPABILITY_LABELS, STATUS_LABELS, type CapabilityStatus } from '../types/provider';

  let provider = $state<ProviderSummary | null>(null);
  let status = $state<AuthorizationStatus>('disconnected');
  let syncHistory = $state<SyncReport[]>([]);
  let remoteFavorites = $state<RemoteTrack[]>([]);
  let remotePlaylists = $state<RemotePlaylist[]>([]);
  let loading = $state(true);
  let actionError = $state<string | null>(null);
  let actionPending = $state(false);
  let syncing = $state(false);
  let syncInfo = $state<string | null>(null);
  let syncProgress = $state<{ done: number; total: number; name: string } | null>(null);

  // ---- 网易云云端播放音质 ----
  const qualityOptions = [
    { value: '128', label: '标准 128k', desc: 'standard 标准音质，加载最快' },
    { value: '320', label: '极高 320k', desc: 'exhigh 极高音质' },
    { value: 'flac', label: '无损 FLAC', desc: 'lossless 无损音质（需黑胶 VIP）' },
    { value: 'high', label: 'Hi-Res', desc: 'hires 高解析度优先，不支持自动降级' },
  ];
  let neteaseQuality = $state('128');
  let qualitySaving = $state(false);

  async function selectQuality(q: string) {
    if (qualitySaving || q === neteaseQuality) return;
    qualitySaving = true;
    actionError = null;
    try {
      const actual = await systemApi.setNeteaseAudioQuality(q);
      neteaseQuality = actual;
      const opt = qualityOptions.find((o) => o.value === actual);
      syncInfo = `网易云端播放音质已切换为「${opt?.label ?? actual}」，下次播放或切歌时生效`;
    } catch (e) {
      actionError = extractError(e);
    } finally {
      qualitySaving = false;
    }
  }

  // ---- 歌曲搜索 ----
  let searchQuery = $state('');
  let searchResults = $state<RemoteTrack[]>([]);
  let searchFeeFilter = $state<'all' | 'free' | 'vip'>('all');
  let searchLoading = $state(false);
  let searchError = $state<string | null>(null);
  let searchSeq = 0;

  const searchSongs = $derived.by(() => {
    const all = searchResults.map(toSong);
    if (searchFeeFilter === 'free') return all.filter((s) => s.feeType === 'free');
    if (searchFeeFilter === 'vip') return all.filter((s) => s.feeType === 'vip' || s.feeType === 'paid');
    return all;
  });

  function toSong(t: RemoteTrack, index: number): Song {
    return {
      id: -3_000_000 - index,
      title: t.title,
      artist: t.artist,
      album: t.album,
      duration: t.duration,
      coverPath: null,
      coverUrl: t.coverUrl,
      sourceType: 'remote',
      providerId: 'netease',
      remoteId: t.remoteId,
      feeType: t.feeType ?? null,
      localPath: null,
      fileMtime: null,
      fileSize: null,
      createdAt: t.addedAt ?? t.syncedAt,
    };
  }

  async function doSearch() {
    const keyword = searchQuery.trim();
    if (!keyword) return;
    const seq = ++searchSeq;
    searchLoading = true;
    searchError = null;
    try {
      const res = await providerApi.searchNeteaseSongs(keyword, 40);
      if (seq !== searchSeq) return;
      searchResults = res;
      if (searchResults.length === 0) {
        searchError = '没有找到匹配的网易云歌曲';
      }
    } catch (e) {
      if (seq !== searchSeq) return;
      searchError = extractError(e);
      searchResults = [];
    } finally {
      if (seq === searchSeq) searchLoading = false;
    }
  }

  async function playFromSearch(startRemoteId?: string) {
    const list = searchSongs.map((s) => s.remoteId).filter((id): id is string => !!id);
    if (list.length === 0) return;
    try {
      await playerApi.playRemoteIds(list, startRemoteId ?? list[0], 'netease');
      searchError = null;
    } catch (e) {
      searchError = extractError(e);
    }
  }

  async function queueResults() {
    const list = searchSongs.map((s) => s.remoteId).filter((id): id is string => !!id);
    if (list.length === 0) return;
    try {
      await playerApi.queueAddRemote(list, 'netease');
      searchError = null;
    } catch (e) {
      searchError = extractError(e);
    }
  }

  async function loadCloudData() {
    const [favs, lists] = await Promise.all([
      providerApi.remoteFavorites('netease').catch(() => [] as RemoteTrack[]),
      providerApi.remotePlaylists('netease').catch(() => [] as RemotePlaylist[]),
    ]);
    remoteFavorites = favs;
    remotePlaylists = lists;
  }

  async function load() {
    loading = true;
    try {
      const list = await providerApi.listProviders();
      provider = list.find((p) => p.providerId === 'netease') ?? null;
      if (provider) {
        status = await providerApi.getStatus('netease');
        syncHistory = await providerApi.syncHistory('netease');
      }
      await loadCloudData();
      const s = await systemApi.getSettings().catch(() => null);
      if (s?.neteaseAudioQuality) neteaseQuality = s.neteaseAudioQuality;
    } catch (e) {
      actionError = String(e);
    } finally {
      loading = false;
    }
  }

  async function logout() {
    actionPending = true;
    try {
      await providerApi.logout('netease');
      await load();
    } catch (e) {
      actionError = extractError(e);
    } finally {
      actionPending = false;
    }
  }

  async function sync() {
    actionError = null;
    syncInfo = null;
    syncing = true;
    syncProgress = { done: 0, total: 0, name: '' };
    try {
      const rep = await providerApi.syncNetease();
      await loadCloudData();
      syncInfo = `同步完成：我喜欢的音乐 ${remoteFavorites.length} 首，歌单 ${remotePlaylists.length} 个（新增 ${rep.added} · 更新 ${rep.updated} · 失效 ${rep.removed}）`;
    } catch (e) {
      actionError = extractError(e);
    } finally {
      syncing = false;
      syncProgress = null;
      syncHistory = await providerApi.syncHistory('netease').catch(() => syncHistory);
    }
  }

  function extractError(e: unknown): string {
    if (e && typeof e === 'object') {
      const obj = e as { message?: string; code?: string };
      return obj.message || obj.code || String(e);
    }
    return String(e);
  }

  function statusClass(s: CapabilityStatus): string {
    return `status-${s}`;
  }

  onMount(() => {
    let disposed = false;
    let unlistenSync: (() => void) | null = null;
    void load();
    const refresh = () => {
      if (!disposed) void load();
    };
    window.addEventListener('netease-session-changed', refresh);
    listen<{ providerId?: string; done: number; total: number; name: string }>(
      'sync-progress',
      (e) => {
        if (disposed) return;
        if (e.payload.providerId !== 'netease') return;
        syncProgress = {
          done: e.payload.done ?? 0,
          total: e.payload.total ?? 0,
          name: e.payload.name ?? '',
        };
      },
    )
      .then((un) => {
        if (disposed) un();
        else unlistenSync = un;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      window.removeEventListener('netease-session-changed', refresh);
      unlistenSync?.();
    };
  });
</script>

<div class="page netease-page">
  <section class="card account-card">
    <div class="account-head">
      <div class="brand">
        <div class="brand-icon"><Disc3 size={26} /></div>
        <div>
          <h2>网易云音乐</h2>
          <p>原生直连 · 二维码扫码登录与云端歌单</p>
        </div>
      </div>
      <span class="conn-badge" class:connected={status === 'connected'}>
        {status === 'connected' ? '已连接' : '未连接'}
      </span>
    </div>

    {#if actionError}
      <div class="notice error">
        <ShieldAlert size={16} />
        <span>{actionError}</span>
      </div>
    {/if}
    {#if syncInfo}
      <div class="notice">
        <Info size={16} />
        <span>{syncInfo}</span>
      </div>
    {/if}

    {#if status === 'connected'}
      <div class="connected-info">
        <p>账号状态：已连接（非 VIP 账号遇到 VIP 歌曲会自动跳过播放下一首，直到歌单结束）</p>
        <p class="muted">
          已同步「我喜欢的音乐」 {remoteFavorites.length} 首、云歌单 {remotePlaylists.length} 个。
        </p>
        {#if syncing && syncProgress && syncProgress.total > 0}
          <p class="muted">
            正在读取歌单 {syncProgress.done}/{syncProgress.total}{syncProgress.name
              ? `：${syncProgress.name}`
              : ''}
          </p>
        {/if}
        <div class="btn-row">
          <button class="btn primary" onclick={sync} disabled={syncing}>
            <RefreshCw size={14} />
            {#if syncing}
              {syncProgress && syncProgress.total > 0
                ? `同步中 ${syncProgress.done}/${syncProgress.total}`
                : '正在同步…'}
            {:else}立即同步{/if}
          </button>
          <button class="btn" onclick={logout} disabled={actionPending}>退出登录</button>
        </div>
      </div>
    {:else}
      <div class="notice">
        <Info size={16} />
        <span>
          通过下方二维码扫码登录网易云账号后，即可同步「我喜欢的音乐」与全部歌单并在线播放。
        </span>
      </div>
    {/if}

    <div class="quality-bar">
      <div class="quality-meta">
        <span class="quality-label"><SlidersHorizontal size={14} /> 云端播放音质</span>
        <span class="muted">权益不支持高音质时自动逐级回退，可在「设置 → 音频输出」同步管理</span>
      </div>
      <div class="seg-tabs" role="radiogroup" aria-label="网易云端播放音质">
        {#each qualityOptions as opt (opt.value)}
          <button
            type="button"
            role="radio"
            aria-checked={neteaseQuality === opt.value}
            class:active={neteaseQuality === opt.value}
            disabled={qualitySaving}
            title={opt.desc}
            onclick={() => selectQuality(opt.value)}
          >{opt.label}</button>
        {/each}
      </div>
    </div>
  </section>

  <!-- 网易云歌曲搜索 -->
  <section class="card">
    <div class="cap-head"><Search size={17} /><h3>搜索网易云歌曲</h3></div>
    <div class="search-row">
      <input
        class="field search-input"
        type="text"
        placeholder="输入歌名、歌手或专辑"
        bind:value={searchQuery}
        onkeydown={(e) => {
          if (e.key === 'Enter') doSearch();
        }}
      />
      <button class="btn primary" onclick={doSearch} disabled={searchLoading || !searchQuery.trim()}>
        {#if searchLoading}<Loader2 size={14} class="rm-spin" />{:else}<Search size={14} />{/if}
        {searchLoading ? '搜索中…' : '搜索'}
      </button>
      {#if searchSongs.length > 0}
        <button class="btn" onclick={() => playFromSearch()}>
          <Play size={14} fill="currentColor" /> 播放全部
        </button>
        <button class="btn" onclick={queueResults}><ListPlus size={14} /> 全部入队</button>
      {/if}
    </div>
    {#if searchError}
      <p class="search-error">{searchError}</p>
    {/if}
    {#if searchResults.length > 0}
      <div class="search-meta-bar">
        <p class="muted search-tip">
          共 {searchResults.length} 首（当前显示 {searchSongs.length} 首）；双击播放，非 VIP 遇到 VIP 曲目将自动跳下一首。
        </p>
        <div class="seg-tabs">
          <button class:active={searchFeeFilter === 'all'} onclick={() => (searchFeeFilter = 'all')}>全部</button>
          <button class:active={searchFeeFilter === 'free'} onclick={() => (searchFeeFilter = 'free')}>免费</button>
          <button class:active={searchFeeFilter === 'vip'} onclick={() => (searchFeeFilter = 'vip')}>VIP / 付费</button>
        </div>
      </div>
      <SongList
        songs={searchSongs}
        onplay={(song) => {
          if (song.remoteId) void playFromSearch(song.remoteId);
        }}
        onqueue={(song) => {
          if (song.remoteId) {
            void playerApi.queueAddRemote([song.remoteId], 'netease').catch((e) => {
              searchError = extractError(e);
            });
          }
        }}
        onfavorite={async (song) => {
          try {
            const res = await manageApi.favoriteSongs([song]);
            syncInfo = res.added > 0 ? `已收藏：${song.title}` : `已在收藏中：${song.title}`;
          } catch (e) {
            actionError = `收藏失败：${String(e)}`;
          }
        }}
      />
    {/if}
  </section>

  <!-- 二维码扫码登录 -->
  <section class="card">
    <div class="cap-head"><PlugZap size={17} /><h3>账号登录（二维码扫码）</h3></div>
    <p class="muted" style="margin-bottom:14px">
      使用网易云音乐手机 App 扫码确认即可登录，登录成功后自动同步「我喜欢的音乐」与全部歌单。
    </p>
    <LoginPanel provider="netease" />
  </section>

  <section class="card cap-card">
    <div class="cap-head"><ListChecks size={17} /><h3>平台能力说明</h3></div>
    {#if provider}
      <div class="cap-list">
        {#each provider.capabilities as cap (cap.capability)}
          <div class="cap-row">
            <span class="cap-name">{CAPABILITY_LABELS[cap.capability]}</span>
            <span class="cap-status {statusClass(cap.status)}">{STATUS_LABELS[cap.status]}</span>
            <span class="cap-reason">{cap.reason}</span>
          </div>
        {/each}
      </div>
    {:else if loading}
      <p class="muted">加载中…</p>
    {/if}
  </section>

  <section class="card">
    <div class="cap-head"><Heart size={17} /><h3>我喜欢的音乐 / 云歌单</h3></div>
    {#if remoteFavorites.length === 0 && remotePlaylists.length === 0}
      <p class="muted">
        还没有同步到网易云数据。扫码登录后点击上方「立即同步」，即可在「我的收藏 → 云平台收藏 → 网易云音乐」中浏览和播放全部歌单。
      </p>
    {:else}
      <p class="muted">
        「我喜欢的音乐」共 {remoteFavorites.length} 首；云歌单 {remotePlaylists.length} 个。
      </p>
      {#if remotePlaylists.length > 0}
        <div class="cap-list">
          {#each remotePlaylists as pl (pl.remoteId)}
            <div class="cap-row">
              <span class="cap-name">{pl.name}</span>
              <span class="cap-status status-supported">{pl.trackCount} 首</span>
              <span class="cap-reason">{new Date(pl.syncedAt * 1000).toLocaleString()} 同步</span>
            </div>
          {/each}
        </div>
      {/if}
    {/if}
  </section>

  <section class="card">
    <div class="cap-head"><RefreshCw size={17} /><h3>最近同步</h3></div>
    {#if syncHistory.length === 0}
      <p class="muted">尚无同步记录。</p>
    {:else}
      <div class="cap-list">
        {#each syncHistory as rec (rec.startedAt)}
          <div class="cap-row sync-row">
            <span
              class="cap-status"
              class:status-supported={rec.status === 'success'}
              class:status-unsupported={rec.status !== 'success'}
            >
              {rec.status === 'success' ? '成功' : '失败'}
            </span>
            <span class="muted">{new Date(rec.startedAt * 1000).toLocaleString()}</span>
            <span class="muted">
              新增 {rec.added} · 更新 {rec.updated} · 失效 {rec.removed}{rec.error ? ` · ${rec.error}` : ''}
            </span>
          </div>
        {/each}
      </div>
    {/if}
  </section>
</div>

<style>
  .netease-page {
    max-width: 980px;
    gap: 18px;
  }
  .account-card {
    display: flex;
    flex-direction: column;
    gap: 16px;
  }
  .account-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
  }
  .brand {
    display: flex;
    align-items: center;
    gap: 14px;
  }
  .brand-icon {
    width: 48px;
    height: 48px;
    border-radius: var(--r-md);
    display: grid;
    place-items: center;
    background: linear-gradient(135deg, rgba(225, 29, 72, 0.2), rgba(244, 63, 94, 0.14));
    border: 1px solid rgba(244, 63, 94, 0.35);
    color: var(--rose);
  }
  .brand h2 {
    margin: 0;
    font-size: 18px;
    font-weight: 700;
    letter-spacing: -0.02em;
  }
  .brand p {
    margin: 2px 0 0;
    font-size: 12.5px;
    color: var(--text-muted);
  }
  .conn-badge {
    padding: 4px 12px;
    border-radius: var(--r-full);
    font-size: 12px;
    font-weight: 600;
    background: var(--panel-hover);
    border: 1px solid var(--border-soft);
    color: var(--text-muted);
  }
  .conn-badge.connected {
    background: var(--success-soft);
    border-color: var(--success-border);
    color: var(--success-text);
  }
  .notice {
    display: flex;
    align-items: flex-start;
    gap: 9px;
    padding: 11px 14px;
    border-radius: var(--r-md);
    border: 1px solid var(--info-border);
    background: var(--info-soft);
    color: var(--info-text);
    font-size: 12.5px;
    line-height: 1.55;
  }
  .notice.error {
    border-color: var(--danger-border);
    background: var(--danger-soft);
    color: var(--danger-text);
  }
  .notice :global(svg) {
    flex-shrink: 0;
    margin-top: 2px;
  }
  .connected-info {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .connected-info p {
    margin: 0;
    font-size: 13px;
  }
  .btn-row {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
    margin-top: 4px;
  }
  .quality-bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    flex-wrap: wrap;
    padding-top: 12px;
    border-top: 1px solid var(--divider);
  }
  .quality-meta {
    display: flex;
    flex-direction: column;
    gap: 3px;
    min-width: 0;
  }
  .quality-label {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 13px;
    font-weight: 600;
    color: var(--text);
  }
  .quality-meta .muted {
    font-size: 11.5px;
  }
  .cap-head {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-bottom: 12px;
    color: var(--text);
  }
  .cap-head h3 {
    margin: 0;
    font-size: 15px;
    font-weight: 650;
  }
  .search-row {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
    align-items: center;
  }
  .search-input {
    flex: 1;
    min-width: 200px;
  }
  .search-error {
    margin: 10px 0 0;
    font-size: 12.5px;
    color: var(--danger-text);
  }
  .search-meta-bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    margin: 12px 0 8px;
    flex-wrap: wrap;
  }
  .search-tip {
    margin: 0;
    font-size: 12px;
  }
  .cap-list {
    display: flex;
    flex-direction: column;
    border: 1px solid var(--border-soft);
    border-radius: var(--r-md);
    overflow: hidden;
    margin-top: 10px;
  }
  .cap-row {
    display: grid;
    grid-template-columns: 140px auto 1fr;
    align-items: center;
    gap: 12px;
    padding: 10px 14px;
    border-bottom: 1px solid var(--divider);
    font-size: 12.5px;
  }
  .cap-row:last-child {
    border-bottom: none;
  }
  .cap-name {
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .cap-status {
    padding: 2px 9px;
    border-radius: var(--r-full);
    font-size: 11px;
    font-weight: 600;
    white-space: nowrap;
  }
  .status-supported {
    background: var(--success-soft);
    color: var(--success-text);
  }
  .status-restricted {
    background: var(--warning-soft);
    color: var(--warning-text);
  }
  .status-unsupported {
    background: var(--panel-hover);
    color: var(--text-muted);
  }
  .cap-reason {
    color: var(--text-muted);
    font-size: 12px;
  }
  .sync-row {
    grid-template-columns: auto 160px 1fr;
  }
</style>
