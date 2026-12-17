<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import { invoke } from '@tauri-apps/api/core';
  import { listen } from '@tauri-apps/api/event';
  import type { SpectrumFrame, SpectrumMode } from '../../types/visualizer';
  import { visualStore, QUALITY_FRAME_MS } from '../../stores/visual.svelte';

  interface Props {
    mode?: SpectrumMode;
    enabled?: boolean;
    /** 高度（CSS 像素）；环形模式会自动用容器高度的最小值 */
    height?: number;
  }
  let { mode = 'bars', enabled = true, height = 56 }: Props = $props();

  const BANDS = 48;
  // 预计算 48 频段色表，避免 60fps 绘制循环中每帧重复做字符串拼接
  const PALETTE_RGB: [number, number, number][] = Array.from({ length: BANDS }, (_, i) => {
    const t = i / (BANDS - 1);
    return [
      Math.round(139 + (96 - 139) * t),
      Math.round(136 + (120 - 136) * t),
      Math.round(245 + (255 - 245) * t),
    ];
  });
  const PALETTE_PREFIX = PALETTE_RGB.map(([r, g, b]) => `rgba(${r},${g},${b},`);
  const BAND_GROUPS = [
    { from: 0, to: 12, color: 'rgba(139,136,245,' },
    { from: 12, to: 36, color: 'rgba(120,132,250,' },
    { from: 36, to: 48, color: 'rgba(96,160,255,' },
  ] as const;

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
    barGradients = PALETTE_PREFIX.map((prefix) => {
      const g = ctx!.createLinearGradient(0, 0, 0, h);
      g.addColorStop(0, prefix + '0.95)');
      g.addColorStop(1, prefix + '0.32)');
      return g;
    });
    fluidStrokeGrad = ctx.createLinearGradient(0, 0, w, 0);
    fluidStrokeGrad.addColorStop(0, 'rgba(139,136,245,0.95)');
    fluidStrokeGrad.addColorStop(1, 'rgba(96,160,255,0.95)');

    fluidFillGrad = ctx.createLinearGradient(0, 0, 0, h);
    fluidFillGrad.addColorStop(0, 'rgba(139,136,245,0.28)');
    fluidFillGrad.addColorStop(1, 'rgba(139,136,245,0.02)');
  }

  function onFrame(e: { payload: SpectrumFrame }) {
    latest = e.payload;
    lastFrameAt = performance.now();
    start();
  }

  function start() {
    if (running) return;
    running = true;
    raf = requestAnimationFrame(tick);
  }

  function stop() {
    running = false;
    if (raf) cancelAnimationFrame(raf);
    raf = 0;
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
    if (!enabled || !visible || !canvas) {
      running = false;
      return;
    }

    if (lastFrameAt === 0 || ts - lastFrameAt > IDLE_MS) {
      for (let i = 0; i < BANDS; i++) displayed[i] *= 0.82;
      draw();
      if (lastFrameAt === 0 || flat()) {
        clearCanvas();
        running = false;
        return;
      }
      raf = requestAnimationFrame(tick);
      return;
    }

    // 按视觉档位限帧：高清不限、均衡 30fps、省电 20fps
    const minGap = QUALITY_FRAME_MS[visualStore.quality];
    if (minGap > 0 && lastDrawAt > 0 && ts - lastDrawAt < minGap) {
      raf = requestAnimationFrame(tick);
      return;
    }
    lastDrawAt = ts;

    for (let i = 0; i < BANDS; i++) {
      const target = latest ? (latest.bandLevels[i] ?? 0) : 0;
      displayed[i] += (target - displayed[i]) * 0.35;
    }
    draw();
    raf = requestAnimationFrame(tick);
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
      for (const g of BAND_GROUPS) {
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
        ctx.strokeStyle = PALETTE_PREFIX[i] + (0.35 + v * 0.6).toFixed(2) + ')';
        ctx.moveTo(cx + Math.cos(a) * r0, cy + Math.sin(a) * r0);
        ctx.lineTo(cx + Math.cos(a) * r1, cy + Math.sin(a) * r1);
        ctx.stroke();
      }
    }
  }

  onMount(() => {
    let disposed = false;
    syncCanvasSize();

    let ro: ResizeObserver | null = null;
    if (canvas && typeof ResizeObserver !== 'undefined') {
      ro = new ResizeObserver(() => syncCanvasSize());
      ro.observe(canvas);
    }

    const onVis = () => {
      visible = document.visibilityState === 'visible';
      if (visible) start();
    };
    document.addEventListener('visibilitychange', onVis);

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
