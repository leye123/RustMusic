<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import { listen } from '@tauri-apps/api/event';
  import { getCurrentWindow } from '@tauri-apps/api/window';
  import {
    Play,
    Pause,
    SkipBack,
    SkipForward,
    Lock,
    Unlock,
    MousePointerClick,
    Languages,
    Settings,
    X,
    Minus,
    Plus,
    GripHorizontal,
    GripVertical,
    Music2,
    RotateCw,
    Palette,
    Eye,
  } from '@lucide/svelte';
  import WordLyricLine from './lyrics/WordLyricLine.svelte';
  import { playerApi } from '../services/player';
  import { mediaApi } from '../services/media';
  import { lyricsApi } from '../services/lyrics';
  import {
    BILINGUAL_MODE_OPTIONS,
    evaluateLyricSync,
    interpolatePlaybackMs,
  } from '../services/lyricSync';
  import {
    DEFAULT_DESKTOP_CONFIG,
    DESKTOP_LYRICS_PRESETS,
  } from '../stores/lyrics.svelte';
  import type {
    DesktopLyricsConfig,
    Lyrics,
    PlayerState,
  } from '../types/music';

  const appWindow = getCurrentWindow();

  let ps = $state<PlayerState>({
    playing: false,
    positionMs: 0,
    durationMs: 0,
    volume: 80,
    muted: false,
    mode: 'listLoop',
    currentSongId: null,
    currentSongTitle: '',
    currentSongArtist: '',
    queueLen: 0,
    sampleRate: 0,
    bitsPerSample: 0,
  });

  let cfg = $state<DesktopLyricsConfig>({ ...DEFAULT_DESKTOP_CONFIG });
  let lyrics = $state<Lyrics | null>(null);
  let loadedFor = $state<number | null>(null);
  let offsetAdjust = $state(0);
  let hovered = $state(false);
  let lyricsSeq = 0;
  let presetIndex = $state(0);

  // 60fps 逐字平滑插值（仅在播放中且存在逐字时间轴时运行 rAF，暂停立即归零开销）
  let anchorPosMs = $state(0);
  let anchorPerfMs = $state(0);
  let smoothPosMs = $state(0);
  let rafId = 0;

  function applyPlayerState(next: PlayerState) {
    const prevSong = ps.currentSongId;
    ps = next;
    anchorPosMs = next.positionMs;
    anchorPerfMs = performance.now();
    smoothPosMs = next.positionMs;
    if (next.currentSongId !== prevSong) {
      void loadLyricsFor(next.currentSongId ?? null);
    }
  }

  async function loadLyricsFor(songId: number | null, force = false) {
    if (!force && songId === loadedFor) return;
    loadedFor = songId;
    const seq = ++lyricsSeq;
    if (songId === null) {
      lyrics = null;
      offsetAdjust = 0;
      return;
    }
    try {
      const [l, off] = await Promise.all([
        mediaApi.getLyrics(songId),
        mediaApi.getLyricOffset(songId).catch(() => 0),
      ]);
      if (seq === lyricsSeq) {
        lyrics = l;
        offsetAdjust = off;
      }
    } catch {
      if (seq === lyricsSeq) {
        lyrics = null;
      }
    }
  }

  let docHidden = $state(typeof document !== 'undefined' ? document.hidden : false);
  let rafTimer: ReturnType<typeof setTimeout> | null = null;
  /** 30 FPS 节拍（33ms）：先定时等待再对齐单帧 rAF，消除 100/144Hz 屏上的高频空唤醒 */
  const WORD_RAF_MIN_MS = 33;

  const needsRaf = $derived(
    !docHidden && cfg.enabled && ps.playing && Boolean(lyrics?.hasWordTiming),
  );

  $effect(() => {
    if (!needsRaf) {
      if (rafTimer) {
        clearTimeout(rafTimer);
        rafTimer = null;
      }
      if (rafId) {
        cancelAnimationFrame(rafId);
        rafId = 0;
      }
      return;
    }
    let alive = true;
    const step = () => {
      rafId = 0;
      if (!alive) return;
      const elapsed = performance.now() - anchorPerfMs;
      smoothPosMs = interpolatePlaybackMs(anchorPosMs, elapsed, ps.playing, ps.durationMs, 1, 340);
      rafTimer = setTimeout(() => {
        rafTimer = null;
        if (!alive) return;
        rafId = requestAnimationFrame(step);
      }, WORD_RAF_MIN_MS);
    };
    rafId = requestAnimationFrame(step);
    return () => {
      alive = false;
      if (rafTimer) {
        clearTimeout(rafTimer);
        rafTimer = null;
      }
      if (rafId) {
        cancelAnimationFrame(rafId);
        rafId = 0;
      }
    };
  });

  const sync = $derived(
    evaluateLyricSync(lyrics, needsRaf ? smoothPosMs : ps.positionMs, offsetAdjust),
  );

  const prevLine = $derived(
    lyrics && sync.prevLineIndex >= 0 ? lyrics.lines[sync.prevLineIndex] : null,
  );
  const currentLine = $derived(
    lyrics && sync.lineIndex >= 0
      ? lyrics.lines[sync.lineIndex]
      : lyrics && lyrics.lines.length > 0
        ? lyrics.lines[0]
        : null,
  );
  const nextLine = $derived(
    lyrics && sync.nextLineIndex >= 0 ? lyrics.lines[sync.nextLineIndex] : null,
  );

  const progressPct = $derived(
    ps.durationMs > 0 ? Math.min(100, Math.max(0, (ps.positionMs / ps.durationMs) * 100)) : 0,
  );

  const bilingualShort = $derived(
    BILINGUAL_MODE_OPTIONS.find((o) => o.id === cfg.bilingualMode)?.short ?? '双语',
  );

  const isVertical = $derived(cfg.orientation === 'vertical');

  let unsubs: (() => void)[] = [];
  let disposed = false;

  onMount(() => {
    const onVis = () => {
      docHidden = document.hidden;
    };
    document.addEventListener('visibilitychange', onVis);
    unsubs.push(() => document.removeEventListener('visibilitychange', onVis));

    void (async () => {
      try {
        const [st, c] = await Promise.all([
          playerApi.getState(),
          lyricsApi.getDesktopConfig(),
        ]);
        if (disposed) return;
        cfg = c;
        applyPlayerState(st);
      } catch {
        /* 保持默认态 */
      }

      const listeners = await Promise.all([
        playerApi.onState((s) => applyPlayerState(s)).catch(() => null),
        listen<DesktopLyricsConfig>('desktop-lyrics-config', (e) => {
          cfg = e.payload;
        }).catch(() => null),
        listen<number>('lyrics-updated', (e) => {
          if (e.payload === ps.currentSongId) {
            void loadLyricsFor(ps.currentSongId, true);
          }
        }).catch(() => null),
        listen<{ songId: number; offsetMs: number }>('lyric-offset-changed', (e) => {
          if (e.payload.songId === ps.currentSongId) {
            offsetAdjust = e.payload.offsetMs;
          }
        }).catch(() => null),
      ]);
      const valid = listeners.filter((u): u is () => void => Boolean(u));
      if (disposed) {
        for (const u of valid) u();
      } else {
        unsubs.push(...valid);
      }
    })();
  });

  onDestroy(() => {
    disposed = true;
    if (rafTimer) clearTimeout(rafTimer);
    if (rafId) cancelAnimationFrame(rafId);
    for (const u of unsubs) u();
    unsubs.length = 0;
  });

  /** 在未锁定状态下，按住歌词文字或任意非按钮空白区即可平滑拖动整个悬浮窗 */
  function onShellMouseDown(e: MouseEvent) {
    if (e.button !== 0 || cfg.locked || cfg.clickThrough) return;
    const el = e.target as HTMLElement | null;
    if (el?.closest('button, input, select, a, .dl-resize')) return;
    void appWindow.startDragging().catch(() => {});
  }

  /** 右下角手柄拖动缩放窗口尺寸 */
  function onResizeMouseDown(e: MouseEvent) {
    if (e.button !== 0 || cfg.locked || cfg.clickThrough) return;
    e.stopPropagation();
    void appWindow.startResizeDragging('SouthEast').catch(() => {});
  }

  function pushConfig(patch: Partial<DesktopLyricsConfig>, applySize = false) {
    const updated = { ...cfg, ...patch };
    cfg = updated;
    void lyricsApi
      .setDesktopConfig(updated, applySize)
      .then((saved) => { cfg = saved; })
      .catch(() => {});
  }

  function togglePlay() {
    void playerApi[ps.playing ? 'pause' : 'play']()
      .then((s) => applyPlayerState(s))
      .catch(() => {});
  }
  function prev() {
    void playerApi.previous().then((s) => applyPlayerState(s)).catch(() => {});
  }
  function next() {
    void playerApi.next().then((s) => applyPlayerState(s)).catch(() => {});
  }
  function nudgeOffset(delta: number) {
    if (ps.currentSongId === null) return;
    const nextOff = Math.max(-30_000, Math.min(30_000, offsetAdjust + delta));
    offsetAdjust = nextOff;
    void mediaApi.setLyricOffset(ps.currentSongId, nextOff).catch(() => {});
  }
  function cycleBilingual() {
    const idx = BILINGUAL_MODE_OPTIONS.findIndex((o) => o.id === cfg.bilingualMode);
    const nextMode = BILINGUAL_MODE_OPTIONS[(idx + 1) % BILINGUAL_MODE_OPTIONS.length].id;
    pushConfig({ bilingualMode: nextMode });
  }
  function cycleBgOpacity() {
    const nextAlpha = cfg.bgOpacity < 0.05 ? 0.35 : cfg.bgOpacity < 0.55 ? 0.72 : 0;
    pushConfig({ bgOpacity: nextAlpha });
  }
  function cycleStylePreset() {
    presetIndex = (presetIndex + 1) % DESKTOP_LYRICS_PRESETS.length;
    pushConfig(DESKTOP_LYRICS_PRESETS[presetIndex].patch);
  }
  function toggleOrientation() {
    const nextOri = cfg.orientation === 'vertical' ? 'horizontal' : 'vertical';
    const nextSize =
      nextOri === 'vertical'
        ? { width: Math.min(280, Math.max(210, cfg.height)), height: Math.max(480, Math.min(720, cfg.width)) }
        : { width: Math.max(660, Math.min(1100, cfg.height)), height: Math.min(220, Math.max(148, cfg.width)) };
    pushConfig({ orientation: nextOri, ...nextSize }, true);
  }
  function bumpFont(delta: number) {
    const nextSize = Math.max(14, Math.min(64, cfg.fontSize + delta));
    pushConfig({ fontSize: nextSize });
  }
  function toggleLock() {
    void lyricsApi.setDesktopLocked(!cfg.locked).then((c) => { cfg = c; }).catch(() => {});
  }
  function toggleClickThrough() {
    void lyricsApi
      .setDesktopClickThrough(!cfg.clickThrough)
      .then((c) => { cfg = c; })
      .catch(() => {});
  }
  function openSettings() {
    void lyricsApi.openLyricsSettings().catch(() => {});
  }
  function closeWindow() {
    void lyricsApi.setDesktopVisible(false).catch(() => {});
  }

  // 严格遵循用户设置的背景透明度（0% 时完全透明无黑底，悬停也不强加黑幕）
  const effectiveBgAlpha = $derived(cfg.bgOpacity);
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<div
  class="dl-shell"
  class:hovered={hovered && !cfg.clickThrough}
  class:locked={cfg.locked}
  class:through={cfg.clickThrough}
  class:vertical={isVertical}
  style="--dl-bg-alpha:{effectiveBgAlpha}; --dl-gap:{cfg.lineSpacing}px"
  role="region"
  aria-label="桌面悬浮歌词"
  onmouseenter={() => (hovered = true)}
  onmouseleave={() => (hovered = false)}
  onmousedown={onShellMouseDown}
>
  <!-- 浮动交互工具栏：横排时贴顶单行，竖排时自动转为左侧纵向独立轨（图标保持正立、零遮挡、零截断） -->
  {#if !cfg.clickThrough}
    <div class="dl-bar" class:visible={hovered} class:vertical={isVertical}>
      <div
        class="dl-drag"
        title={cfg.locked ? '已锁定位置（点击锁按钮解锁拖动）' : '按住任意歌词区域或此处拖动位置'}
      >
        {#if isVertical}
          <GripVertical size={14} />
        {:else}
          <GripHorizontal size={14} />
          {#if cfg.showSongInfo}
            <span class="dl-song truncate">
              {ps.currentSongTitle || 'RustMusic'}{ps.currentSongArtist ? ` - ${ps.currentSongArtist}` : ''}
            </span>
          {/if}
        {/if}
      </div>

      <div class="dl-controls">
        <button type="button" onclick={prev} title="上一首" aria-label="上一首"><SkipBack size={13} /></button>
        <button type="button" class="play" onclick={togglePlay} title={ps.playing ? '暂停' : '播放'} aria-label={ps.playing ? '暂停' : '播放'}>
          {#if ps.playing}<Pause size={13} />{:else}<Play size={13} />{/if}
        </button>
        <button type="button" onclick={next} title="下一首" aria-label="下一首"><SkipForward size={13} /></button>
        <span class="sep"></span>
        {#if !isVertical}
          <button type="button" onclick={() => nudgeOffset(-500)} title="歌词提前 0.5 秒">−0.5s</button>
          <button type="button" onclick={() => nudgeOffset(500)} title="歌词延后 0.5 秒">+0.5s</button>
        {/if}
        <button type="button" onclick={cycleBilingual} title="切换双语布局（当前：{bilingualShort}）" aria-label="切换双语布局">
          <Languages size={12} />{#if !isVertical}<span>{bilingualShort}</span>{/if}
        </button>
        <button type="button" onclick={cycleBgOpacity} title="切换背景透明度（当前 {Math.round(cfg.bgOpacity * 100)}%）" aria-label="切换背景透明度">
          <Eye size={12} />
        </button>
        <button type="button" onclick={cycleStylePreset} title="一键切换桌面歌词配色样式" aria-label="切换配色样式">
          <Palette size={12} />
        </button>
        <button type="button" class:active={isVertical} onclick={toggleOrientation} title={isVertical ? '旋转回横排歌词' : '旋转为竖排歌词'} aria-label="切换横排或竖排">
          <RotateCw size={12} />
        </button>
        <button type="button" onclick={() => bumpFont(-2)} title="缩小字号" aria-label="缩小字号"><Minus size={12} /></button>
        <button type="button" onclick={() => bumpFont(2)} title="增大字号" aria-label="增大字号"><Plus size={12} /></button>
        <span class="sep"></span>
        <button
          type="button"
          class:active={cfg.locked}
          onclick={toggleLock}
          title={cfg.locked ? '解锁窗口位置' : '锁定窗口位置'}
          aria-label="锁定或解锁窗口"
        >
          {#if cfg.locked}<Lock size={12} />{:else}<Unlock size={12} />{/if}
        </button>
        <button
          type="button"
          class:active={cfg.clickThrough}
          onclick={toggleClickThrough}
          title="开启鼠标穿透（可用托盘菜单或 Ctrl+Alt+Shift+L 恢复交互）"
          aria-label="切换鼠标穿透"
        >
          <MousePointerClick size={12} />
        </button>
        <button type="button" onclick={openSettings} title="打开歌词与桌面歌词设置" aria-label="歌词设置">
          <Settings size={12} />
        </button>
        <button type="button" onclick={closeWindow} title="隐藏桌面歌词" aria-label="隐藏桌面歌词">
          <X size={13} />
        </button>
      </div>
    </div>
  {/if}

  <!-- 歌词核心展示区（未锁定时按住任意歌词均可直接拖动） -->
  <div
    class="dl-stage"
    class:vertical={isVertical}
    class:align-left={cfg.alignment === 'left'}
    class:align-center={cfg.alignment === 'center'}
    class:align-right={cfg.alignment === 'right'}
  >
    {#if !currentLine}
      <div class="dl-placeholder">
        <Music2 size={16} />
        <span>
          {ps.currentSongTitle
            ? `${ps.currentSongTitle}${ps.currentSongArtist ? ` · ${ps.currentSongArtist}` : ''}（暂无歌词）`
            : 'RustMusic 桌面歌词 · 按住拖动位置'}
        </span>
      </div>
    {:else}
      {#if cfg.displayLines === 3 && prevLine}
        <div class="dl-sub prev">
          <WordLyricLine
            line={prevLine}
            active={false}
            past={true}
            bilingualMode="original"
            showTranslation={false}
            wordByWordEnabled={false}
            alignment={cfg.alignment}
            originalFontSize={Math.max(12, Math.round(cfg.fontSize * 0.64))}
            originalFontFamily={cfg.fontFamily}
            originalColor={cfg.textColor}
            originalOpacity={0.78}
            strokeEnabled={cfg.strokeEnabled}
            strokeColor={cfg.strokeColor}
            shadowEnabled={cfg.shadowEnabled}
            compact={true}
          />
        </div>
      {/if}

      <div class="dl-cur">
        <WordLyricLine
          line={currentLine}
          active={sync.lineIndex >= 0}
          past={false}
          effectiveTimeMs={sync.effectiveTimeMs}
          bilingualMode={cfg.bilingualMode}
          showTranslation={cfg.bilingualMode !== 'original'}
          wordByWordEnabled={true}
          animationStyle={cfg.animationStyle}
          animationSpeed={cfg.animationSpeed}
          alignment={cfg.alignment}
          originalFontSize={cfg.fontSize}
          translationFontSize={cfg.translationFontSize}
          originalFontFamily={cfg.fontFamily}
          translationFontFamily={cfg.fontFamily}
          originalColor={cfg.textColor}
          highlightColor={cfg.highlightColor}
          translationColor={cfg.translationColor}
          originalOpacity={1}
          translationOpacity={0.94}
          strokeEnabled={cfg.strokeEnabled}
          strokeColor={cfg.strokeColor}
          shadowEnabled={cfg.shadowEnabled}
          compact={true}
        />
      </div>

      {#if cfg.displayLines >= 2 && nextLine && nextLine !== currentLine}
        <div class="dl-sub next">
          <WordLyricLine
            line={nextLine}
            active={false}
            past={false}
            bilingualMode="original"
            showTranslation={false}
            wordByWordEnabled={false}
            alignment={cfg.alignment}
            originalFontSize={Math.max(12, Math.round(cfg.fontSize * 0.68))}
            originalFontFamily={cfg.fontFamily}
            originalColor={cfg.textColor}
            originalOpacity={0.84}
            strokeEnabled={cfg.strokeEnabled}
            strokeColor={cfg.strokeColor}
            shadowEnabled={cfg.shadowEnabled}
            compact={true}
          />
        </div>
      {/if}
    {/if}
  </div>

  {#if cfg.showProgress && ps.durationMs > 0}
    <div class="dl-progress" aria-hidden="true">
      <div
        class="dl-progress-fill"
        style="width:{progressPct}%; background:{cfg.highlightColor || 'var(--accent)'}"
      ></div>
    </div>
  {/if}

  <!-- 右下角无边框透明窗缩放手柄（悬停且未锁定时显示） -->
  {#if !cfg.locked && !cfg.clickThrough}
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div
      class="dl-resize"
      class:visible={hovered}
      title="按住拖动调整桌面歌词窗口大小"
      onmousedown={onResizeMouseDown}
    ></div>
  {/if}
</div>

<style>
  .dl-shell {
    position: relative;
    width: 100%;
    height: 100%;
    box-sizing: border-box;
    padding: 10px 18px 12px;
    border-radius: 14px;
    display: flex;
    flex-direction: column;
    justify-content: center;
    background: rgba(10, 13, 20, var(--dl-bg-alpha, 0));
    border: 1px solid transparent;
    transition: background 180ms ease, border-color 180ms ease, box-shadow 180ms ease;
    overflow: hidden;
    cursor: grab;
  }
  .dl-shell:active:not(.locked) {
    cursor: grabbing;
  }
  .dl-shell.locked,
  .dl-shell.through {
    cursor: default;
  }
  .dl-shell.hovered {
    border-color: rgba(255, 255, 255, 0.24);
    box-shadow: inset 0 0 0 1px rgba(0, 0, 0, 0.28);
  }

  .dl-bar {
    position: absolute;
    top: 6px;
    left: 10px;
    right: 10px;
    z-index: 6;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 6px;
    padding: 3px 8px;
    border-radius: 999px;
    background: rgba(14, 17, 26, 0.88);
    border: 1px solid rgba(255, 255, 255, 0.16);
    opacity: 0;
    pointer-events: none;
    transform: translateY(-4px);
    transition: opacity 150ms ease, transform 150ms ease;
    overflow-x: auto;
    scrollbar-width: none;
  }
  .dl-bar::-webkit-scrollbar {
    display: none;
  }
  .dl-bar.visible {
    opacity: 1;
    pointer-events: auto;
    transform: translateY(0);
  }

  /* 竖排模式：工具栏自动切换为左侧纤细纵向轨（所有图标保持正立、单列排布、不截断不挡词） */
  .dl-bar.vertical {
    top: 10px;
    bottom: 12px;
    left: 6px;
    right: auto;
    width: 32px;
    padding: 6px 3px;
    flex-direction: column;
    justify-content: flex-start;
    align-items: center;
    gap: 4px;
    border-radius: 999px;
    transform: translateX(-4px);
    overflow-x: hidden;
    overflow-y: auto;
  }
  .dl-bar.vertical.visible {
    transform: translateX(0);
  }
  .dl-drag {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
    flex: 1;
    color: rgba(255, 255, 255, 0.82);
    font-size: 11px;
    cursor: grab;
  }
  .dl-bar.vertical .dl-drag {
    flex: 0 0 auto;
    justify-content: center;
    width: 24px;
    height: 18px;
  }
  .dl-shell.locked .dl-drag {
    cursor: default;
  }
  .dl-song {
    max-width: 180px;
  }
  @media (max-width: 560px) {
    .dl-song {
      display: none;
    }
  }
  .dl-controls {
    display: flex;
    align-items: center;
    flex-wrap: nowrap;
    gap: 2px;
    flex-shrink: 0;
  }
  .dl-bar.vertical .dl-controls {
    flex-direction: column;
    gap: 3px;
    width: 100%;
  }
  .dl-controls button {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 3px;
    height: 22px;
    padding: 0 5px;
    border: none;
    border-radius: 6px;
    background: transparent;
    color: rgba(255, 255, 255, 0.88);
    font-size: 10.5px;
    white-space: nowrap;
    cursor: pointer;
    flex-shrink: 0;
  }
  .dl-bar.vertical .dl-controls button {
    width: 24px;
    height: 24px;
    padding: 0;
    border-radius: 50%;
  }
  .dl-controls button:hover {
    background: rgba(255, 255, 255, 0.16);
    color: #fff;
  }
  .dl-controls button.play,
  .dl-controls button.active {
    background: rgba(56, 232, 255, 0.24);
    color: #67e8f9;
  }
  .dl-controls .sep {
    width: 1px;
    height: 12px;
    background: rgba(255, 255, 255, 0.18);
    margin: 0 2px;
    flex-shrink: 0;
  }
  .dl-bar.vertical .dl-controls .sep {
    width: 14px;
    height: 1px;
    margin: 2px 0;
  }

  .dl-stage {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    justify-content: center;
    gap: var(--dl-gap, 8px);
    padding-top: 12px;
  }
  .dl-stage.vertical {
    writing-mode: vertical-rl;
    text-orientation: upright;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    padding: 10px 8px 12px 42px;
    gap: var(--dl-gap, 12px);
  }
  .dl-stage.align-left {
    align-items: flex-start;
  }
  .dl-stage.align-center {
    align-items: center;
  }
  .dl-stage.align-right {
    align-items: flex-end;
  }
  .dl-cur,
  .dl-sub {
    width: 100%;
  }
  .dl-stage.vertical .dl-cur,
  .dl-stage.vertical .dl-sub {
    width: auto;
    height: 100%;
  }
  .dl-placeholder {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    color: rgba(248, 250, 252, 0.92);
    font-size: 15px;
    font-weight: 550;
    text-shadow:
      1px 0 0 #090b10,
      -1px 0 0 #090b10,
      0 1px 0 #090b10,
      0 -1px 0 #090b10,
      0 2px 10px rgba(0, 0, 0, 0.7);
  }
  .dl-progress {
    position: absolute;
    left: 16px;
    right: 16px;
    bottom: 4px;
    height: 2px;
    border-radius: 999px;
    background: rgba(255, 255, 255, 0.14);
    overflow: hidden;
  }
  .dl-progress-fill {
    height: 100%;
    border-radius: 999px;
    transition: width 220ms linear;
  }

  .dl-resize {
    position: absolute;
    right: 3px;
    bottom: 3px;
    width: 14px;
    height: 14px;
    cursor: nwse-resize;
    opacity: 0;
    transition: opacity 150ms ease;
    background: linear-gradient(
      135deg,
      transparent 45%,
      rgba(255, 255, 255, 0.55) 45%,
      rgba(255, 255, 255, 0.55) 58%,
      transparent 58%,
      transparent 72%,
      rgba(255, 255, 255, 0.75) 72%
    );
    border-radius: 2px;
  }
  .dl-resize.visible {
    opacity: 1;
  }
</style>
