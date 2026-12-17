<script lang="ts">
  import { convertFileSrc } from '@tauri-apps/api/core';
  import { visualStore } from '../stores/visual.svelte';
  import { backgroundStore } from '../stores/background.svelte';
  import { buildColorBackgroundCss, findBackgroundPreset } from '../services/background';

  const v = $derived(visualStore.current);
  const bgCfg = $derived(backgroundStore.config);
  const useCustomBg = $derived(backgroundStore.active && bgCfg.applyToLyrics);

  const customImgSrc = $derived.by(() => {
    if (!useCustomBg || bgCfg.mode !== 'image') return null;
    const target = bgCfg.blur > 0 && bgCfg.blurredPath ? bgCfg.blurredPath : bgCfg.imagePath;
    return target ? convertFileSrc(target) : null;
  });

  const customPaint = $derived.by(() => {
    if (!useCustomBg) return '';
    if (bgCfg.mode === 'preset') return findBackgroundPreset(bgCfg.presetId).css;
    if (bgCfg.mode === 'color') return buildColorBackgroundCss(bgCfg);
    return '';
  });

  const customLyricsMask = $derived.by(() => {
    const base = Math.max(0.32, Math.min(0.86, bgCfg.overlay / 100 + 0.14));
    const top = Math.min(0.9, base + 0.08).toFixed(3);
    const mid = Math.max(0.24, base - 0.06).toFixed(3);
    const bot = Math.min(0.92, base + 0.2).toFixed(3);
    return `background: linear-gradient(180deg, rgba(8, 10, 16, ${top}) 0%, rgba(8, 10, 16, ${mid}) 46%, rgba(8, 10, 16, ${bot}) 100%)`;
  });

  const showBlurImg = $derived(!useCustomBg && visualStore.backdrop && visualStore.quality !== 'low');
  const blurred = $derived(showBlurImg && v?.blurred ? convertFileSrc(v.blurred) : null);

  // 把暗角蒙版、双色径向光晕和线性底色合并为单层 CSS 多重背景，
  // 彻底移除全屏 filter: blur(40px) 离屏渲染目标，避免 WebView2 GPU/渲染进程内存飙升。
  const paintStyle = $derived.by(() => {
    const mask =
      'linear-gradient(180deg, rgba(8, 10, 16, 0.44) 0%, rgba(8, 10, 16, 0.28) 42%, rgba(8, 10, 16, 0.74) 100%)';
    if (!v) {
      return `background: ${mask}, radial-gradient(62% 58% at 22% 24%, rgba(124, 117, 255, 0.32) 0%, transparent 72%), radial-gradient(54% 52% at 82% 76%, rgba(56, 189, 248, 0.22) 0%, transparent 72%), linear-gradient(160deg, #0d101b 0%, #090b12 100%)`;
    }
    if (visualStore.quality === 'low') {
      return `background: ${mask}, linear-gradient(145deg, ${v.background} 0%, ${v.secondary} 125%)`;
    }
    const baseOpacity = blurred ? 'cc' : 'ff';
    return `background: ${mask}, radial-gradient(64% 60% at 22% 26%, ${v.primary}66 0%, ${v.primary}18 46%, transparent 74%), radial-gradient(56% 54% at 82% 74%, ${v.accent}4d 0%, ${v.accent}14 48%, transparent 74%), linear-gradient(140deg, ${v.background}${baseOpacity} 0%, ${v.secondary}${baseOpacity} 125%)`;
  });
</script>

<!-- 全幅沉浸大气背景：支持跟随自定义背景或专辑预模糊封面，零实时模糊滤镜 -->
<div class="backdrop" aria-hidden="true">
  {#if useCustomBg}
    {#if bgCfg.mode === 'image' && customImgSrc}
      <img
        class="custom-img"
        class:is-contain={bgCfg.fit === 'contain'}
        src={customImgSrc}
        alt=""
        decoding="async"
      />
    {:else if customPaint}
      <div class="paint" style="background: {customPaint}"></div>
    {/if}
    <div class="paint" style={customLyricsMask}></div>
  {:else}
    {#if blurred}
      <img class="blur-img" src={blurred} alt="" decoding="async" />
    {/if}
    <div class="paint" style={paintStyle}></div>
  {/if}
</div>

<style>
  .backdrop {
    position: absolute;
    inset: 0;
    z-index: 0;
    overflow: hidden;
    pointer-events: none;
    background: #0a0c13;
    contain: strict;
  }
  .blur-img {
    position: absolute;
    inset: -3%;
    width: 106%;
    height: 106%;
    object-fit: cover;
    opacity: 0.52;
  }
  .custom-img {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    object-fit: cover;
    object-position: center;
  }
  .custom-img.is-contain {
    object-fit: contain;
  }
  .paint {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
  }
</style>
