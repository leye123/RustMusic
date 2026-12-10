<script lang="ts">
  import { onMount } from 'svelte';
  import { Play, Pause, SkipBack, SkipForward, Music2 } from '@lucide/svelte';
  import { convertFileSrc } from '@tauri-apps/api/core';
  import { playerApi } from '../services/player';
  import { mediaApi } from '../services/media';
  import { playerStore } from '../stores/player.svelte';
  import { formatDuration } from '../types/music';

  let ps = $derived(playerStore.state);
  const positionSec = $derived(ps.positionMs / 1000);
  const durationSec = $derived(Math.max(ps.durationMs / 1000, 0));

  let cover = $state<string | null>(null);
  let coverFor = $state<number | null>(null);
  /// 拖动进度条期间用本地值渲染，避免被 4Hz 的状态事件打回去
  let dragging = $state(false);
  let dragValue = $state(0);
  /// 有一次拖动还没提交。不能拿 `dragging` 当这个标记：
  /// 实测 range 的事件顺序是 pointerup → change（同一帧内），
  /// 而 window 上的 pointerup 兜底会先把 dragging 置回 false，
  /// 于是 change 里再判断 dragging 就永远提前返回 —— 松手后不跳转。
  let pendingSeek = false;

  async function interact(value: boolean) {
    try {
      await playerApi.setMiniInteracting(value);
    } catch {
      /* 面板已关闭时忽略 */
    }
  }

  function startDrag() {
    dragging = true;
    pendingSeek = true;
    dragValue = Math.floor(positionSec);
    void interact(true);
  }

  function onDragInput(e: Event) {
    dragValue = Number((e.currentTarget as HTMLInputElement).value);
  }

  /// 提交拖动结果：既由 input 的 change 触发，也由 pointerup 兜底触发
  /// （拖到面板外松手不会产生 change）。谁先到谁提交，靠 pendingSeek 保证只提交一次。
  async function commitDrag() {
    if (!pendingSeek) return;
    pendingSeek = false;
    const target = Math.max(0, Math.round(dragValue));
    void interact(false);
    try {
      playerStore.update(await playerApi.seek(target));
    } catch {
      /* 无音频引擎时忽略 */
    } finally {
      // 等 seek 结果回来再交还渲染权，避免滑杆先弹回旧进度再跳到新位置
      dragging = false;
    }
  }

  async function toggle() {
    try {
      playerStore.update(ps.playing ? await playerApi.pause() : await playerApi.play());
    } catch {
      /* ignore */
    }
  }

  async function next() {
    try {
      playerStore.update(await playerApi.next());
    } catch {
      /* ignore */
    }
  }

  async function prev() {
    try {
      playerStore.update(await playerApi.previous());
    } catch {
      /* ignore */
    }
  }

  onMount(() => {
    let unlisten: (() => void) | null = null;
    playerApi.getState().then((s) => playerStore.update(s)).catch(() => {});
    playerApi
      .onState((s) => playerStore.update(s))
      .then((un) => (unlisten = un))
      .catch(() => {});

    // 在窗口外松手也要退出"交互中"，否则面板不会自动隐藏
    const stop = () => {
      // 在面板外松手不会触发 change，这里兜底走同一条提交路径
      if (pendingSeek) {
        void commitDrag();
        return;
      }
      if (dragging) {
        dragging = false;
        void interact(false);
      }
    };
    window.addEventListener('pointerup', stop);
    window.addEventListener('pointercancel', stop);

    return () => {
      unlisten?.();
      window.removeEventListener('pointerup', stop);
      window.removeEventListener('pointercancel', stop);
    };
  });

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
      .then((p) => {
        cover = p ? convertFileSrc(p) : null;
      })
      .catch(() => (cover = null));
  });
</script>

<div
  class="mini"
  role="group"
  aria-label="迷你播放器"
  onpointerdown={() => interact(true)}
  onpointerup={() => interact(false)}
>
  <div class="cover">
    {#if cover}
      <img src={cover} alt="" />
    {:else}
      <Music2 size={20} strokeWidth={1.6} />
    {/if}
  </div>

  <div class="mid">
    <div class="title" title={ps.currentSongTitle}>{ps.currentSongTitle || '未在播放'}</div>
    <div class="artist">{ps.currentSongArtist || '—'}</div>
    <div class="progress-row">
      <span class="time">{formatDuration(Math.floor(positionSec))}</span>
      <input
        class="bar"
        type="range"
        min="0"
        max={Math.max(1, Math.floor(durationSec))}
        step="1"
        value={dragging ? dragValue : Math.floor(positionSec)}
        disabled={durationSec <= 0}
        onpointerdown={startDrag}
        oninput={onDragInput}
        onchange={commitDrag}
        aria-label="播放进度"
      />
      <span class="time">{formatDuration(Math.floor(durationSec))}</span>
    </div>
  </div>

  <div class="controls">
    <button class="ctl" onclick={prev} title="上一首" aria-label="上一首">
      <SkipBack size={15} fill="currentColor" />
    </button>
    <button class="ctl primary" onclick={toggle} title={ps.playing ? '暂停' : '播放'} aria-label={ps.playing ? '暂停' : '播放'}>
      {#if ps.playing}
        <Pause size={16} fill="currentColor" />
      {:else}
        <Play size={16} fill="currentColor" />
      {/if}
    </button>
    <button class="ctl" onclick={next} title="下一首" aria-label="下一首">
      <SkipForward size={15} fill="currentColor" />
    </button>
  </div>
</div>

<style>
  .mini {
    box-sizing: border-box;
    height: 100vh;
    display: grid;
    grid-template-columns: 58px minmax(0, 1fr) auto;
    align-items: center;
    gap: 12px;
    padding: 14px 16px;
    border-radius: 14px;
    border: 1px solid var(--border);
    background: var(--mini-bg);
    box-shadow: 0 14px 34px rgba(0, 0, 0, 0.28);
    color: var(--text);
    user-select: none;
  }
  .cover {
    width: 58px;
    height: 58px;
    border-radius: 10px;
    overflow: hidden;
    display: grid;
    place-items: center;
    background: var(--panel-hover);
    color: var(--text-muted);
  }
  .cover img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    display: block;
  }
  .mid {
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 3px;
  }
  .title {
    font-size: 13px;
    font-weight: 600;
    line-height: 1.2;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .artist {
    font-size: 11px;
    color: var(--text-muted);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .progress-row {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-top: 2px;
  }
  .time {
    font-size: 10px;
    color: var(--text-muted);
    font-variant-numeric: tabular-nums;
    min-width: 30px;
  }
  .time:last-child {
    text-align: right;
  }
  .bar {
    -webkit-appearance: none;
    appearance: none;
    flex: 1;
    height: 12px;
    background: transparent;
    cursor: pointer;
  }
  .bar::-webkit-slider-runnable-track {
    height: 3px;
    border-radius: 999px;
    background: var(--border);
  }
  .bar::-webkit-slider-thumb {
    -webkit-appearance: none;
    appearance: none;
    width: 10px;
    height: 10px;
    margin-top: -3.5px;
    border-radius: 50%;
    background: var(--accent);
    box-shadow: 0 1px 4px rgba(0, 0, 0, 0.25);
  }
  .bar:disabled {
    cursor: default;
    opacity: 0.55;
  }
  .controls {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .ctl {
    display: grid;
    place-items: center;
    width: 28px;
    height: 28px;
    border: none;
    border-radius: 8px;
    background: transparent;
    color: var(--text-muted);
    cursor: pointer;
  }
  .ctl:hover {
    background: var(--panel-hover);
    color: var(--text);
  }
  .ctl.primary {
    width: 34px;
    height: 34px;
    border-radius: 50%;
    background: var(--accent);
    color: #fff;
  }
  .ctl.primary:hover {
    background: var(--accent);
    color: #fff;
    filter: brightness(1.08);
  }
</style>
