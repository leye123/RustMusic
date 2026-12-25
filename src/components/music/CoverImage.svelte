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

  function optimizeCoverUrl(raw: string | null | undefined, px: number): string | null {
    if (!raw) return null;
    const trimmed = raw.trim();
    if (!trimmed) return null;
    const lower = trimmed.toLowerCase();
    // 网易云 CDN 原图常为 1500–3000px，列表展示按显示尺寸追加 ?param= 避免占用大量 GPU 纹理内存
    if (lower.includes('music.126.net/') && !lower.includes('param=')) {
      const target = px > 0 && px <= 96 ? 180 : px > 0 && px <= 200 ? 320 : 400;
      const sep = trimmed.includes('?') ? '&' : '?';
      return `${trimmed}${sep}param=${target}y${target}`;
    }
    return trimmed;
  }

  let failed = $state(false);
  // 本地封面缓存优先（不依赖网络、已校验），云端 CDN 直链按尺寸裁切兜底
  const src = $derived(path ? convertFileSrc(path) : optimizeCoverUrl(url, size));

  // 源地址变更时（如虚拟列表复用或异步补全封面）重置失败状态，避免永久停在占位图标
  $effect(() => {
    void src;
    failed = false;
  });
</script>

<div
  class="cover"
  class:fill={size <= 0}
  style={size > 0
    ? `width:${size}px;height:${size}px;border-radius:${radius}`
    : `border-radius:${radius}`}
>
  {#if src && !failed}
    <img
      {src}
      {alt}
      loading="lazy"
      decoding="async"
      onerror={() => {
        // 封面加载失败原先只静默换成占位图标，排查时无从下手；
        // 这里把实际请求的地址与原始路径打出来。
        console.error('[cover] 封面加载失败', { src, path, url });
        failed = true;
      }}
    />
  {:else}
    <Music2 size={Math.round((size > 0 ? size : 120) * 0.32)} strokeWidth={1.6} />
  {/if}
</div>

<style>
  /* size <= 0 时填充父容器并锁定 1:1，避免各页面各写一套封面尺寸 */
  .cover.fill {
    width: 100%;
    aspect-ratio: 1;
  }
  .cover img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    display: block;
    /* 悬停微缩放由使用方通过 :global 触发，这里只声明过渡 */
    transition: transform 320ms var(--ease);
  }
  @media (prefers-reduced-motion: reduce) {
    .cover img {
      transition: none;
    }
  }
</style>
