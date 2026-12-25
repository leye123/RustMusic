<script lang="ts">
  import { onMount } from 'svelte';
  import { getCurrentWindow } from '@tauri-apps/api/window';

  type ResizeDir =
    | 'North'
    | 'South'
    | 'East'
    | 'West'
    | 'NorthEast'
    | 'NorthWest'
    | 'SouthEast'
    | 'SouthWest';

  const win = getCurrentWindow();
  let disabled = $state(false);

  onMount(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    let rafId = 0;

    const check = () => {
      if (disposed) return;
      void Promise.all([win.isMaximized(), win.isFullscreen()])
        .then(([max, full]) => {
          if (!disposed) disabled = max || full;
        })
        .catch(() => {});
    };

    const scheduleCheck = () => {
      if (rafId) return;
      rafId = requestAnimationFrame(() => {
        rafId = 0;
        check();
      });
    };

    check();
    void win
      .onResized(scheduleCheck)
      .then((un) => {
        if (disposed) un();
        else unlisten = un;
      })
      .catch(() => {});

    return () => {
      disposed = true;
      if (rafId) cancelAnimationFrame(rafId);
      unlisten?.();
    };
  });

  function beginResize(dir: ResizeDir, e: MouseEvent) {
    if (e.button !== 0 || disabled) return;
    e.preventDefault();
    e.stopPropagation();
    void win.startResizeDragging(dir).catch(() => {});
  }
</script>

<!-- 无边框主窗口 8 方向缩放热区：绕过 WebView2 子窗口吞掉 WM_NCHITTEST 的系统限制，实现四边与四角自由缩放 -->
{#if !disabled}
  <div class="rz-edge rz-n" aria-hidden="true" onmousedown={(e) => beginResize('North', e)}></div>
  <div class="rz-edge rz-s" aria-hidden="true" onmousedown={(e) => beginResize('South', e)}></div>
  <div class="rz-edge rz-w" aria-hidden="true" onmousedown={(e) => beginResize('West', e)}></div>
  <div class="rz-edge rz-e" aria-hidden="true" onmousedown={(e) => beginResize('East', e)}></div>
  <div class="rz-corner rz-nw" aria-hidden="true" onmousedown={(e) => beginResize('NorthWest', e)}></div>
  <div class="rz-corner rz-ne" aria-hidden="true" onmousedown={(e) => beginResize('NorthEast', e)}></div>
  <div class="rz-corner rz-sw" aria-hidden="true" onmousedown={(e) => beginResize('SouthWest', e)}></div>
  <div class="rz-corner rz-se" aria-hidden="true" onmousedown={(e) => beginResize('SouthEast', e)}></div>
{/if}

<style>
  .rz-edge,
  .rz-corner {
    position: fixed;
    z-index: 9999;
    user-select: none;
    -webkit-user-select: none;
    background: transparent;
  }
  .rz-n {
    top: 0;
    left: 10px;
    right: 10px;
    height: 4px;
    cursor: ns-resize;
  }
  .rz-s {
    bottom: 0;
    left: 10px;
    right: 10px;
    height: 5px;
    cursor: ns-resize;
  }
  .rz-w {
    left: 0;
    top: 10px;
    bottom: 10px;
    width: 5px;
    cursor: ew-resize;
  }
  .rz-e {
    right: 0;
    top: 10px;
    bottom: 10px;
    width: 5px;
    cursor: ew-resize;
  }
  .rz-corner {
    width: 10px;
    height: 10px;
  }
  .rz-nw {
    top: 0;
    left: 0;
    cursor: nwse-resize;
  }
  .rz-ne {
    top: 0;
    right: 0;
    cursor: nesw-resize;
  }
  .rz-sw {
    bottom: 0;
    left: 0;
    cursor: nesw-resize;
  }
  .rz-se {
    bottom: 0;
    right: 0;
    cursor: nwse-resize;
  }
</style>
