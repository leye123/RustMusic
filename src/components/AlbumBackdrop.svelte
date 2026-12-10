<script lang="ts">
  import { convertFileSrc } from '@tauri-apps/api/core';
  import { visualStore } from '../stores/visual.svelte';

  const v = $derived(visualStore.current);
  const blurred = $derived(v?.blurred ? convertFileSrc(v.blurred) : null);
</script>

{#if v}
  <!-- 纯装饰层：不参与交互、不进无障碍树 -->
  <div
    class="backdrop"
    class:lite={visualStore.quality !== 'high'}
    class:minimal={visualStore.quality === 'low'}
    aria-hidden="true"
  >
    <!-- 预处理好的 64x64 模糊封面：直接拉伸，不做实时 CSS 模糊（省掉持续重绘） -->
    {#if blurred}
      <img class="blur-img" src={blurred} alt="" />
    {/if}
    <div
      class="grad"
      style="background: linear-gradient(135deg, {v.background} 0%, {v.secondary} 130%)"
    ></div>
    <div
      class="glow"
      style="background: radial-gradient(58% 58% at 26% 28%, {v.primary}55, transparent 72%)"
    ></div>
    <div class="mask"></div>
  </div>
{/if}

<style>
  .backdrop {
    position: absolute;
    inset: 0;
    z-index: 0;
    overflow: hidden;
    pointer-events: none;
  }
  .blur-img,
  .grad,
  .glow,
  .mask {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
  }
  .blur-img {
    object-fit: cover;
    opacity: 0.55;
    /* 换歌时交叉淡入，不重建 DOM */
    transition: opacity 600ms var(--ease);
  }
  .grad {
    transition: background 600ms var(--ease);
  }
  .glow {
    filter: blur(42px);
    transition: background 600ms var(--ease);
  }
  /*
   * 性能档位：42px 模糊光斑是一层全屏离屏合成，是这一层里最贵的东西；
   * 省电模式再关掉氛围底图，只留纯色渐变。
   */
  .backdrop.lite .glow {
    filter: none;
    opacity: 0.8;
  }
  .backdrop.minimal .blur-img {
    display: none;
  }
  /* 暗色遮罩：保证歌词与文字对比度，背景只做氛围 */
  .mask {
    background: linear-gradient(180deg, rgba(10, 12, 16, 0.42), rgba(10, 12, 16, 0.78));
  }
</style>
