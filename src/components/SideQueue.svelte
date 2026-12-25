<script lang="ts">
  import { ListMusic, X, Trash2, Music2, XCircle, Loader2, Shuffle } from '@lucide/svelte';
  import { playerApi } from '../services/player';
  import { playerStore } from '../stores/player.svelte';
  import { visualStore } from '../stores/visual.svelte';
  import { noticeStore } from '../stores/notice.svelte';
  import { formatDuration, type Song } from '../types/music';

  interface Props {
    open: boolean;
    onclose: () => void;
    onopenCloudShuffle?: () => void;
  }
  let { open, onclose, onopenCloudShuffle }: Props = $props();

  const ps = $derived(playerStore.state);
  const cover = $derived(playerStore.currentCover);
  const ambience = $derived(visualStore.backdrop ? visualStore.current : null);

  let queue = $state<Song[]>([]);
  let loading = $state(false);
  let refreshSeq = 0;

  const ROW = 50;
  const OVERSCAN = 6;
  let listEl: HTMLDivElement | null = $state(null);
  let scrollTop = $state(0);
  let viewportH = $state(520);

  function onScroll() {
    if (!listEl) return;
    scrollTop = listEl.scrollTop;
    viewportH = listEl.clientHeight || 520;
  }

  $effect(() => {
    const el = listEl;
    if (!el || typeof ResizeObserver === 'undefined') return;
    viewportH = el.clientHeight || 520;
    const ro = new ResizeObserver(() => {
      viewportH = el.clientHeight || 520;
    });
    ro.observe(el);
    return () => ro.disconnect();
  });

  const visible = $derived.by(() => {
    if (queue.length === 0) return [] as { song: Song; i: number }[];
    const first = Math.max(0, Math.floor(scrollTop / ROW) - OVERSCAN);
    const last = Math.min(queue.length, Math.ceil((scrollTop + viewportH) / ROW) + OVERSCAN);
    const out: { song: Song; i: number }[] = [];
    for (let i = first; i < last; i++) out.push({ song: queue[i], i });
    return out;
  });

  async function refresh() {
    const seq = ++refreshSeq;
    loading = true;
    try {
      const list = await playerApi.getQueue();
      if (seq === refreshSeq) queue = list;
    } catch {
      if (seq === refreshSeq) queue = [];
    } finally {
      if (seq === refreshSeq) loading = false;
    }
  }

  $effect(() => {
    void ps.queueLen;
    if (open) {
      void refresh();
    } else {
      // 队列抽屉关闭或切进沉浸歌词页时释放前端数组副本，避免长期持有数百条歌曲对象
      refreshSeq += 1;
      queue = [];
    }
  });

  function playIndex(i: number) {
    playerApi
      .playIndex(i)
      .then((s) => {
        playerStore.update(s);
        void refresh();
      })
      .catch((e) => {
        noticeStore.show(String(e));
        void refresh();
      });
  }

  async function removeAt(i: number) {
    try {
      playerStore.update(await playerApi.queueRemove(i));
      await refresh();
    } catch (e) {
      noticeStore.show(String(e));
    }
  }

  async function clear() {
    try {
      playerStore.update(await playerApi.queueClear());
      await refresh();
    } catch (e) {
      noticeStore.show(String(e));
    }
  }
</script>

{#if open}
  <aside class="side-queue" aria-label="播放队列">
    <header class="sq-head">
      <span class="sq-title"><ListMusic size={15} /> 播放队列</span>
      <div class="sq-head-ops">
        {#if onopenCloudShuffle}
          <button
            class="sq-icon"
            onclick={() => onopenCloudShuffle?.()}
            title="跨平台云端随机播放"
            aria-label="跨平台云端随机播放"
          >
            <Shuffle size={14} />
          </button>
        {/if}
        {#if queue.length > 0}
          <button class="sq-icon" onclick={clear} title="清空队列" aria-label="清空队列">
            <Trash2 size={14} />
          </button>
        {/if}
        <button class="sq-icon" onclick={onclose} title="收起队列" aria-label="收起队列">
          <X size={15} />
        </button>
      </div>
    </header>

    <!-- 精炼横向当前播放卡片：释放近 2 倍纵向空间给待播队列 -->
    <div
      class="sq-now"
      style={ambience
        ? `--sq-glow:${ambience.primary}`
        : ''}
    >
      <div class="sq-cover" class:empty={!cover}>
        {#if cover}
          <img src={cover} alt="专辑封面" decoding="async" />
        {:else}
          <Music2 size={24} strokeWidth={1.4} />
        {/if}
      </div>
      <div class="sq-now-meta">
        <span class="sq-status" class:playing={ps.playing}>
          <span class="sq-dot"></span>
          {ps.playing ? '正在播放' : '已暂停'}
        </span>
        <p class="sq-now-title" title={ps.currentSongTitle}>{ps.currentSongTitle || '暂无播放'}</p>
        <p class="sq-now-artist" title={ps.currentSongArtist}>{ps.currentSongArtist || '—'}</p>
      </div>
    </div>

    <div class="sq-list-head">
      <span>接下来播放</span>
      <span class="chip">{queue.length} 首</span>
    </div>

    <div class="sq-list" bind:this={listEl} onscroll={onScroll}>
      {#if loading && queue.length === 0}
        <div class="sq-empty"><Loader2 size={14} class="rm-spin" /> 加载中…</div>
      {:else if queue.length === 0}
        <div class="sq-empty">队列为空，挑选一首歌加入聆听</div>
      {:else}
        <div class="sq-virtual" style="height:{queue.length * ROW}px">
          {#each visible as { song, i } (song.id + '-' + i)}
            {@const isCurrent = song.id === ps.currentSongId}
            <div
              class="sq-row"
              class:active={isCurrent}
              style="top:{i * ROW}px"
              role="listitem"
            >
              <button class="sq-play" onclick={() => playIndex(i)} title={song.title}>
                <span class="sq-idx">
                  {#if isCurrent}
                    <span class="equalizer" class:paused={!ps.playing}>
                      <span></span><span></span><span></span>
                    </span>
                  {:else}
                    {i + 1}
                  {/if}
                </span>
                <span class="sq-row-text">
                  <span class="sq-row-title truncate">{song.title}</span>
                  <span class="sq-row-artist truncate">{song.artist || '未知艺术家'}</span>
                </span>
                <span class="sq-row-time t-num">{formatDuration(song.duration)}</span>
              </button>
              <button
                class="sq-remove"
                onclick={() => removeAt(i)}
                title="移出队列"
                aria-label={`把 ${song.title} 移出队列`}
              >
                <XCircle size={14} />
              </button>
            </div>
          {/each}
        </div>
      {/if}
    </div>
  </aside>
{/if}

<style>
  .side-queue {
    width: 300px;
    flex-shrink: 0;
    display: flex;
    flex-direction: column;
    min-height: 0;
    border-radius: var(--r-lg);
    border: 1px solid var(--border-soft);
    background: var(--sidebar);
    box-shadow: var(--rim), var(--shell-shadow);
    overflow: hidden;
    animation: sq-in 200ms var(--ease);
  }
  /* 窄窗口下自动切换为右侧悬浮抽屉，绝不挤压主内容区 */
  @media (max-width: 960px) {
    .side-queue {
      position: fixed;
      top: calc(var(--titlebar-h) + 6px);
      right: 8px;
      bottom: calc(var(--player-h) + 14px);
      z-index: 60;
      width: min(300px, calc(100vw - 68px));
      background: var(--panel-elevated);
      box-shadow: var(--rim), var(--shadow-lg);
    }
  }
  @keyframes sq-in {
    from {
      opacity: 0;
      transform: translateX(12px);
    }
    to {
      opacity: 1;
      transform: none;
    }
  }

  .sq-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    height: 50px;
    flex-shrink: 0;
    padding: 0 12px 0 16px;
  }
  .sq-title {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    font-size: 13.5px;
    font-weight: 700;
    letter-spacing: -0.01em;
  }
  .sq-head-ops {
    display: flex;
    align-items: center;
    gap: 2px;
  }
  .sq-icon {
    display: grid;
    place-items: center;
    width: 28px;
    height: 28px;
    border: none;
    border-radius: var(--r-sm);
    background: transparent;
    color: var(--text-faint);
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease);
  }
  .sq-icon:hover {
    background: var(--panel-hover);
    color: var(--text);
  }

  /* 精炼的当前曲目卡片 */
  .sq-now {
    margin: 0 12px 12px;
    padding: 12px;
    display: flex;
    align-items: center;
    gap: 12px;
    border-radius: var(--r-md);
    border: 1px solid var(--border-soft);
    background:
      radial-gradient(100% 140% at 0% 0%, color-mix(in srgb, var(--sq-glow, var(--accent)) 22%, transparent) 0%, transparent 65%),
      var(--panel);
    box-shadow: var(--rim), var(--card-shadow);
  }
  .sq-cover {
    width: 64px;
    height: 64px;
    flex-shrink: 0;
    display: grid;
    place-items: center;
    border-radius: var(--r-sm);
    overflow: hidden;
    background: var(--panel-hover);
    color: var(--text-faint);
    border: 1px solid var(--border-soft);
    box-shadow: 0 8px 20px -8px rgba(0, 0, 0, 0.45);
  }
  .sq-cover.empty {
    box-shadow: none;
    opacity: 0.72;
  }
  .sq-cover img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    display: block;
  }
  .sq-now-meta {
    min-width: 0;
    flex: 1;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .sq-status {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    font-size: 10.5px;
    font-weight: 650;
    letter-spacing: 0.04em;
    color: var(--text-faint);
  }
  .sq-status.playing {
    color: var(--accent);
  }
  .sq-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: currentColor;
  }
  .sq-now-title {
    margin: 2px 0 0;
    font-size: 14px;
    font-weight: 650;
    line-height: 1.25;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .sq-now-artist {
    margin: 0;
    font-size: 12px;
    color: var(--text-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .sq-list-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 4px 16px 8px;
    font-size: 11px;
    font-weight: 650;
    letter-spacing: 0.05em;
    text-transform: uppercase;
    color: var(--text-faint);
  }

  .sq-list {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 0 8px 12px;
  }
  .sq-virtual {
    position: relative;
  }
  .sq-row {
    position: absolute;
    left: 0;
    right: 0;
    height: 50px;
    display: flex;
    align-items: center;
    border-radius: var(--r-md);
    border: 1px solid transparent;
    transition: background var(--t-fast) var(--ease), border-color var(--t-fast) var(--ease);
  }
  .sq-row:hover {
    background: var(--panel-hover);
  }
  .sq-play {
    flex: 1;
    min-width: 0;
    height: 100%;
    display: grid;
    grid-template-columns: 22px minmax(0, 1fr) 40px;
    align-items: center;
    gap: 8px;
    padding: 0 9px;
    border: none;
    border-radius: var(--r-md);
    background: transparent;
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
  }
  .sq-remove {
    display: grid;
    place-items: center;
    width: 26px;
    height: 26px;
    margin-right: 6px;
    flex-shrink: 0;
    border: none;
    border-radius: var(--r-xs);
    background: transparent;
    color: var(--text-faint);
    cursor: pointer;
    opacity: 0;
    transition: opacity var(--t-fast) var(--ease), background var(--t-fast) var(--ease),
      color var(--t-fast) var(--ease);
  }
  .sq-row:hover .sq-remove,
  .sq-row:focus-within .sq-remove {
    opacity: 1;
  }
  .sq-remove:hover {
    background: var(--danger-soft);
    color: var(--danger);
  }
  .sq-row.active {
    background: var(--accent-soft);
    border-color: color-mix(in srgb, var(--accent) 22%, transparent);
  }
  .sq-row.active .sq-row-title {
    color: var(--accent);
    font-weight: 650;
  }
  .sq-idx {
    display: grid;
    place-items: center;
    font-size: 11px;
    color: var(--text-faint);
    font-variant-numeric: tabular-nums;
  }
  .sq-row-text {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }
  .sq-row-title {
    font-size: 12.5px;
    font-weight: 550;
  }
  .sq-row-artist {
    font-size: 11px;
    color: var(--text-faint);
  }
  .sq-row-time {
    font-size: 11px;
    color: var(--text-faint);
    text-align: right;
  }
  .truncate {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .sq-empty {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 6px;
    padding: 36px 14px;
    margin: 0;
    font-size: 12px;
    color: var(--text-muted);
    text-align: center;
  }

  @media (max-width: 1180px) {
    .side-queue {
      width: 264px;
    }
  }
</style>
