<script lang="ts">
  import { onMount } from 'svelte';
  import { getCurrentWindow } from '@tauri-apps/api/window';
  import { Minus, Square, Copy, X, Music2 } from '@lucide/svelte';

  // 自绘标题栏：原生装饰已关闭（tauri.conf.json: decorations=false），
  // 拖拽靠 data-tauri-drag-region，按钮走 window API，关闭仍会触发 CloseRequested（收进托盘）。
  const win = getCurrentWindow();
  let maximized = $state(false);
  let barEl: HTMLElement | null = $state(null);

  onMount(() => {
    let unlisten: (() => void) | null = null;
    // 双击标题栏切换最大化：用 addEventListener 而不是模板指令，
    // 免掉 a11y 对「非交互元素带事件」的告警（header 自带 banner 角色）。
    const onDblClick = (e: MouseEvent) => {
      if ((e.target as HTMLElement).closest('button')) return;
      void win.toggleMaximize();
    };
    barEl?.addEventListener('dblclick', onDblClick);
    const sync = () => {
      void win
        .isMaximized()
        .then((v) => (maximized = v))
        .catch(() => {});
    };
    sync();
    void win
      .onResized(sync)
      .then((un) => (unlisten = un))
      .catch(() => {});
    return () => {
      unlisten?.();
      barEl?.removeEventListener('dblclick', onDblClick);
    };
  });

  // 窗口命令被 ACL 拒绝时 Promise 会静默失败，按钮就成了「点了没反应」；
  // 统一记一条警告，别让这类问题从界面上消失。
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
    <span class="logo"><Music2 size={14} strokeWidth={2.2} /></span>
    <span class="name">RustMusic</span>
  </div>
  <div class="spacer" data-tauri-drag-region></div>
  <div class="controls">
    <button class="wc" onclick={minimize} title="最小化" aria-label="最小化"><Minus size={15} strokeWidth={1.8} /></button>
    <button class="wc" onclick={toggleMax} title={maximized ? "向下还原" : "最大化"} aria-label={maximized ? "向下还原" : "最大化"}>
      {#if maximized}<Copy size={12} strokeWidth={1.8} />{:else}<Square size={11} strokeWidth={1.8} />{/if}
    </button>
    <button class="wc close" onclick={close} title="关闭" aria-label="关闭"><X size={15} strokeWidth={1.8} /></button>
  </div>
</header>

<style>
  .titlebar {
    display: flex;
    align-items: center;
    gap: 10px;
    height: var(--titlebar-h);
    flex-shrink: 0;
    padding-left: 14px;
    background: var(--sidebar);
    border-bottom: 1px solid var(--divider);
    user-select: none;
  }
  .brand {
    display: flex;
    align-items: center;
    gap: 8px;
    height: 100%;
  }
  .logo {
    display: grid;
    place-items: center;
    width: 24px;
    height: 24px;
    border-radius: 8px;
    background: var(--accent);
    color: var(--accent-contrast);
    box-shadow: var(--edge-highlight), 0 6px 14px -8px var(--accent);
  }
  .name {
    font-size: 12.5px;
    font-weight: 600;
    color: var(--text);
  }
  .spacer {
    flex: 1;
    height: 100%;
  }
  .controls {
    display: flex;
    height: 100%;
    align-items: stretch;
  }
  .wc {
    width: 46px;
    height: 100%;
    display: grid;
    place-items: center;
    border: none;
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
    background: #e5484d;
    color: #fff;
  }
</style>
