<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import { listen } from '@tauri-apps/api/event';
  import {
    X, Music2, Disc3, Play, Pause, SkipBack, SkipForward, Heart, Check,
    Shuffle, Repeat, Repeat1, ArrowRightLeft, Sparkles, Download, FileText, FolderDown, Copy, Loader2,
    Languages, SlidersHorizontal, PictureInPicture2, AlertTriangle,
  } from '@lucide/svelte';
  import AlbumBackdrop from './AlbumBackdrop.svelte';
  import WordLyricLine from './lyrics/WordLyricLine.svelte';
  import LyricManageModal from './lyrics/LyricManageModal.svelte';
  import { visualStore, QUALITY_LABEL } from '../stores/visual.svelte';
  import { themeStore } from '../stores/theme.svelte';
  import { lyricsStore } from '../stores/lyrics.svelte';
  import { mediaApi } from '../services/media';
  import {
    BILINGUAL_MODE_OPTIONS,
    buildBilingualPlan,
    evaluateLyricSync,
    formatLyricFormatLabel,
    formatLyricSourceLabel,
    interpolatePlaybackMs,
  } from '../services/lyricSync';
  import {
    copyPlainLyricsWithNotice,
    exportAudioWithNotice,
    exportBundleWithNotice,
    exportLyricsWithNotice,
  } from '../services/export';

  import AudioVisualizer from './visualizer/AudioVisualizer.svelte';
  import type { SpectrumMode } from '../types/visualizer';
  import { audioCenterApi } from '../services/audioCenter';
  import { playerApi } from '../services/player';
  import { manageApi } from '../services/manage';
  import { noticeStore } from '../stores/notice.svelte';
  import { playerStore } from '../stores/player.svelte';
  import { formatDuration, type Lyrics, type PlayMode, type Song } from '../types/music';

  interface Props {
    onclose: () => void;
  }
  let { onclose }: Props = $props();

  const ps = $derived(playerStore.state);
  const cover = $derived(playerStore.currentCover);
  const ambience = $derived(visualStore.current);

  /// 艺术模式（沉浸封面）与歌词模式（分栏同步歌词）
  let mode = $state<'art' | 'lyrics'>('art');

  const VIZ_MODES: { id: SpectrumMode; label: string }[] = [
    { id: 'bars', label: '柱状' },
    { id: 'line', label: '曲线' },
    { id: 'filled', label: '填充' },
    { id: 'circular', label: '环形' },
    { id: 'waveform', label: '波形' },
    { id: 'stereo', label: '立体声' },
  ];
  let vizMode = $state<SpectrumMode>('bars');
  let vizPrimaryColor = $state('');
  let vizSecondaryColor = $state('');
  let vizBgOpacity = $state(0);

  onMount(() => {
    const saved = localStorage.getItem('rustmusic-spectrum-mode');
    if (saved && VIZ_MODES.some((m) => m.id === saved)) {
      vizMode = saved as SpectrumMode;
    }
    audioCenterApi
      .getSpectrumConfig()
      .then((c) => {
        if (VIZ_MODES.some((m) => m.id === c.displayMode)) {
          vizMode = c.displayMode as SpectrumMode;
        }
        vizPrimaryColor = c.primaryColor;
        vizSecondaryColor = c.secondaryColor;
        vizBgOpacity = c.bgOpacity;
      })
      .catch(() => {});
  });

  function setVizMode(m: SpectrumMode) {
    vizMode = m;
    try {
      localStorage.setItem('rustmusic-spectrum-mode', m);
    } catch {
      /* 忽略存储受限 */
    }
    audioCenterApi
      .getSpectrumConfig()
      .then((c) => audioCenterApi.setSpectrumConfig({ ...c, displayMode: m }))
      .catch(() => {});
  }

  let lyrics = $state<Lyrics | null>(null);
  let loadedFor = $state<number | null>(null);
  let lyricsSeq = 0;
  let offsetAdjust = $state(0);
  let exportingKind = $state<'audio' | 'lyrics' | 'bundle' | null>(null);
  let copiedLyrics = $state(false);
  let copyTimer: ReturnType<typeof setTimeout> | null = null;
  let showManageModal = $state(false);
  let reloadSignal = $state(0);

  // ---- 60fps 逐字插值时钟（严格锚定播放器权威 positionMs，仅在逐字播放时启动 rAF） ----
  let anchorPosMs = $state(0);
  let anchorPerfMs = $state(0);
  let smoothPosMs = $state(0);
  let docHidden = $state(typeof document !== 'undefined' ? document.hidden : false);
  let winVisible = $state(
    typeof document !== 'undefined'
      ? !document.documentElement.classList.contains('win-hidden')
      : true,
  );
  let rafId = 0;
  let rafTimer: ReturnType<typeof setTimeout> | null = null;

  /** 逐字插值节拍（~30 FPS）：先定时等待再对齐单帧 rAF，杜绝 100/144Hz 屏高频空唤醒 JS 线程 */
  const WORD_RAF_MIN_MS = 33;

  $effect(() => {
    const pos = ps.positionMs;
    anchorPosMs = pos;
    anchorPerfMs = performance.now();
    smoothPosMs = pos;
  });

  const needsWordRaf = $derived(
    !docHidden
      && winVisible
      && mode === 'lyrics'
      && ps.playing
      && Boolean(lyrics?.hasWordTiming)
      && lyricsStore.display.wordByWordEnabled,
  );

  $effect(() => {
    if (!needsWordRaf) {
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
    let active = true;
    const step = () => {
      rafId = 0;
      if (!active) return;
      const elapsed = performance.now() - anchorPerfMs;
      smoothPosMs = interpolatePlaybackMs(anchorPosMs, elapsed, ps.playing, ps.durationMs, 1, 340);
      rafTimer = setTimeout(() => {
        rafTimer = null;
        if (!active) return;
        rafId = requestAnimationFrame(step);
      }, WORD_RAF_MIN_MS);
    };
    rafId = requestAnimationFrame(step);
    return () => {
      active = false;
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

  const disp = $derived(lyricsStore.display);

  // 共享静态歌词行的样式变量挂在父容器一次，避免为整首歌 100~200 行重复创建子组件与行内 style 字符串
  const lyricLinesStyle = $derived(
    [
      `gap:${disp.lineSpacing}px`,
      `--wl-orig-size:${disp.originalFontSize}px`,
      `--wl-tr-size:${disp.translationFontSize}px`,
      `--wl-orig-font:${disp.originalFontFamily || 'inherit'}`,
      `--wl-tr-font:${disp.translationFontFamily || 'inherit'}`,
      disp.originalColor ? `--wl-orig-color:${disp.originalColor}` : '',
      disp.translationColor ? `--wl-tr-color:${disp.translationColor}` : '',
      `--wl-orig-alpha:${disp.originalOpacity}`,
      `--wl-tr-alpha:${disp.translationOpacity}`,
    ]
      .filter(Boolean)
      .join(';'),
  );

  function cycleBilingualMode() {
    const idx = BILINGUAL_MODE_OPTIONS.findIndex((o) => o.id === disp.bilingualMode);
    const next = BILINGUAL_MODE_OPTIONS[(idx + 1) % BILINGUAL_MODE_OPTIONS.length];
    lyricsStore.updateDisplay(
      {
        bilingualMode: next.id,
        showTranslation: next.id !== 'original',
      },
      true,
    );
  }

  const bilingualShortLabel = $derived(
    BILINGUAL_MODE_OPTIONS.find((o) => o.id === disp.bilingualMode)?.short ?? '双语',
  );

  let unlistenLyrics: (() => void) | null = null;
  let unlistenOffset: (() => void) | null = null;
  let unlistenWinVis: (() => void) | null = null;
  let disposed = false;

  onMount(() => {
    void lyricsStore.init();
    listen<number>('lyrics-updated', (e) => {
      if (e.payload === ps.currentSongId) {
        loadedFor = null;
        reloadSignal += 1;
      }
    })
      .then((u) => {
        if (disposed) u();
        else unlistenLyrics = u;
      })
      .catch(() => {});
    listen<{ songId: number; offsetMs: number }>('lyric-offset-changed', (e) => {
      if (e.payload.songId === ps.currentSongId) {
        offsetAdjust = e.payload.offsetMs;
      }
    })
      .then((u) => {
        if (disposed) u();
        else unlistenOffset = u;
      })
      .catch(() => {});
    listen<boolean>('window-visibility', (e) => {
      winVisible = e.payload;
      if (e.payload) visibleTick += 1;
    })
      .then((u) => {
        if (disposed) u();
        else unlistenWinVis = u;
      })
      .catch(() => {});
  });

  async function runExport(kind: 'audio' | 'lyrics' | 'bundle') {
    if (exportingKind || ps.currentSongId === null) return;
    exportingKind = kind;
    try {
      const target = { songId: ps.currentSongId };
      if (kind === 'audio') {
        await exportAudioWithNotice(target, ps.currentSongTitle, true);
      } else if (kind === 'lyrics') {
        await exportLyricsWithNotice(target, ps.currentSongTitle);
      } else {
        await exportBundleWithNotice(target, ps.currentSongTitle, true);
      }
    } finally {
      exportingKind = null;
    }
  }

  async function copyLyrics() {
    const ok = await copyPlainLyricsWithNotice(lyrics);
    if (!ok) return;
    copiedLyrics = true;
    if (copyTimer) clearTimeout(copyTimer);
    copyTimer = setTimeout(() => {
      copiedLyrics = false;
      copyTimer = null;
    }, 1800);
  }

  onDestroy(() => {
    disposed = true;
    if (copyTimer) clearTimeout(copyTimer);
    if (rafTimer) clearTimeout(rafTimer);
    if (rafId) cancelAnimationFrame(rafId);
    unlistenLyrics?.();
    unlistenOffset?.();
    unlistenWinVis?.();
  });
  const totalOffset = $derived((lyrics?.offsetMs ?? 0) - offsetAdjust);
  let scroller: HTMLDivElement | null = $state(null);
  const lineEls: (HTMLButtonElement | undefined)[] = [];
  let lastScrolledIndex = -2;

  // ---- 交互式进度条 ----
  let barEl: HTMLDivElement | null = $state(null);
  let dragging = $state(false);
  let dragSec = $state(0);
  let seekSeq = 0;
  let pendingSeek = $state<number | null>(null);

  const durationSec = $derived(Math.max(ps.durationMs / 1000, 0));
  const positionSec = $derived(dragging ? dragSec : (pendingSeek ?? Math.max(ps.positionMs / 1000, 0)));
  const displaySec = $derived(durationSec > 0 ? Math.min(positionSec, durationSec) : positionSec);
  const progressPct = $derived(durationSec > 0 ? Math.min(100, (positionSec / durationSec) * 100) : 0);

  function ratioAt(clientX: number): number {
    if (!barEl) return 0;
    const rect = barEl.getBoundingClientRect();
    return Math.min(1, Math.max(0, (clientX - rect.left) / rect.width));
  }
  function commitSeek(target: number) {
    const seq = ++seekSeq;
    pendingSeek = target;
    playerApi
      .seek(target)
      .then((s) => {
        if (seq !== seekSeq) return;
        pendingSeek = null;
        playerStore.update(s);
      })
      .catch(() => {
        if (seq === seekSeq) pendingSeek = null;
      });
  }
  function onBarDown(e: PointerEvent) {
    if (durationSec <= 0) return;
    dragging = true;
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    dragSec = ratioAt(e.clientX) * durationSec;
  }
  function onBarMove(e: PointerEvent) {
    if (!dragging || durationSec <= 0) return;
    dragSec = ratioAt(e.clientX) * durationSec;
  }
  function onBarUp(e: PointerEvent) {
    if (!dragging) return;
    dragging = false;
    commitSeek(ratioAt(e.clientX) * durationSec);
  }

  const syncState = $derived(
    evaluateLyricSync(lyrics, needsWordRaf ? smoothPosMs : ps.positionMs, offsetAdjust),
  );
  const activeIndex = $derived(syncState.lineIndex);

  $effect(() => {
    const id = ps.currentSongId ?? null;
    if (id !== null && visualStore.current === null && visualStore.backdrop) {
      void visualStore.load(id);
    }
  });

  let visibleTick = $state(0);
  $effect(() => {
    void visibleTick;
    void reloadSignal;
    const id = ps.currentSongId;
    if (id === loadedFor) return;
    if ((typeof document !== 'undefined' && document.hidden) || !winVisible) return;
    loadedFor = id;
    const seq = ++lyricsSeq;
    if (id === null || id === undefined) {
      lyrics = null;
      return;
    }
    mediaApi
      .getLyrics(id)
      .then((l) => {
        if (seq === lyricsSeq) {
          lineEls.length = 0;
          lastScrolledIndex = -2;
          lyrics = l;
        }
      })
      .catch(() => {
        if (seq === lyricsSeq) {
          lineEls.length = 0;
          lastScrolledIndex = -2;
          lyrics = null;
        }
      });
  });

  $effect(() => {
    const onVis = () => {
      docHidden = document.hidden;
      if (!document.hidden) visibleTick += 1;
    };
    document.addEventListener('visibilitychange', onVis);
    return () => document.removeEventListener('visibilitychange', onVis);
  });

  // 3D 封面倾斜
  const artTilt = $derived(visualStore.quality === 'high');
  let tiltX = $state(0);
  let tiltY = $state(0);
  $effect(() => {
    if (!artTilt) {
      tiltX = 0;
      tiltY = 0;
    }
  });
  function onArtMove(e: MouseEvent) {
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    tiltY = ((e.clientX - r.left) / r.width - 0.5) * 12;
    tiltX = -((e.clientY - r.top) / r.height - 0.5) * 12;
  }
  function onArtLeave() {
    tiltX = 0;
    tiltY = 0;
  }

  // 当前歌词自动居中：直接使用缓存元素引用，跳过重复滚动与 DOM 查询
  $effect(() => {
    const idx = activeIndex;
    const box = scroller;
    if (!box || mode !== 'lyrics') {
      lastScrolledIndex = -2;
      return;
    }
    if (idx < 0 || idx === lastScrolledIndex) return;
    lastScrolledIndex = idx;
    const el = lineEls[idx];
    if (el) {
      const top = el.offsetTop - box.clientHeight / 2 + el.clientHeight / 2;
      box.scrollTo({ top, behavior: 'smooth' });
    }
  });

  $effect(() => {
    const id = ps.currentSongId;
    offsetAdjust = 0;
    if (id === null || id === undefined) return;
    mediaApi
      .getLyricOffset(id)
      .then((v) => {
        if (ps.currentSongId === id) offsetAdjust = v;
      })
      .catch(() => {});
  });

  function nudgeOffset(delta: number) {
    const id = ps.currentSongId;
    offsetAdjust = Math.max(-30_000, Math.min(30_000, offsetAdjust + delta));
    if (id === null || id === undefined) return;
    mediaApi.setLyricOffset(id, offsetAdjust).catch(() => {});
  }

  function resetOffset() {
    const id = ps.currentSongId;
    offsetAdjust = 0;
    if (id === null || id === undefined) return;
    mediaApi.setLyricOffset(id, 0).catch(() => {});
  }

  function seekTo(index: number) {
    if (!lyrics) return;
    const t = Math.max(0, lyrics.lines[index].timeMs - totalOffset);
    playerApi.seek(t / 1000).catch(console.error);
  }

  function togglePlay() {
    playerApi[ps.playing ? 'pause' : 'play']()
      .then((s) => playerStore.update(s))
      .catch(console.error);
  }
  function prev() {
    playerApi.previous().then((s) => playerStore.update(s)).catch(console.error);
  }
  function next() {
    playerApi.next().then((s) => playerStore.update(s)).catch(console.error);
  }

  function cycleMode() {
    const order: PlayMode[] = ['listLoop', 'sequential', 'singleLoop', 'shuffle'];
    const idx = order.indexOf(ps.mode);
    playerApi
      .setMode(order[(idx + 1) % order.length])
      .then((s) => playerStore.update(s))
      .catch(console.error);
  }

  const ModeIcon = $derived(
    ps.mode === 'shuffle' ? Shuffle
      : ps.mode === 'singleLoop' ? Repeat1
      : ps.mode === 'sequential' ? ArrowRightLeft
      : Repeat,
  );
  const modeTitle = $derived(
    ps.mode === 'shuffle' ? '随机播放'
      : ps.mode === 'singleLoop' ? '单曲循环'
      : ps.mode === 'sequential' ? '顺序播放'
      : '列表循环',
  );

  let isFav = $state(false);
  let favBusy = $state(false);
  let favDone = $state(false);
  let favTimer: ReturnType<typeof setTimeout> | null = null;
  let songSeq = 0;

  onDestroy(() => {
    if (favTimer) clearTimeout(favTimer);
    lyrics = null;
    currentSong = null;
    lineEls.length = 0;
  });

  let currentSong = $state<Song | null>(null);
  $effect(() => {
    const id = ps.currentSongId;
    const seq = ++songSeq;
    if (id === null || id === undefined) {
      currentSong = null;
      isFav = false;
      return;
    }
    void (async () => {
      try {
        const s = await playerApi.getCurrentSong();
        if (seq !== songSeq) return;
        currentSong = s;
        if (s && s.sourceType === 'local' && s.id > 0) {
          const liked = await manageApi.isFavorite(s.id);
          if (seq === songSeq) isFav = liked;
        } else {
          isFav = false;
        }
      } catch {
        if (seq === songSeq) {
          currentSong = null;
          isFav = false;
        }
      }
    })();
  });

  const specLabels = $derived.by(() => {
    const out: string[] = [];
    if (ps.sampleRate > 0) out.push(`${(ps.sampleRate / 1000).toFixed(1)} kHz`);
    if (ps.bitsPerSample > 0) out.push(`${ps.bitsPerSample}-bit`);
    return out;
  });

  const formatLabel = $derived.by(() => {
    const p = currentSong?.localPath;
    if (!p) return null;
    const ext = p.split('.').pop()?.toUpperCase() ?? '';
    return ['FLAC', 'MP3', 'WAV', 'AAC', 'M4A', 'OGG', 'OPUS'].includes(ext) ? ext : null;
  });

  async function addFavorite() {
    if (ps.currentSongId === null || favBusy) return;
    const song = currentSong ?? (await playerApi.getCurrentSong().catch(() => null));
    if (!song) return;
    if (song.sourceType === 'remote') {
      const platform =
        song.providerId === 'netease'
          ? '网易云音乐'
          : song.providerId === 'kugou'
            ? '酷狗音乐'
            : '对应云音乐';
      noticeStore.show(`云端歌曲请在${platform}客户端收藏，或在底部播放栏点击「加入歌单」保存到本地`, 3800);
      return;
    }
    favBusy = true;
    try {
      if (isFav) {
        await manageApi.removeFavorite(song.id);
        isFav = false;
        favDone = false;
        noticeStore.show(`已取消本地收藏：${song.title}`, 2600);
      } else {
        const res = await manageApi.favoriteSongs([song]);
        isFav = true;
        if (res.added > 0) {
          favDone = true;
          if (favTimer) clearTimeout(favTimer);
          favTimer = setTimeout(() => {
            favDone = false;
            favTimer = null;
          }, 1600);
          noticeStore.show(`已收藏：${song.title}`, 2600);
        } else {
          noticeStore.show(`已在收藏中：${song.title}`, 2600);
        }
      }
    } catch (e) {
      noticeStore.show(`收藏操作失败：${String(e)}`, 3600);
    } finally {
      favBusy = false;
    }
  }
</script>

<svelte:window onkeydown={(e) => { if (e.key === 'Escape') onclose(); }} />

<div
  class="stage"
  class:is-light={themeStore.resolved === 'light'}
  style={ambience ? `--halo:${ambience.primary};--halo-2:${ambience.accent}` : ''}
>
  <AlbumBackdrop />

  <!-- 全幅沉浸布局：无黑框囚笼，画布与氛围融为一体 -->
  <div class="immersive">
    <!-- 顶栏：状态 + 音频规格 + 视图切换 + 关闭 -->
    <header class="stage-head">
      <div class="head-left">
        <span class="live-pill" class:playing={ps.playing}>
          <span class="live-dot"></span>
          {ps.playing ? 'NOW PLAYING' : 'PAUSED'}
        </span>
        {#if formatLabel}
          <span class="spec-pill">{formatLabel}</span>
        {/if}
        {#each specLabels as s (s)}
          <span class="spec-pill t-num">{s}</span>
        {/each}
      </div>

      <div class="modes" role="tablist" aria-label="显示模式">
        <button
          role="tab"
          aria-selected={mode === 'art'}
          class:active={mode === 'art'}
          onclick={() => (mode = 'art')}
        >沉浸封面</button>
        <button
          role="tab"
          aria-selected={mode === 'lyrics'}
          class:active={mode === 'lyrics'}
          onclick={() => (mode = 'lyrics')}
        >同步歌词</button>
      </div>

      <div class="head-right">
        {#if ps.currentSongId !== null}
          <div class="export-group" role="group" aria-label="导出当前歌曲">
            <button
              type="button"
              class="head-pill"
              onclick={() => void runExport('audio')}
              disabled={exportingKind !== null}
              title="一键导出当前歌曲 MP3 到「下载/RustMusic」"
            >
              {#if exportingKind === 'audio'}
                <Loader2 size={13} class="rm-spin" />
              {:else}
                <Download size={13} />
              {/if}
              <span>MP3</span>
            </button>
            <button
              type="button"
              class="head-pill"
              onclick={() => void runExport('lyrics')}
              disabled={exportingKind !== null}
              title="一键导出当前歌曲 .lrc 歌词到「下载/RustMusic」"
            >
              {#if exportingKind === 'lyrics'}
                <Loader2 size={13} class="rm-spin" />
              {:else}
                <FileText size={13} />
              {/if}
              <span>歌词</span>
            </button>
            <button
              type="button"
              class="head-pill accent"
              onclick={() => void runExport('bundle')}
              disabled={exportingKind !== null}
              title="一键同时导出 MP3 与同名 .lrc 歌词到「下载/RustMusic」"
            >
              {#if exportingKind === 'bundle'}
                <Loader2 size={13} class="rm-spin" />
              {:else}
                <FolderDown size={13} />
              {/if}
              <span>MP3+词</span>
            </button>
          </div>
        {/if}
        <button
          class="vinyl-btn"
          class:active={lyricsStore.desktopVisible}
          onclick={() => void lyricsStore.toggleDesktop()}
          title={lyricsStore.desktopVisible ? '隐藏桌面悬浮歌词（Ctrl+Alt+L）' : '打开桌面悬浮歌词（Ctrl+Alt+L）'}
          aria-label="切换桌面悬浮歌词"
        >
          <PictureInPicture2 size={15} />
        </button>
        <button
          class="vinyl-btn"
          class:active={visualStore.vinyl}
          onclick={() => visualStore.setVinyl(!visualStore.vinyl)}
          title="切换黑胶旋转样式"
          aria-label="切换黑胶旋转样式"
        >
          <Disc3 size={15} />
        </button>
        <button class="close-btn" onclick={onclose} title="收起播放详情（Esc）" aria-label="收起播放详情">
          <X size={16} />
        </button>
      </div>
    </header>

    <!-- 主体：沉浸封面 / 双栏同步歌词 -->
    <div class="stage-body" class:is-lyrics={mode === 'lyrics'}>
      {#if mode === 'art'}
        <div class="art-slot">
          <!-- 外层仅负责 3D 鼠标倾斜与稳定阴影，内层仅负责黑胶旋转，避免 transform 相互覆盖导致悬停回弹 -->
          <div
            class="art-tilt"
            class:vinyl={visualStore.vinyl}
            class:tilting={artTilt && (tiltX !== 0 || tiltY !== 0)}
            role="img"
            aria-label={ps.currentSongTitle ? `${ps.currentSongTitle} 的专辑封面` : '专辑封面'}
            onmousemove={artTilt ? onArtMove : null}
            onmouseleave={artTilt ? onArtLeave : null}
            style={artTilt && (tiltX !== 0 || tiltY !== 0)
              ? `transform: perspective(900px) rotateX(${tiltX}deg) rotateY(${tiltY}deg)`
              : ''}
          >
            <div
              class="artwork"
              class:vinyl={visualStore.vinyl}
              class:playing={ps.playing}
            >
              {#if cover}
                <img src={cover} alt="专辑封面" />
              {:else}
                <Music2 size={64} strokeWidth={1.2} />
              {/if}
            </div>
          </div>
        </div>

        <div class="meta">
          <h1 class="song-title">{ps.currentSongTitle || '暂无播放'}</h1>
          <p class="song-artist">{ps.currentSongArtist || '从音乐库挑选一首歌开始'}</p>
          <div class="badges">
            <span class="glass-chip">{modeTitle}</span>
            {#if ps.queueLen > 0}<span class="glass-chip t-num">队列 {ps.queueLen} 首</span>{/if}
            {#if favDone}<span class="glass-chip fav"><Heart size={11} fill="currentColor" /> 已收藏</span>{/if}
          </div>

          <!-- 沉浸频谱仪表台 -->
          <div class="viz-dock">
            <div class="viz-head">
              <span class="viz-title"><Sparkles size={12} /> LIVE SPECTRUM</span>
              <div class="viz-modes" role="tablist" aria-label="频谱模式">
                {#each VIZ_MODES as m (m.id)}
                  <button
                    role="tab"
                    aria-selected={vizMode === m.id}
                    class:active={vizMode === m.id}
                    onclick={() => setVizMode(m.id)}
                  >{m.label}</button>
                {/each}
              </div>
              <button
                class="quality"
                title="视觉性能：{QUALITY_LABEL[visualStore.quality]}（点击切换 高清 / 均衡 / 省电）"
                aria-label="视觉性能：{QUALITY_LABEL[visualStore.quality]}，点击切换"
                onclick={() => visualStore.cycleQuality()}
              >{QUALITY_LABEL[visualStore.quality]}</button>
            </div>
            <AudioVisualizer
              mode={vizMode}
              height={68}
              primaryColor={vizPrimaryColor}
              secondaryColor={vizSecondaryColor}
              bgOpacity={vizBgOpacity}
            />
          </div>
        </div>
      {:else}
        <!-- 歌词模式：宽屏左侧展示迷你封面与曲目锚点，右侧全高同步歌词 -->
        <aside class="lyrics-side">
          <div class="side-art" class:vinyl={visualStore.vinyl} class:playing={ps.playing}>
            {#if cover}
              <img src={cover} alt="专辑封面" />
            {:else}
              <Music2 size={44} strokeWidth={1.3} />
            {/if}
          </div>
          <h2 class="side-title">{ps.currentSongTitle || '暂无播放'}</h2>
          <p class="side-artist">{ps.currentSongArtist || '—'}</p>
          {#if lyrics && lyrics.lines.length > 0}
            <div class="side-badges">
              <span class="glass-chip">{formatLyricFormatLabel(lyrics.format)}</span>
              <span class="glass-chip">{formatLyricSourceLabel(lyrics.source)}</span>
              {#if lyrics.hasWordTiming}<span class="glass-chip accent">逐字</span>{/if}
              {#if lyrics.hasTranslation}<span class="glass-chip accent">双语</span>{/if}
            </div>
          {/if}
        </aside>

        <div class="lyrics-col">
          <div class="lyrics" bind:this={scroller}>
            {#if !lyrics || lyrics.lines.length === 0}
              <div class="lyrics-empty">
                <Disc3 size={34} strokeWidth={1.3} />
                <p class="empty-title">暂无同步歌词</p>
                <p class="empty-desc">支持自动读取本地 .ttml / .yrc / .elrc / .lrc 及音频内嵌标签，云端曲目自动拉取逐字与翻译歌词。</p>
                {#if ps.currentSongId !== null}
                  <button
                    type="button"
                    class="empty-import-btn"
                    onclick={() => (showManageModal = true)}
                  >
                    <SlidersHorizontal size={13} /> 导入 / 搜索本地歌词
                  </button>
                {/if}
              </div>
            {:else}
              <div class="lyric-tools">
                <button type="button" onclick={() => nudgeOffset(-500)} title="歌词提前 0.5 秒">−0.5s</button>
                <span class="lyric-offset-value" class:adjusted={offsetAdjust !== 0}>
                  {offsetAdjust === 0
                    ? '时间轴同步'
                    : offsetAdjust > 0
                      ? `延后 ${(offsetAdjust / 1000).toFixed(1)}s`
                      : `提前 ${(-offsetAdjust / 1000).toFixed(1)}s`}
                </span>
                <button type="button" onclick={() => nudgeOffset(500)} title="歌词延后 0.5 秒">+0.5s</button>
                {#if offsetAdjust !== 0}
                  <button type="button" class="lyric-reset" onclick={resetOffset} title="恢复与歌词文件一致的原始时间轴">归零</button>
                {/if}
                <span class="lyric-tools-sep" aria-hidden="true"></span>
                {#if lyrics.hasTranslation}
                  <button
                    type="button"
                    class="lyric-act"
                    class:is-on={disp.showTranslation && disp.bilingualMode !== 'original'}
                    onclick={cycleBilingualMode}
                    title="切换双语显示模式（原文 / 仅译 / 原上译下 / 译上原下 / 双语并显）"
                  >
                    <Languages size={11} /> {bilingualShortLabel}
                  </button>
                  {#if lyrics.availableLanguages && lyrics.availableLanguages.length > 1}
                    <select
                      class="lyric-lang-select"
                      value={disp.preferredLang}
                      onchange={(e) =>
                        lyricsStore.updateDisplay(
                          { preferredLang: (e.currentTarget as HTMLSelectElement).value },
                          true,
                        )}
                      aria-label="翻译语言轨道"
                    >
                      {#each lyrics.availableLanguages as lg (lg)}
                        <option value={lg}>{lg}</option>
                      {/each}
                    </select>
                  {/if}
                {/if}
                <button
                  type="button"
                  class="lyric-act"
                  onclick={() => (showManageModal = true)}
                  title="导入歌词、关联翻译、手动编辑译文与查看音频标签"
                >
                  <SlidersHorizontal size={11} /> 歌词管理
                </button>
                <button
                  type="button"
                  class="lyric-act"
                  onclick={() => void copyLyrics()}
                  title="复制纯文本歌词（不含时间轴）"
                >
                  {#if copiedLyrics}<Check size={11} /> 已复制{:else}<Copy size={11} /> 复制{/if}
                </button>
                <button
                  type="button"
                  class="lyric-act"
                  onclick={() => void runExport('lyrics')}
                  disabled={exportingKind !== null}
                  title="导出 .lrc 歌词文件（保留当前偏移）"
                >
                  <FileText size={11} /> 导出
                </button>
                {#if lyrics.warnings && lyrics.warnings.length > 0}
                  <span
                    class="lyric-warn-dot"
                    title={lyrics.warnings.join('\n')}
                    aria-label="歌词解析提示"
                  >
                    <AlertTriangle size={12} />
                  </span>
                {/if}
              </div>
              <div
                class="lyric-lines"
                class:align-center={disp.alignment === 'center'}
                class:align-right={disp.alignment === 'right'}
                style={lyricLinesStyle}
              >
                {#each lyrics.lines as line, i (i)}
                  <button
                    type="button"
                    bind:this={lineEls[i]}
                    class="lyric-line"
                    class:active={i === activeIndex}
                    class:past={i < activeIndex}
                    class:align-center={disp.alignment === 'center'}
                    class:align-right={disp.alignment === 'right'}
                    aria-current={i === activeIndex ? 'true' : undefined}
                    onclick={() => seekTo(i)}
                  >
                    {#if i === activeIndex}
                      <WordLyricLine
                        {line}
                        active={true}
                        past={false}
                        effectiveTimeMs={syncState.effectiveTimeMs}
                        bilingualMode={disp.bilingualMode}
                        showTranslation={disp.showTranslation}
                        preferredLang={disp.preferredLang}
                        wordByWordEnabled={disp.wordByWordEnabled}
                        animationStyle={disp.animationStyle}
                        animationSpeed={disp.animationSpeed}
                        alignment={disp.alignment}
                        originalFontSize={disp.originalFontSize}
                        translationFontSize={disp.translationFontSize}
                        originalFontFamily={disp.originalFontFamily}
                        translationFontFamily={disp.translationFontFamily}
                        originalColor={disp.originalColor}
                        highlightColor={disp.highlightColor}
                        translationColor={disp.translationColor}
                        originalOpacity={disp.originalOpacity}
                        translationOpacity={disp.translationOpacity}
                      />
                    {:else}
                      {@const p = buildBilingualPlan(line, disp.bilingualMode, disp.showTranslation, disp.preferredLang)}
                      <div
                        class="sl-root"
                        class:bg-vocal={Boolean(line.isBackground)}
                        class:dual={p.dualColumns}
                        class:align-center={disp.alignment === 'center'}
                        class:align-right={disp.alignment === 'right'}
                      >
                        {#if p.translationFirst}
                          {#if p.showTranslation && p.translationText}<span class="sl-tr">{p.translationText}</span>{/if}
                          {#if p.showOriginal}<span class="sl-orig">{line.text || '♪'}</span>{/if}
                        {:else}
                          {#if p.showOriginal}<span class="sl-orig">{line.text || '♪'}</span>{/if}
                          {#if p.showTranslation && p.translationText}<span class="sl-tr">{p.translationText}</span>{/if}
                        {/if}
                      </div>
                    {/if}
                  </button>
                {/each}
              </div>
            {/if}
          </div>
        </div>
      {/if}
    </div>

    <!-- 底部交互进度条与控制栏 -->
    <footer class="stage-foot">
      <div class="progress">
        <span class="time t-num">{formatDuration(displaySec)}</span>
        <div
          class="bar"
          class:dragging
          bind:this={barEl}
          role="slider"
          tabindex="0"
          aria-label="播放进度"
          aria-valuemin="0"
          aria-valuemax={Math.round(durationSec)}
          aria-valuenow={Math.round(displaySec)}
          onpointerdown={onBarDown}
          onpointermove={onBarMove}
          onpointerup={onBarUp}
          onpointercancel={onBarUp}
        >
          <div class="bar-track">
            <div class="bar-fill" style="width:{progressPct}%"></div>
            <div class="bar-knob" style="left:{progressPct}%"></div>
          </div>
        </div>
        <span class="time t-num">{formatDuration(durationSec)}</span>
      </div>

      <div class="controls">
        <button class="ctl-btn" onclick={cycleMode} title={modeTitle} aria-label={modeTitle}>
          <ModeIcon size={17} />
        </button>
        <button class="ctl-btn" onclick={prev} title="上一首" aria-label="上一首">
          <SkipBack size={19} fill="currentColor" />
        </button>
        <button class="play-btn" onclick={togglePlay} title={ps.playing ? '暂停' : '播放'} aria-label={ps.playing ? '暂停' : '播放'}>
          <span class="play-ico" class:on={!ps.playing}><Play size={21} fill="currentColor" style="margin-left:2px" /></span>
          <span class="play-ico" class:on={ps.playing}><Pause size={21} fill="currentColor" /></span>
        </button>
        <button class="ctl-btn" onclick={next} title="下一首" aria-label="下一首">
          <SkipForward size={19} fill="currentColor" />
        </button>
        <button
          class="ctl-btn"
          class:is-active={isFav || favDone}
          onclick={addFavorite}
          disabled={ps.currentSongId === null || favBusy}
          title={isFav ? '取消本地收藏' : '添加到本地收藏'}
          aria-label={isFav ? '取消本地收藏' : '添加到本地收藏'}
        >
          {#if favDone}<Check size={17} />{:else}<Heart size={17} fill={isFav ? 'currentColor' : 'none'} />{/if}
        </button>
      </div>
    </footer>
  </div>

  {#if showManageModal && ps.currentSongId !== null}
    <LyricManageModal
      songId={ps.currentSongId}
      songTitle={ps.currentSongTitle || '未命名歌曲'}
      songArtist={ps.currentSongArtist || ''}
      {lyrics}
      onclose={() => (showManageModal = false)}
      onupdated={(next) => {
        lyrics = next;
        lastScrolledIndex = -2;
      }}
    />
  {/if}
</div>

<style>
  .stage {
    --imm-text: #ffffff;
    --imm-text-sub: rgba(255, 255, 255, 0.72);
    --imm-text-muted: rgba(255, 255, 255, 0.56);
    --imm-surface: rgba(255, 255, 255, 0.08);
    --imm-surface-hover: rgba(255, 255, 255, 0.16);
    --imm-surface-soft: rgba(255, 255, 255, 0.06);
    --imm-dock: rgba(var(--rgb-panel), 0.56);
    --imm-border: rgba(255, 255, 255, 0.14);
    --imm-border-soft: rgba(255, 255, 255, 0.1);
    --imm-track: rgba(255, 255, 255, 0.18);
    --imm-art-shadow:
      0 20px 42px -12px rgba(0, 0, 0, 0.62),
      0 0 38px -8px color-mix(in srgb, var(--accent) 46%, var(--halo, var(--accent)));
    --imm-side-shadow: 0 16px 34px -10px rgba(0, 0, 0, 0.55);
    --imm-knob-ring: rgba(255, 255, 255, 0.9);
    --imm-lyric-color: rgba(255, 255, 255, 0.9);
    --imm-karaoke-base: rgba(255, 255, 255, 0.48);
    --imm-karaoke-hi: #ffffff;
    --imm-lyric-glow: 0 0 24px color-mix(in srgb, var(--accent) 42%, transparent);

    position: relative;
    height: 100%;
    overflow: hidden;
    color: var(--imm-text);
    transition: color var(--t-base) var(--ease);
  }
  .stage.is-light {
    --imm-text: var(--text);
    --imm-text-sub: var(--text-secondary);
    --imm-text-muted: var(--text-muted);
    --imm-surface: rgba(var(--rgb-panel), 0.74);
    --imm-surface-hover: rgba(var(--rgb-panel), 0.96);
    --imm-surface-soft: rgba(var(--rgb-panel), 0.6);
    --imm-dock: rgba(var(--rgb-panel), 0.74);
    --imm-border: var(--border);
    --imm-border-soft: var(--border-soft);
    --imm-track: rgba(15, 23, 42, 0.14);
    --imm-art-shadow:
      0 22px 44px -14px rgba(15, 23, 42, 0.24),
      0 0 36px -8px color-mix(in srgb, var(--accent) 34%, transparent);
    --imm-side-shadow: 0 16px 32px -12px rgba(15, 23, 42, 0.22);
    --imm-knob-ring: #ffffff;
    --imm-lyric-color: rgba(15, 23, 42, 0.82);
    --imm-karaoke-base: rgba(15, 23, 42, 0.36);
    --imm-karaoke-hi: var(--accent);
    --imm-lyric-glow: none;
  }

  .immersive {
    position: relative;
    z-index: 1;
    height: 100%;
    display: flex;
    flex-direction: column;
    max-width: 1180px;
    margin: 0 auto;
    padding: 18px 36px 22px;
  }

  /* 顶栏 */
  .stage-head {
    display: grid;
    grid-template-columns: 1fr auto 1fr;
    align-items: center;
    gap: 12px;
    flex-shrink: 0;
  }
  .head-left {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
    min-width: 0;
  }
  .live-pill {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: 26px;
    padding: 0 11px;
    border-radius: var(--r-full);
    background: var(--imm-surface);
    border: 1px solid var(--imm-border);
    font-size: 10px;
    font-weight: 700;
    letter-spacing: 0.12em;
    color: var(--imm-text-sub);
  }
  .live-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--imm-text-muted);
  }
  .live-pill.playing .live-dot {
    background: var(--accent);
    box-shadow: 0 0 10px var(--accent-glow);
  }
  .spec-pill {
    display: inline-flex;
    align-items: center;
    height: 24px;
    padding: 0 9px;
    border-radius: var(--r-full);
    background: var(--imm-surface-soft);
    border: 1px solid var(--imm-border-soft);
    font-size: 10.5px;
    font-weight: 600;
    color: var(--imm-text-sub);
  }

  .modes {
    display: inline-flex;
    gap: 3px;
    padding: 3px;
    border-radius: var(--r-full);
    background: var(--imm-surface);
    border: 1px solid var(--imm-border-soft);
  }
  .modes button {
    height: 28px;
    padding: 0 16px;
    border: none;
    border-radius: var(--r-full);
    background: transparent;
    color: var(--imm-text-muted);
    font-size: 12px;
    font-weight: 600;
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease),
      box-shadow var(--t-fast) var(--ease);
  }
  .modes button:hover:not(.active) {
    color: var(--imm-text);
  }
  .modes button.active {
    background: linear-gradient(135deg, var(--accent) 0%, var(--accent-2) 100%);
    color: var(--accent-contrast);
    box-shadow: 0 4px 14px -4px var(--accent-glow);
  }

  .head-right {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: 8px;
  }
  .export-group {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 3px;
    border-radius: var(--r-full);
    background: var(--imm-surface);
    border: 1px solid var(--imm-border-soft);
  }
  .head-pill {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    height: 26px;
    padding: 0 9px;
    border: 1px solid transparent;
    border-radius: var(--r-full);
    background: transparent;
    color: var(--imm-text-sub);
    font-size: 11px;
    font-weight: 600;
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease),
      border-color var(--t-fast) var(--ease);
  }
  .head-pill:hover:not(:disabled) {
    background: var(--imm-surface-hover);
    color: var(--imm-text);
  }
  .head-pill.accent {
    background: var(--accent-soft);
    border-color: var(--accent-border);
    color: var(--accent);
  }
  .head-pill.accent:hover:not(:disabled) {
    background: var(--accent-soft-2);
  }
  .head-pill:disabled {
    opacity: 0.55;
    cursor: default;
  }
  .vinyl-btn,
  .close-btn {
    display: grid;
    place-items: center;
    width: 34px;
    height: 34px;
    border-radius: 50%;
    border: 1px solid var(--imm-border);
    background: var(--imm-surface);
    color: var(--imm-text-sub);
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease),
      border-color var(--t-fast) var(--ease);
  }
  .vinyl-btn:hover,
  .close-btn:hover {
    background: var(--imm-surface-hover);
    color: var(--imm-text);
  }
  .vinyl-btn.active {
    background: var(--accent-soft-2);
    border-color: var(--accent-border);
    color: var(--accent);
  }

  /* 主体：艺术封面模式 */
  .stage-body {
    flex: 1;
    min-height: 0;
    display: grid;
    grid-template-columns: minmax(0, 0.92fr) minmax(0, 1.08fr);
    align-items: center;
    gap: 48px;
    padding: 20px 8px;
  }

  .art-slot {
    align-self: stretch;
    justify-self: stretch;
    min-width: 0;
    min-height: 0;
    display: grid;
    place-items: center;
    container-type: size;
  }
  .art-tilt {
    width: min(100%, 400px, 100cqh);
    aspect-ratio: 1;
    min-width: 0;
    min-height: 0;
    border-radius: 22px;
    box-shadow: var(--imm-art-shadow);
    transition:
      transform 280ms var(--ease),
      border-radius var(--t-base) var(--ease),
      box-shadow var(--t-base) var(--ease);
  }
  .art-tilt.tilting {
    transition:
      transform 75ms linear,
      border-radius var(--t-base) var(--ease),
      box-shadow var(--t-base) var(--ease);
  }
  .art-tilt.vinyl {
    border-radius: 50%;
  }
  .artwork {
    width: 100%;
    height: 100%;
    min-width: 0;
    min-height: 0;
    display: grid;
    place-items: center;
    border-radius: inherit;
    overflow: hidden;
    background: var(--imm-surface-soft);
    border: 1px solid var(--imm-border);
    color: var(--imm-text-muted);
  }
  .artwork img {
    width: 100%;
    height: 100%;
    object-fit: contain;
    display: block;
    user-select: none;
    pointer-events: none;
  }
  .artwork.vinyl {
    border-radius: 50%;
    animation: vinyl-spin 22s linear infinite;
  }
  .artwork.vinyl img {
    object-fit: cover;
  }
  .artwork.vinyl:not(.playing) {
    animation-play-state: paused;
  }
  @keyframes vinyl-spin {
    from {
      transform: rotate(0deg);
    }
    to {
      transform: rotate(360deg);
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .artwork.vinyl,
    .side-art.vinyl {
      animation: none;
    }
  }

  .meta {
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 14px;
  }
  .song-title {
    margin: 0;
    font-size: clamp(28px, 3.6vw, 44px);
    font-weight: 750;
    letter-spacing: -0.03em;
    line-height: 1.12;
    color: var(--imm-text);
    overflow-wrap: anywhere;
  }
  .song-artist {
    margin: 0;
    font-size: 16.5px;
    font-weight: 500;
    color: var(--imm-text-sub);
  }
  .badges {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
  }
  .glass-chip {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    padding: 4px 12px;
    border-radius: var(--r-full);
    background: var(--imm-surface);
    border: 1px solid var(--imm-border-soft);
    font-size: 11.5px;
    font-weight: 550;
    color: var(--imm-text-sub);
  }
  .glass-chip.fav {
    background: var(--danger-soft);
    border-color: var(--danger-border);
    color: var(--danger-text);
  }

  /* 频谱仪表台 */
  .viz-dock {
    margin-top: 8px;
    padding: 12px 14px 10px;
    border-radius: 16px;
    background: var(--imm-dock);
    border: 1px solid var(--imm-border-soft);
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .viz-head {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }
  .viz-title {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    font-size: 10px;
    font-weight: 700;
    letter-spacing: 0.12em;
    color: var(--imm-text-muted);
  }
  .viz-modes {
    margin-left: auto;
    display: flex;
    gap: 2px;
    padding: 2px;
    border-radius: var(--r-full);
    background: var(--imm-surface-soft);
    border: 1px solid var(--imm-border-soft);
  }
  .viz-modes button {
    padding: 3px 10px;
    border: none;
    border-radius: var(--r-full);
    background: transparent;
    color: var(--imm-text-muted);
    font-size: 10.5px;
    font-weight: 600;
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease);
  }
  .viz-modes button:hover:not(.active) {
    color: var(--imm-text);
  }
  .viz-modes button.active {
    background: var(--accent);
    color: var(--accent-contrast);
  }
  .quality {
    padding: 3px 10px;
    border: 1px solid var(--imm-border);
    border-radius: var(--r-full);
    background: transparent;
    color: var(--imm-text-muted);
    font-size: 10.5px;
    font-weight: 600;
    cursor: pointer;
    transition: border-color var(--t-fast) var(--ease), color var(--t-fast) var(--ease);
  }
  .quality:hover {
    border-color: var(--accent-border);
    color: var(--imm-text);
  }

  /* 歌词模式：双栏电影级排版 */
  .stage-body.is-lyrics {
    grid-template-columns: 270px minmax(0, 1fr);
    gap: 40px;
    padding: 16px 8px 8px;
  }
  .lyrics-side {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 10px;
    min-width: 0;
  }
  .side-art {
    width: 100%;
    max-width: 248px;
    aspect-ratio: 1;
    border-radius: 18px;
    overflow: hidden;
    display: grid;
    place-items: center;
    background: var(--imm-surface-soft);
    border: 1px solid var(--imm-border);
    color: var(--imm-text-muted);
    box-shadow: var(--imm-side-shadow);
  }
  .side-art.vinyl {
    border-radius: 50%;
    animation: vinyl-spin 22s linear infinite;
  }
  .side-art.vinyl:not(.playing) {
    animation-play-state: paused;
  }
  .side-art img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    display: block;
  }
  .side-title {
    margin: 6px 0 0;
    font-size: 20px;
    font-weight: 700;
    letter-spacing: -0.02em;
    line-height: 1.25;
    color: var(--imm-text);
    overflow-wrap: anywhere;
  }
  .side-artist {
    margin: 0;
    font-size: 13.5px;
    color: var(--imm-text-sub);
  }

  .lyrics-col {
    position: relative;
    height: 100%;
    min-height: 0;
    contain: layout style;
  }
  .lyrics {
    height: 100%;
    overflow-y: auto;
    padding: 8px 20px 28px;
  }
  .lyric-lines {
    display: flex;
    flex-direction: column;
    gap: 18px;
    padding: 36% 0;
  }
  .lyric-lines.align-center {
    align-items: center;
  }
  .lyric-lines.align-right {
    align-items: flex-end;
  }
  .lyric-line {
    display: block;
    width: 100%;
    max-width: 92%;
    border: none;
    background: transparent;
    font: inherit;
    text-align: left;
    color: var(--imm-lyric-color);
    cursor: pointer;
    border-radius: var(--r-sm);
    padding: 4px 10px;
    opacity: 0.56;
    transform-origin: left center;
    /* 跳过视口外歌词行的光栅化与 GPU 瓦片分配，显著降低长歌词内存占用 */
    content-visibility: auto;
    contain-intrinsic-size: auto 44px;
    /* 固定 font-size，改用合成器 scale 高亮：零重排、避免 Skia 字形图集双尺寸膨胀 */
  }
  .lyric-line.align-center {
    transform-origin: center center;
  }
  .lyric-line.align-right {
    transform-origin: right center;
  }
  .lyric-line:hover {
    color: var(--imm-text);
    opacity: 0.92;
  }
  .lyric-line.past {
    opacity: 0.42;
  }
  .lyric-line.active {
    color: var(--imm-text);
    text-shadow: var(--imm-lyric-glow);
    letter-spacing: -0.015em;
    opacity: 1;
    transform: scale(1.06);
  }
  .stage.is-light .lyric-line.active {
    color: var(--accent);
  }
  /* 非当前高亮歌词行的纯静态轻量化渲染（替代数百个子组件实例，样式与 WordLyricLine 保持完全一致） */
  .sl-root {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    text-align: left;
    gap: 4px;
    width: 100%;
  }
  .sl-root.align-center {
    align-items: center;
    text-align: center;
  }
  .sl-root.align-right {
    align-items: flex-end;
    text-align: right;
  }
  .sl-root.dual {
    gap: 6px;
  }
  .sl-orig {
    display: inline-block;
    max-width: 100%;
    font-family: var(--wl-orig-font, inherit);
    font-size: var(--wl-orig-size, 20px);
    line-height: 1.38;
    font-weight: 650;
    letter-spacing: 0.01em;
    color: var(--wl-orig-color, var(--imm-lyric-color, rgba(255, 255, 255, 0.92)));
    opacity: var(--wl-orig-alpha, 0.95);
    word-break: break-word;
    white-space: pre-wrap;
  }
  .sl-root.bg-vocal .sl-orig {
    font-size: calc(var(--wl-orig-size, 20px) * 0.84);
    font-style: italic;
  }
  .sl-tr {
    display: inline-block;
    max-width: 100%;
    font-family: var(--wl-tr-font, inherit);
    font-size: var(--wl-tr-size, 14px);
    line-height: 1.42;
    font-weight: 550;
    color: var(--wl-tr-color, var(--imm-text-sub, rgba(255, 255, 255, 0.84)));
    opacity: var(--wl-tr-alpha, 0.85);
    word-break: break-word;
  }
  .sl-root.dual .sl-tr {
    padding: 2px 8px;
    border-radius: 6px;
    background: color-mix(in srgb, var(--wl-tr-color, #ffffff) 12%, transparent);
  }

  .side-badges {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    margin-top: 4px;
  }
  .side-badges .glass-chip.accent {
    border-color: var(--accent-border);
    color: var(--accent);
    background: var(--accent-soft);
  }
  .empty-import-btn {
    margin-top: 8px;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 7px 14px;
    border-radius: var(--r-full);
    border: 1px solid var(--accent-border);
    background: var(--accent-soft);
    color: var(--accent);
    font-size: 12.5px;
    font-weight: 600;
    cursor: pointer;
  }
  .empty-import-btn:hover {
    background: var(--accent-soft-2);
  }
  .lyric-tools .lyric-act.is-on {
    border-color: var(--accent-border);
    color: var(--accent);
    background: var(--accent-soft);
  }
  .lyric-lang-select {
    padding: 1px 6px;
    border-radius: var(--r-full);
    border: 1px solid var(--imm-border);
    background: var(--imm-surface);
    color: var(--imm-text);
    font-size: 10.5px;
    cursor: pointer;
  }
  .lyric-warn-dot {
    display: inline-flex;
    align-items: center;
    color: #fbbf24;
    cursor: help;
  }

  .lyrics-empty {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 10px;
    height: 100%;
    color: var(--imm-text-muted);
    text-align: center;
  }
  .empty-title {
    margin: 0;
    font-size: 16px;
    font-weight: 650;
    color: var(--imm-text);
  }
  .empty-desc {
    margin: 0;
    max-width: 340px;
    font-size: 12.5px;
    line-height: 1.7;
  }

  .lyric-tools {
    position: sticky;
    top: 0;
    z-index: 2;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    margin-bottom: 12px;
    padding: 4px 10px;
    border-radius: var(--r-full);
    background: var(--imm-dock);
    border: 1px solid var(--imm-border);
    font-size: 11px;
    color: var(--imm-text-sub);
  }
  .lyric-tools button {
    padding: 2px 9px;
    border: 1px solid var(--imm-border);
    border-radius: var(--r-full);
    background: transparent;
    color: var(--imm-text-sub);
    font-size: 10.5px;
    cursor: pointer;
  }
  .lyric-tools button:hover:not(:disabled) {
    border-color: var(--accent-border);
    color: var(--imm-text);
  }
  .lyric-tools-sep {
    width: 1px;
    height: 12px;
    background: var(--imm-border);
    margin: 0 2px;
  }
  .lyric-tools .lyric-act {
    display: inline-flex;
    align-items: center;
    gap: 4px;
  }
  .lyric-offset-value {
    min-width: 64px;
    text-align: center;
    font-variant-numeric: tabular-nums;
  }
  .lyric-offset-value.adjusted {
    color: var(--accent);
    font-weight: 600;
  }

  /* 底部控制 */
  .stage-foot {
    display: flex;
    flex-direction: column;
    gap: 12px;
    flex-shrink: 0;
    padding: 6px 8px 0;
  }
  .progress {
    display: flex;
    align-items: center;
    gap: 12px;
  }
  .time {
    min-width: 38px;
    font-size: 11px;
    color: var(--imm-text-muted);
  }
  .time:last-child {
    text-align: right;
  }
  .bar {
    flex: 1;
    height: 18px;
    display: flex;
    align-items: center;
    cursor: pointer;
    outline: none;
  }
  .bar-track {
    position: relative;
    width: 100%;
    height: 4px;
    border-radius: var(--r-full);
    background: var(--imm-track);
    transition: height var(--t-fast) var(--ease);
  }
  .bar:hover .bar-track,
  .bar.dragging .bar-track {
    height: 6px;
  }
  .bar-fill {
    position: absolute;
    inset: 0 auto 0 0;
    border-radius: var(--r-full);
    background: linear-gradient(90deg, var(--accent) 0%, var(--accent-2) 100%);
  }
  .bar-knob {
    position: absolute;
    top: 50%;
    width: 0;
    height: 0;
    border-radius: 50%;
    background: var(--accent);
    box-shadow: 0 0 0 2px var(--imm-knob-ring), 0 2px 10px var(--accent-glow);
    transform: translate(-50%, -50%);
    transition: width var(--t-fast) var(--ease), height var(--t-fast) var(--ease);
  }
  .bar:hover .bar-knob,
  .bar.dragging .bar-knob {
    width: 13px;
    height: 13px;
  }

  .controls {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 18px;
  }
  .ctl-btn {
    display: grid;
    place-items: center;
    width: 40px;
    height: 40px;
    border-radius: 50%;
    border: 1px solid var(--imm-border);
    background: var(--imm-surface-soft);
    color: var(--imm-text-sub);
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease),
      transform var(--t-fast) var(--ease);
  }
  .ctl-btn:hover:not(:disabled) {
    background: var(--imm-surface-hover);
    color: var(--imm-text);
  }
  .ctl-btn:active:not(:disabled) {
    transform: scale(0.92);
  }
  .ctl-btn:disabled {
    opacity: 0.35;
    cursor: default;
  }
  .ctl-btn.is-active {
    background: var(--danger-soft);
    border-color: var(--danger-border);
    color: var(--danger-text);
  }
  .play-btn {
    position: relative;
    display: grid;
    place-items: center;
    width: 56px;
    height: 56px;
    border: none;
    border-radius: 50%;
    background: linear-gradient(135deg, var(--accent) 0%, var(--accent-2) 100%);
    color: var(--accent-contrast);
    cursor: pointer;
    box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.25), 0 12px 30px -6px var(--accent-glow);
    transition: transform 150ms var(--ease-spring), box-shadow var(--t-base) var(--ease),
      filter var(--t-fast) var(--ease);
  }
  .play-btn:hover {
    transform: scale(1.07);
    filter: brightness(1.06);
    box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.32), 0 14px 36px -4px var(--accent-glow);
  }
  .play-btn:active {
    transform: scale(0.93);
  }
  .play-ico {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    opacity: 0;
    transform: scale(0.55) rotate(-65deg);
    transition: opacity 170ms var(--ease), transform 220ms var(--ease-spring);
    pointer-events: none;
  }
  .play-ico.on {
    opacity: 1;
    transform: scale(1) rotate(0deg);
  }

  @media (max-width: 900px) {
    .immersive {
      padding: 14px 20px 18px;
    }
    .stage-body {
      grid-template-columns: 1fr;
      gap: 20px;
      justify-items: center;
    }
    .stage-body.is-lyrics {
      grid-template-columns: 1fr;
    }
    .lyrics-side {
      display: none;
    }
    .lyric-line {
      text-align: center;
      max-width: 100%;
      transform-origin: center center;
    }
    .art-slot {
      align-self: center;
      width: min(68%, 260px);
      height: clamp(140px, 26vh, 260px);
      container-type: size;
    }
    .art-tilt {
      width: min(100%, 100cqh);
    }
    .meta {
      align-items: center;
      text-align: center;
      width: 100%;
    }
    .viz-dock {
      width: 100%;
    }
  }
  @media (max-width: 680px) {
    .immersive {
      padding: 10px 14px 14px;
    }
    .stage-head {
      grid-template-columns: auto 1fr auto;
      gap: 8px;
    }
    .head-left {
      display: none;
    }
    .modes {
      grid-column: 2;
      justify-self: center;
    }
    .modes button {
      padding: 0 12px;
      height: 26px;
      font-size: 11.5px;
    }
    .head-pill {
      padding: 0 7px;
      font-size: 10.5px;
    }
    .export-group {
      display: none;
    }
    .song-title {
      font-size: clamp(20px, 5vw, 28px);
    }
    .song-artist {
      font-size: 14px;
    }
    .controls {
      gap: 12px;
    }
    .ctl-btn {
      width: 34px;
      height: 34px;
    }
    .play-btn {
      width: 46px;
      height: 46px;
    }
  }
  @media (max-height: 620px) {
    .immersive {
      padding: 8px 18px 10px;
    }
    .art-slot {
      height: clamp(92px, 22vh, 176px);
    }
    .badges {
      display: none;
    }
    .viz-dock {
      padding: 8px 10px;
      gap: 6px;
    }
    .meta {
      gap: 8px;
    }
  }
</style>
