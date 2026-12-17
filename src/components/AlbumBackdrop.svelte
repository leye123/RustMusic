<script lang="ts">
  import { convertFileSrc } from '@tauri-apps/api/core';
  import { visualStore } from '../stores/visual.svelte';

  const v = $derived(visualStore.current);
  const showBlurImg = $derived(visualStore.backdrop && visualStore.quality !== 'low');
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

<!-- 全幅沉浸大气背景：最多 2 层（64×64 预模糊底图 + 单层复合渐变），零实时模糊滤镜 -->
<div class="backdrop" aria-hidden="true">
  {#if blurred}
    <img class="blur-img" src={blurred} alt="" decoding="async" />
  {/if}
  <div class="paint" style={paintStyle}></div>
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
  .paint {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
  }
</style>
