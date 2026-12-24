<script lang="ts">
  import { onMount } from 'svelte';
  import {
    Shuffle, X, Play, ListPlus, ListMusic, RefreshCw, Cloud, Disc3, Check, Loader2,
    Sparkles, Crown, Trash2, ArrowRight,
  } from '@lucide/svelte';
  import {
    playerApi,
    type CloudShuffleScope,
    type CloudShuffleStrategy,
    type ProviderPoolStats,
    type QueuePlayMode,
    type SaveToPlaylistOption,
  } from '../services/player';
  import { manageApi, type Playlist } from '../services/manage';
  import { playerStore } from '../stores/player.svelte';
  import { noticeStore } from '../stores/notice.svelte';
  import { formatDuration } from '../types/music';
  import type { RemoteTrack } from '../services/provider';

  interface Props {
    onclose: () => void;
    onnavigate?: (id: string) => void;
    onplaylistsChanged?: () => void;
  }
  let { onclose, onnavigate, onplaylistsChanged }: Props = $props();

  type TargetMode = 'queue' | 'newPlaylist' | 'existingPlaylist';

  const PREFS_KEY = 'rustmusic-cloud-shuffle-prefs';
  const PRESET_COUNTS = [10, 20, 30, 50, 100];

  let summary = $state<ProviderPoolStats[]>([]);
  let playlists = $state<Playlist[]>([]);
  let loadingInit = $state(true);
  let drawing = $state(false);
  let submitting = $state(false);
  let errorMsg = $state('');

  // ---- 抽选配置 ----
  let selectedProviders = $state<string[]>(['kugou', 'netease']);
  let count = $state(20);
  let customCountText = $state('20');
  let scope = $state<CloudShuffleScope>('all');
  let strategy = $state<CloudShuffleStrategy>('balanced');
  let excludeVip = $state(false);
  let dedupeByTitle = $state(true);

  // ---- 目标播放 / 歌单方式 ----
  let targetMode = $state<TargetMode>('queue');
  let newPlaylistName = $state(defaultPlaylistName());
  let targetPlaylistId = $state<number | null>(null);

  // ---- 抽选结果预览 ----
  let previewTracks = $state<RemoteTrack[]>([]);
  let drawSeq = 0;

  function defaultPlaylistName() {
    const now = new Date();
    const pad = (n: number) => String(n).padStart(2, '0');
    return `云端随机 · ${pad(now.getMonth() + 1)}-${pad(now.getDate())} ${pad(now.getHours())}:${pad(now.getMinutes())}`;
  }

  function providerLabel(pid: string) {
    return pid === 'netease' ? '网易云' : pid === 'kugou' ? '酷狗' : pid;
  }

  function availableFor(p: ProviderPoolStats): number {
    if (scope === 'favorites') {
      return excludeVip ? p.favoriteFreeTracks : p.favoriteTracks;
    }
    return excludeVip ? p.playableFreeTracks : p.totalTracks;
  }

  const totalSyncedAcrossAll = $derived(
    summary.reduce((acc, p) => acc + p.totalTracks, 0),
  );

  const selectedPoolTotal = $derived(
    summary
      .filter((p) => selectedProviders.includes(p.providerId))
      .reduce((acc, p) => acc + availableFor(p), 0),
  );

  const previewCounts = $derived.by(() => {
    const map: Record<string, number> = {};
    for (const t of previewTracks) {
      map[t.providerId] = (map[t.providerId] ?? 0) + 1;
    }
    return map;
  });

  function loadPrefs(): { hasSavedExcludeVip: boolean } {
    try {
      const raw = localStorage.getItem(PREFS_KEY);
      if (!raw) return { hasSavedExcludeVip: false };
      const parsed = JSON.parse(raw) as Partial<{
        count: number;
        providers: string[];
        scope: CloudShuffleScope;
        strategy: CloudShuffleStrategy;
        excludeVip: boolean;
        dedupeByTitle: boolean;
      }>;
      if (typeof parsed.count === 'number' && parsed.count >= 1 && parsed.count <= 500) {
        count = Math.round(parsed.count);
        customCountText = String(count);
      }
      if (Array.isArray(parsed.providers) && parsed.providers.length > 0) {
        selectedProviders = parsed.providers.filter((p) => typeof p === 'string');
      }
      if (parsed.scope === 'all' || parsed.scope === 'favorites') scope = parsed.scope;
      if (parsed.strategy === 'balanced' || parsed.strategy === 'uniform') strategy = parsed.strategy;
      if (typeof parsed.excludeVip === 'boolean') excludeVip = parsed.excludeVip;
      if (typeof parsed.dedupeByTitle === 'boolean') dedupeByTitle = parsed.dedupeByTitle;
      return { hasSavedExcludeVip: typeof parsed.excludeVip === 'boolean' };
    } catch {
      return { hasSavedExcludeVip: false };
    }
  }

  function savePrefs() {
    try {
      localStorage.setItem(
        PREFS_KEY,
        JSON.stringify({
          count,
          providers: selectedProviders,
          scope,
          strategy,
          excludeVip,
          dedupeByTitle,
        }),
      );
    } catch {
      // 忽略本地存储不可用
    }
  }

  async function refreshPreview() {
    if (selectedProviders.length === 0) {
      previewTracks = [];
      return;
    }
    const seq = ++drawSeq;
    drawing = true;
    errorMsg = '';
    try {
      const res = await playerApi.previewCloudShuffle({
        count,
        providers: selectedProviders,
        scope,
        strategy,
        excludeVip,
        dedupeByTitle,
      });
      if (seq !== drawSeq) return;
      previewTracks = res.tracks;
    } catch (e) {
      if (seq === drawSeq) {
        errorMsg = String(e);
        previewTracks = [];
      }
    } finally {
      if (seq === drawSeq) drawing = false;
    }
  }

  function toggleProvider(pid: string) {
    if (selectedProviders.includes(pid)) {
      if (selectedProviders.length === 1) return; // 至少保留一个平台
      selectedProviders = selectedProviders.filter((id) => id !== pid);
    } else {
      selectedProviders = [...selectedProviders, pid];
    }
    savePrefs();
    void refreshPreview();
  }

  function pickCount(n: number) {
    const clamped = Math.max(1, Math.min(500, Math.round(n)));
    count = clamped;
    customCountText = String(clamped);
    savePrefs();
    void refreshPreview();
  }

  function onCustomCountInput(e: Event) {
    const raw = (e.currentTarget as HTMLInputElement).value;
    customCountText = raw;
    const parsed = Number.parseInt(raw, 10);
    if (Number.isFinite(parsed) && parsed >= 1) {
      const clamped = Math.min(500, parsed);
      if (clamped !== count) {
        count = clamped;
        savePrefs();
        void refreshPreview();
      }
    }
  }

  function onCustomCountBlur() {
    const parsed = Number.parseInt(customCountText, 10);
    const valid = Number.isFinite(parsed) ? Math.max(1, Math.min(500, parsed)) : count;
    pickCount(valid);
  }

  function setScope(next: CloudShuffleScope) {
    if (scope === next) return;
    scope = next;
    savePrefs();
    void refreshPreview();
  }

  function setStrategy(next: CloudShuffleStrategy) {
    if (strategy === next) return;
    strategy = next;
    savePrefs();
    void refreshPreview();
  }

  function toggleExcludeVip() {
    excludeVip = !excludeVip;
    savePrefs();
    void refreshPreview();
  }

  function toggleDedupe() {
    dedupeByTitle = !dedupeByTitle;
    savePrefs();
    void refreshPreview();
  }

  function removePreviewAt(index: number) {
    previewTracks = previewTracks.filter((_, i) => i !== index);
  }

  function formatBreakdown(counts: Record<string, number>): string {
    const parts: string[] = [];
    if (counts.kugou) parts.push(`酷狗 ${counts.kugou}`);
    if (counts.netease) parts.push(`网易云 ${counts.netease}`);
    for (const [k, v] of Object.entries(counts)) {
      if (k !== 'kugou' && k !== 'netease' && v > 0) {
        parts.push(`${k} ${v}`);
      }
    }
    return parts.join(' · ');
  }

  async function execute(queueMode: QueuePlayMode) {
    if (submitting || previewTracks.length === 0) return;
    let saveOpt: SaveToPlaylistOption | null = null;
    if (targetMode === 'newPlaylist') {
      const name = newPlaylistName.trim() || defaultPlaylistName();
      saveOpt = { newName: name };
    } else if (targetMode === 'existingPlaylist') {
      if (targetPlaylistId === null) {
        errorMsg = '请先选择一个目标本地歌单，或切换到「新建歌单并播放」';
        return;
      }
      saveOpt = { playlistId: targetPlaylistId };
    }

    submitting = true;
    errorMsg = '';
    try {
      const items = previewTracks.map((t) => ({
        providerId: t.providerId,
        remoteId: t.remoteId,
      }));
      const res = await playerApi.playCloudTracksBatch(items, queueMode, saveOpt);
      playerStore.update(res.playerState);

      const breakdown = formatBreakdown(res.providerCounts);
      const detail = breakdown ? `（${breakdown}）` : '';
      if (res.savedPlaylistName) {
        const prefix = targetMode === 'newPlaylist' ? '已创建歌单' : '已加入歌单';
        noticeStore.show(
          `${prefix}「${res.savedPlaylistName}」并开始播放 ${res.queuedCount} 首${detail}`,
          4500,
        );
        onplaylistsChanged?.();
        window.dispatchEvent(new CustomEvent('rustmusic:playlists-changed'));
      } else if (queueMode === 'appendToQueue') {
        noticeStore.show(`已将 ${res.queuedCount} 首随机云歌曲追加到播放队列${detail}`, 4000);
      } else {
        noticeStore.show(`已随机播放 ${res.queuedCount} 首云端歌曲${detail}`, 4000);
      }
      onclose();
    } catch (e) {
      errorMsg = String(e);
    } finally {
      submitting = false;
    }
  }

  function jumpToPlatform(pid: string) {
    onclose();
    onnavigate?.(pid);
  }

  onMount(async () => {
    const { hasSavedExcludeVip } = loadPrefs();
    loadingInit = true;
    try {
      const [stats, pls] = await Promise.all([
        playerApi.getCloudShuffleSummary(),
        manageApi.listPlaylists().catch(() => [] as Playlist[]),
      ]);
      summary = stats;
      playlists = pls;
      if (pls.length > 0) targetPlaylistId = pls[0].id;

      // 只保留已同步出曲目的平台作为默认勾选（若全为空则保留全部以便提示同步）
      const withTracks = stats.filter((s) => s.totalTracks > 0).map((s) => s.providerId);
      const intersection = selectedProviders.filter((id) => withTracks.includes(id));
      if (intersection.length > 0) {
        selectedProviders = intersection;
      } else if (withTracks.length > 0) {
        selectedProviders = withTracks;
      } else {
        selectedProviders = stats.map((s) => s.providerId);
      }

      // 首次打开时按账号 VIP 情况智能推荐「跳过 VIP」默认值
      if (!hasSavedExcludeVip) {
        const activeStats = stats.filter((s) => selectedProviders.includes(s.providerId));
        const anyVip = activeStats.some((s) => s.isVip);
        const anyFree = activeStats.some((s) => s.playableFreeTracks > 0);
        if (!anyVip && anyFree) {
          excludeVip = true;
        }
      }

      await refreshPreview();
    } catch (e) {
      errorMsg = String(e);
    } finally {
      loadingInit = false;
    }
  });
</script>

<svelte:window
  onkeydown={(e) => {
    if (e.key === 'Escape' && !submitting) onclose();
  }}
/>

<div
  class="backdrop"
  onclick={(e) => {
    if (e.target === e.currentTarget && !submitting) onclose();
  }}
  role="presentation"
>
  <div class="modal" role="dialog" aria-modal="true" aria-label="云端随机播放">
    <header class="head">
      <div class="head-ico">
        <Shuffle size={17} strokeWidth={2.2} />
      </div>
      <div class="head-title">
        <h3>云端随机播放</h3>
        <p>跨多个已同步云平台随机抽选歌曲，直接播放或存入歌单</p>
      </div>
      <button class="icon-btn" onclick={onclose} disabled={submitting} title="关闭" aria-label="关闭">
        <X size={16} />
      </button>
    </header>

    {#if loadingInit}
      <div class="center-state">
        <Loader2 size={18} class="rm-spin" />
        <span>正在统计各云平台已同步曲库…</span>
      </div>
    {:else if totalSyncedAcrossAll === 0}
      <div class="empty-cloud">
        <Sparkles size={26} strokeWidth={1.6} />
        <h4>还没有已同步的云端曲库</h4>
        <p>先到「酷狗音乐」或「网易云音乐」扫码登录并同步一次歌单/喜欢，即可开启跨平台随机播放。</p>
        <div class="empty-actions">
          <button class="btn primary" onclick={() => jumpToPlatform('kugou')}>
            <Cloud size={14} /> 去同步酷狗音乐 <ArrowRight size={13} />
          </button>
          <button class="btn" onclick={() => jumpToPlatform('netease')}>
            <Disc3 size={14} /> 去同步网易云音乐 <ArrowRight size={13} />
          </button>
        </div>
      </div>
    {:else}
      <div class="body">
        {#if errorMsg}
          <div class="err-banner">{errorMsg}</div>
        {/if}

        <!-- 1. 多云平台选择 -->
        <section class="block">
          <div class="block-head">
            <span class="block-label">选择云平台（可多选）</span>
            <span class="pool-chip t-num">当前候选池 {selectedPoolTotal} 首</span>
          </div>
          <div class="platform-grid">
            {#each summary as p (p.providerId)}
              {@const checked = selectedProviders.includes(p.providerId)}
              {@const avail = availableFor(p)}
              <button
                type="button"
                class="platform-card"
                class:checked
                class:muted={p.totalTracks === 0}
                onclick={() => toggleProvider(p.providerId)}
              >
                <span class="plat-check" class:checked aria-hidden="true">
                  {#if checked}<Check size={12} strokeWidth={2.8} />{/if}
                </span>
                <span class="plat-ico" class:netease={p.providerId === 'netease'}>
                  {#if p.providerId === 'netease'}
                    <Disc3 size={16} />
                  {:else}
                    <Cloud size={16} />
                  {/if}
                </span>
                <span class="plat-info">
                  <span class="plat-top">
                    <span class="plat-name">{p.displayName}</span>
                    {#if p.isVip}
                      <span class="badge vip"><Crown size={10} /> VIP</span>
                    {:else if p.loggedIn}
                      <span class="badge ok">已登录</span>
                    {:else}
                      <span class="badge">未登录</span>
                    {/if}
                  </span>
                  <span class="plat-sub t-num">
                    {#if p.totalTracks === 0}
                      尚未同步曲库
                    {:else}
                      符合条件 {avail} 首 · 同步库 {p.totalTracks} 首
                    {/if}
                  </span>
                </span>
              </button>
            {/each}
          </div>
        </section>

        <!-- 2. 抽选数量 -->
        <section class="block">
          <div class="block-head">
            <span class="block-label">随机播放数量</span>
            <span class="hint">可点快捷档位或自定义（1–500 首）</span>
          </div>
          <div class="count-row">
            <div class="presets">
              {#each PRESET_COUNTS as n (n)}
                <button
                  type="button"
                  class="pill-btn t-num"
                  class:active={count === n}
                  onclick={() => pickCount(n)}
                >
                  {n} 首
                </button>
              {/each}
            </div>
            <label class="custom-count">
              <input
                type="number"
                min="1"
                max="500"
                step="1"
                value={customCountText}
                oninput={onCustomCountInput}
                onblur={onCustomCountBlur}
                aria-label="自定义随机歌曲数量"
              />
              <span>首</span>
            </label>
          </div>
        </section>

        <!-- 3. 范围、配比与过滤 -->
        <section class="block">
          <div class="options-grid">
            <div class="opt-group">
              <span class="opt-label">抽选范围</span>
              <div class="seg">
                <button
                  type="button"
                  class:active={scope === 'all'}
                  onclick={() => setScope('all')}
                >
                  全部云曲库
                </button>
                <button
                  type="button"
                  class:active={scope === 'favorites'}
                  onclick={() => setScope('favorites')}
                >
                  仅云端我喜欢
                </button>
              </div>
            </div>
            <div class="opt-group">
              <span class="opt-label">跨平台配比</span>
              <div class="seg">
                <button
                  type="button"
                  class:active={strategy === 'balanced'}
                  onclick={() => setStrategy('balanced')}
                  title="选中的每个平台尽量分配相同数量，不足时自动由其他平台补足"
                >
                  各平台均衡
                </button>
                <button
                  type="button"
                  class:active={strategy === 'uniform'}
                  onclick={() => setStrategy('uniform')}
                  title="合并全部选中平台曲库后按曲库规模完全等概率随机"
                >
                  按曲库比例
                </button>
              </div>
            </div>
          </div>

          <div class="toggles">
            <button
              type="button"
              class="toggle-chip"
              class:on={excludeVip}
              onclick={toggleExcludeVip}
            >
              <span class="t-box" aria-hidden="true">{#if excludeVip}<Check size={11} strokeWidth={2.8} />{/if}</span>
              跳过 VIP 曲目（仅抽免费/未标记）
            </button>
            <button
              type="button"
              class="toggle-chip"
              class:on={dedupeByTitle}
              onclick={toggleDedupe}
            >
              <span class="t-box" aria-hidden="true">{#if dedupeByTitle}<Check size={11} strokeWidth={2.8} />{/if}</span>
              跨平台同名去重
            </button>
          </div>
        </section>

        <!-- 4. 加入方式（仅播队列 / 新建歌单 / 加入已有歌单） -->
        <section class="block">
          <div class="block-head">
            <span class="block-label">加入歌单与播放方式</span>
          </div>
          <div class="seg seg-3">
            <button
              type="button"
              class:active={targetMode === 'queue'}
              onclick={() => (targetMode = 'queue')}
            >
              仅加入播放队列
            </button>
            <button
              type="button"
              class:active={targetMode === 'newPlaylist'}
              onclick={() => (targetMode = 'newPlaylist')}
            >
              新建歌单并播放
            </button>
            <button
              type="button"
              class:active={targetMode === 'existingPlaylist'}
              onclick={() => (targetMode = 'existingPlaylist')}
            >
              加入已有歌单并播放
            </button>
          </div>

          {#if targetMode === 'newPlaylist'}
            <div class="playlist-extra">
              <ListMusic size={14} />
              <input
                class="field"
                bind:value={newPlaylistName}
                placeholder="输入新歌单名称"
                onkeydown={(e) => {
                  if (e.key === 'Enter') void execute('replaceAndPlay');
                }}
              />
            </div>
          {:else if targetMode === 'existingPlaylist'}
            <div class="playlist-extra">
              <ListMusic size={14} />
              {#if playlists.length === 0}
                <span class="hint">暂无本地歌单，可切换至「新建歌单并播放」自动创建</span>
              {:else}
                <select
                  class="field"
                  value={targetPlaylistId ?? ''}
                  onchange={(e) => {
                    const v = Number((e.currentTarget as HTMLSelectElement).value);
                    targetPlaylistId = Number.isFinite(v) ? v : null;
                  }}
                >
                  {#each playlists as pl (pl.id)}
                    <option value={pl.id}>{pl.name}（{pl.songCount} 首）</option>
                  {/each}
                </select>
              {/if}
            </div>
          {/if}
        </section>

        <!-- 5. 随机抽选结果实时预览 -->
        <section class="block preview-block">
          <div class="block-head">
            <span class="block-label">
              抽选预览
              {#if previewTracks.length > 0}
                <span class="preview-summary t-num">
                  已抽 {previewTracks.length} 首
                  {#if formatBreakdown(previewCounts)}
                    · {formatBreakdown(previewCounts)}
                  {/if}
                </span>
              {/if}
            </span>
            <button
              type="button"
              class="btn ghost sm"
              onclick={() => void refreshPreview()}
              disabled={drawing || selectedProviders.length === 0}
            >
              <RefreshCw size={12.5} class={drawing ? 'rm-spin' : ''} /> 换一批
            </button>
          </div>

          <div class="preview-list">
            {#if drawing && previewTracks.length === 0}
              <div class="preview-empty"><Loader2 size={14} class="rm-spin" /> 正在随机抽选…</div>
            {:else if previewTracks.length === 0}
              <div class="preview-empty">
                当前条件下暂无可抽选曲目（可尝试关闭「跳过 VIP」或切换至「全部云曲库」）。
              </div>
            {:else}
              {#each previewTracks as t, i (t.providerId + ':' + t.remoteId)}
                <div class="p-row">
                  <span class="p-idx t-num">{i + 1}</span>
                  <span class="p-main">
                    <span class="p-title truncate">{t.title}</span>
                    <span class="p-artist truncate">{t.artist || '未知艺术家'}</span>
                  </span>
                  <span class="p-tags">
                    {#if t.feeType === 'vip'}
                      <span class="tag vip">VIP</span>
                    {/if}
                    <span class="tag" class:netease={t.providerId === 'netease'} class:kugou={t.providerId === 'kugou'}>
                      {providerLabel(t.providerId)}
                    </span>
                  </span>
                  <span class="p-dur t-num">{formatDuration(t.duration)}</span>
                  <button
                    type="button"
                    class="p-del"
                    onclick={() => removePreviewAt(i)}
                    title="移除该首"
                    aria-label={`移出 ${t.title}`}
                  >
                    <Trash2 size={12} />
                  </button>
                </div>
              {/each}
            {/if}
          </div>
        </section>
      </div>

      <footer class="foot">
        <button type="button" class="btn" onclick={onclose} disabled={submitting}>取消</button>
        <div class="foot-right">
          {#if targetMode === 'queue'}
            <button
              type="button"
              class="btn"
              onclick={() => void execute('appendToQueue')}
              disabled={submitting || previewTracks.length === 0}
            >
              <ListPlus size={14} /> 追加到队列
            </button>
          {/if}
          <button
            type="button"
            class="btn primary"
            onclick={() => void execute('replaceAndPlay')}
            disabled={submitting || previewTracks.length === 0 || (targetMode === 'existingPlaylist' && playlists.length === 0)}
          >
            {#if submitting}
              <Loader2 size={14} class="rm-spin" /> 正在加入…
            {:else if targetMode === 'newPlaylist'}
              <Play size={14} fill="currentColor" /> 创建歌单并播放（{previewTracks.length}）
            {:else if targetMode === 'existingPlaylist'}
              <Play size={14} fill="currentColor" /> 加入歌单并播放（{previewTracks.length}）
            {:else}
              <Play size={14} fill="currentColor" /> 立即随机播放（{previewTracks.length}）
            {/if}
          </button>
        </div>
      </footer>
    {/if}
  </div>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    z-index: 70;
    display: grid;
    place-items: center;
    background: rgba(0, 0, 0, 0.52);
    animation: modal-fade var(--t-fast) var(--ease);
  }
  .modal {
    width: min(620px, calc(100vw - 32px));
    max-height: min(86vh, 760px);
    display: flex;
    flex-direction: column;
    border-radius: var(--r-xl);
    border: 1px solid var(--border);
    background: var(--panel);
    box-shadow: var(--rim), var(--shadow-lg);
    overflow: hidden;
    animation: modal-pop var(--t-base) var(--ease);
  }

  .head {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 16px 18px 14px;
    border-bottom: 1px solid var(--divider);
    background:
      radial-gradient(85% 160% at 0% 0%, var(--accent-soft) 0%, transparent 60%),
      var(--panel);
  }
  .head-ico {
    width: 36px;
    height: 36px;
    flex-shrink: 0;
    display: grid;
    place-items: center;
    border-radius: var(--r-md);
    background: linear-gradient(135deg, var(--accent) 0%, var(--accent-2) 100%);
    color: var(--accent-contrast);
    box-shadow: 0 6px 16px -6px var(--accent-glow);
  }
  .head-title {
    min-width: 0;
    flex: 1;
  }
  .head-title h3 {
    margin: 0;
    font-size: 15.5px;
    font-weight: 700;
    letter-spacing: -0.015em;
  }
  .head-title p {
    margin: 2px 0 0;
    font-size: 12px;
    color: var(--text-muted);
  }

  .body {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 16px 18px;
    display: flex;
    flex-direction: column;
    gap: 16px;
  }

  .err-banner {
    padding: 9px 12px;
    border-radius: var(--r-md);
    background: var(--danger-soft);
    border: 1px solid color-mix(in srgb, var(--danger) 30%, transparent);
    color: var(--danger);
    font-size: 12.5px;
  }

  .block {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .block-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
  }
  .block-label {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    font-size: 12.5px;
    font-weight: 650;
    color: var(--text);
  }
  .hint {
    font-size: 11.5px;
    color: var(--text-faint);
  }
  .pool-chip {
    font-size: 11px;
    font-weight: 600;
    padding: 2px 8px;
    border-radius: var(--r-full);
    background: var(--accent-soft);
    color: var(--accent);
    border: 1px solid var(--accent-border);
  }

  /* 平台多选卡 */
  .platform-grid {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 10px;
  }
  .platform-card {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 11px 12px;
    border-radius: var(--r-md);
    border: 1px solid var(--border-soft);
    background: var(--panel-2);
    color: var(--text);
    text-align: left;
    cursor: pointer;
    transition: border-color var(--t-fast) var(--ease), background var(--t-fast) var(--ease),
      transform var(--t-fast) var(--ease);
  }
  .platform-card:hover {
    border-color: var(--border);
    background: var(--panel-hover);
  }
  .platform-card.checked {
    border-color: var(--accent-border);
    background: color-mix(in srgb, var(--accent-soft) 72%, var(--panel-2));
  }
  .platform-card.muted {
    opacity: 0.65;
  }
  .plat-check {
    width: 18px;
    height: 18px;
    flex-shrink: 0;
    border-radius: 5px;
    border: 1.5px solid var(--border);
    display: grid;
    place-items: center;
    background: var(--panel);
    color: var(--accent-contrast);
    transition: background var(--t-fast) var(--ease), border-color var(--t-fast) var(--ease);
  }
  .plat-check.checked {
    background: var(--accent);
    border-color: var(--accent);
  }
  .plat-ico {
    width: 30px;
    height: 30px;
    flex-shrink: 0;
    border-radius: var(--r-sm);
    display: grid;
    place-items: center;
    background: var(--teal-soft);
    color: var(--teal);
  }
  .plat-ico.netease {
    background: var(--rose-soft);
    color: var(--rose);
  }
  .plat-info {
    min-width: 0;
    flex: 1;
    display: flex;
    flex-direction: column;
    gap: 3px;
  }
  .plat-top {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .plat-name {
    font-size: 13px;
    font-weight: 650;
  }
  .plat-sub {
    font-size: 11px;
    color: var(--text-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .badge {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    padding: 1px 6px;
    border-radius: var(--r-full);
    font-size: 10px;
    font-weight: 650;
    background: var(--panel-hover);
    color: var(--text-faint);
  }
  .badge.ok {
    background: color-mix(in srgb, var(--success) 16%, transparent);
    color: var(--success);
  }
  .badge.vip {
    background: color-mix(in srgb, #f59e0b 18%, transparent);
    color: #f59e0b;
  }

  /* 数量选择 */
  .count-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-wrap: wrap;
  }
  .presets {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
  }
  .pill-btn {
    height: 30px;
    padding: 0 12px;
    border-radius: var(--r-full);
    border: 1px solid var(--border-soft);
    background: var(--panel-2);
    color: var(--text-muted);
    font-size: 12px;
    font-weight: 600;
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease),
      border-color var(--t-fast) var(--ease);
  }
  .pill-btn:hover {
    background: var(--panel-hover);
    color: var(--text);
  }
  .pill-btn.active {
    background: var(--accent-soft);
    border-color: var(--accent-border);
    color: var(--accent);
  }
  .custom-count {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: 30px;
    padding: 0 10px;
    border-radius: var(--r-md);
    border: 1px solid var(--border);
    background: var(--panel-2);
    font-size: 12px;
    color: var(--text-muted);
  }
  .custom-count input {
    width: 56px;
    border: none;
    outline: none;
    background: transparent;
    color: var(--text);
    font-size: 12.5px;
    font-weight: 650;
    font-variant-numeric: tabular-nums;
    text-align: right;
  }

  /* 范围与策略分段控制 */
  .options-grid {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 10px;
  }
  .opt-group {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .opt-label {
    font-size: 11.5px;
    font-weight: 600;
    color: var(--text-muted);
  }
  .seg {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    padding: 3px;
    gap: 3px;
    border-radius: var(--r-md);
    border: 1px solid var(--border-soft);
    background: var(--panel-2);
  }
  .seg.seg-3 {
    grid-template-columns: repeat(3, minmax(0, 1fr));
  }
  .seg button {
    height: 28px;
    padding: 0 8px;
    border: none;
    border-radius: var(--r-sm);
    background: transparent;
    color: var(--text-muted);
    font-size: 12px;
    font-weight: 550;
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease);
  }
  .seg button:hover {
    color: var(--text);
  }
  .seg button.active {
    background: var(--panel);
    color: var(--accent);
    font-weight: 650;
    box-shadow: var(--rim);
  }

  .toggles {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
    margin-top: 2px;
  }
  .toggle-chip {
    display: inline-flex;
    align-items: center;
    gap: 7px;
    height: 28px;
    padding: 0 10px;
    border-radius: var(--r-full);
    border: 1px solid var(--border-soft);
    background: var(--panel-2);
    color: var(--text-muted);
    font-size: 11.5px;
    font-weight: 550;
    cursor: pointer;
    transition: border-color var(--t-fast) var(--ease), background var(--t-fast) var(--ease),
      color var(--t-fast) var(--ease);
  }
  .toggle-chip.on {
    border-color: var(--accent-border);
    background: var(--accent-soft);
    color: var(--text);
  }
  .t-box {
    width: 14px;
    height: 14px;
    border-radius: 4px;
    border: 1.5px solid var(--border);
    display: grid;
    place-items: center;
    color: var(--accent-contrast);
  }
  .toggle-chip.on .t-box {
    background: var(--accent);
    border-color: var(--accent);
  }

  .playlist-extra {
    display: flex;
    align-items: center;
    gap: 8px;
    color: var(--text-muted);
    margin-top: 2px;
  }
  .playlist-extra .field {
    flex: 1;
    height: 32px;
    padding: 0 10px;
    border-radius: var(--r-md);
    border: 1px solid var(--border);
    background: var(--panel-2);
    color: var(--text);
    font-size: 12.5px;
    outline: none;
  }
  .playlist-extra .field:focus {
    border-color: var(--accent);
  }

  /* 抽选预览列表 */
  .preview-summary {
    font-size: 11.5px;
    font-weight: 550;
    color: var(--text-muted);
  }
  .preview-list {
    max-height: 186px;
    overflow-y: auto;
    border-radius: var(--r-md);
    border: 1px solid var(--border-soft);
    background: var(--panel-2);
    padding: 4px;
  }
  .preview-empty {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 6px;
    padding: 26px 14px;
    font-size: 12px;
    color: var(--text-muted);
    text-align: center;
  }
  .p-row {
    display: grid;
    grid-template-columns: 24px minmax(0, 1fr) auto 38px 24px;
    align-items: center;
    gap: 8px;
    padding: 5px 8px;
    border-radius: var(--r-sm);
    transition: background var(--t-fast) var(--ease);
  }
  .p-row:hover {
    background: var(--panel-hover);
  }
  .p-idx {
    font-size: 11px;
    color: var(--text-faint);
    text-align: right;
  }
  .p-main {
    min-width: 0;
    display: flex;
    align-items: baseline;
    gap: 7px;
  }
  .p-title {
    font-size: 12.5px;
    font-weight: 550;
    color: var(--text);
    max-width: 62%;
  }
  .p-artist {
    font-size: 11.5px;
    color: var(--text-faint);
    flex: 1;
    min-width: 0;
  }
  .p-tags {
    display: inline-flex;
    align-items: center;
    gap: 4px;
  }
  .tag {
    padding: 1px 6px;
    border-radius: var(--r-full);
    font-size: 10px;
    font-weight: 650;
    background: var(--panel-hover);
    color: var(--text-muted);
  }
  .tag.kugou {
    background: var(--teal-soft);
    color: var(--teal);
  }
  .tag.netease {
    background: var(--rose-soft);
    color: var(--rose);
  }
  .tag.vip {
    background: color-mix(in srgb, #f59e0b 18%, transparent);
    color: #f59e0b;
  }
  .p-dur {
    font-size: 11px;
    color: var(--text-faint);
    text-align: right;
  }
  .p-del {
    display: grid;
    place-items: center;
    width: 22px;
    height: 22px;
    border: none;
    border-radius: var(--r-xs);
    background: transparent;
    color: var(--text-faint);
    cursor: pointer;
    opacity: 0;
    transition: opacity var(--t-fast) var(--ease), color var(--t-fast) var(--ease),
      background var(--t-fast) var(--ease);
  }
  .p-row:hover .p-del,
  .p-row:focus-within .p-del {
    opacity: 1;
  }
  .p-del:hover {
    background: var(--danger-soft);
    color: var(--danger);
  }

  .center-state,
  .empty-cloud {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 10px;
    padding: 40px 24px;
    text-align: center;
    color: var(--text-muted);
  }
  .empty-cloud h4 {
    margin: 2px 0 0;
    font-size: 15px;
    color: var(--text);
  }
  .empty-cloud p {
    margin: 0;
    max-width: 380px;
    font-size: 12.5px;
    line-height: 1.6;
  }
  .empty-actions {
    display: flex;
    align-items: center;
    gap: 10px;
    margin-top: 6px;
    flex-wrap: wrap;
    justify-content: center;
  }

  .foot {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 12px 18px 14px;
    border-top: 1px solid var(--divider);
    background: var(--panel);
  }
  .foot-right {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  @media (max-width: 600px) {
    .platform-grid,
    .options-grid {
      grid-template-columns: 1fr;
    }
    .seg.seg-3 {
      grid-template-columns: 1fr;
    }
  }
</style>
