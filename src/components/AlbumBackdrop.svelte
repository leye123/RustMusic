<script lang="ts">
  import { convertFileSrc } from '@tauri-apps/api/core';
  import { visualStore } from '../stores/visual.svelte';
  import { backgroundStore } from '../stores/background.svelte';
  import { themeStore } from '../stores/theme.svelte';
  import { buildColorBackgroundCss, findBackgroundPreset } from '../services/background';

  const v = $derived(visualStore.current);
  const bgCfg = $derived(backgroundStore.config);
  const useCustomBg = $derived(backgroundStore.active && bgCfg.applyToLyrics);
  const isLight = $derived(themeStore.resolved === 'light');
  const isMinimal = $derived(themeStore.style === 'minimal');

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
    if (isLight) {
      return `background: linear-gradient(180deg, rgba(var(--rgb-bg), ${top}) 0%, rgba(var(--rgb-bg), ${mid}) 46%, rgba(var(--rgb-bg), ${bot}) 100%)`;
    }
    return `background: linear-gradient(180deg, rgba(8, 10, 16, ${top}) 0%, rgba(8, 10, 16, ${mid}) 46%, rgba(8, 10, 16, ${bot}) 100%)`;
  });

  const showBlurImg = $derived(!useCustomBg && visualStore.backdrop && visualStore.quality !== 'low');
  const blurred = $derived(showBlurImg && v?.blurred ? convertFileSrc(v.blurred) : null);

  // 把暗角/柔雾蒙版、主题风格光晕、专辑动态色与线性底色合并为单层 CSS 多重背景，
  // 随明暗模式与 6 套视觉皮肤实时响应，同时全程零 filter: blur() 离屏渲染开销。
  const paintStyle = $derived.by(() => {
    // 显式读取 style，确保切换皮肤时即使色板未变也能触发重算与视觉刷新
    void themeStore.style;

    if (isLight) {
      const veil = isMinimal
        ? 'linear-gradient(180deg, rgba(var(--rgb-bg), 0.84) 0%, rgba(var(--rgb-bg), 0.76) 46%, rgba(var(--rgb-bg), 0.92) 100%)'
        : 'linear-gradient(180deg, rgba(var(--rgb-bg), 0.72) 0%, rgba(var(--rgb-bg), 0.56) 44%, rgba(var(--rgb-bg), 0.86) 100%)';
      const themeGlow1 = isMinimal
        ? 'radial-gradient(58% 54% at 20% 24%, color-mix(in srgb, var(--accent) 9%, transparent) 0%, transparent 72%)'
        : 'radial-gradient(62% 58% at 20% 22%, color-mix(in srgb, var(--accent) 24%, transparent) 0%, transparent 72%)';
      const themeGlow2 = isMinimal
        ? 'radial-gradient(54% 50% at 84% 78%, color-mix(in srgb, var(--accent-2) 7%, transparent) 0%, transparent 72%)'
        : 'radial-gradient(56% 52% at 84% 78%, color-mix(in srgb, var(--accent-2) 18%, transparent) 0%, transparent 72%)';
      const base = 'linear-gradient(160deg, var(--panel-2) 0%, var(--bg) 100%)';

      if (!v || !visualStore.backdrop) {
        return `background: ${themeGlow1}, ${themeGlow2}, ${base}`;
      }
      if (visualStore.quality === 'low') {
        return `background: ${veil}, ${themeGlow1}, linear-gradient(145deg, color-mix(in srgb, ${v.primary} 16%, var(--bg)) 0%, var(--bg) 100%)`;
      }
      if (isMinimal) {
        return `background: ${veil}, ${themeGlow1}, ${themeGlow2}, linear-gradient(145deg, rgba(var(--rgb-bg), 0.78) 0%, rgba(var(--rgb-bg), 0.9) 100%)`;
      }
      return `background: ${veil}, ${themeGlow1}, ${themeGlow2}, radial-gradient(62% 58% at 24% 28%, ${v.primary}38 0%, transparent 72%), radial-gradient(56% 52% at 80% 72%, ${v.accent}2b 0%, transparent 72%), linear-gradient(145deg, rgba(var(--rgb-bg), ${blurred ? '0.68' : '0.92'}) 0%, rgba(var(--rgb-bg), ${blurred ? '0.82' : '0.98'}) 100%)`;
    }

    // 深色模式：融合当前风格皮肤的底色（--rgb-bg）与强调光晕（--accent / --accent-2）
    const mask = isMinimal
      ? 'linear-gradient(180deg, rgba(var(--rgb-bg), 0.72) 0%, rgba(var(--rgb-bg), 0.54) 44%, rgba(var(--rgb-bg), 0.88) 100%)'
      : 'linear-gradient(180deg, rgba(var(--rgb-bg), 0.54) 0%, rgba(var(--rgb-bg), 0.34) 44%, rgba(var(--rgb-bg), 0.82) 100%)';
    const themeGlow1 = isMinimal
      ? 'radial-gradient(60% 54% at 20% 24%, color-mix(in srgb, var(--accent) 12%, transparent) 0%, transparent 72%)'
      : 'radial-gradient(62% 56% at 18% 22%, color-mix(in srgb, var(--accent) 34%, transparent) 0%, transparent 72%)';
    const themeGlow2 = isMinimal
      ? 'radial-gradient(54% 50% at 84% 78%, color-mix(in srgb, var(--accent-2) 8%, transparent) 0%, transparent 72%)'
      : 'radial-gradient(56% 52% at 84% 78%, color-mix(in srgb, var(--accent-2) 24%, transparent) 0%, transparent 72%)';
    const base = 'linear-gradient(160deg, var(--panel) 0%, var(--bg) 52%, var(--shell-solid) 100%)';

    if (!v || !visualStore.backdrop) {
      return `background: ${themeGlow1}, ${themeGlow2}, ${base}`;
    }
    if (visualStore.quality === 'low') {
      return `background: ${mask}, ${themeGlow1}, linear-gradient(145deg, color-mix(in srgb, ${v.background} 55%, var(--bg)) 0%, var(--shell-solid) 125%)`;
    }
    if (isMinimal) {
      return `background: ${mask}, ${themeGlow1}, ${themeGlow2}, linear-gradient(145deg, rgba(var(--rgb-bg), ${blurred ? '0.78' : '0.96'}) 0%, var(--shell-solid) 100%)`;
    }
    const baseOpacity = blurred ? '0.68' : '0.92';
    return `background: ${mask}, ${themeGlow1}, ${themeGlow2}, radial-gradient(64% 60% at 24% 28%, ${v.primary}4d 0%, ${v.primary}14 48%, transparent 74%), radial-gradient(56% 54% at 80% 72%, ${v.accent}3a 0%, ${v.accent}10 48%, transparent 74%), linear-gradient(140deg, rgba(var(--rgb-bg), ${baseOpacity}) 0%, var(--shell-solid) 125%)`;
  });
</script>

<!-- 全幅沉浸大气背景：实时响应明暗模式、皮肤风格、自定义背景与专辑预模糊封面，零实时模糊滤镜 -->
<div class="backdrop" class:is-light={isLight} class:is-minimal={isMinimal} aria-hidden="true">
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
    background: var(--bg);
    contain: strict;
    transition: background var(--t-base) var(--ease);
  }
  .blur-img {
    position: absolute;
    inset: -3%;
    width: 106%;
    height: 106%;
    object-fit: cover;
    opacity: 0.44;
    transition: opacity var(--t-base) var(--ease);
  }
  .backdrop.is-minimal .blur-img {
    opacity: 0.22;
  }
  .backdrop.is-light .blur-img {
    opacity: 0.22;
  }
  .backdrop.is-light.is-minimal .blur-img {
    opacity: 0.1;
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
