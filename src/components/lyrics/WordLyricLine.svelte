<script lang="ts">
  import {
    buildBilingualPlan,
    computeWordProgress,
  } from '../../services/lyricSync';
  import type {
    BilingualMode,
    LyricAlignment,
    LyricAnimationStyle,
    LyricLine,
  } from '../../types/music';

  interface Props {
    line: LyricLine;
    active?: boolean;
    past?: boolean;
    /** 当前等效播放时间（毫秒），仅在 active && wordByWordEnabled 时驱动逐字填充 */
    effectiveTimeMs?: number;
    bilingualMode?: BilingualMode;
    showTranslation?: boolean;
    preferredLang?: string;
    wordByWordEnabled?: boolean;
    animationStyle?: LyricAnimationStyle;
    animationSpeed?: number;
    alignment?: LyricAlignment;
    originalFontSize?: number;
    translationFontSize?: number;
    originalFontFamily?: string;
    translationFontFamily?: string;
    originalColor?: string;
    highlightColor?: string;
    translationColor?: string;
    originalOpacity?: number;
    translationOpacity?: number;
    /** 桌面悬浮歌词可选描边与阴影 */
    strokeEnabled?: boolean;
    strokeColor?: string;
    shadowEnabled?: boolean;
    compact?: boolean;
  }

  let {
    line,
    active = false,
    past = false,
    effectiveTimeMs = 0,
    bilingualMode = 'originalTop',
    showTranslation = true,
    preferredLang = 'zh',
    wordByWordEnabled = true,
    animationStyle = 'karaoke',
    animationSpeed = 1,
    alignment = 'left',
    originalFontSize = 20,
    translationFontSize = 14,
    originalFontFamily = 'inherit',
    translationFontFamily = 'inherit',
    originalColor = '',
    highlightColor = '',
    translationColor = '',
    originalOpacity = 0.92,
    translationOpacity = 0.72,
    strokeEnabled = false,
    strokeColor = '#090b10',
    shadowEnabled = false,
    compact = false,
  }: Props = $props();

  const plan = $derived(
    buildBilingualPlan(line, bilingualMode, showTranslation, preferredLang),
  );
  const useWordTiming = $derived(
    wordByWordEnabled && Boolean(line.isWordTimed && line.words && line.words.length > 0),
  );

  const transitionMs = $derived(Math.round(220 / Math.max(0.5, Math.min(2, animationSpeed))));
  const resolvedStrokeColor = $derived(strokeColor || '#05070d');
  const useKaraokeUnderlay = $derived(
    useWordTiming
      && active
      && animationStyle === 'karaoke'
      && (strokeEnabled || shadowEnabled),
  );

  // 非卡拉OK渐变的普通文字（上一句、下一句、译文、非逐字歌词、glow/step 模式）直接使用原生 text-shadow，
  // 由 Skia 字形图集直接渲染，零离屏 GPU filter 纹理分配。
  const textShadowCss = $derived.by(() => {
    const parts: string[] = [];
    if (strokeEnabled) {
      const c = resolvedStrokeColor;
      parts.push(
        `1px 0 0 ${c}`,
        `-1px 0 0 ${c}`,
        `0 1px 0 ${c}`,
        `0 -1px 0 ${c}`,
      );
    }
    if (shadowEnabled) {
      parts.push('0 2px 6px rgba(0, 0, 0, 0.85)');
    }
    return parts.join(', ');
  });

  const rootStyle = $derived(
    [
      `--wl-orig-size:${originalFontSize}px`,
      `--wl-tr-size:${translationFontSize}px`,
      `--wl-orig-font:${originalFontFamily || 'inherit'}`,
      `--wl-tr-font:${translationFontFamily || 'inherit'}`,
      originalColor ? `--wl-orig-color:${originalColor}` : '',
      highlightColor ? `--wl-hl-color:${highlightColor}` : '',
      translationColor ? `--wl-tr-color:${translationColor}` : '',
      `--wl-orig-alpha:${originalOpacity}`,
      `--wl-tr-alpha:${translationOpacity}`,
      `--wl-dur:${transitionMs}ms`,
      strokeEnabled ? `--wl-stroke-color:${resolvedStrokeColor}` : '',
      textShadowCss ? `--wl-text-shadow:${textShadowCss}` : '',
      `--wl-base-shadow:${textShadowCss || '0 0 0 transparent'}`,
    ]
      .filter(Boolean)
      .join(';'),
  );
</script>

{#snippet originalBlock()}
  <span
    class="wl-orig"
    class:is-word-timed={useWordTiming && active}
    class:has-underlay={useKaraokeUnderlay}
    class:anim-karaoke={animationStyle === 'karaoke'}
    class:anim-glow={animationStyle === 'glow'}
    class:anim-step={animationStyle === 'step'}
  >
    {#if useWordTiming && active && line.words}
      {#if useKaraokeUnderlay}
        <!-- 静态描边/阴影底层：整句播放期间零 DOM/样式变化，彻底替代 6 层 filter: drop-shadow 离屏 GPU 渲染 -->
        <span
          class="wl-underlay"
          class:has-stroke={strokeEnabled}
          class:has-shadow={shadowEnabled}
          aria-hidden="true"
        >{#each line.words as word, wi (wi)}<span class="wl-uword">{word.text}</span>{/each}</span>
      {/if}
      <span class="wl-fg">
        {#each line.words as word, wi (wi)}
          {@const pct = Math.round(computeWordProgress(word, effectiveTimeMs) * 100)}
          <span
            class="wl-word"
            class:todo={pct <= 0}
            class:done={pct >= 100}
            class:singing={pct > 0 && pct < 100}
            style={pct > 0 && pct < 100 ? `--wp:${pct}%` : undefined}
          >{word.text}</span>
        {/each}
      </span>
    {:else}
      {line.text || '♪'}
    {/if}
  </span>
{/snippet}

{#snippet translationBlock()}
  {#if plan.translationText}
    <span class="wl-tr">{plan.translationText}</span>
  {/if}
{/snippet}

<div
  class="wl-root"
  class:active
  class:past
  class:bg-vocal={Boolean(line.isBackground)}
  class:compact
  class:align-left={alignment === 'left'}
  class:align-center={alignment === 'center'}
  class:align-right={alignment === 'right'}
  class:dual={plan.dualColumns}
  style={rootStyle}
>
  {#if plan.translationFirst}
    {#if plan.showTranslation}{@render translationBlock()}{/if}
    {#if plan.showOriginal}{@render originalBlock()}{/if}
  {:else}
    {#if plan.showOriginal}{@render originalBlock()}{/if}
    {#if plan.showTranslation}{@render translationBlock()}{/if}
  {/if}
</div>

<style>
  .wl-root {
    display: flex;
    flex-direction: column;
    gap: 4px;
    width: 100%;
    transition:
      opacity var(--wl-dur, 220ms) var(--ease, ease),
      transform var(--wl-dur, 220ms) var(--ease, ease);
  }
  .wl-root.compact {
    gap: 2px;
  }
  .wl-root.align-left {
    align-items: flex-start;
    text-align: left;
  }
  .wl-root.align-center {
    align-items: center;
    text-align: center;
  }
  .wl-root.align-right {
    align-items: flex-end;
    text-align: right;
  }
  .wl-root.dual {
    gap: 6px;
  }
  .wl-root.bg-vocal .wl-orig {
    font-size: calc(var(--wl-orig-size, 20px) * 0.84);
    font-style: italic;
  }

  .wl-orig {
    position: relative;
    display: inline-block;
    max-width: 100%;
    font-family: var(--wl-orig-font, inherit);
    font-size: var(--wl-orig-size, 20px);
    line-height: 1.38;
    font-weight: 650;
    letter-spacing: 0.01em;
    color: var(--wl-orig-color, var(--imm-lyric-color, rgba(255, 255, 255, 0.92)));
    opacity: var(--wl-orig-alpha, 0.95);
    text-shadow: var(--wl-text-shadow, none);
    word-break: break-word;
    white-space: pre-wrap;
    transition: color var(--wl-dur, 220ms) ease;
  }
  /* 启用独立底层描边时，关闭外层 text-shadow 避免穿透卡拉OK渐变填充 */
  .wl-orig.has-underlay {
    text-shadow: none;
  }
  .wl-underlay {
    position: absolute;
    inset: 0;
    z-index: 0;
    pointer-events: none;
    user-select: none;
    color: transparent;
    -webkit-text-fill-color: transparent;
  }
  .wl-underlay.has-stroke {
    color: var(--wl-stroke-color, #05070d);
    -webkit-text-fill-color: var(--wl-stroke-color, #05070d);
    -webkit-text-stroke: 2.6px var(--wl-stroke-color, #05070d);
    paint-order: stroke fill;
  }
  .wl-underlay.has-shadow {
    text-shadow: 0 2px 6px rgba(0, 0, 0, 0.85);
  }
  .wl-uword {
    display: inline;
    white-space: pre-wrap;
  }
  .wl-fg {
    position: relative;
    z-index: 1;
  }
  .wl-root.active .wl-orig:not(.is-word-timed) {
    --hi: var(--wl-hl-color, var(--imm-text, #ffffff));
    font-weight: 750;
    color: var(--hi);
    opacity: 1;
  }
  /* 非逐字（普通逐行 LRC）歌词同样体现三种动效的视觉风格差异 */
  .wl-root.active .wl-orig:not(.is-word-timed).anim-glow {
    text-shadow:
      var(--wl-base-shadow, 0 0 0 transparent),
      0 0 12px color-mix(in srgb, var(--hi) 85%, transparent),
      0 0 24px color-mix(in srgb, var(--hi) 55%, transparent);
  }
  .wl-root.active .wl-orig:not(.is-word-timed).anim-step {
    transition: none;
    box-shadow: inset 0 -2.5px 0 color-mix(in srgb, var(--hi) 88%, transparent);
    padding-bottom: 2px;
  }
  :global(.dl-stage.vertical) .wl-root.active .wl-orig:not(.is-word-timed).anim-step {
    box-shadow: inset -2.5px 0 0 color-mix(in srgb, var(--hi) 88%, transparent);
    padding-bottom: 0;
    padding-right: 3px;
  }
  .wl-root.active .wl-orig.is-word-timed {
    font-weight: 750;
    opacity: 1;
  }

  .wl-word {
    display: inline;
    white-space: pre-wrap;
  }

  /* 动效 1：卡拉 OK 逐字平滑填充
   * 仅对正在演唱的那 1 个字（.singing）启用 background-clip: text 梯度裁剪，
   * 已唱（.done）与未唱（.todo）字词全部走原生纯色渲染，大幅降低 GPU 合成与显存开销。 */
  .anim-karaoke .wl-word {
    --base: var(--wl-orig-color, var(--imm-karaoke-base, rgba(255, 255, 255, 0.56)));
    --hi: var(--wl-hl-color, var(--imm-karaoke-hi, var(--accent, #38e8ff)));
    color: var(--base);
    text-shadow: none;
  }
  .anim-karaoke .wl-word.done {
    color: var(--hi);
  }
  .anim-karaoke .wl-word.singing {
    background-image: linear-gradient(
      90deg,
      var(--hi) 0%,
      var(--hi) var(--wp, 0%),
      var(--base) var(--wp, 0%),
      var(--base) 100%
    );
    -webkit-background-clip: text;
    background-clip: text;
    color: transparent;
    -webkit-text-fill-color: transparent;
  }
  :global(.dl-stage.vertical) .anim-karaoke .wl-word.singing {
    background-image: linear-gradient(
      180deg,
      var(--hi) 0%,
      var(--hi) var(--wp, 0%),
      var(--base) var(--wp, 0%),
      var(--base) 100%
    );
  }

  /* 动效 2：流光高亮（未唱微暗 → 当前字柔光绽放并轻盈上浮 → 已唱保留柔和余晕，零 GPU filter 负担） */
  .anim-glow .wl-word {
    --base: var(--wl-orig-color, var(--imm-karaoke-base, rgba(255, 255, 255, 0.56)));
    --hi: var(--wl-hl-color, var(--imm-karaoke-hi, var(--accent, #38e8ff)));
    display: inline-block;
    vertical-align: baseline;
    color: var(--base);
    opacity: 0.48;
    transform: translate3d(0, 0, 0) scale(1);
    text-shadow: var(--wl-text-shadow, none);
    transition:
      color var(--wl-dur, 220ms) ease,
      opacity var(--wl-dur, 220ms) ease,
      transform var(--wl-dur, 220ms) cubic-bezier(0.22, 1, 0.36, 1),
      text-shadow var(--wl-dur, 220ms) ease;
  }
  .anim-glow .wl-word.done {
    color: var(--hi);
    opacity: 0.96;
    text-shadow:
      var(--wl-base-shadow, 0 0 0 transparent),
      0 0 8px color-mix(in srgb, var(--hi) 52%, transparent);
  }
  .anim-glow .wl-word.singing {
    color: color-mix(in srgb, var(--hi) 68%, #ffffff);
    opacity: 1;
    transform: translate3d(0, -3px, 0) scale(1.07);
    text-shadow:
      var(--wl-base-shadow, 0 0 0 transparent),
      0 0 10px var(--hi),
      0 0 22px color-mix(in srgb, var(--hi) 82%, transparent);
  }
  :global(.dl-stage.vertical) .anim-glow .wl-word.singing {
    transform: translate3d(3px, 0, 0) scale(1.07);
  }

  /* 动效 3：利落步进（零过渡延迟，踩拍瞬时切换 + 节拍底轨/高亮光标块，节奏分明、零横向抖动） */
  .anim-step .wl-word {
    --base: var(--wl-orig-color, var(--imm-karaoke-base, rgba(255, 255, 255, 0.56)));
    --hi: var(--wl-hl-color, var(--imm-karaoke-hi, var(--accent, #38e8ff)));
    color: var(--base);
    opacity: 0.42;
    text-shadow: var(--wl-text-shadow, none);
    transition: none;
  }
  .anim-step .wl-word.done {
    color: var(--hi);
    opacity: 0.92;
  }
  .anim-step .wl-word.singing {
    color: color-mix(in srgb, var(--hi) 42%, #ffffff);
    opacity: 1;
    background: color-mix(in srgb, var(--hi) 24%, transparent);
    border-radius: 5px;
    box-shadow: inset 0 -3px 0 var(--hi);
  }
  :global(.dl-stage.vertical) .anim-step .wl-word.singing {
    box-shadow: inset -3px 0 0 var(--hi);
  }

  .wl-tr {
    display: inline-block;
    max-width: 100%;
    font-family: var(--wl-tr-font, inherit);
    font-size: var(--wl-tr-size, 14px);
    line-height: 1.42;
    font-weight: 550;
    color: var(--wl-tr-color, var(--imm-text-sub, rgba(255, 255, 255, 0.84)));
    opacity: var(--wl-tr-alpha, 0.85);
    text-shadow: var(--wl-text-shadow, none);
    word-break: break-word;
  }
  .wl-root.active .wl-tr {
    opacity: min(1, calc(var(--wl-tr-alpha, 0.85) + 0.12));
    font-weight: 600;
  }
  .wl-root.dual .wl-tr {
    padding: 2px 8px;
    border-radius: 6px;
    background: color-mix(in srgb, var(--wl-tr-color, #ffffff) 12%, transparent);
  }
</style>
