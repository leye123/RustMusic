<script lang="ts">
  import { onMount } from 'svelte';
  import { getCurrentWindow } from '@tauri-apps/api/window';
  import { Minus, Square, Copy, X, AudioLines } from '@lucide/svelte';
  import { playerStore } from '../../stores/player.svelte';

  const win = getCurrentWindow();
  let maximized = $state(false);
  let barEl: HTMLElement | null = $state(null);

  const ps = $derived(playerStore.state);

  onMount(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    const onDblClick = (e: MouseEvent) => {
      if ((e.target as HTMLElement).closest('button')) return;
      void win.toggleMaximize();
    };
    barEl?.addEventListener('dblclick', onDblClick);
    const sync = () => {
      void win
        .isMaximized()
        .then((v) => {
          if (!disposed) maximized = v;
        })
        .catch(() => {});
    };
    sync();
    void win
      .onResized(sync)
      .then((un) => {
        if (disposed) un();
        else unlisten = un;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      unlisten?.();
      barEl?.removeEventListener('dblclick', onDblClick);
    };
  });

  const warn = (e: unknown) => console.warn('[titlebar] 窗口操作失败', e);

  function minimize() {
    void win.minimize().catch(warn);
  }
  function toggleMax() {
    void win.toggleMaximize().catch(warn);
  }
  function close() {
    void win.close().catch(warn);
  }
</script>

<header class="titlebar" data-tauri-drag-region bind:this={barEl}>
  <div class="brand" data-tauri-drag-region>
    <span class="logo">
      <AudioLines size={13} strokeWidth={2.4} />
    </span>
    <span class="name">RustMusic</span>
    {#if ps.currentSongTitle}
      <span class="now-pill" class:playing={ps.playing} data-tauri-drag-region>
        <span class="dot"></span>
        <span class="pill-text truncate">{ps.currentSongTitle}</span>
      </span>
    {/if}
  </div>

  <div class="spacer" data-tauri-drag-region></div>

  <div class="controls">
    <button class="wc" onclick={minimize} title="最小化" aria-label="最小化">
      <Minus size={14} strokeWidth={1.9} />
    </button>
    <button
      class="wc"
      onclick={toggleMax}
      title={maximized ? '向下还原' : '最大化'}
      aria-label={maximized ? '向下还原' : '最大化'}
    >
      {#if maximized}<Copy size={11} strokeWidth={1.9} />{:else}<Square size={10.5} strokeWidth={1.9} />{/if}
    </button>
    <button class="wc close" onclick={close} title="关闭" aria-label="关闭">
      <X size={14} strokeWidth={1.9} />
    </button>
  </div>
</header>

<style>
  .titlebar {
    display: flex;
    align-items: center;
    gap: 10px;
    height: var(--titlebar-h);
    flex-shrink: 0;
    padding: 0 6px 0 14px;
    background: var(--shell);
    user-select: none;
  }
  .brand {
    display: flex;
    align-items: center;
    gap: 9px;
    height: 100%;
    min-width: 0;
  }
  .logo {
    display: grid;
    place-items: center;
    width: 22px;
    height: 22px;
    flex-shrink: 0;
    border-radius: 7px;
    background: linear-gradient(135deg, var(--accent) 0%, var(--accent-2) 100%);
    color: var(--accent-contrast);
    box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.3), 0 4px 12px -4px var(--accent-glow);
  }
  .name {
    font-size: 12.5px;
    font-weight: 700;
    letter-spacing: -0.015em;
    color: var(--text);
  }
  .now-pill {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    max-width: 280px;
    height: 22px;
    padding: 0 9px;
    margin-left: 4px;
    border-radius: var(--r-full);
    background: var(--panel);
    border: 1px solid var(--border-soft);
    font-size: 11px;
    color: var(--text-muted);
  }
  .now-pill .dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    flex-shrink: 0;
    background: var(--text-faint);
  }
  .now-pill.playing .dot {
    background: var(--accent);
    box-shadow: 0 0 8px var(--accent-glow);
  }
  .pill-text {
    min-width: 0;
  }
  .spacer {
    flex: 1;
    height: 100%;
  }
  .controls {
    display: flex;
    align-items: center;
    gap: 3px;
  }
  .wc {
    width: 34px;
    height: 26px;
    display: grid;
    place-items: center;
    border: none;
    border-radius: var(--r-sm);
    background: transparent;
    color: var(--text-muted);
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease);
  }
  .wc:hover {
    background: var(--panel-hover);
    color: var(--text);
  }
  .wc.close:hover {
    background: #e11d48;
    color: #ffffff;
  }
  @media (max-width: 720px) {
    .now-pill {
      display: none;
    }
  }
</style>
