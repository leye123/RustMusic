<script lang="ts">
  import type { Component } from 'svelte';

  export interface MenuItem {
    id: string;
    label: string;
    icon?: Component;
    danger?: boolean;
    run: () => void;
  }

  interface Props {
    x: number;
    y: number;
    items: MenuItem[];
    onclose: () => void;
  }

  let { x, y, items, onclose }: Props = $props();

  let el: HTMLDivElement | null = $state(null);
  let posX = $state(0);
  let posY = $state(0);

  // 贴边时向内收，避免菜单超出窗口
  $effect(() => {
    if (!el) return;
    const rect = el.getBoundingClientRect();
    posX = Math.min(x, Math.max(8, window.innerWidth - rect.width - 8));
    posY = Math.min(y, Math.max(8, window.innerHeight - rect.height - 8));
  });

  function closeOnOutside(e: MouseEvent) {
    if (el && !el.contains(e.target as Node)) onclose();
  }

  $effect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onclose();
    };
    // 延后一帧再注册，避免触发菜单的那次点击立刻把它关掉
    const timer = window.setTimeout(() => {
      window.addEventListener('mousedown', closeOnOutside);
      window.addEventListener('contextmenu', closeOnOutside);
    }, 0);
    window.addEventListener('keydown', onKey);
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener('mousedown', closeOnOutside);
      window.removeEventListener('contextmenu', closeOnOutside);
      window.removeEventListener('keydown', onKey);
    };
  });
</script>

<div class="context-menu" bind:this={el} style="left:{posX}px;top:{posY}px" role="menu">
  {#each items as item, i (item.id)}
    {#if i > 0 && item.danger && !items[i - 1].danger}
      <div class="context-sep"></div>
    {/if}
    <button
      class="context-item"
      class:danger={item.danger}
      role="menuitem"
      onclick={() => {
        item.run();
        onclose();
      }}
    >
      {#if item.icon}<item.icon size={15} strokeWidth={1.8} />{/if}
      <span>{item.label}</span>
    </button>
  {/each}
</div>
