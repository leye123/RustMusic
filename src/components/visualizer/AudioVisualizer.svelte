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
  let canvas: HTMLCanvasElement | null = $state(null);

  // 关键：频谱数据**不进 $state**。
  // 每秒 20–30 帧的数据如果进响应式，整个组件会持续重渲染，
  // 播放页的合成开销会立刻体现为卡顿（波形那一版已经踩过一次）。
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
    const c = canvas;
    const ctx = c?.getContext('2d');
    if (!c || !ctx) return;
    const dpr = window.devicePixelRatio || 1;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, c.clientWidth, c.clientHeight);
  }

  function tick(ts: number) {
    raf = 0;
    if (!enabled || !visible || !canvas) {
      running = false;
      return;
    }

    /*
     * 后端停止发射（暂停 / 停止播放）后，前端若继续按 60Hz 跑 rAF，
     * 每一帧都是一次无意义的合成——实测暂停态白烧约 1% 单核。
     * 这里把残留柱子衰减干净就彻底停掉，收到新帧时由 onFrame 重新拉起。
     */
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

    // 前端插值：后端 30 FPS 发射，这里每帧向前逼近，
    // 让 60Hz 屏幕上也是连续的（文档：UI 可以通过插值平滑显示最新的频谱帧）。
    for (let i = 0; i < BANDS; i++) {
      const target = latest ? (latest.bandLevels[i] ?? 0) : 0;
      displayed[i] += (target - displayed[i]) * 0.35;
    }
    draw();
    raf = requestAnimationFrame(tick);
  }

  function palette(bandIndex: number) {
    // 品牌紫 → 蓝紫 → 少量蓝：低频偏紫、高频偏蓝，保持统一风格
    const t = bandIndex / (BANDS - 1);
    const r = Math.round(139 + (96 - 139) * t);
    const g = Math.round(136 + (120 - 136) * t);
    const b = Math.round(245 + (255 - 245) * t);
    return `rgba(${r}, ${g}, ${b}, `;
  }

  function draw() {
    const c = canvas;
    if (!c) return;
    const ctx = c.getContext('2d');
    if (!ctx) return;
    const dpr = window.devicePixelRatio || 1;
    const w = c.clientWidth;
    const h = c.clientHeight;
    if (!w || !h) return;
    if (c.width !== Math.round(w * dpr) || c.height !== Math.round(h * dpr)) {
      c.width = Math.round(w * dpr);
      c.height = Math.round(h * dpr);
    }
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, w, h);

    // 还没收到任何频谱帧（暂停 / 尚未播放）：直接留空。
    // 否则 48 根 2px 的最小柱会连成一条蓝线，看起来像「频谱坏了」。
    if (!latest) return;

    const pulse = latest.beatPulse ?? 0;

    if (mode === 'bars') {
      const gap = 2;
      const bw = Math.max(1, (w - gap * (BANDS - 1)) / BANDS);
      for (let i = 0; i < BANDS; i++) {
        const v = Math.min(1, Math.max(0, displayed[i]));
        const bh = Math.max(2, v * h);
        const grad = ctx.createLinearGradient(0, h - bh, 0, h);
        grad.addColorStop(0, palette(i) + '0.95)');
        grad.addColorStop(1, palette(i) + '0.35)');
        ctx.fillStyle = grad;
        ctx.fillRect(i * (bw + gap), h - bh, bw, bh);
      }
    } else if (mode === 'bands') {
      // 低/中/高三段各自成组，用不同明度区分
      const groups = [
        { from: 0, to: 12, color: 'rgba(139,136,245,' },
        { from: 12, to: 36, color: 'rgba(120,132,250,' },
        { from: 36, to: 48, color: 'rgba(96,160,255,' },
      ];
      const gap = 2;
      const bw = Math.max(1, (w - gap * (BANDS - 1)) / BANDS);
      for (const g of groups) {
        for (let i = g.from; i < g.to; i++) {
          const v = Math.min(1, Math.max(0, displayed[i]));
          const bh = Math.max(2, v * h);
          ctx.fillStyle = g.color + (0.35 + v * 0.6) + ')';
          ctx.fillRect(i * (bw + gap), h - bh, bw, bh);
        }
      }
    } else if (mode === 'fluid') {
      // 平滑曲线：用二次贝塞尔连接每个频段的中点
      ctx.beginPath();
      const step = w / (BANDS - 1);
      const yAt = (i: number) => h - Math.max(2, Math.min(1, Math.max(0, displayed[i])) * h);
      ctx.moveTo(0, yAt(0));
      for (let i = 1; i < BANDS; i++) {
        const cx = (i - 0.5) * step;
        ctx.quadraticCurveTo(cx, yAt(i - 1), i * step, yAt(i));
      }
      const stroke = ctx.createLinearGradient(0, 0, w, 0);
      stroke.addColorStop(0, 'rgba(139,136,245,0.95)');
      stroke.addColorStop(1, 'rgba(96,160,255,0.95)');
      ctx.strokeStyle = stroke;
      ctx.lineWidth = 2;
      ctx.stroke();
      // 曲线下方填充半透明区域，让形态更实
      ctx.lineTo(w, h);
      ctx.lineTo(0, h);
      ctx.closePath();
      const fill = ctx.createLinearGradient(0, 0, 0, h);
      fill.addColorStop(0, 'rgba(139,136,245,0.28)');
      fill.addColorStop(1, 'rgba(139,136,245,0.02)');
      ctx.fillStyle = fill;
      ctx.fill();
    } else {
      // 环形：频谱沿圆周分布，中心留空（封面在下面一层）
      const cx = w / 2;
      const cy = h / 2;
      const r0 = Math.min(w, h) * 0.30;
      const rMax = Math.min(w, h) * 0.48 * (1 + pulse * 0.06);
      for (let i = 0; i < BANDS; i++) {
        const v = Math.min(1, Math.max(0, displayed[i]));
        const a = (i / BANDS) * Math.PI * 2 - Math.PI / 2;
        const r1 = r0 + v * (rMax - r0);
        ctx.beginPath();
        ctx.strokeStyle = palette(i) + (0.35 + v * 0.6) + ')';
        ctx.lineWidth = Math.max(1.5, (Math.PI * 2 * r0) / BANDS / 2);
        ctx.moveTo(cx + Math.cos(a) * r0, cy + Math.sin(a) * r0);
        ctx.lineTo(cx + Math.cos(a) * r1, cy + Math.sin(a) * r1);
        ctx.stroke();
      }
    }
  }

  onMount(() => {
    const onVis = () => {
      visible = document.visibilityState === 'visible';
      if (visible) start();
    };
    document.addEventListener('visibilitychange', onVis);

    let un: (() => void) | null = null;
    listen<SpectrumFrame>('spectrum-frame', onFrame)
      .then((f) => (un = f))
      .catch(() => {});

    // 组件挂载即开启分析；卸载时关闭，避免后台空转
    invoke('set_spectrum_enabled', { enabled: true }).catch(() => {});
    start();

    return () => {
      document.removeEventListener('visibilitychange', onVis);
      if (un) un();
    };
  });

  onDestroy(() => {
    stop();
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
