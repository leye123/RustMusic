<script lang="ts">
  import { onMount } from 'svelte';
  import {
    PictureInPicture2,
    Languages,
    Lock,
    MousePointerClick,
    RotateCcw,
    RotateCw,
    Sparkles,
  } from '@lucide/svelte';
  import { DESKTOP_LYRICS_PRESETS, lyricsStore } from '../../stores/lyrics.svelte';
  import { BILINGUAL_MODE_OPTIONS } from '../../services/lyricSync';
  import type {
    LyricAlignment,
    LyricAnimationStyle,
  } from '../../types/music';

  interface Props {
    onsaved?: () => void;
  }
  let { onsaved }: Props = $props();

  let subTab = $state<'desktop' | 'inapp'>('desktop');
  const d = $derived(lyricsStore.desktop);
  const s = $derived(lyricsStore.display);

  onMount(() => {
    void lyricsStore.init();
  });

  const alignOptions: { id: LyricAlignment; label: string }[] = [
    { id: 'left', label: '左对齐' },
    { id: 'center', label: '居中' },
    { id: 'right', label: '右对齐' },
  ];

  const animOptions: { id: LyricAnimationStyle; label: string }[] = [
    { id: 'karaoke', label: '卡拉OK逐字填充' },
    { id: 'glow', label: '流光高亮' },
    { id: 'step', label: '利落步进' },
  ];

  const fontPresets = [
    { label: '跟随系统', value: 'system-ui, "Microsoft YaHei UI", sans-serif' },
    { label: '微软雅黑', value: '"Microsoft YaHei UI", "Microsoft YaHei", sans-serif' },
    { label: '思源 / 苹方无衬线', value: '"PingFang SC", "Noto Sans SC", sans-serif' },
    { label: '衬线宋体', value: '"Songti SC", "Noto Serif SC", Georgia, serif' },
    { label: '等宽字体', value: 'Consolas, "Cascadia Mono", monospace' },
  ];

  function patchDesktop(patch: Parameters<typeof lyricsStore.updateDesktop>[0], immediate = false) {
    lyricsStore.updateDesktop(patch, immediate);
    onsaved?.();
  }

  function patchDisplay(patch: Parameters<typeof lyricsStore.updateDisplay>[0], immediate = false) {
    lyricsStore.updateDisplay(patch, immediate);
    onsaved?.();
  }
</script>

<section class="card lyrics-card">
  <div class="head">
    <span class="head-ico tone-violet"><PictureInPicture2 size={16} /></span>
    <h3>歌词显示与桌面悬浮歌词</h3>
    <div class="sub-tabs" role="tablist">
      <button type="button" role="tab" class:active={subTab === 'desktop'} onclick={() => (subTab = 'desktop')}>
        桌面悬浮歌词
      </button>
      <button type="button" role="tab" class:active={subTab === 'inapp'} onclick={() => (subTab = 'inapp')}>
        <Languages size={12} /> 双语与逐字样式
      </button>
    </div>
  </div>

  {#if subTab === 'desktop'}
    <p class="muted">
      独立置顶透明悬浮窗，支持逐字卡拉OK、双语展示、拖动与多屏位置记忆、锁定及鼠标穿透。
      快捷键：<code>Ctrl+Alt+L</code> 显隐桌面歌词，<code>Ctrl+Alt+Shift+L</code> 切换鼠标穿透（托盘菜单也可随时解锁）。
    </p>

    <div class="setting-row">
      <div>
        <p class="row-title">桌面悬浮歌词开关</p>
        <p class="muted">显示在所有应用窗口上方，重启后自动恢复上次开关状态与屏幕位置。</p>
      </div>
      <div class="options inline">
        <button
          type="button"
          class="option"
          class:active={lyricsStore.desktopVisible}
          onclick={() => void lyricsStore.toggleDesktop().then(() => onsaved?.())}
        >
          {lyricsStore.desktopVisible ? '已开启（点击隐藏）' : '点击开启'}
        </button>
      </div>
    </div>

    <div class="setting-row">
      <div>
        <p class="row-title">窗口锁定与鼠标穿透</p>
        <p class="muted">锁定后禁止拖动缩放；开启鼠标穿透后点击会直接落到底层工作窗口。</p>
      </div>
      <div class="options inline">
        <button
          type="button"
          class="option"
          class:active={d.locked}
          onclick={() => void lyricsStore.setDesktopLocked(!d.locked).then(() => onsaved?.())}
        >
          <Lock size={12} /> {d.locked ? '已锁定位置' : '锁定位置'}
        </button>
        <button
          type="button"
          class="option"
          class:active={d.clickThrough}
          onclick={() => void lyricsStore.setDesktopClickThrough(!d.clickThrough).then(() => onsaved?.())}
        >
          <MousePointerClick size={12} /> {d.clickThrough ? '鼠标穿透已开启' : '开启鼠标穿透'}
        </button>
      </div>
    </div>

    <div class="setting-row">
      <div>
        <p class="row-title">一键样式预设与排布方向</p>
        <p class="muted">快速切换纯透明描边、极光微雾、电影深幕等预设，或旋转为横排 / 竖排歌词。</p>
      </div>
      <div class="options inline wrap">
        {#each DESKTOP_LYRICS_PRESETS as preset (preset.id)}
          <button
            type="button"
            class="option"
            class:active={d.highlightColor.toLowerCase() === (preset.patch.highlightColor ?? '').toLowerCase() && Math.abs(d.bgOpacity - (preset.patch.bgOpacity ?? 0)) < 0.05}
            title={preset.desc}
            onclick={() => patchDesktop(preset.patch, true)}
          >
            {preset.name}
          </button>
        {/each}
        <button
          type="button"
          class="option"
          class:active={d.orientation === 'vertical'}
          onclick={() => {
            const nextOri = d.orientation === 'vertical' ? 'horizontal' : 'vertical';
            const sizePatch =
              nextOri === 'vertical'
                ? { width: 220, height: 540 }
                : { width: 780, height: 168 };
            patchDesktop({ orientation: nextOri, ...sizePatch }, true);
          }}
        >
          <RotateCw size={12} /> {d.orientation === 'vertical' ? '竖排模式' : '横排模式'}
        </button>
      </div>
    </div>

    <div class="setting-row">
      <div>
        <p class="row-title">展示行数与双语布局</p>
        <p class="muted">选择单行、双行（当前+下句）或三行（上/当前/下句）及双语排列方式。</p>
      </div>
      <div class="options inline wrap">
        {#each ([1, 2, 3] as const) as n (n)}
          <button
            type="button"
            class="option"
            class:active={d.displayLines === n}
            onclick={() => patchDesktop({ displayLines: n }, true)}
          >
            {n} 行
          </button>
        {/each}
        <select
          class="sel"
          value={d.bilingualMode}
          onchange={(e) => patchDesktop({ bilingualMode: (e.currentTarget as HTMLSelectElement).value as typeof d.bilingualMode }, true)}
        >
          {#each BILINGUAL_MODE_OPTIONS as opt (opt.id)}
            <option value={opt.id}>{opt.label}</option>
          {/each}
        </select>
      </div>
    </div>

    <div class="grid-sliders">
      <label class="slider-item">
        <span>主字号 <b>{d.fontSize}px</b></span>
        <input type="range" min="16" max="56" value={d.fontSize} oninput={(e) => patchDesktop({ fontSize: Number((e.currentTarget as HTMLInputElement).value) })} />
      </label>
      <label class="slider-item">
        <span>译文字号 <b>{d.translationFontSize}px</b></span>
        <input type="range" min="12" max="36" value={d.translationFontSize} oninput={(e) => patchDesktop({ translationFontSize: Number((e.currentTarget as HTMLInputElement).value) })} />
      </label>
      <label class="slider-item">
        <span>背景透明度 <b>{Math.round(d.bgOpacity * 100)}%</b></span>
        <input type="range" min="0" max="90" value={Math.round(d.bgOpacity * 100)} oninput={(e) => patchDesktop({ bgOpacity: Number((e.currentTarget as HTMLInputElement).value) / 100 })} />
      </label>
      <label class="slider-item">
        <span>行间距 <b>{d.lineSpacing}px</b></span>
        <input type="range" min="0" max="28" value={d.lineSpacing} oninput={(e) => patchDesktop({ lineSpacing: Number((e.currentTarget as HTMLInputElement).value) })} />
      </label>
      <label class="slider-item">
        <span>窗口宽度 <b>{d.width}px</b></span>
        <input type="range" min="360" max="1400" step="20" value={d.width} oninput={(e) => patchDesktop({ width: Number((e.currentTarget as HTMLInputElement).value) })} />
      </label>
      <label class="slider-item">
        <span>窗口高度 <b>{d.height}px</b></span>
        <input type="range" min="96" max="380" step="8" value={d.height} oninput={(e) => patchDesktop({ height: Number((e.currentTarget as HTMLInputElement).value) })} />
      </label>
    </div>

    <div class="color-row">
      <label class="color-item">
        <span>原文字色</span>
        <input type="color" value={d.textColor} oninput={(e) => patchDesktop({ textColor: (e.currentTarget as HTMLInputElement).value })} />
      </label>
      <label class="color-item">
        <span>高亮字色</span>
        <input type="color" value={d.highlightColor} oninput={(e) => patchDesktop({ highlightColor: (e.currentTarget as HTMLInputElement).value })} />
      </label>
      <label class="color-item">
        <span>译文字色</span>
        <input type="color" value={d.translationColor} oninput={(e) => patchDesktop({ translationColor: (e.currentTarget as HTMLInputElement).value })} />
      </label>
      <label class="color-item">
        <span>描边颜色</span>
        <input type="color" value={d.strokeColor} oninput={(e) => patchDesktop({ strokeColor: (e.currentTarget as HTMLInputElement).value })} />
      </label>
      <label class="color-item">
        <span>字体</span>
        <select class="sel" value={d.fontFamily} onchange={(e) => patchDesktop({ fontFamily: (e.currentTarget as HTMLSelectElement).value }, true)}>
          {#each fontPresets as f (f.value)}
            <option value={f.value}>{f.label}</option>
          {/each}
        </select>
      </label>
    </div>

    <div class="setting-row">
      <div>
        <p class="row-title">对齐、逐字效果与辅助元素</p>
        <p class="muted">描边与阴影可显著提升浅色桌面壁纸下的可读性。</p>
      </div>
      <div class="options inline wrap">
        {#each alignOptions as a (a.id)}
          <button type="button" class="option" class:active={d.alignment === a.id} onclick={() => patchDesktop({ alignment: a.id }, true)}>{a.label}</button>
        {/each}
        {#each animOptions as m (m.id)}
          <button type="button" class="option" class:active={d.animationStyle === m.id} onclick={() => patchDesktop({ animationStyle: m.id }, true)}>{m.label}</button>
        {/each}
        <button type="button" class="option" class:active={d.strokeEnabled} onclick={() => patchDesktop({ strokeEnabled: !d.strokeEnabled }, true)}>描边</button>
        <button type="button" class="option" class:active={d.shadowEnabled} onclick={() => patchDesktop({ shadowEnabled: !d.shadowEnabled }, true)}>阴影</button>
        <button type="button" class="option" class:active={d.showSongInfo} onclick={() => patchDesktop({ showSongInfo: !d.showSongInfo }, true)}>歌曲信息</button>
        <button type="button" class="option" class:active={d.showProgress} onclick={() => patchDesktop({ showProgress: !d.showProgress }, true)}>进度条</button>
      </div>
    </div>

    <div class="reset-row">
      <button type="button" class="btn-reset" onclick={() => { lyricsStore.resetDesktopStyle(); onsaved?.(); }}>
        <RotateCcw size={13} /> 恢复桌面歌词默认样式
      </button>
    </div>
  {:else}
    <p class="muted">
      配置应用内同步歌词页的双语排版、逐字动画与原文/译文独立字体颜色；全部设置自动持久化。
    </p>

    <div class="setting-row">
      <div>
        <p class="row-title">双语展示模式</p>
        <p class="muted">支持仅原文、仅翻译、原上译下、译上原下以及独立样式双语并显。</p>
      </div>
      <div class="options inline wrap">
        {#each BILINGUAL_MODE_OPTIONS as opt (opt.id)}
          <button
            type="button"
            class="option"
            class:active={s.bilingualMode === opt.id}
            onclick={() => patchDisplay({ bilingualMode: opt.id, showTranslation: opt.id !== 'original' }, true)}
          >
            {opt.short}
          </button>
        {/each}
      </div>
    </div>

    <div class="setting-row">
      <div>
        <p class="row-title">逐字歌词动效与对齐</p>
        <p class="muted">对 TTML / YRC / Enhanced LRC 自动启用逐字推进动画。</p>
      </div>
      <div class="options inline wrap">
        <button
          type="button"
          class="option"
          class:active={s.wordByWordEnabled}
          onclick={() => patchDisplay({ wordByWordEnabled: !s.wordByWordEnabled }, true)}
        >
          <Sparkles size={12} /> {s.wordByWordEnabled ? '逐字已开启' : '逐字已关闭'}
        </button>
        {#each animOptions as m (m.id)}
          <button type="button" class="option" class:active={s.animationStyle === m.id} onclick={() => patchDisplay({ animationStyle: m.id }, true)}>{m.label}</button>
        {/each}
        {#each alignOptions as a (a.id)}
          <button type="button" class="option" class:active={s.alignment === a.id} onclick={() => patchDisplay({ alignment: a.id }, true)}>{a.label}</button>
        {/each}
      </div>
    </div>

    <div class="grid-sliders">
      <label class="slider-item">
        <span>原文字号 <b>{s.originalFontSize}px</b></span>
        <input type="range" min="14" max="36" value={s.originalFontSize} oninput={(e) => patchDisplay({ originalFontSize: Number((e.currentTarget as HTMLInputElement).value) })} />
      </label>
      <label class="slider-item">
        <span>译文字号 <b>{s.translationFontSize}px</b></span>
        <input type="range" min="11" max="28" value={s.translationFontSize} oninput={(e) => patchDisplay({ translationFontSize: Number((e.currentTarget as HTMLInputElement).value) })} />
      </label>
      <label class="slider-item">
        <span>原文透明度 <b>{Math.round(s.originalOpacity * 100)}%</b></span>
        <input type="range" min="30" max="100" value={Math.round(s.originalOpacity * 100)} oninput={(e) => patchDisplay({ originalOpacity: Number((e.currentTarget as HTMLInputElement).value) / 100 })} />
      </label>
      <label class="slider-item">
        <span>译文透明度 <b>{Math.round(s.translationOpacity * 100)}%</b></span>
        <input type="range" min="25" max="100" value={Math.round(s.translationOpacity * 100)} oninput={(e) => patchDisplay({ translationOpacity: Number((e.currentTarget as HTMLInputElement).value) / 100 })} />
      </label>
      <label class="slider-item">
        <span>行间距 <b>{s.lineSpacing}px</b></span>
        <input type="range" min="6" max="32" value={s.lineSpacing} oninput={(e) => patchDisplay({ lineSpacing: Number((e.currentTarget as HTMLInputElement).value) })} />
      </label>
      <label class="slider-item">
        <span>过渡速度 <b>{s.animationSpeed.toFixed(1)}x</b></span>
        <input type="range" min="5" max="20" value={Math.round(s.animationSpeed * 10)} oninput={(e) => patchDisplay({ animationSpeed: Number((e.currentTarget as HTMLInputElement).value) / 10 })} />
      </label>
    </div>

    <div class="color-row">
      <label class="color-item">
        <span>原文颜色</span>
        <input type="color" value={s.originalColor || '#e2e8f0'} oninput={(e) => patchDisplay({ originalColor: (e.currentTarget as HTMLInputElement).value })} />
      </label>
      <label class="color-item">
        <span>高亮颜色</span>
        <input type="color" value={s.highlightColor || '#8b85ff'} oninput={(e) => patchDisplay({ highlightColor: (e.currentTarget as HTMLInputElement).value })} />
      </label>
      <label class="color-item">
        <span>译文颜色</span>
        <input type="color" value={s.translationColor || '#cbd5e1'} oninput={(e) => patchDisplay({ translationColor: (e.currentTarget as HTMLInputElement).value })} />
      </label>
      <label class="color-item">
        <span>原文字体</span>
        <select class="sel" value={s.originalFontFamily} onchange={(e) => patchDisplay({ originalFontFamily: (e.currentTarget as HTMLSelectElement).value }, true)}>
          <option value="inherit">默认字体</option>
          {#each fontPresets as f (f.value)}
            <option value={f.value}>{f.label}</option>
          {/each}
        </select>
      </label>
      <label class="color-item">
        <span>译文字体</span>
        <select class="sel" value={s.translationFontFamily} onchange={(e) => patchDisplay({ translationFontFamily: (e.currentTarget as HTMLSelectElement).value }, true)}>
          <option value="inherit">默认字体</option>
          {#each fontPresets as f (f.value)}
            <option value={f.value}>{f.label}</option>
          {/each}
        </select>
      </label>
    </div>

    <div class="reset-row">
      <button type="button" class="btn-reset" onclick={() => { lyricsStore.resetDisplay(); onsaved?.(); }}>
        <RotateCcw size={13} /> 恢复应用内歌词默认样式
      </button>
    </div>
  {/if}
</section>

<style>
  .lyrics-card {
    display: flex;
    flex-direction: column;
    gap: 14px;
    padding: 18px 20px;
    border-radius: var(--r-lg);
    background: var(--panel);
    border: 1px solid var(--border-soft);
  }
  .head {
    display: flex;
    align-items: center;
    gap: 10px;
    flex-wrap: wrap;
  }
  .head h3 {
    margin: 0;
    font-size: 15px;
    font-weight: 650;
  }
  .head-ico {
    width: 30px;
    height: 30px;
    border-radius: var(--r-sm);
    display: grid;
    place-items: center;
    background: var(--accent-soft);
    color: var(--accent);
  }
  .sub-tabs {
    margin-left: auto;
    display: inline-flex;
    gap: 4px;
    padding: 3px;
    border-radius: var(--r-sm);
    background: var(--bg);
    border: 1px solid var(--border-soft);
  }
  .sub-tabs button {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    padding: 5px 10px;
    border: none;
    border-radius: 6px;
    background: transparent;
    color: var(--text-muted);
    font-size: 12px;
    cursor: pointer;
  }
  .sub-tabs button.active {
    background: var(--accent-soft);
    color: var(--accent);
    font-weight: 600;
  }
  .setting-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 14px;
    flex-wrap: wrap;
    padding-top: 10px;
    border-top: 1px solid var(--border-soft);
  }
  .row-title {
    margin: 0;
    font-size: 13px;
    font-weight: 600;
  }
  .muted {
    margin: 3px 0 0;
    font-size: 12px;
    color: var(--text-muted);
    line-height: 1.55;
  }
  .options.inline {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .options.wrap {
    flex-wrap: wrap;
  }
  .option {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    padding: 5px 10px;
    border-radius: var(--r-sm);
    border: 1px solid var(--border);
    background: var(--bg);
    color: var(--text-secondary);
    font-size: 12px;
    cursor: pointer;
  }
  .option.active {
    border-color: var(--accent-border);
    background: var(--accent-soft);
    color: var(--accent);
    font-weight: 600;
  }
  .grid-sliders {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 10px 14px;
    padding-top: 6px;
  }
  .slider-item {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 12px;
    color: var(--text-secondary);
  }
  .slider-item span {
    display: flex;
    justify-content: space-between;
  }
  .slider-item b {
    color: var(--text);
    font-variant-numeric: tabular-nums;
  }
  .color-row {
    display: flex;
    flex-wrap: wrap;
    gap: 12px 16px;
    padding-top: 6px;
  }
  .color-item {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 12px;
    color: var(--text-secondary);
  }
  .color-item input[type='color'] {
    width: 26px;
    height: 24px;
    padding: 0;
    border: 1px solid var(--border);
    border-radius: 6px;
    background: transparent;
    cursor: pointer;
  }
  .sel {
    padding: 5px 8px;
    border-radius: var(--r-sm);
    border: 1px solid var(--border);
    background: var(--bg);
    color: var(--text);
    font-size: 12px;
  }
  .reset-row {
    display: flex;
    justify-content: flex-end;
    padding-top: 4px;
  }
  .btn-reset {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    padding: 5px 11px;
    border-radius: var(--r-sm);
    border: 1px solid var(--border);
    background: transparent;
    color: var(--text-muted);
    font-size: 12px;
    cursor: pointer;
  }
  .btn-reset:hover {
    color: var(--text);
    background: var(--panel-hover);
  }
  @media (max-width: 780px) {
    .grid-sliders {
      grid-template-columns: repeat(2, minmax(0, 1fr));
    }
  }
</style>
