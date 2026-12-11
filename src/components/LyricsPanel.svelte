<script lang="ts">
  import { onMount } from 'svelte';
  import {
    X, Music2, Disc3, Play, Pause, SkipBack, SkipForward, Heart, Check,
    Shuffle, Repeat, Repeat1, ArrowRightLeft,
  } from '@lucide/svelte';
  import { convertFileSrc } from '@tauri-apps/api/core';
  import AlbumBackdrop from './AlbumBackdrop.svelte';
  import { visualStore, QUALITY_LABEL } from '../stores/visual.svelte';
  import { mediaApi } from '../services/media';

  import AudioVisualizer from './visualizer/AudioVisualizer.svelte';
  import type { SpectrumMode } from '../types/visualizer';
  import { playerApi } from '../services/player';
  import { manageApi } from '../services/manage';
  import { playerStore } from '../stores/player.svelte';
  import { formatDuration, type Lyrics, type PlayMode } from '../types/music';

  interface Props {
    onclose: () => void;
  }
  let { onclose }: Props = $props();

  const ps = $derived(playerStore.state);

  /// 艺术模式（大封面）与歌词模式（全屏歌词）
  let mode = $state<'art' | 'lyrics'>('art');

  // ---- 频谱模式（可独立切换，持久化） ----
  const VIZ_MODES: { id: SpectrumMode; label: string }[] = [
    { id: 'bars', label: '柱状' },
    { id: 'circular', label: '环形' },
    { id: 'fluid', label: '流体' },
    { id: 'bands', label: '多频段' },
  ];
  let vizMode = $state<SpectrumMode>('bars');

  onMount(() => {
    const saved = localStorage.getItem('rustmusic-spectrum-mode');
    if (saved && VIZ_MODES.some((m) => m.id === saved)) {
      vizMode = saved as SpectrumMode;
    }
  });

  function setVizMode(m: SpectrumMode) {
    vizMode = m;
    localStorage.setItem('rustmusic-spectrum-mode', m);
  }

  let lyrics = $state<Lyrics | null>(null);
  let loadedFor = $state<number | null>(null);
  /// 用户手动微调的时间轴偏移（毫秒）：正数表示歌词延后
  let offsetAdjust = $state(0);
  /// 实际参与比较的偏移 = LRC 自带 [offset:] 再减去手动调整
  const totalOffset = $derived((lyrics?.offsetMs ?? 0) - offsetAdjust);
  let cover = $state<string | null>(null);
  let coverFor = $state<number | null>(null);
  let scroller: HTMLDivElement | null = $state(null);

  const positionSec = $derived(Math.max(ps.positionMs / 1000, 0));
  const durationSec = $derived(Math.max(ps.durationMs / 1000, 0));
  /// 时间文本不超过总时长（元数据偏短时后端位置会超出，进度条却已钳在 100%）
  const displaySec = $derived(durationSec > 0 ? Math.min(positionSec, durationSec) : positionSec);
  const progressPct = $derived(durationSec > 0 ? Math.min(100, (positionSec / durationSec) * 100) : 0);

  const activeIndex = $derived.by(() => {
    if (!lyrics || lyrics.lines.length === 0) return -1;
    const t = ps.positionMs + totalOffset;
    let idx = -1;
    for (let i = 0; i < lyrics.lines.length; i++) {
      if (lyrics.lines[i].timeMs <= t) idx = i;
      else break;
    }
    return idx;
  });

  // 专辑氛围：驱动动态背景与 3D 封面（store 内部有切歌竞态保护）
  $effect(() => {
    void visualStore.load(ps.currentSongId ?? null);
  });

  /// 重新可见时递增，让歌词/封面 effect 重跑（隐藏期间不拉）
  let visibleTick = $state(0);
  $effect(() => {
    void visibleTick;
    const id = ps.currentSongId;
    if (id === loadedFor) return;
    // 隐藏时不读歌词：后台连播时每次切歌都要解析 LRC，没人看得见
    if (typeof document !== 'undefined' && document.hidden) return;
    loadedFor = id;
    if (id === null || id === undefined) {
      lyrics = null;
      return;
    }
    mediaApi
      .getLyrics(id)
      .then((l) => (lyrics = l))
      .catch(() => (lyrics = null));
  });

  $effect(() => {
    const onVis = () => {
      if (!document.hidden) visibleTick += 1;
    };
    document.addEventListener('visibilitychange', onVis);
    return () => document.removeEventListener('visibilitychange', onVis);
  });

  $effect(() => {
    void visibleTick;
    const id = ps.currentSongId;
    if (id === coverFor) return;
    if (typeof document !== 'undefined' && document.hidden) return;
    coverFor = id;
    if (id === null || id === undefined) {
      cover = null;
      return;
    }
    mediaApi
      .getCurrentCover()
      .then((p) => (cover = p ? convertFileSrc(p) : null))
      .catch(() => (cover = null));
  });

  // 3D 封面：鼠标悬停轻微倾斜（CSS Transform，默认不持续计算）
  // 性能档位不是「高清」时不挂这个效果：3D 变换会给封面单独开一个合成层。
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

  // 当前歌词自动居中
  $effect(() => {
    void activeIndex;
    if (!scroller) return;
    const el = scroller.querySelector<HTMLElement>('.lyric-line.active');
    if (el) {
      const top = el.offsetTop - scroller.clientHeight / 2 + el.clientHeight / 2;
      scroller.scrollTo({ top, behavior: 'smooth' });
    }
  });

  /// 加载当前歌曲的手动偏移（切歌归零后再读库，避免上一首的值串到下一首）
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

  let favDone = $state(false);

  // 当前歌曲完整信息：收藏与规格标签都需要（播放状态里只有 id/标题）
  let currentSong = $state<{ localPath: string | null; sourceType: string } | null>(null);
  $effect(() => {
    const id = ps.currentSongId;
    if (id === null || id === undefined) {
      currentSong = null;
      return;
    }
    playerApi
      .getCurrentSong()
      .then((s) => (currentSong = s))
      .catch(() => (currentSong = null));
  });

  // 静态波形已移除：进度条只保留细线，音乐的能量表达交给下方的实时频谱（FFT）。
  // 之前那版「静态峰值轮廓 + 电平脉动」既要有额外的一次整曲解码，
  // 又和频谱在视觉上重复，属于冗余。


  /// 音频规格：采样率与位深由后端从解码器读出（0 表示未知，不显示）。
  const specLabels = $derived.by(() => {
    const out: string[] = [];
    if (ps.sampleRate > 0) out.push(`${(ps.sampleRate / 1000).toFixed(1)} kHz`);
    if (ps.bitsPerSample > 0) out.push(`${ps.bitsPerSample}-bit`);
    return out;
  });

  /// 音频格式：从文件扩展名推断。真实解码格式需要后端额外暴露，这里不假装精确。
  const formatLabel = $derived.by(() => {
    const p = currentSong?.localPath;
    if (!p) return null;
    const ext = p.split('.').pop()?.toUpperCase() ?? '';
    return ['FLAC', 'MP3', 'WAV', 'AAC', 'M4A', 'OGG', 'OPUS'].includes(ext) ? ext : null;
  });

  async function addFavorite() {
    if (ps.currentSongId === null) return;
    const song = await playerApi.getCurrentSong().catch(() => null);
    if (!song || song.sourceType === 'remote') return;
    try {
      const res = await manageApi.favoriteSongs([song]);
      if (res.added > 0) {
        favDone = true;
        setTimeout(() => (favDone = false), 1600);
      }
    } catch (e) {
      console.error(e);
    }
  }
</script>

<div class="stage">
  <AlbumBackdrop />

  <button class="close" onclick={onclose} title="收起播放详情" aria-label="收起播放详情">
    <X size={17} />
  </button>

  <div class="card">
    <!-- 顶部：播放状态 + 模式切换 -->
    <header class="card-head">
      <span class="status">{ps.playing ? 'PLAYING' : 'PAUSED'}</span>
      <div class="modes" role="tablist" aria-label="显示模式">
        <button
          role="tab"
          aria-selected={mode === 'art'}
          class:active={mode === 'art'}
          onclick={() => (mode = 'art')}
        >ART</button>
        <button
          role="tab"
          aria-selected={mode === 'lyrics'}
          class:active={mode === 'lyrics'}
          onclick={() => (mode = 'lyrics')}
        >LYRICS</button>
      </div>
    </header>

    <!-- 主体：艺术模式 / 歌词模式 -->
    <div class="card-body" class:is-lyrics={mode === 'lyrics'}>
      {#if mode === 'art'}
        <!-- 封面槽：容器查询的参照物，尺寸由布局决定（宽 = 列宽，高 = 卡片剩余高度） -->
        <div class="art-slot">
          <div
            class="artwork"
            class:vinyl={visualStore.vinyl}
            role="img"
            aria-label={ps.currentSongTitle ? `${ps.currentSongTitle} 的专辑封面` : '专辑封面'}
            onmousemove={artTilt ? onArtMove : null}
            onmouseleave={artTilt ? onArtLeave : null}
            style={artTilt
              ? `transform: perspective(900px) rotateX(${tiltX}deg) rotateY(${tiltY}deg)`
              : ''}
          >
            {#if cover}
              <img src={cover} alt="专辑封面" />
            {:else}
              <Music2 size={56} strokeWidth={1.2} />
            {/if}
          </div>
        </div>
        <div class="meta">
          <h1 class="song-title">{ps.currentSongTitle || '暂无播放'}</h1>
          <p class="song-artist">{ps.currentSongArtist || '—'}</p>
          <div class="badges">
            <span class="chip">{modeTitle}</span>
            {#if ps.queueLen > 0}<span class="chip">队列 {ps.queueLen} 首</span>{/if}
          </div>
        </div>
      {:else}
        <div class="lyrics" bind:this={scroller}>
          {#if !lyrics || lyrics.lines.length === 0}
            <div class="lyrics-empty">
              <Disc3 size={30} strokeWidth={1.3} />
              <p class="empty-title">暂无歌词</p>
              <p class="empty-desc">本地歌曲会读取同名 .lrc；酷狗歌曲在播放时在线获取并缓存。</p>
            </div>
          {:else}
            <div class="lyric-tools">
              <button type="button" onclick={() => nudgeOffset(-500)} title="歌词提前 0.5 秒">−0.5s</button>
              <span class="lyric-offset-value" class:adjusted={offsetAdjust !== 0}>
                {offsetAdjust === 0
                  ? '同步'
                  : offsetAdjust > 0
                    ? `延后 ${(offsetAdjust / 1000).toFixed(1)}s`
                    : `提前 ${(-offsetAdjust / 1000).toFixed(1)}s`}
              </span>
              <button type="button" onclick={() => nudgeOffset(500)} title="歌词延后 0.5 秒">+0.5s</button>
              {#if offsetAdjust !== 0}
                <button type="button" class="lyric-reset" onclick={resetOffset} title="恢复与 LRC 一致的原始时间轴">归零</button>
              {/if}
            </div>
            <div class="lyric-lines">
              {#each lyrics.lines as line, i (i)}
                <button
                  type="button"
                  class="lyric-line"
                  class:active={i === activeIndex}
                  class:past={i < activeIndex}
                  aria-current={i === activeIndex ? 'true' : undefined}
                  onclick={() => seekTo(i)}
                >
                  {line.text || '♪'}
                </button>
              {/each}
            </div>
          {/if}
        </div>
      {/if}
    </div>

    <!-- 底部：频谱 + 控制 + 进度 -->
    <footer class="card-foot">
      {#if mode === 'art'}
        <div class="viz-head">
          <span class="viz-title">实时频谱</span>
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
            title="性能模式：{QUALITY_LABEL[visualStore.quality]}（点击切换 高清 / 均衡 / 省电）"
            aria-label="性能模式：{QUALITY_LABEL[visualStore.quality]}，点击切换"
            onclick={() => visualStore.cycleQuality()}
          >{QUALITY_LABEL[visualStore.quality]}</button>
        </div>
        <AudioVisualizer mode={vizMode} height={54} />
      {/if}
      <div class="controls">
        <button class="icon-btn" onclick={cycleMode} title={modeTitle} aria-label={modeTitle}>
          <ModeIcon size={17} />
        </button>
        <button class="icon-btn" onclick={prev} title="上一首" aria-label="上一首">
          <SkipBack size={18} fill="currentColor" />
        </button>
        <button class="play-btn" onclick={togglePlay} title={ps.playing ? '暂停' : '播放'} aria-label={ps.playing ? '暂停' : '播放'}>
          <span class="play-ico" class:on={!ps.playing}><Play size={20} fill="currentColor" /></span>
          <span class="play-ico" class:on={ps.playing}><Pause size={20} fill="currentColor" /></span>
        </button>
        <button class="icon-btn" onclick={next} title="下一首" aria-label="下一首">
          <SkipForward size={18} fill="currentColor" />
        </button>
        <button class="icon-btn fav" class:is-active={favDone} onclick={addFavorite} disabled={ps.currentSongId === null} title={favDone ? '已加入收藏' : '添加到收藏'} aria-label="添加到收藏">
          {#if favDone}<Check size={17} />{:else}<Heart size={17} />{/if}
        </button>
      </div>

      <div class="progress">
        <span class="time t-num">{formatDuration(displaySec)}</span>
        <div
          class="bar"
          role="progressbar"
          aria-label="播放进度"
          aria-valuemin="0"
          aria-valuemax={Math.round(durationSec)}
          aria-valuenow={Math.round(positionSec)}
        >
          <div class="bar-fill" style="width:{progressPct}%"></div>
        </div>
        <span class="time t-num">{formatDuration(durationSec)}</span>
      </div>

      <!-- 规格标签（对齐参考图底部右侧那一排小标签） -->
      <div class="specs">
        <span class="spec"><Heart size={11} /> {favDone ? '已收藏' : '收藏'}</span>
        {#if formatLabel}<span class="spec">{formatLabel}</span>{/if}
        {#each specLabels as s (s)}<span class="spec">{s}</span>{/each}
        <span class="spec">队列 {ps.queueLen}</span>
        <span class="spec">{modeTitle}</span>
      </div>
    </footer>
  </div>
</div>

<style>
  /* 整页：动态氛围背景 + 居中卡片（对齐参考图的双层结构） */
  .stage {
    position: relative;
    height: 100%;
    display: grid;
    place-items: center;
    padding: 24px;
    overflow: hidden;
  }

  .close {
    position: absolute;
    top: 18px;
    right: 20px;
    z-index: 3;
    display: grid;
    place-items: center;
    width: 34px;
    height: 34px;
    border: 1px solid rgba(255, 255, 255, 0.1);
    border-radius: 50%;
    background: rgba(20, 22, 28, 0.6);
    color: var(--text-muted);
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease);
  }
  .close:hover {
    background: rgba(40, 44, 54, 0.9);
    color: var(--text);
  }

  .card {
    position: relative;
    z-index: 1;
    display: flex;
    flex-direction: column;
    width: min(1040px, 100%);
    height: min(680px, 100%);
    border: 1px solid rgba(255, 255, 255, 0.09);
    border-radius: 22px;
    /*
     * 这里**刻意不用 backdrop-filter**：卡片内部有每帧重绘的波形 canvas，
     * 而 backdrop-filter 会让浏览器在内部内容变化时重新采集并模糊背后画面，
     * 结果是整个播放页持续闪烁（实测反馈）。改用较实的半透明底 + 边框，
     * 视觉上几乎无差别，但没有每帧重新合成的成本。
     */
    background: rgba(15, 17, 22, 0.94);
    /* 阴影只影响观感不影响布局：100px 模糊半径要栅格化一整圈大区域，收到 56px */
    box-shadow: 0 24px 56px rgba(0, 0, 0, 0.55);
    overflow: hidden;
  }

  .card-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 16px 22px 0;
  }
  .status {
    font-size: 10.5px;
    font-weight: 600;
    letter-spacing: 0.14em;
    color: var(--text-faint);
  }
  .modes {
    display: flex;
    gap: 4px;
    padding: 3px;
    border-radius: var(--r-full);
    background: rgba(255, 255, 255, 0.05);
  }
  .modes button {
    padding: 5px 14px;
    border: none;
    border-radius: var(--r-full);
    background: transparent;
    color: var(--text-faint);
    font-size: 10.5px;
    font-weight: 600;
    letter-spacing: 0.1em;
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease);
  }
  .modes button.active {
    background: rgba(255, 255, 255, 0.12);
    color: var(--text);
  }

  .card-body {
    flex: 1;
    min-height: 0;
    display: grid;
    grid-template-columns: minmax(0, 0.85fr) minmax(0, 1fr);
    align-items: center;
    gap: 44px;
    padding: 28px 44px;
  }
  .card-body.is-lyrics {
    grid-template-columns: 1fr;
    padding: 12px 0 0;
    position: relative;
  }
  /* 上下淡出：用覆盖层替代 mask-image，避免整块歌词区失去图块化能力 */
  .card-body.is-lyrics::before,
  .card-body.is-lyrics::after {
    content: '';
    position: absolute;
    left: 0;
    right: 0;
    height: 46px;
    z-index: 1;
    pointer-events: none;
  }
  .card-body.is-lyrics::before {
    top: 12px;
    background: linear-gradient(to bottom, rgba(15, 17, 22, 0.96), rgba(15, 17, 22, 0));
  }
  .card-body.is-lyrics::after {
    bottom: 0;
    background: linear-gradient(to top, rgba(15, 17, 22, 0.96), rgba(15, 17, 22, 0));
  }

  /*
   * 封面槽：容器查询的参照物。
   * 它自己不猜尺寸，宽高都由布局给定（宽 = 列宽，高 = 卡片扣掉头尾后的剩余高度），
   * 所以里面的封面可以用 cqh 知道「这一列到底还剩多少空间」。
   */
  .art-slot {
    align-self: stretch;
    justify-self: stretch;
    min-width: 0;
    min-height: 0;
    display: grid;
    place-items: center;
    container-type: size;
  }

  .artwork {
    /*
     * 封面必须始终是正方形，否则画面一定被裁。
     * 三条约束同时成立才是安全写法：
     *   - 100cqh：载体高度（解决「窗口不高时封面撑破卡片被裁」）；
     *   - 100%：列宽（解决「窗口很窄时正方形横向溢出」）；
     *   - 380px：视觉上限。
     * min() 取三者最小，再由 aspect-ratio 反推另一边，比例永远成立。
     * 千万不要再写成 height + max-height：浏览器会让 max-height 直接覆盖
     * aspect-ratio，得到宽 380、高 230 的横长方形——这正是前两次「封面被裁」的根因。
     */
    width: min(100%, 380px, 100cqh);
    aspect-ratio: 1;
    /* 极端矮窗口下允许被压到很小：宁可小，也不要撑破卡片后被 overflow: hidden 裁掉 */
    min-width: 0;
    min-height: 0;
    display: grid;
    place-items: center;
    border-radius: 16px;
    overflow: hidden;
    background: rgba(255, 255, 255, 0.04);
    color: var(--text-faint);
    box-shadow: 0 18px 40px rgba(0, 0, 0, 0.6);
    transition: transform 220ms var(--ease), box-shadow 220ms var(--ease);
  }
  .artwork img {
    width: 100%;
    height: 100%;
    /*
     * contain 而不是 cover：正方形源图在正方形框里两者完全等价，
     * 但万一源图不是正方形，contain 只会留白，绝不会把画面裁掉。
     */
    object-fit: contain;
    display: block;
  }
  .artwork.vinyl {
    border-radius: 50%;
    animation: vinyl-spin 20s linear infinite;
  }
  @keyframes vinyl-spin {
    to { transform: rotate(360deg); }
  }
  @media (prefers-reduced-motion: reduce) {
    .artwork.vinyl { animation: none; }
  }

  .meta {
    min-width: 0;
  }
  .song-title {
    margin: 0;
    font-size: 40px;
    font-weight: 700;
    letter-spacing: -0.025em;
    line-height: 1.1;
    color: #fff;
    overflow-wrap: anywhere;
  }
  .song-artist {
    margin: 14px 0 0;
    font-size: 16px;
    color: rgba(255, 255, 255, 0.66);
  }
  .badges {
    display: flex;
    gap: 8px;
    margin-top: 20px;
    flex-wrap: wrap;
  }
  .chip {
    padding: 5px 12px;
    border: 1px solid rgba(255, 255, 255, 0.1);
    border-radius: var(--r-full);
    font-size: 11px;
    color: rgba(255, 255, 255, 0.6);
  }

  .lyrics {
    height: 100%;
    overflow-y: auto;
    padding: 8px 40px 24px;
    /*
     * 这里原来用 mask-image 做上下淡出，实测是个性能陷阱：
     * 遮罩会让整块歌词区变成一个不可分块栅格化的图层，
     * 任何一次重绘都要重画整张卡片（1200x760 @DPR1.25 ≈ 4.4 MB/帧）。
     * 改成在容器上加两条渐变覆盖层（见 .card-body.is-lyrics::before/::after），
     * 视觉一致，但内容可以正常按图块栅格化。
     */
  }
  .lyric-lines {
    display: flex;
    flex-direction: column;
    gap: 16px;
    padding: 40% 0;
  }
  .lyric-line {
    display: block;
    width: 100%;
    border: none;
    background: transparent;
    font: inherit;
    text-align: center;
    font-size: 17px;
    line-height: 1.55;
    color: rgba(255, 255, 255, 0.75);
    cursor: pointer;
    border-radius: var(--r-sm);
    padding: 2px 8px;
    opacity: 0.42;
    /*
     * 这里刻意不写 transition：
     * - 原来有 font-size 的过渡（17px → 当前行 24px），字号动画每帧都要重排重绘，
     *   叠加当时歌词区的 mask-image，会把整张卡片逐帧重栅格化，
     *   实测切到歌词后 GPU 进程内存从 114 MB 一路涨到 829 MB 才停住。
     * - 歌词本来就是「跳到当前行」，瞬时切换反而更跟手。
     * 只保留 opacity 的静态取值（下面 .past / .active）。
     */
  }
  .lyric-line:hover {
    color: #fff;
    opacity: 0.8;
  }
  .lyric-line.past {
    opacity: 0.26;
  }
  .lyric-line.active {
    color: #fff;
    /* 一次性重排，不做过渡动画 */
    font-size: 24px;
    font-weight: 650;
    opacity: 1;
    filter: none;
  }

  .lyrics-empty {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 10px;
    height: 100%;
    color: rgba(255, 255, 255, 0.5);
    text-align: center;
  }
  .empty-title {
    margin: 0;
    font-size: 15px;
    font-weight: 600;
    color: rgba(255, 255, 255, 0.8);
  }
  .empty-desc {
    margin: 0;
    max-width: 320px;
    font-size: 12px;
    line-height: 1.7;
  }

  /* 歌词时间轴微调：吸顶显示，不随歌词滚动。
     刻意不加 backdrop-filter：整块歌词区已经踩过"滤镜导致逐帧重栅格化"的坑。 */
  .lyric-tools {
    position: sticky;
    top: 0;
    z-index: 2;
    display: flex;
    align-items: center;
    gap: 6px;
    width: fit-content;
    margin: 0 auto 10px;
    padding: 4px 8px;
    border-radius: var(--r-full);
    background: rgba(0, 0, 0, 0.45);
    font-size: 10.5px;
    color: rgba(255, 255, 255, 0.55);
  }
  .lyric-tools button {
    padding: 2px 8px;
    border: 1px solid rgba(255, 255, 255, 0.12);
    border-radius: var(--r-full);
    background: transparent;
    color: rgba(255, 255, 255, 0.72);
    font-size: 10.5px;
    cursor: pointer;
  }
  .lyric-tools button:hover {
    border-color: rgba(255, 255, 255, 0.3);
    color: #fff;
  }
  .lyric-tools .lyric-reset {
    border-color: rgba(255, 255, 255, 0.22);
  }
  .lyric-offset-value {
    min-width: 58px;
    text-align: center;
    font-variant-numeric: tabular-nums;
  }
  .lyric-offset-value.adjusted {
    color: #fff;
  }

  .card-foot {
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding: 0 44px 20px;
  }
  .viz-head {
    display: flex;
    align-items: center;
    gap: 10px;
  }
  .viz-title {
    font-size: 10px;
    font-weight: 600;
    letter-spacing: 0.12em;
    text-transform: uppercase;
    color: rgba(255, 255, 255, 0.42);
  }
  .viz-modes {
    margin-left: auto;
    display: flex;
    gap: 2px;
    padding: 2px;
    border-radius: var(--r-full);
    background: rgba(255, 255, 255, 0.05);
  }
  .viz-modes button {
    padding: 3px 10px;
    border: none;
    border-radius: var(--r-full);
    background: transparent;
    color: rgba(255, 255, 255, 0.5);
    font-size: 10.5px;
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease);
  }
  .viz-modes button.active {
    background: rgba(255, 255, 255, 0.14);
    color: #fff;
  }
  /* 性能模式：和频谱模式同一行，独立成一个胶囊，避免和模式切换混淆 */
  .quality {
    padding: 3px 10px;
    border: 1px solid rgba(255, 255, 255, 0.1);
    border-radius: var(--r-full);
    background: transparent;
    color: rgba(255, 255, 255, 0.5);
    font-size: 10.5px;
    cursor: pointer;
    transition: border-color var(--t-fast) var(--ease), color var(--t-fast) var(--ease);
  }
  .quality:hover {
    border-color: rgba(255, 255, 255, 0.24);
    color: #fff;
  }
  .controls {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 16px;
  }
  .controls :global(.icon-btn) {
    width: 38px;
    height: 38px;
    border-radius: 50%;
    border: 1px solid rgba(255, 255, 255, 0.1);
    color: rgba(255, 255, 255, 0.7);
  }
  .controls :global(.icon-btn:hover) {
    background: rgba(255, 255, 255, 0.09);
    color: #fff;
  }
  .controls :global(.icon-btn.is-active) {
    color: var(--accent);
    border-color: var(--accent);
  }
  .play-btn {
    position: relative;
    display: grid;
    place-items: center;
    width: 54px;
    height: 54px;
    border: none;
    border-radius: 50%;
    background: #fff;
    color: #14161c;
    cursor: pointer;
    transition: transform 140ms cubic-bezier(0.2, 0.8, 0.2, 1), box-shadow var(--t-base) var(--ease);
  }
  .play-btn:hover {
    transform: scale(1.07);
    box-shadow: 0 8px 24px rgba(0, 0, 0, 0.45);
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
    transform: scale(0.55) rotate(-70deg);
    transition: opacity 170ms var(--ease), transform 220ms cubic-bezier(0.2, 0.8, 0.2, 1);
    pointer-events: none;
  }
  .play-ico.on {
    opacity: 1;
    transform: scale(1) rotate(0deg);
  }

  .progress {
    display: flex;
    align-items: center;
    gap: 12px;
  }
  .time {
    min-width: 38px;
    font-size: 11px;
    color: rgba(255, 255, 255, 0.5);
  }
  .time:last-child {
    text-align: right;
  }
  .bar {
    flex: 1;
    min-width: 0;
    height: 3px;
    border-radius: var(--r-full);
    background: rgba(255, 255, 255, 0.14);
    overflow: hidden;
  }
  .bar-fill {
    height: 100%;
    border-radius: var(--r-full);
    background: #fff;
    transition: width 250ms linear;
  }

  .specs {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 4px;
  }
  .spec {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 3px 9px;
    border: 1px solid rgba(255, 255, 255, 0.09);
    border-radius: var(--r-full);
    font-size: 10px;
    font-weight: 600;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: rgba(255, 255, 255, 0.45);
  }

  /*
   * 矮窗口（常见笔记本 1366x768 去掉标题栏与播放条后就落在这个区间）：
   * 底部一行规格标签和上面的控件信息完全重复，优先把高度让给封面，
   * 否则封面会被压到一百多像素，观感比裁切还糟。
   */
  @media (max-height: 820px) {
    .card-foot {
      gap: 8px;
      padding-bottom: 12px;
    }
    .specs {
      display: none;
    }
  }

  /* 窄窗口：改为上下堆叠，保证封面与信息都不被压扁 */
  @media (max-width: 860px) {
    .card-body {
      grid-template-columns: 1fr;
      gap: 20px;
      padding: 20px 24px;
      justify-items: center;
    }
    /*
     * 上下堆叠时行高是 auto，「剩余高度」无从谈起，改成显式的视口高度：
     * 载体自己先定一个宽高，封面再取二者的较小值，仍是正方形。
     */
    .art-slot {
      align-self: center;
      width: min(70%, 260px);
      height: clamp(140px, 26vh, 260px);
      container-type: size;
    }
    .artwork {
      width: min(100%, 100cqh);
    }
    .meta {
      text-align: center;
    }
    .song-title {
      font-size: 28px;
    }
    .card-foot {
      padding: 0 24px 16px;
    }
  }
</style>
