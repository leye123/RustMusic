<script lang="ts">
  import { convertFileSrc } from '@tauri-apps/api/core';
  import { ListMusic, X, Trash2, Music2, XCircle } from '@lucide/svelte';
  import { playerApi } from '../services/player';
  import { mediaApi } from '../services/media';
  import { playerStore } from '../stores/player.svelte';
  import { noticeStore } from '../stores/notice.svelte';
  import { formatDuration, type Song } from '../types/music';

  interface Props {
    open: boolean;
    onclose: () => void;
  }
  let { open, onclose }: Props = $props();

  const ps = $derived(playerStore.state);

  let queue = $state<Song[]>([]);
  let loading = $state(false);
  let cover = $state<string | null>(null);
  let coverFor = $state<number | null>(null);

  // 虚拟滚动：队列可能上万首（播放全部会把整库塞进来），全量渲染会卡死
  const ROW = 46;
  const OVERSCAN = 6;
  let listEl: HTMLDivElement | null = $state(null);
  let scrollTop = $state(0);
  let viewportH = $state(520);

  function onScroll() {
    if (!listEl) return;
    scrollTop = listEl.scrollTop;
    viewportH = listEl.clientHeight || 520;
  }

  const visible = $derived.by(() => {
    if (queue.length === 0) return [] as { song: Song; i: number }[];
    const first = Math.max(0, Math.floor(scrollTop / ROW) - OVERSCAN);
    const last = Math.min(queue.length, Math.ceil((scrollTop + viewportH) / ROW) + OVERSCAN);
    const out: { song: Song; i: number }[] = [];
    for (let i = first; i < last; i++) out.push({ song: queue[i], i });
    return out;
  });

  async function refresh() {
    loading = true;
    try {
      queue = await playerApi.getQueue();
    } catch {
      queue = [];
    } finally {
      loading = false;
    }
  }

  $effect(() => {
    if (open) void refresh();
  });

  // 队列长度变化时刷新（切歌、增删、清空）
  $effect(() => {
    void ps.queueLen;
    if (open) void refresh();
  });

  // 当前歌曲封面
  $effect(() => {
    const id = ps.currentSongId;
    if (id === coverFor) return;
    coverFor = id;
    if (id === null || id === undefined) {
      cover = null;
      return;
    }
    mediaApi
      .getCurrentCover()
      .then((p) => (cover = p ? convertFileSrc(p) : null))
      .catch(() => (cover = null));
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
        // 队列可能已过期：刷新一下，用户能看到那首歌确实没了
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
      <button class="sq-icon" onclick={onclose} title="收起队列" aria-label="收起队列">
        <X size={15} />
      </button>
    </header>

    <!-- 当前播放：大封面 + 信息（对齐参考图右栏的 CURATED ALBUM 区块） -->
    <div class="sq-now">
      <div class="sq-cover" class:empty={!cover}>
        {#if cover}
          <img src={cover} alt="专辑封面" />
        {:else}
          <Music2 size={44} strokeWidth={1.2} />
        {/if}
      </div>
      <p class="sq-now-label">正在播放</p>
      <p class="sq-now-title" title={ps.currentSongTitle}>{ps.currentSongTitle || '暂无播放'}</p>
      <p class="sq-now-artist" title={ps.currentSongArtist}>{ps.currentSongArtist || '—'}</p>
    </div>

    <div class="sq-list-head">
      <span>队列</span>
      <span class="sq-count">{queue.length} 首</span>
      {#if queue.length > 0}
        <button class="sq-icon" onclick={clear} title="清空队列" aria-label="清空队列">
          <Trash2 size={14} />
        </button>
      {/if}
    </div>

    <div class="sq-list" bind:this={listEl} onscroll={onScroll}>
      {#if loading && queue.length === 0}
        <p class="sq-empty">加载中…</p>
      {:else if queue.length === 0}
        <p class="sq-empty">队列为空，先播放一首歌吧</p>
      {:else}
        <div class="sq-virtual" style="height:{queue.length * ROW}px">
          {#each visible as { song, i } (song.id + '-' + i)}
            <div
              class="sq-row"
              class:active={song.id === ps.currentSongId}
              style="top:{i * ROW}px"
              role="listitem"
            >
              <button class="sq-play" onclick={() => playIndex(i)} title={song.title}>
                <span class="sq-idx">{song.id === ps.currentSongId ? '▶' : i + 1}</span>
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
    width: 296px;
    flex-shrink: 0;
    display: flex;
    flex-direction: column;
    min-height: 0;
    border-left: 1px solid var(--border-soft);
    background: var(--panel);
    animation: sq-in 220ms var(--ease);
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
    padding: 14px 16px 10px;
  }
  .sq-title {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    font-size: 13px;
    font-weight: 600;
  }
  .sq-icon {
    display: grid;
    place-items: center;
    width: 26px;
    height: 26px;
    border: none;
    border-radius: var(--r-sm);
    background: transparent;
    color: var(--text-faint);
    cursor: pointer;
  }
  .sq-icon:hover {
    background: var(--panel-hover);
    color: var(--text);
  }

  .sq-now {
    padding: 0 16px 16px;
  }
  .sq-cover {
    width: 100%;
    aspect-ratio: 1;
    display: grid;
    place-items: center;
    border-radius: var(--r-lg);
    overflow: hidden;
    background: var(--panel-hover);
    color: var(--text-faint);
    box-shadow: 0 16px 40px rgba(0, 0, 0, 0.42);
  }
  /* 无封面时降低存在感：避免一个大空块占满右栏 */
  .sq-cover.empty {
    background: linear-gradient(145deg, var(--panel-hover), var(--panel));
    box-shadow: none;
    opacity: 0.7;
  }
  .sq-cover img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    display: block;
  }
  .sq-now-label {
    margin: 14px 0 0;
    font-size: 10px;
    font-weight: 600;
    letter-spacing: 0.12em;
    text-transform: uppercase;
    color: var(--text-faint);
  }
  .sq-now-title {
    margin: 6px 0 0;
    font-size: 16px;
    font-weight: 650;
    line-height: 1.3;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .sq-now-artist {
    margin: 4px 0 0;
    font-size: 12px;
    color: var(--text-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .sq-list-head {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 10px 16px;
    border-top: 1px solid var(--border-soft);
    font-size: 11px;
    font-weight: 600;
    letter-spacing: 0.08em;
    text-transform: uppercase;
    color: var(--text-faint);
  }
  .sq-count {
    margin-right: auto;
    font-weight: 500;
    letter-spacing: 0;
    text-transform: none;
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
    height: 46px;
    display: flex;
    align-items: center;
    border-radius: var(--r-sm);
    transition: background var(--t-fast) var(--ease);
  }
  .sq-row:hover {
    background: var(--panel-hover);
  }
  /* 整行可点播放；移出按钮独立存在，避免 button 嵌套 */
  .sq-play {
    flex: 1;
    min-width: 0;
    height: 100%;
    display: grid;
    grid-template-columns: 20px minmax(0, 1fr) 40px;
    align-items: center;
    gap: 10px;
    padding: 0 8px;
    border: none;
    border-radius: var(--r-sm);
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
    transition: opacity var(--t-fast) var(--ease), background var(--t-fast) var(--ease);
  }
  /* 悬停与键盘聚焦都要显示，否则键盘用户看不到这个操作 */
  .sq-row:hover .sq-remove,
  .sq-row:focus-within .sq-remove {
    opacity: 1;
  }
  .sq-remove:hover {
    background: var(--panel-hover);
    color: var(--danger);
  }
  .sq-row.active {
    background: var(--accent-soft);
  }
  .sq-row.active .sq-row-title {
    color: var(--accent);
    font-weight: 600;
  }
  .sq-idx {
    font-size: 11px;
    color: var(--text-faint);
    text-align: center;
  }
  .sq-row-text {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }
  .sq-row-title {
    font-size: 12.5px;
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
    padding: 28px 12px;
    margin: 0;
    font-size: 12px;
    color: var(--text-muted);
    text-align: center;
  }

  /* 窄窗口自动收起，避免挤压主内容 */
  @media (max-width: 1180px) {
    .side-queue {
      width: 260px;
    }
  }
</style>
