<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import { invoke } from '@tauri-apps/api/core';
  import { listen } from '@tauri-apps/api/event';
  import type { SpectrumFrame, SpectrumMode } from '../../types/visualizer';
  import { visualStore, QUALITY_FRAME_MS } from '../../stores/visual.svelte';
  import { themeStore } from '../../stores/theme.svelte';

  interface Props {
    mode?: SpectrumMode;
    enabled?: boolean;
    /** 高度（CSS 像素）；环形模式会自动用容器高度的最小值 */
    height?: number;
  }
  let { mode = 'bars', enabled = true, height = 56 }: Props = $props();

  const BANDS = 48;

  type Rgb = [number, number, number];
  const FALLBACK_C1: Rgb = [139, 136, 245];
  const FALLBACK_C2: Rgb = [96, 160, 255];

  function parseCssColor(raw: string, fallback: Rgb): Rgb {
    const s = raw.trim();
    if (s.startsWith('#')) {
      const hex = s.slice(1);
      if (hex.length === 3) {
        return [
          parseInt(hex[0] + hex[0], 16),
          parseInt(hex[1] + hex[1], 16),
          parseInt(hex[2] + hex[2], 16),
        ];
      }
      if (hex.length >= 6) {
        const r = parseInt(hex.slice(0, 2), 16);
        const g = parseInt(hex.slice(2, 4), 16);
        const b = parseInt(hex.slice(4, 6), 16);
        if (!Number.isNaN(r) && !Number.isNaN(g) && !Number.isNaN(b)) return [r, g, b];
      }
    }
    const m = s.match(/rgba?\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)/i);
    if (m) return [Number(m[1]), Number(m[2]), Number(m[3])];
    return fallback;
  }

  function buildPalette(c1: Rgb, c2: Rgb) {
    const prefixes: string[] = Array.from({ length: BANDS }, (_, i) => {
      const t = i / (BANDS - 1);
      const r = Math.round(c1[0] + (c2[0] - c1[0]) * t);
      const g = Math.round(c1[1] + (c2[1] - c1[1]) * t);
      const b = Math.round(c1[2] + (c2[2] - c1[2]) * t);
      return `rgba(${r},${g},${b},`;
    });
    const mid: Rgb = [
      Math.round((c1[0] + c2[0]) / 2),
      Math.round((c1[1] + c2[1]) / 2),
      Math.round((c1[2] + c2[2]) / 2),
    ];
    return {
      c1,
      c2,
      prefixes,
      groups: [
        { from: 0, to: 12, color: `rgba(${c1[0]},${c1[1]},${c1[2]},` },
        { from: 12, to: 36, color: `rgba(${mid[0]},${mid[1]},${mid[2]},` },
        { from: 36, to: 48, color: `rgba(${c2[0]},${c2[1]},${c2[2]},` },
      ] as const,
    };
  }

  // 随主题与皮肤更新的 48 频段色表，仅在切换主题/尺寸时重建，绘制循环零分配
  let palette = buildPalette(FALLBACK_C1, FALLBACK_C2);

  function readThemeColors(): [Rgb, Rgb] {
    if (typeof document === 'undefined') return [FALLBACK_C1, FALLBACK_C2];
    const styles = getComputedStyle(document.documentElement);
    const c1 = parseCssColor(styles.getPropertyValue('--accent'), FALLBACK_C1);
    const c2 = parseCssColor(styles.getPropertyValue('--accent-2'), FALLBACK_C2);
    return [c1, c2];
  }

  function rebuildGradients() {
    if (!ctx || !cachedW || !cachedH) return;
    const w = cachedW;
    const h = cachedH;
    barGradients = palette.prefixes.map((prefix) => {
      const g = ctx!.createLinearGradient(0, 0, 0, h);
      g.addColorStop(0, prefix + '0.95)');
      g.addColorStop(1, prefix + '0.32)');
      return g;
    });
    const [r1, g1, b1] = palette.c1;
    const [r2, g2, b2] = palette.c2;
    fluidStrokeGrad = ctx.createLinearGradient(0, 0, w, 0);
    fluidStrokeGrad.addColorStop(0, `rgba(${r1},${g1},${b1},0.95)`);
    fluidStrokeGrad.addColorStop(1, `rgba(${r2},${g2},${b2},0.95)`);

    fluidFillGrad = ctx.createLinearGradient(0, 0, 0, h);
    fluidFillGrad.addColorStop(0, `rgba(${r1},${g1},${b1},0.28)`);
    fluidFillGrad.addColorStop(1, `rgba(${r1},${g1},${b1},0.02)`);
  }

  function refreshThemePalette() {
    const [c1, c2] = readThemeColors();
    palette = buildPalette(c1, c2);
    rebuildGradients();
    if (latest) draw();
  }

  let canvas: HTMLCanvasElement | null = $state(null);
  let ctx: CanvasRenderingContext2D | null = null;

  // 缓存画布逻辑尺寸与渐变，避免每帧读 clientWidth/clientHeight 触发布局检查，
  // 也避免每帧分配 48 个 CanvasGradient 对象（60fps 下原本高达 2880 次/秒）。
  let cachedW = 0;
  let cachedH = 0;
  let cachedDpr = 1;
  let barGradients: CanvasGradient[] = [];
  let fluidStrokeGrad: CanvasGradient | null = null;
  let fluidFillGrad: CanvasGradient | null = null;

  // 关键：频谱数据**不进 $state**。
  let latest: SpectrumFrame | null = null;
  const displayed = new Float32Array(BANDS);
  let raf = 0;
  let running = false;
  let visible = true;
  /** 最近一次收到后端频谱帧的时刻（与 rAF 同一时间轴） */
  let lastFrameAt = 0;
  /** 最近一次真正绘制的时刻，用于按性能档位限帧 */
  let lastDrawAt = 0;

  /** 多久没有新帧就认为播放已停：开始收尾并停掉循环 */
  const IDLE_MS = 900;

  function syncCanvasSize() {
    const c = canvas;
    if (!c) return;
    if (!ctx) ctx = c.getContext('2d');
    if (!ctx) return;

    // 限制画布 DPR 上限为 1.5：高分屏下把 2D Canvas 显存开销减半，条状频谱肉眼无差异
    const dpr = Math.min(window.devicePixelRatio || 1, 1.5);
    const w = c.clientWidth;
    const h = c.clientHeight;
    if (!w || !h) return;
    if (w === cachedW && h === cachedH && dpr === cachedDpr && barGradients.length === BANDS) {
      return;
    }

    cachedW = w;
    cachedH = h;
    cachedDpr = dpr;
    c.width = Math.round(w * dpr);
    c.height = Math.round(h * dpr);

    // 尺寸变更时才重建渐变对象，绘制阶段零分配
    rebuildGradients();
  }

  // 切换明暗模式或视觉皮肤时即时同步频谱配色
  $effect(() => {
    void themeStore.resolved;
    void themeStore.style;
    refreshThemePalette();
  });

  function onFrame(e: { payload: SpectrumFrame }) {
    latest = e.payload;
    lastFrameAt = performance.now();
    start();
  }

  let rafTimer: ReturnType<typeof setTimeout> | null = null;
  let winVisible =
    typeof document !== 'undefined'
      ? !document.documentElement.classList.contains('win-hidden')
      : true;

  function isActiveVisible() {
    return visible && winVisible;
  }

  function start() {
    if (running || !enabled || !isActiveVisible()) return;
    running = true;
    raf = requestAnimationFrame(tick);
  }

  function stop() {
    running = false;
    if (rafTimer) {
      clearTimeout(rafTimer);
      rafTimer = null;
    }
    if (raf) cancelAnimationFrame(raf);
    raf = 0;
  }

  function scheduleNext(delayMs: number) {
    if (delayMs > 4) {
      rafTimer = setTimeout(() => {
        rafTimer = null;
        if (!running) return;
        raf = requestAnimationFrame(tick);
      }, delayMs);
    } else {
      raf = requestAnimationFrame(tick);
    }
  }

  function flat() {
    for (let i = 0; i < BANDS; i++) if (displayed[i] > 0.004) return false;
    return true;
  }

  function clearCanvas() {
    if (!ctx || !cachedW || !cachedH) return;
    ctx.setTransform(cachedDpr, 0, 0, cachedDpr, 0, 0);
    ctx.clearRect(0, 0, cachedW, cachedH);
  }

  function tick(ts: number) {
    raf = 0;
    if (!enabled || !isActiveVisible() || !canvas) {
      running = false;
      return;
    }

    const minGap = QUALITY_FRAME_MS[visualStore.quality];

    if (lastFrameAt === 0 || ts - lastFrameAt > IDLE_MS) {
      for (let i = 0; i < BANDS; i++) displayed[i] *= 0.82;
      draw();
      if (lastFrameAt === 0 || flat()) {
        clearCanvas();
        running = false;
        return;
      }
      scheduleNext(minGap || 16);
      return;
    }

    if (minGap > 0 && lastDrawAt > 0 && ts - lastDrawAt < minGap) {
      scheduleNext(Math.max(0, minGap - (ts - lastDrawAt)));
      return;
    }
    lastDrawAt = ts;

    for (let i = 0; i < BANDS; i++) {
      const target = latest ? (latest.bandLevels[i] ?? 0) : 0;
      displayed[i] += (target - displayed[i]) * 0.35;
    }
    draw();
    scheduleNext(minGap);
  }

  function draw() {
    if (!canvas) return;
    if (!cachedW || !cachedH || !ctx) syncCanvasSize();
    if (!ctx || !cachedW || !cachedH) return;

    const w = cachedW;
    const h = cachedH;
    ctx.setTransform(cachedDpr, 0, 0, cachedDpr, 0, 0);
    ctx.clearRect(0, 0, w, h);

    if (!latest) return;

    const pulse = latest.beatPulse ?? 0;

    if (mode === 'bars') {
      const gap = 3;
      const bw = Math.max(2, (w - gap * (BANDS - 1)) / BANDS);
      const radius = Math.min(bw / 2, 3);
      for (let i = 0; i < BANDS; i++) {
        const v = Math.min(1, Math.max(0, displayed[i]));
        const bh = Math.max(3, v * h);
        const x = i * (bw + gap);
        const y = h - bh;
        ctx.fillStyle = barGradients[i];
        ctx.beginPath();
        ctx.roundRect(x, y, bw, bh, [radius, radius, 1, 1]);
        ctx.fill();
      }
    } else if (mode === 'bands') {
      const gap = 3;
      const bw = Math.max(2, (w - gap * (BANDS - 1)) / BANDS);
      const radius = Math.min(bw / 2, 3);
      for (const g of palette.groups) {
        for (let i = g.from; i < g.to; i++) {
          const v = Math.min(1, Math.max(0, displayed[i]));
          const bh = Math.max(3, v * h);
          const x = i * (bw + gap);
          const y = h - bh;
          ctx.fillStyle = g.color + (0.35 + v * 0.62).toFixed(2) + ')';
          ctx.beginPath();
          ctx.roundRect(x, y, bw, bh, [radius, radius, 1, 1]);
          ctx.fill();
        }
      }
    } else if (mode === 'fluid') {
      ctx.beginPath();
      const step = w / (BANDS - 1);
      const yAt = (i: number) => h - Math.max(2, Math.min(1, Math.max(0, displayed[i])) * h);
      ctx.moveTo(0, yAt(0));
      for (let i = 1; i < BANDS; i++) {
        const cx = (i - 0.5) * step;
        ctx.quadraticCurveTo(cx, yAt(i - 1), i * step, yAt(i));
      }
      if (fluidStrokeGrad) ctx.strokeStyle = fluidStrokeGrad;
      ctx.lineWidth = 2;
      ctx.stroke();
      ctx.lineTo(w, h);
      ctx.lineTo(0, h);
      ctx.closePath();
      if (fluidFillGrad) ctx.fillStyle = fluidFillGrad;
      ctx.fill();
    } else {
      const cx = w / 2;
      const cy = h / 2;
      const r0 = Math.min(w, h) * 0.30;
      const rMax = Math.min(w, h) * 0.48 * (1 + pulse * 0.06);
      ctx.lineWidth = Math.max(1.5, (Math.PI * 2 * r0) / BANDS / 2);
      for (let i = 0; i < BANDS; i++) {
        const v = Math.min(1, Math.max(0, displayed[i]));
        const a = (i / BANDS) * Math.PI * 2 - Math.PI / 2;
        const r1 = r0 + v * (rMax - r0);
        ctx.beginPath();
        ctx.strokeStyle = palette.prefixes[i] + (0.35 + v * 0.6).toFixed(2) + ')';
        ctx.moveTo(cx + Math.cos(a) * r0, cy + Math.sin(a) * r0);
        ctx.lineTo(cx + Math.cos(a) * r1, cy + Math.sin(a) * r1);
        ctx.stroke();
      }
    }
  }

  onMount(() => {
    let disposed = false;
    const [c1, c2] = readThemeColors();
    palette = buildPalette(c1, c2);
    syncCanvasSize();

    let ro: ResizeObserver | null = null;
    if (canvas && typeof ResizeObserver !== 'undefined') {
      ro = new ResizeObserver(() => syncCanvasSize());
      ro.observe(canvas);
    }

    const onVis = () => {
      visible = document.visibilityState === 'visible';
      if (isActiveVisible()) start();
      else stop();
    };
    document.addEventListener('visibilitychange', onVis);

    let unWinVis: (() => void) | null = null;
    listen<boolean>('window-visibility', (e) => {
      winVisible = e.payload;
      if (isActiveVisible()) start();
      else stop();
    })
      .then((f) => {
        if (disposed) f();
        else unWinVis = f;
      })
      .catch(() => {});

    let un: (() => void) | null = null;
    listen<SpectrumFrame>('spectrum-frame', onFrame)
      .then((f) => {
        if (disposed) f();
        else un = f;
      })
      .catch(() => {});

    // 组件挂载即开启分析；卸载时关闭，避免后台空转
    invoke('set_spectrum_enabled', { enabled: true }).catch(() => {});
    start();

    return () => {
      disposed = true;
      ro?.disconnect();
      document.removeEventListener('visibilitychange', onVis);
      unWinVis?.();
      un?.();
    };
  });

  onDestroy(() => {
    stop();
    // 卸载时主动归零画布尺寸并释放渐变对象，立即归还 WebView2 GPU 纹理显存
    if (canvas) {
      canvas.width = 0;
      canvas.height = 0;
    }
    ctx = null;
    latest = null;
    barGradients = [];
    fluidStrokeGrad = null;
    fluidFillGrad = null;
    cachedW = 0;
    cachedH = 0;
    invoke('set_spectrum_enabled', { enabled: false }).catch(() => {});
  });
</script>

<canvas bind:this={canvas} class="viz" style="height:{height}px" aria-hidden="true"></canvas>

<style>
  .viz {
    width: 100%;
    display: block;
    pointer-events: none;
  }
</style>
