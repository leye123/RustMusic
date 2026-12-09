<script lang="ts">
  import { Music2 } from '@lucide/svelte';
  import { convertFileSrc } from '@tauri-apps/api/core';

  interface Props {
    path?: string | null;
    url?: string | null;
    size?: number;
    radius?: string;
    alt?: string;
  }

  let { path = null, url = null, size = 42, radius = 'var(--r-xs)', alt = '' }: Props = $props();

  let failed = $state(false);
  // 本地封面缓存文件走资源协议，云端封面直接用 CDN 直链
  const src = $derived(url || (path ? convertFileSrc(path) : null));
</script>

<div
  class="cover"
  style="width:{size}px;height:{size}px;border-radius:{radius}"
>
  {#if src && !failed}
    <img {src} {alt} loading="lazy" decoding="async" onerror={() => (failed = true)} />
  {:else}
    <Music2 size={Math.round(size * 0.32)} strokeWidth={1.6} />
  {/if}
</div>
