<script lang="ts">
  import { convertFileSrc } from '@tauri-apps/api/core';
  import {
    Image as ImageIcon,
    Sparkles,
    Palette,
    Upload,
    Trash2,
    RotateCcw,
    Check,
    Loader2,
    Layers,
  } from '@lucide/svelte';
  import { backgroundStore } from '../../stores/background.svelte';
  import {
    BACKGROUND_PRESETS,
    buildColorBackgroundCss,
    findBackgroundPreset,
    type BackgroundFit,
    type BackgroundMode,
  } from '../../services/background';

  interface Props {
    onsaved?: () => void;
  }
  let { onsaved }: Props = $props();

  const cfg = $derived(backgroundStore.config);
  const active = $derived(backgroundStore.active);

  let fileInput: HTMLInputElement | null = $state(null);
  let dragOver = $state(false);
  /** 面板当前展开的标签页（允许在尚未导入图片时停留在「本地图片」上传页签，不干扰当前生效背景） */
  let uiTab = $state<BackgroundMode>(backgroundStore.config.mode);
  let lastSyncedMode = backgroundStore.config.mode;

  $effect(() => {
    const m = cfg.mode;
    if (m !== lastSyncedMode) {
      lastSyncedMode = m;
      uiTab = m;
    }
  });

  const modeTabs: { id: BackgroundMode; label: string }[] = [
    { id: 'none', label: '默认样式' },
    { id: 'preset', label: '精选渐变' },
    { id: 'image', label: '本地图片' },
    { id: 'color', label: '纯色 / 渐变' },
  ];

  const modeBadge = $derived(
    cfg.mode === 'image' && cfg.imagePath
      ? '自定义图片'
      : cfg.mode === 'preset'
        ? findBackgroundPreset(cfg.presetId).name
        : cfg.mode === 'color'
          ? cfg.colorSecondary
            ? '双色渐变'
            : '自定义纯色'
          : '默认',
  );

  const quickColorSwatches: { name: string; c1: string; c2: string; angle: number }[] = [
    { name: '深邃星海', c1: '#141b33', c2: '#2a1d3d', angle: 135 },
    { name: '暮夜绯红', c1: '#26121b', c2: '#15192b', angle: 135 },
    { name: '松影青黛', c1: '#0e221b', c2: '#10202e', angle: 145 },
    { name: '暖棕复古', c1: '#231810', c2: '#141114', angle: 135 },
    { name: '冷雾天青', c1: '#dbeafe', c2: '#ede9fe', angle: 135 },
    { name: '纯黑极简', c1: '#09090b', c2: '', angle: 135 },
  ];

  const angleOptions = [45, 90, 135, 180, 225, 315];

  const previewImageSrc = $derived.by(() => {
    if (cfg.mode !== 'image') return null;
    const target = cfg.blur > 0 && cfg.blurredPath ? cfg.blurredPath : cfg.imagePath;
    return target ? convertFileSrc(target) : null;
  });

  const previewPaint = $derived.by(() => {
    if (cfg.mode === 'preset') return findBackgroundPreset(cfg.presetId).css;
    if (cfg.mode === 'color') return buildColorBackgroundCss(cfg);
    return '';
  });

  const previewScrimAlpha = $derived((Math.max(0, Math.min(90, cfg.overlay)) / 100).toFixed(3));
  const previewPanelAlpha = $derived((Math.max(20, Math.min(95, cfg.surfaceOpacity)) / 100).toFixed(2));
  const previewCanvasAlpha = $derived(
    Math.max(0.08, Math.min(0.82, (cfg.surfaceOpacity / 100) * 0.52)).toFixed(2),
  );

  function selectMode(mode: BackgroundMode) {
    uiTab = mode;
    if (mode === 'image' && !cfg.imagePath) {
      // 尚未导入图片时仅展开上传区，保留当前背景直到用户完成图片导入
      return;
    }
    backgroundStore.update({ mode }, { immediate: true });
    onsaved?.();
  }

  function selectPreset(presetId: string) {
    backgroundStore.update({ mode: 'preset', presetId }, { immediate: true });
    onsaved?.();
  }

  function selectFit(fit: BackgroundFit) {
    backgroundStore.update({ fit }, { immediate: true });
    onsaved?.();
  }

  function toggleGradient(on: boolean) {
    backgroundStore.update(
      {
        mode: 'color',
        colorSecondary: on ? cfg.colorSecondary || '#2d1f3d' : '',
      },
      { immediate: true },
    );
    onsaved?.();
  }

  function applyColorSwatch(c1: string, c2: string, angle: number) {
    backgroundStore.update(
      { mode: 'color', color: c1, colorSecondary: c2, gradientAngle: angle },
      { immediate: true },
    );
    onsaved?.();
  }

  function openPicker() {
    fileInput?.click();
  }

  async function handleFiles(files: FileList | null | undefined) {
    const file = files?.[0];
    if (!file) return;
    const ok = await backgroundStore.importFile(file);
    if (ok) onsaved?.();
    if (fileInput) fileInput.value = '';
  }

  function onDrop(e: DragEvent) {
    e.preventDefault();
    dragOver = false;
    void handleFiles(e.dataTransfer?.files);
  }

  async function handleClearImage() {
    const ok = await backgroundStore.clearImage();
    if (ok) onsaved?.();
  }

  async function handleReset() {
    uiTab = 'none';
    const ok = await backgroundStore.resetToDefault();
    if (ok) onsaved?.();
  }
</script>

<section class="card bg-card">
  <div class="head">
    <span class="head-ico tone-rose"><ImageIcon size={16} /></span>
    <h3>自定义背景</h3>
    <span class="badge">{modeBadge}</span>
    {#if active}
      <button type="button" class="btn ghost sm head-reset" onclick={handleReset}>
        <RotateCcw size={13} /> 恢复默认
      </button>
    {/if}
  </div>
  <p class="muted">
    支持导入本地壁纸、精选工作室渐变或自定义配色；背景模糊由后端预渲染，保持低显存占用与清晰文字对比度。
  </p>

  <!-- 模式切换 + 实时迷你窗口预览 -->
  <div class="bg-top">
    <div class="bg-controls-col">
      <div class="mode-bar" role="tablist" aria-label="背景类型">
        {#each modeTabs as tab (tab.id)}
          <button
            type="button"
            role="tab"
            class="mode-pill"
            class:active={uiTab === tab.id}
            aria-selected={uiTab === tab.id}
            onclick={() => selectMode(tab.id)}
          >
            {#if tab.id === 'preset'}
              <Sparkles size={13} />
            {:else if tab.id === 'image'}
              <ImageIcon size={13} />
            {:else if tab.id === 'color'}
              <Palette size={13} />
            {:else}
              <Layers size={13} />
            {/if}
            <span>{tab.label}</span>
          </button>
        {/each}
      </div>

      <p class="mode-hint muted">
        {#if uiTab === 'none'}
          当前使用主题默认实色画布与专辑氛围光晕，切换到其他模式即可个性化全局窗口背景。
        {:else if uiTab === 'preset'}
          挑选 8 套工作室调色渐变背景，零图片内存占用，实时生效于全窗口。
        {:else if uiTab === 'image'}
          支持 JPG、PNG、WebP、BMP、AVIF，导入时自动等比优化至 1080p 并安全保存在数据目录内。
        {:else}
          自由搭配单色或双色线性渐变，配合面板通透度打造专属视觉氛围。
        {/if}
      </p>
    </div>

    <!-- 实时窗口微缩预览 -->
    <div class="mini-stage" aria-label="背景效果实时预览">
      <div class="stage-bg">
        {#if cfg.mode === 'image' && previewImageSrc}
          <img
            class="stage-img"
            class:is-contain={cfg.fit === 'contain'}
            src={previewImageSrc}
            alt=""
          />
        {:else if previewPaint}
          <div class="stage-paint" style="background: {previewPaint}"></div>
        {:else}
          <div class="stage-default"></div>
        {/if}
        {#if active}
          <div class="stage-scrim" style="--scrim: {previewScrimAlpha}"></div>
        {/if}
      </div>

      <div
        class="stage-ui"
        style="--p-alpha: {active ? previewPanelAlpha : '1'}; --c-alpha: {active ? previewCanvasAlpha : '1'}"
      >
        <div class="stage-titlebar">
          <span class="st-dot"></span>
          <span class="st-dot"></span>
          <span class="st-dot"></span>
        </div>
        <div class="stage-body">
          <div class="stage-sidebar">
            <span class="st-line active"></span>
            <span class="st-line"></span>
            <span class="st-line short"></span>
          </div>
          <div class="stage-main">
            <div class="stage-card">
              <span class="st-accent"></span>
              <span class="st-line"></span>
              <span class="st-line short"></span>
            </div>
          </div>
        </div>
        <div class="stage-dock">
          <span class="st-cover"></span>
          <span class="st-bar"></span>
        </div>
      </div>

      {#if backgroundStore.renderingBlur}
        <span class="stage-badge"><Loader2 size={11} class="rm-spin" /> 渲染模糊中</span>
      {/if}
    </div>
  </div>

  {#if backgroundStore.error}
    <div class="bg-err">{backgroundStore.error}</div>
  {/if}

  <!-- 1. 精选渐变面板 -->
  {#if uiTab === 'preset'}
    <div class="sub-panel">
      <p class="row-title">精选氛围渐变</p>
      <div class="preset-grid">
        {#each BACKGROUND_PRESETS as p (p.id)}
          <button
            type="button"
            class="preset-card"
            class:active={cfg.presetId === p.id}
            onclick={() => selectPreset(p.id)}
          >
            <span class="preset-swatch" style="background: {p.preview}">
              {#if cfg.presetId === p.id}
                <span class="preset-check"><Check size={12} /></span>
              {/if}
            </span>
            <span class="preset-meta">
              <span class="preset-name">{p.name}</span>
              <span class="preset-desc">{p.desc}</span>
            </span>
          </button>
        {/each}
      </div>
    </div>
  {/if}

  <!-- 2. 本地图片面板 -->
  {#if uiTab === 'image'}
    <div class="sub-panel">
      <input
        bind:this={fileInput}
        class="sr-only"
        type="file"
        accept="image/png,image/jpeg,image/webp,image/bmp,image/avif,image/gif"
        onchange={(e) => void handleFiles((e.currentTarget as HTMLInputElement).files)}
      />

      <div
        class="dropzone"
        class:is-over={dragOver}
        class:has-img={!!cfg.imagePath}
        role="region"
        aria-label="背景图片导入区域"
        ondragover={(e) => {
          e.preventDefault();
          dragOver = true;
        }}
        ondragleave={() => (dragOver = false)}
        ondrop={onDrop}
      >
        {#if cfg.imagePath && previewImageSrc}
          <img class="drop-thumb" src={previewImageSrc} alt="当前背景预览" />
        {:else}
          <span class="drop-ico"><Upload size={20} /></span>
        {/if}

        <div class="drop-copy">
          <p class="row-title">
            {#if backgroundStore.importing}
              正在优化并导入图片…
            {:else if cfg.imagePath}
              已导入本地背景图片
            {:else}
              拖拽图片到此处，或点击选择本地壁纸
            {/if}
          </p>
          <p class="muted">
            支持 JPG / PNG / WebP / BMP / AVIF · 自动缩放至 ≤1080p，节省内存与磁盘空间
          </p>
        </div>

        <div class="drop-actions">
          <button
            type="button"
            class="btn primary sm"
            onclick={openPicker}
            disabled={backgroundStore.importing}
          >
            {#if backgroundStore.importing}
              <Loader2 size={13} class="rm-spin" /> 处理中…
            {:else}
              <Upload size={13} /> {cfg.imagePath ? '更换图片' : '选择图片'}
            {/if}
          </button>
          {#if cfg.imagePath}
            <button
              type="button"
              class="btn sm"
              onclick={handleClearImage}
              disabled={backgroundStore.importing}
            >
              <Trash2 size={13} /> 移除
            </button>
          {/if}
        </div>
      </div>

      {#if cfg.imagePath}
        <div class="setting-row">
          <div>
            <p class="row-title">图片填充方式</p>
            <p class="muted">铺满裁切可消除黑边；完整适应会保留图片全部画面。</p>
          </div>
          <div class="options inline">
            <button
              type="button"
              class="option"
              class:active={cfg.fit === 'cover'}
              onclick={() => selectFit('cover')}
            >
              铺满裁切
            </button>
            <button
              type="button"
              class="option"
              class:active={cfg.fit === 'contain'}
              onclick={() => selectFit('contain')}
            >
              完整适应
            </button>
          </div>
        </div>

        <div class="slider-row">
          <div class="slider-head">
            <div>
              <p class="row-title">背景模糊程度</p>
              <p class="muted">0% 保持原图锐利；提高模糊可突出前景文字（后端预渲染，不增加实时 GPU 开销）。</p>
            </div>
            <span class="slider-val t-num">{cfg.blur}%</span>
          </div>
          <input
            class="bg-range"
            type="range"
            min="0"
            max="100"
            step="5"
            value={cfg.blur}
            aria-label="背景模糊程度"
            oninput={(e) => {
              const v = Number((e.currentTarget as HTMLInputElement).value);
              backgroundStore.update({ blur: v });
            }}
            onchange={() => onsaved?.()}
          />
        </div>
      {/if}
    </div>
  {/if}

  <!-- 3. 自定义纯色 / 渐变面板 -->
  {#if uiTab === 'color'}
    <div class="sub-panel">
      <div class="color-bar">
        <label class="color-picker">
          <span class="picker-label">主色</span>
          <span class="picker-box">
            <input
              type="color"
              value={cfg.color}
              oninput={(e) =>
                backgroundStore.update({
                  mode: 'color',
                  color: (e.currentTarget as HTMLInputElement).value,
                })}
              onchange={() => onsaved?.()}
            />
            <span class="t-num">{cfg.color.toUpperCase()}</span>
          </span>
        </label>

        <div class="color-grad-toggle">
          <span class="picker-label">双色渐变</span>
          <div class="options inline">
            <button
              type="button"
              class="option"
              class:active={!!cfg.colorSecondary}
              onclick={() => toggleGradient(true)}
            >
              开启
            </button>
            <button
              type="button"
              class="option"
              class:active={!cfg.colorSecondary}
              onclick={() => toggleGradient(false)}
            >
              纯色
            </button>
          </div>
        </div>

        {#if cfg.colorSecondary}
          <label class="color-picker">
            <span class="picker-label">次色</span>
            <span class="picker-box">
              <input
                type="color"
                value={cfg.colorSecondary}
                oninput={(e) =>
                  backgroundStore.update({
                    mode: 'color',
                    colorSecondary: (e.currentTarget as HTMLInputElement).value,
                  })}
                onchange={() => onsaved?.()}
              />
              <span class="t-num">{cfg.colorSecondary.toUpperCase()}</span>
            </span>
          </label>
        {/if}
      </div>

      {#if cfg.colorSecondary}
        <div class="setting-row compact">
          <div>
            <p class="row-title">渐变方向</p>
          </div>
          <div class="options inline">
            {#each angleOptions as deg (deg)}
              <button
                type="button"
                class="option"
                class:active={cfg.gradientAngle === deg}
                onclick={() => {
                  backgroundStore.update({ mode: 'color', gradientAngle: deg }, { immediate: true });
                  onsaved?.();
                }}
              >
                {deg}°
              </button>
            {/each}
          </div>
        </div>
      {/if}

      <div class="quick-swatches">
        <span class="muted">快速配色：</span>
        {#each quickColorSwatches as sw (sw.name)}
          <button
            type="button"
            class="quick-chip"
            onclick={() => applyColorSwatch(sw.c1, sw.c2, sw.angle)}
          >
            <span
              class="quick-dot"
              style="background: {sw.c2 ? `linear-gradient(${sw.angle}deg, ${sw.c1}, ${sw.c2})` : sw.c1}"
            ></span>
            <span>{sw.name}</span>
          </button>
        {/each}
      </div>
    </div>
  {/if}

  <!-- 通用微调（任意自定义背景生效时展示） -->
  {#if active}
    <div class="tune-section">
      <div class="slider-row">
        <div class="slider-head">
          <div>
            <p class="row-title">护眼遮罩浓度</p>
            <p class="muted">随明暗模式自动叠加深色或浅色柔光蒙层，保证高对比度阅读体验。</p>
          </div>
          <span class="slider-val t-num">{cfg.overlay}%</span>
        </div>
        <input
          class="bg-range"
          type="range"
          min="0"
          max="90"
          step="2"
          value={cfg.overlay}
          aria-label="护眼遮罩浓度"
          oninput={(e) => {
            const v = Number((e.currentTarget as HTMLInputElement).value);
            backgroundStore.update({ overlay: v });
          }}
          onchange={() => onsaved?.()}
        />
      </div>

      <div class="slider-row">
        <div class="slider-head">
          <div>
            <p class="row-title">面板不透明度</p>
            <p class="muted">数值越低界面越通透、背景露出越多；数值越高卡片与侧栏越沉稳。</p>
          </div>
          <span class="slider-val t-num">{cfg.surfaceOpacity}%</span>
        </div>
        <input
          class="bg-range"
          type="range"
          min="20"
          max="95"
          step="1"
          value={cfg.surfaceOpacity}
          aria-label="面板不透明度"
          oninput={(e) => {
            const v = Number((e.currentTarget as HTMLInputElement).value);
            backgroundStore.update({ surfaceOpacity: v });
          }}
          onchange={() => onsaved?.()}
        />
      </div>

      <div class="setting-row last-row">
        <div>
          <p class="row-title">同步应用于沉浸歌词页</p>
          <p class="muted">开启后播放详情与歌词页也使用此自定义背景；关闭则保留专辑封面动态氛围。</p>
        </div>
        <div class="options inline">
          <button
            type="button"
            class="option"
            class:active={cfg.applyToLyrics}
            onclick={() => {
              backgroundStore.update({ applyToLyrics: true }, { immediate: true });
              onsaved?.();
            }}
          >
            开启
          </button>
          <button
            type="button"
            class="option"
            class:active={!cfg.applyToLyrics}
            onclick={() => {
              backgroundStore.update({ applyToLyrics: false }, { immediate: true });
              onsaved?.();
            }}
          >
            关闭
          </button>
        </div>
      </div>
    </div>
  {/if}
</section>

<style>
  .head {
    display: flex;
    align-items: center;
    gap: 10px;
    margin-bottom: 10px;
  }
  .head-ico {
    width: 30px;
    height: 30px;
    border-radius: var(--r-sm);
    display: grid;
    place-items: center;
    flex-shrink: 0;
  }
  .head-ico.tone-rose {
    background: var(--rose-soft);
    color: var(--rose);
  }
  .head h3 {
    margin: 0;
    font-size: 15.5px;
    font-weight: 650;
    letter-spacing: -0.01em;
  }
  .badge {
    padding: 2px 9px;
    border-radius: var(--r-full);
    background: var(--accent-soft);
    border: 1px solid var(--accent-border);
    color: var(--accent);
    font-size: 11px;
    font-weight: 600;
  }
  .head-reset {
    margin-left: auto;
  }
  .row-title {
    margin: 0 0 4px;
    font-size: 13px;
    font-weight: 600;
  }

  .bg-top {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 236px;
    gap: 16px;
    align-items: center;
    margin-top: 14px;
  }
  @media (max-width: 720px) {
    .bg-top {
      grid-template-columns: 1fr;
    }
  }
  .bg-controls-col {
    display: flex;
    flex-direction: column;
    gap: 10px;
    min-width: 0;
  }
  .mode-bar {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .mode-pill {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: 32px;
    padding: 0 13px;
    border-radius: var(--r-full);
    border: 1px solid var(--border-soft);
    background: var(--panel-hover);
    color: var(--text-muted);
    font-size: 12.5px;
    font-weight: 550;
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease),
      border-color var(--t-fast) var(--ease);
  }
  .mode-pill:hover {
    background: var(--selected);
    color: var(--text);
  }
  .mode-pill.active {
    background: var(--accent-soft);
    border-color: var(--accent-border);
    color: var(--accent);
    font-weight: 650;
  }
  .mode-hint {
    margin: 0;
    font-size: 12px;
    line-height: 1.55;
  }

  /* 迷你窗口实时预览 */
  .mini-stage {
    position: relative;
    width: 100%;
    height: 128px;
    border-radius: var(--r-md);
    border: 1px solid var(--border);
    overflow: hidden;
    box-shadow: var(--shadow-sm);
    background: var(--shell-solid);
  }
  .stage-bg {
    position: absolute;
    inset: 0;
  }
  .stage-img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    display: block;
  }
  .stage-img.is-contain {
    object-fit: contain;
  }
  .stage-paint,
  .stage-default,
  .stage-scrim {
    position: absolute;
    inset: 0;
  }
  .stage-default {
    background:
      radial-gradient(60% 55% at 20% 0%, var(--accent-soft-2) 0%, transparent 70%),
      var(--shell-solid);
  }
  .stage-scrim {
    background: rgba(8, 10, 16, var(--scrim, 0.36));
  }
  :global([data-theme='light']) .stage-scrim {
    background: rgba(246, 248, 252, var(--scrim, 0.36));
  }
  .stage-ui {
    position: relative;
    z-index: 1;
    display: flex;
    flex-direction: column;
    height: 100%;
    padding: 6px;
    gap: 5px;
  }
  .stage-titlebar {
    display: flex;
    align-items: center;
    gap: 4px;
    padding: 0 2px;
  }
  .st-dot {
    width: 5px;
    height: 5px;
    border-radius: 50%;
    background: rgba(var(--rgb-panel), 0.72);
    border: 1px solid var(--border);
  }
  .stage-body {
    flex: 1;
    min-height: 0;
    display: flex;
    gap: 5px;
  }
  .stage-sidebar {
    width: 38px;
    border-radius: 6px;
    background: rgba(var(--rgb-sidebar), var(--p-alpha, 0.68));
    border: 1px solid var(--border-soft);
    padding: 6px 5px;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .stage-main {
    flex: 1;
    border-radius: 6px;
    background: rgba(var(--rgb-bg), var(--c-alpha, 0.36));
    border: 1px solid var(--border-soft);
    padding: 6px;
    display: flex;
    flex-direction: column;
    justify-content: center;
  }
  .stage-card {
    border-radius: 5px;
    background: rgba(var(--rgb-panel), var(--p-alpha, 0.68));
    border: 1px solid var(--border-soft);
    padding: 6px 7px;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .st-accent {
    width: 26px;
    height: 4px;
    border-radius: 99px;
    background: linear-gradient(90deg, var(--accent), var(--accent-2));
  }
  .st-line {
    height: 4px;
    border-radius: 99px;
    background: color-mix(in srgb, var(--text) 28%, transparent);
    width: 78%;
  }
  .st-line.active {
    background: var(--accent);
    width: 100%;
  }
  .st-line.short {
    width: 48%;
    opacity: 0.7;
  }
  .stage-dock {
    height: 18px;
    border-radius: 6px;
    background: rgba(var(--rgb-sidebar), var(--p-alpha, 0.74));
    border: 1px solid var(--border-soft);
    padding: 0 6px;
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .st-cover {
    width: 10px;
    height: 10px;
    border-radius: 3px;
    background: linear-gradient(135deg, var(--accent), var(--accent-2));
  }
  .st-bar {
    flex: 1;
    height: 3px;
    border-radius: 99px;
    background: color-mix(in srgb, var(--text) 24%, transparent);
  }
  .stage-badge {
    position: absolute;
    right: 6px;
    bottom: 6px;
    z-index: 2;
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 2px 7px;
    border-radius: var(--r-full);
    background: var(--panel-elevated);
    border: 1px solid var(--border);
    color: var(--text);
    font-size: 10.5px;
    font-weight: 550;
  }

  .bg-err {
    margin-top: 12px;
    padding: 9px 12px;
    border-radius: var(--r-md);
    border: 1px solid var(--danger-border);
    background: var(--danger-soft);
    color: var(--danger-text);
    font-size: 12px;
  }

  .sub-panel {
    margin-top: 16px;
    padding-top: 14px;
    border-top: 1px solid var(--divider);
  }

  /* 精选渐变网格 */
  .preset-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(170px, 1fr));
    gap: 10px;
    margin-top: 10px;
  }
  .preset-card {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 8px 10px;
    border-radius: var(--r-md);
    border: 1px solid var(--border-soft);
    background: var(--panel-2);
    color: var(--text);
    text-align: left;
    cursor: pointer;
    transition: border-color var(--t-fast) var(--ease), transform var(--t-fast) var(--ease),
      background var(--t-fast) var(--ease);
  }
  .preset-card:hover {
    border-color: var(--border);
    background: var(--panel-hover);
    transform: translateY(-1px);
  }
  .preset-card.active {
    border-color: var(--accent-border);
    background: var(--accent-soft);
  }
  .preset-swatch {
    position: relative;
    width: 38px;
    height: 38px;
    border-radius: var(--r-sm);
    flex-shrink: 0;
    border: 1px solid rgba(255, 255, 255, 0.16);
    display: grid;
    place-items: center;
  }
  .preset-check {
    width: 18px;
    height: 18px;
    border-radius: 50%;
    background: var(--accent);
    color: var(--accent-contrast);
    display: grid;
    place-items: center;
    box-shadow: 0 2px 8px rgba(0, 0, 0, 0.35);
  }
  .preset-meta {
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .preset-name {
    font-size: 12.5px;
    font-weight: 600;
    line-height: 1.25;
  }
  .preset-desc {
    font-size: 11px;
    color: var(--text-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  /* 图片上传拖拽区 */
  .dropzone {
    display: flex;
    align-items: center;
    gap: 14px;
    padding: 14px 16px;
    border-radius: var(--r-md);
    border: 1.5px dashed var(--border);
    background: var(--input-bg);
    flex-wrap: wrap;
    transition: border-color var(--t-fast) var(--ease), background var(--t-fast) var(--ease);
  }
  .dropzone.is-over {
    border-color: var(--accent);
    background: var(--accent-soft);
  }
  .drop-ico {
    width: 48px;
    height: 48px;
    border-radius: var(--r-md);
    display: grid;
    place-items: center;
    background: var(--panel-hover);
    color: var(--accent);
    flex-shrink: 0;
  }
  .drop-thumb {
    width: 68px;
    height: 48px;
    border-radius: var(--r-sm);
    object-fit: cover;
    border: 1px solid var(--border);
    flex-shrink: 0;
  }
  .drop-copy {
    flex: 1;
    min-width: 180px;
  }
  .drop-copy .muted {
    margin: 0;
    font-size: 12px;
  }
  .drop-actions {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-shrink: 0;
  }

  /* 颜色选择器 */
  .color-bar {
    display: flex;
    align-items: center;
    gap: 18px;
    flex-wrap: wrap;
  }
  .color-picker,
  .color-grad-toggle {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .picker-label {
    font-size: 12.5px;
    font-weight: 600;
    color: var(--text-secondary);
  }
  .picker-box {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    height: 32px;
    padding: 0 10px 0 6px;
    border-radius: var(--r-full);
    border: 1px solid var(--border);
    background: var(--input-bg);
    font-size: 12px;
    color: var(--text);
    cursor: pointer;
  }
  .picker-box input[type='color'] {
    width: 22px;
    height: 22px;
    padding: 0;
    border: none;
    border-radius: 50%;
    background: transparent;
    cursor: pointer;
  }
  .picker-box input[type='color']::-webkit-color-swatch-wrapper {
    padding: 0;
  }
  .picker-box input[type='color']::-webkit-color-swatch {
    border: 1px solid rgba(255, 255, 255, 0.25);
    border-radius: 50%;
  }

  .quick-swatches {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
    margin-top: 12px;
    font-size: 12px;
  }
  .quick-chip {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: 28px;
    padding: 0 10px 0 7px;
    border-radius: var(--r-full);
    border: 1px solid var(--border-soft);
    background: var(--panel-hover);
    color: var(--text-secondary);
    font-size: 11.5px;
    font-weight: 550;
    cursor: pointer;
    transition: border-color var(--t-fast) var(--ease), background var(--t-fast) var(--ease);
  }
  .quick-chip:hover {
    border-color: var(--border);
    background: var(--selected);
    color: var(--text);
  }
  .quick-dot {
    width: 14px;
    height: 14px;
    border-radius: 50%;
    border: 1px solid rgba(255, 255, 255, 0.2);
  }

  /* 通用滑块与行 */
  .tune-section {
    margin-top: 14px;
    padding-top: 6px;
    border-top: 1px solid var(--divider);
  }
  .setting-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    padding: 13px 0;
    border-bottom: 1px solid var(--divider);
    flex-wrap: wrap;
  }
  .setting-row.compact {
    padding: 10px 0;
    border-bottom: none;
  }
  .setting-row.last-row {
    border-bottom: none;
    padding-bottom: 2px;
  }
  .setting-row .muted {
    margin: 0;
    font-size: 12px;
  }
  .options {
    display: flex;
    gap: 6px;
    flex-wrap: wrap;
  }
  .options.inline {
    flex-shrink: 0;
  }
  .option {
    padding: 6px 13px;
    font-size: 12px;
    font-weight: 550;
    border-radius: var(--r-full);
    border: 1px solid var(--border-soft);
    background: var(--panel-hover);
    color: var(--text-muted);
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease),
      border-color var(--t-fast) var(--ease);
  }
  .option:hover {
    background: var(--selected);
    color: var(--text);
  }
  .option.active {
    background: var(--accent-soft);
    color: var(--accent);
    border-color: var(--accent-border);
    font-weight: 650;
  }

  .slider-row {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 13px 0;
    border-bottom: 1px solid var(--divider);
  }
  .slider-head {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: 12px;
  }
  .slider-head .muted {
    margin: 0;
    font-size: 12px;
  }
  .slider-val {
    font-size: 12.5px;
    font-weight: 650;
    color: var(--accent);
    flex-shrink: 0;
  }
  .bg-range {
    width: 100%;
    height: 6px;
    accent-color: var(--accent);
    cursor: pointer;
  }
</style>
