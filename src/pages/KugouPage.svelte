<script lang="ts">
  import { onMount } from 'svelte';
  import { listen } from '@tauri-apps/api/event';
  import { Cloud, ShieldAlert, Info, RefreshCw, PlugZap, ListChecks, Heart, Search, Loader2, ListPlus, Image as ImageIcon } from '@lucide/svelte';
  import LoginPanel from '../components/LoginPanel.svelte';
  import SongList from '../components/music/SongList.svelte';
  import { playerApi } from '../services/player';
  import { manageApi } from '../services/manage';
  import type { Song } from '../types/music';
  import { providerApi, type ProviderSummary, type AuthorizationStatus, type SyncReport, type RemoteTrack, type RemotePlaylist } from '../services/provider';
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
  /// 歌单可能有上百个：显示后端推来的同步进度，而不是只写"正在同步…"
  let syncProgress = $state<{ done: number; total: number; name: string } | null>(null);

  // ---- 歌曲搜索 ----
  let searchQuery = $state('');
  let searchResults = $state<RemoteTrack[]>([]);
  let searchFeeFilter = $state<'all' | 'free' | 'vip'>('all');
  let searchLoading = $state(false);
  let searchError = $state<string | null>(null);
  let searchSeq = 0;

  // 派生数组缓存：避免模板更新时反复重建整份列表，并支持按免费/VIP筛选
  const searchSongs = $derived.by(() => {
    const all = searchResults.map(toSong);
    if (searchFeeFilter === 'free') return all.filter((s) => s.feeType === 'free');
    if (searchFeeFilter === 'vip') return all.filter((s) => s.feeType === 'vip' || s.feeType === 'paid');
    return all;
  });

  /** 搜索结果映射为列表行（id 用负数且带索引避免重复） */
  function toSong(t: RemoteTrack, index: number): Song {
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

  let backfilling = $state(false);

  async function backfillCovers() {
    backfilling = true;
    syncInfo = null;
    actionError = null;
    try {
      const n = await providerApi.backfillCovers(300);
      await loadCloudData();
      syncInfo = n > 0 ? `已补齐 ${n} 首歌曲的封面` : '没有需要补齐的封面';
    } catch (e) {
      actionError = extractError(e);
    } finally {
      backfilling = false;
    }
  }

  async function doSearch() {
    const keyword = searchQuery.trim();
    if (!keyword) return;
    const seq = ++searchSeq;
    searchLoading = true;
    searchError = null;
    try {
      const res = await providerApi.searchSongs(keyword, 40);
      if (seq !== searchSeq) return;
      searchResults = res;
      if (searchResults.length === 0) {
        searchError = '没有找到匹配的歌曲';
      }
    } catch (e) {
      if (seq !== searchSeq) return;
      searchError = extractError(e);
      searchResults = [];
    } finally {
      if (seq === searchSeq) searchLoading = false;
    }
  }

  async function playResult(t: RemoteTrack) {
    try {
      const ids = searchSongs.map((s) => s.remoteId).filter((id): id is string => !!id);
      if (ids.length > 1) {
        await playerApi.playRemoteIds(ids, t.remoteId, 'kugou');
      } else {
        await playerApi.playRemote(t.remoteId, 'kugou');
      }
    } catch (e) {
      searchError = extractError(e);
    }
  }

  async function queueResults() {
    if (searchResults.length === 0) return;
    try {
      await playerApi.queueAddRemote(searchResults.map((t) => t.remoteId), 'kugou');
      searchError = null;
    } catch (e) {
      searchError = extractError(e);
    }
  }

  async function loadCloudData() {
    const [favs, lists] = await Promise.all([
      providerApi.remoteFavorites('kugou').catch(() => [] as RemoteTrack[]),
      providerApi.remotePlaylists('kugou').catch(() => [] as RemotePlaylist[]),
    ]);
    remoteFavorites = favs;
    remotePlaylists = lists;
  }

  async function load() {
    loading = true;
    try {
      const list = await providerApi.listProviders();
      provider = list.find((p) => p.providerId === 'kugou') ?? null;
      if (provider) {
        status = await providerApi.getStatus('kugou');
        syncHistory = await providerApi.syncHistory('kugou');
      }
      await loadCloudData();
    } catch (e) {
      actionError = String(e);
    } finally {
      loading = false;
    }
  }

  async function logout() {
    actionPending = true;
    try {
      await providerApi.logout('kugou');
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
      const rep = await providerApi.syncKugou();
      await loadCloudData();
      syncInfo = `同步完成：云端收藏 ${remoteFavorites.length} 首，歌单 ${remotePlaylists.length} 个（新增 ${rep.added} · 更新 ${rep.updated} · 失效 ${rep.removed}）`;
    } catch (e) {
      actionError = extractError(e);
    } finally {
      syncing = false;
      syncProgress = null;
      syncHistory = await providerApi.syncHistory('kugou').catch(() => syncHistory);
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
    // 登录 / 退出 / 同步后由登录面板广播，页面即时刷新状态与云端数据
    const refresh = () => {
      if (!disposed) void load();
    };
    window.addEventListener('kugou-session-changed', refresh);
    listen<{ providerId?: string; done: number; total: number; name: string }>('sync-progress', (e) => {
      if (disposed) return;
      if (e.payload.providerId && e.payload.providerId !== 'kugou') return;
      syncProgress = {
        done: e.payload.done ?? 0,
        total: e.payload.total ?? 0,
        name: e.payload.name ?? '',
      };
    })
      .then((un) => {
        if (disposed) un();
        else unlistenSync = un;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      window.removeEventListener('kugou-session-changed', refresh);
      unlistenSync?.();
    };
  });
</script>

<div class="page kugou-page">
  <section class="card account-card">
    <div class="account-head">
      <div class="brand">
        <div class="brand-icon"><Cloud size={26} /></div>
        <div>
          <h2>酷狗音乐</h2>
          <p>音乐平台账号管理</p>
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
        <p>账号状态：已连接</p>
        <p class="muted">已同步云端收藏 {remoteFavorites.length} 首、歌单 {remotePlaylists.length} 个。</p>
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
          <button class="btn" onclick={backfillCovers} disabled={backfilling}>
            {#if backfilling}<Loader2 size={14} class="rm-spin" />{:else}<ImageIcon size={14} />{/if}
            {backfilling ? '补齐封面中…' : '补全封面'}
          </button>
          <button class="btn" onclick={logout} disabled={actionPending}>退出登录</button>
        </div>
      </div>
    {:else}
      <div class="notice">
        <Info size={16} />
        <span>
          酷狗官方开放平台未开放第三方桌面应用账号授权；
          本应用通过下方「二维码扫码登录」读取真实账号数据并支持在线播放。
        </span>
      </div>
      <p class="muted detail">
        登录成功后，「已连接」状态与云端收藏、歌单都来自真实接口数据；未登录时不会伪造任何数据。
      </p>
    {/if}
  </section>

  <!-- 歌曲搜索（社区接口） -->
  <section class="card">
    <div class="cap-head"><Search size={17} /><h3>搜索歌曲</h3></div>
    <div class="search-row">
      <input
        class="field search-input"
        type="text"
        placeholder="输入歌名、歌手或专辑"
        bind:value={searchQuery}
        onkeydown={(e) => { if (e.key === 'Enter') doSearch(); }}
      />
      <button class="btn primary" onclick={doSearch} disabled={searchLoading || !searchQuery.trim()}>
        {#if searchLoading}<Loader2 size={14} class="rm-spin" />{:else}<Search size={14} />{/if}
        {searchLoading ? '搜索中…' : '搜索'}
      </button>
      {#if searchResults.length > 0}
        <button class="btn" onclick={queueResults}><ListPlus size={14} /> 全部入队</button>
      {/if}
    </div>
    {#if searchError}
      <p class="search-error">{searchError}</p>
    {/if}
    {#if searchResults.length > 0}
      <div class="search-meta-bar">
        <p class="muted search-tip">共 {searchResults.length} 首（当前显示 {searchSongs.length} 首）；双击播放，可按权益筛选。</p>
        <div class="seg-tabs">
          <button class:active={searchFeeFilter === 'all'} onclick={() => (searchFeeFilter = 'all')}>全部</button>
          <button class:active={searchFeeFilter === 'free'} onclick={() => (searchFeeFilter = 'free')}>免费</button>
          <button class:active={searchFeeFilter === 'vip'} onclick={() => (searchFeeFilter = 'vip')}>VIP / 付费</button>
        </div>
      </div>
      <SongList
        songs={searchSongs}
        onplay={(song) => {
          const t = searchResults.find((r) => r.remoteId === song.remoteId);
          if (t) playResult(t);
        }}
        onfavorite={async (song) => {
          // 搜索结果是云端曲目：收藏会把它物化进本地 songs 表再写 favorites，
          // 不改动酷狗云端的「我喜欢」。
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

  <!-- 社区接口登录（仅二维码扫码登录） -->
  <section class="card">
    <div class="cap-head"><PlugZap size={17} /><h3>账号登录（二维码扫码）</h3></div>
    <p class="muted" style="margin-bottom:14px">
      使用酷狗手机 App 扫描下方二维码确认即可登录，登录成功后自动同步「我喜欢」与云歌单。
    </p>
    <LoginPanel provider="kugou" />
  </section>

  <section class="card cap-card">
    <div class="cap-head"><ListChecks size={17} /><h3>官方接口能力清单</h3></div>
    <p class="muted">以下状态来自酷狗官方开放平台文档的实际调查结果，非推测。</p>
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
    <p class="doc-link">
      以上状态由后端实时返回（<code>providers/kugou/mod.rs</code> 的能力声明），不是前端写死的。
    </p>
  </section>

  <section class="card">
    <div class="cap-head"><Heart size={17} /><h3>我的收藏 / 我的歌单</h3></div>
    {#if remoteFavorites.length === 0 && remotePlaylists.length === 0}
      <p class="muted">
        还没有同步到云端数据。登录酷狗账号后点击上方「立即同步」，
        会拉取真实账号的「我喜欢」列表与云歌单（未登录时不会展示任何模拟数据）。
      </p>
    {:else}
      <p class="muted">
        云端「我喜欢」共 {remoteFavorites.length} 首；云歌单 {remotePlaylists.length} 个。
        收藏与歌单仅做展示/同步，不会伪装成本地歌曲。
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
      <p class="muted">尚无同步记录。获得官方授权并执行同步后，这里会显示真实的同步结果（含失败原因）。</p>
    {:else}
      <div class="cap-list">
        {#each syncHistory as rec (rec.startedAt)}
          <div class="cap-row sync-row">
            <span class="cap-status" class:status-supported={rec.status === 'success'} class:status-unsupported={rec.status !== 'success'}>
              {rec.status === 'success' ? '成功' : '失败'}
            </span>
            <span class="muted">{new Date(rec.startedAt * 1000).toLocaleString()}</span>
            <span class="muted">新增 {rec.added} · 更新 {rec.updated} · 失效 {rec.removed}{rec.error ? ` · ${rec.error}` : ''}</span>
          </div>
        {/each}
      </div>
    {/if}
  </section>
</div>

<style>
  .kugou-page {
    max-width: 980px;
    gap: 18px;
  }
  .account-card {
    background:
      radial-gradient(95% 150% at 0% 0%, var(--rose-soft) 0%, transparent 58%),
      linear-gradient(180deg, var(--panel-2) 0%, var(--panel) 100%);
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
    display: grid;
    place-items: center;
    width: 50px;
    height: 50px;
    border-radius: var(--r-lg);
    background: linear-gradient(135deg, #f43f5e 0%, #e11d48 100%);
    color: #ffffff;
    box-shadow: 0 10px 26px -10px rgba(225, 29, 72, 0.7);
  }
  .brand h2 {
    margin: 0;
    font-size: 17px;
    font-weight: 650;
  }
  .brand p {
    margin: 3px 0 0;
    font-size: 12px;
    color: var(--text-muted);
  }
  .conn-badge {
    padding: 4px 12px;
    border-radius: var(--r-full);
    font-size: 11.5px;
    font-weight: 500;
    background: var(--panel-hover);
    color: var(--text-muted);
    border: 1px solid var(--border-soft);
  }
  .conn-badge.connected {
    background: var(--success-soft);
    border-color: var(--success-border);
    color: var(--success-text);
  }
  .notice {
    display: flex;
    gap: 10px;
    margin-top: 16px;
    padding: 11px 14px;
    border-radius: var(--r-md);
    border: 1px solid var(--border-soft);
    background: var(--panel-hover);
    font-size: 12.5px;
    line-height: 1.6;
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
  .detail {
    margin-top: 12px;
    font-size: 12px;
  }
  .btn-row {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
    margin-top: 16px;
  }
  .connected-info {
    margin-top: 16px;
    font-size: 13px;
  }
  .cap-head {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-bottom: 8px;
  }
  .cap-head h3 {
    margin: 0;
    font-size: 15px;
    font-weight: 600;
  }
  .cap-list {
    display: flex;
    flex-direction: column;
    margin-top: 14px;
    border: 1px solid var(--border-soft);
    border-radius: var(--r-md);
    overflow: hidden;
  }
  .cap-row {
    display: grid;
    grid-template-columns: 124px 74px minmax(0, 1fr);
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
    font-weight: 500;
  }
  .cap-status {
    text-align: center;
    padding: 2px 8px;
    border-radius: var(--r-full);
    font-size: 11px;
    font-weight: 500;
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
  .status-unverified {
    background: var(--info-soft);
    color: var(--info-text);
  }
  .cap-reason {
    color: var(--text-muted);
  }
  .doc-link {
    margin-top: 14px;
    font-size: 11.5px;
    color: var(--text-muted);
  }
  .doc-link code {
    background: var(--panel-hover);
    padding: 2px 6px;
    border-radius: var(--r-xs);
  }
  .sync-row {
    grid-template-columns: 64px 176px minmax(0, 1fr);
  }
  .search-row {
    display: flex;
    gap: 8px;
    margin-top: 10px;
    flex-wrap: wrap;
    align-items: center;
  }
  .search-input {
    flex: 1;
    min-width: 200px;
    height: 34px;
  }
  .search-error {
    margin: 10px 0 0;
    font-size: 12px;
    color: var(--danger-text);
  }
  .search-meta-bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-wrap: wrap;
    margin: 12px 0 8px;
  }
  .search-tip {
    margin: 0;
    font-size: 12px;
  }
</style>
