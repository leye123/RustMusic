<script lang="ts">
  import { convertFileSrc } from '@tauri-apps/api/core';
  import { backgroundStore } from '../../stores/background.svelte';
  import {
    buildColorBackgroundCss,
    findBackgroundPreset,
  } from '../../services/background';

  const cfg = $derived(backgroundStore.config);
  const active = $derived(backgroundStore.active);

  const imageSrc = $derived.by(() => {
    if (cfg.mode !== 'image') return null;
    const target = cfg.blur > 0 && cfg.blurredPath ? cfg.blurredPath : cfg.imagePath;
    return target ? convertFileSrc(target) : null;
  });

  const paintBg = $derived.by(() => {
    if (cfg.mode === 'preset') {
      return findBackgroundPreset(cfg.presetId).css;
    }
    if (cfg.mode === 'color') {
      return buildColorBackgroundCss(cfg);
    }
    return '';
  });

  const scrimAlpha = $derived((Math.max(0, Math.min(90, cfg.overlay)) / 100).toFixed(3));
</script>

{#if active}
  <div class="custom-backdrop" aria-hidden="true">
    {#if cfg.mode === 'image' && imageSrc}
      <img
        class="bg-img"
        class:is-contain={cfg.fit === 'contain'}
        src={imageSrc}
        alt=""
        decoding="async"
      />
    {:else if paintBg}
      <div class="bg-paint" style="background: {paintBg}"></div>
    {/if}
    <div class="bg-scrim" style="--scrim-alpha: {scrimAlpha}"></div>
  </div>
{/if}

<style>
  .custom-backdrop {
    position: fixed;
    inset: 0;
    z-index: 0;
    pointer-events: none;
    overflow: hidden;
    contain: strict;
    background: var(--shell-solid);
  }
  .bg-img {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    object-fit: cover;
    object-position: center;
    display: block;
    user-select: none;
  }
  .bg-img.is-contain {
    object-fit: contain;
  }
  .bg-paint {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
  }
  /* 自适应明暗模式的柔和护眼蒙层，确保任何亮/暗图片下文字依然高对比度清晰 */
  .bg-scrim {
    position: absolute;
    inset: 0;
    background: rgba(8, 10, 16, var(--scrim-alpha, 0.36));
    transition: background 180ms var(--ease);
  }
  :global([data-theme='light']) .bg-scrim {
    background: rgba(246, 248, 252, var(--scrim-alpha, 0.36));
  }
</style>
