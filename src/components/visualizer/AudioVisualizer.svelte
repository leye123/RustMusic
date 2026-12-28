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
    /** 可选自定义主色（空串时自动跟随当前主题 --accent） */
    primaryColor?: string;
    /** 可选自定义辅色（空串时自动跟随当前主题 --accent-2） */
    secondaryColor?: string;
    /** 画布背景暗色遮罩不透明度（0..0.85） */
    bgOpacity?: number;
    /** 设为 true 时不随组件卸载关闭后端频谱线程（供设置页实时预览安全复用） */
    keepBackendAlive?: boolean;
  }
  let {
    mode = 'bars',
    enabled = true,
    height = 56,
    primaryColor = '',
    secondaryColor = '',
    bgOpacity = 0,
    keepBackendAlive = false,
  }: Props = $props();

  const BANDS = 48;
  const WAVE_PTS = 96;

  type Rgb = [number, number, number];
  const FALLBACK_C1: Rgb = [139, 136, 245];
  const FALLBACK_C2: Rgb = [96, 160, 255];

  function parseCssColor(raw: string, fallback: Rgb): Rgb {
    const s = raw.trim();
    if (!s) return fallback;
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

  let palette = buildPalette(FALLBACK_C1, FALLBACK_C2);

  function resolveColors(): [Rgb, Rgb] {
    if (typeof document === 'undefined') return [FALLBACK_C1, FALLBACK_C2];
    const styles = getComputedStyle(document.documentElement);
    const themeC1 = parseCssColor(styles.getPropertyValue('--accent'), FALLBACK_C1);
    const themeC2 = parseCssColor(styles.getPropertyValue('--accent-2'), FALLBACK_C2);
    const c1 = primaryColor.trim() ? parseCssColor(primaryColor, themeC1) : themeC1;
    const c2 = secondaryColor.trim() ? parseCssColor(secondaryColor, themeC2) : themeC2;
    return [c1, c2];
  }

  function rebuildGradients() {
    if (!ctx || !cachedW || !cachedH) return;
    const w = cachedW;
    const h = cachedH;
    barGradients = palette.prefixes.map((prefix) => {
      const g = ctx!.createLinearGradient(0, 0, 0, h);
      g.addColorStop(0, prefix + '0.96)');
      g.addColorStop(1, prefix + '0.32)');
      return g;
    });
    const [r1, g1, b1] = palette.c1;
    const [r2, g2, b2] = palette.c2;
    fluidStrokeGrad = ctx.createLinearGradient(0, 0, w, 0);
    fluidStrokeGrad.addColorStop(0, `rgba(${r1},${g1},${b1},0.96)`);
    fluidStrokeGrad.addColorStop(1, `rgba(${r2},${g2},${b2},0.96)`);

    fluidFillGrad = ctx.createLinearGradient(0, 0, w, 0);
    fluidFillGrad.addColorStop(0, `rgba(${r1},${g1},${b1},0.78)`);
    fluidFillGrad.addColorStop(0.5, `rgba(${Math.round((r1 + r2) / 2)},${Math.round((g1 + g2) / 2)},${Math.round((b1 + b2) / 2)},0.74)`);
    fluidFillGrad.addColorStop(1, `rgba(${r2},${g2},${b2},0.78)`);

    filledDepthGrad = ctx.createLinearGradient(0, 0, 0, h);
    filledDepthGrad.addColorStop(0, `rgba(${r1},${g1},${b1},0.52)`);
    filledDepthGrad.addColorStop(0.65, `rgba(${r2},${g2},${b2},0.28)`);
    filledDepthGrad.addColorStop(1, `rgba(${r2},${g2},${b2},0.08)`);

    waveRibbonGrad = ctx.createLinearGradient(0, 0, w, 0);
    waveRibbonGrad.addColorStop(0, `rgba(${r1},${g1},${b1},0.03)`);
    waveRibbonGrad.addColorStop(0.55, `rgba(${r1},${g1},${b1},0.16)`);
    waveRibbonGrad.addColorStop(1, `rgba(${r2},${g2},${b2},0.30)`);

    waveEdgeGrad = ctx.createLinearGradient(0, 0, w, 0);
    waveEdgeGrad.addColorStop(0, `rgba(${r1},${g1},${b1},0.12)`);
    waveEdgeGrad.addColorStop(0.45, `rgba(${r1},${g1},${b1},0.72)`);
    waveEdgeGrad.addColorStop(1, `rgba(${r2},${g2},${b2},0.98)`);

    stereoTopGrad = ctx.createLinearGradient(0, 0, 0, h * 0.5);
    stereoTopGrad.addColorStop(0, `rgba(${r1},${g1},${b1},0.95)`);
    stereoTopGrad.addColorStop(1, `rgba(${r1},${g1},${b1},0.35)`);

    stereoBottomGrad = ctx.createLinearGradient(0, h * 0.5, 0, h);
    stereoBottomGrad.addColorStop(0, `rgba(${r2},${g2},${b2},0.35)`);
    stereoBottomGrad.addColorStop(1, `rgba(${r2},${g2},${b2},0.95)`);
  }

  function refreshThemePalette() {
    const [c1, c2] = resolveColors();
    palette = buildPalette(c1, c2);
    rebuildGradients();
    if (latest) draw();
  }

  let canvas: HTMLCanvasElement | null = $state(null);
  let ctx: CanvasRenderingContext2D | null = null;

  let cachedW = 0;
  let cachedH = 0;
  let cachedDpr = 1;
  let barGradients: CanvasGradient[] = [];
  let fluidStrokeGrad: CanvasGradient | null = null;
  let fluidFillGrad: CanvasGradient | null = null;
  let filledDepthGrad: CanvasGradient | null = null;
  let waveRibbonGrad: CanvasGradient | null = null;
  let waveEdgeGrad: CanvasGradient | null = null;
  let stereoTopGrad: CanvasGradient | null = null;
  let stereoBottomGrad: CanvasGradient | null = null;

  // 关键：频谱数据不进 $state，避免触发 Svelte 响应式重绘
  let latest: SpectrumFrame | null = null;
  const displayed = new Float32Array(BANDS);
  const displayedL = new Float32Array(BANDS);
  const displayedR = new Float32Array(BANDS);
  const peakCaps = new Float32Array(BANDS);
  const wavePos = new Float32Array(WAVE_PTS);
  const waveNeg = new Float32Array(WAVE_PTS);
  let waveCount = WAVE_PTS;
  let lastWaveSeq = -1;
  let waveLastPushAt = 0;
  let waveStepMs = 33.3;
  let currentFrameTs = 0;

  let raf = 0;
  let running = false;
  let visible = true;
  let lastFrameAt = 0;
  let lastDrawAt = 0;

  const IDLE_MS = 900;

  function syncCanvasSize() {
    const c = canvas;
    if (!c) return;
    if (!ctx) ctx = c.getContext('2d');
    if (!ctx) return;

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

    rebuildGradients();
  }

  $effect(() => {
    void themeStore.resolved;
    void themeStore.style;
    void primaryColor;
    void secondaryColor;
    refreshThemePalette();
  });

  $effect(() => {
    void bgOpacity;
    void mode;
    if (ctx && cachedW && cachedH) draw();
  });

  $effect(() => {
    if (enabled) {
      invoke('set_spectrum_enabled', { enabled: true }).catch(() => {});
      start();
    } else {
      stop();
      clearCanvas();
    }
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
    for (let i = 0; i < BANDS; i++) {
      if (displayed[i] > 0.004 || displayedL[i] > 0.004 || displayedR[i] > 0.004) return false;
    }
    for (let i = 0; i < WAVE_PTS; i++) {
      if (wavePos[i] > 0.004 || waveNeg[i] > 0.004) return false;
    }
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

    currentFrameTs = ts;
    const minGap = QUALITY_FRAME_MS[visualStore.quality];

    if (lastFrameAt === 0 || ts - lastFrameAt > IDLE_MS) {
      for (let i = 0; i < BANDS; i++) {
        displayed[i] *= 0.82;
        displayedL[i] *= 0.82;
        displayedR[i] *= 0.82;
        peakCaps[i] *= 0.88;
      }
      for (let i = 0; i < WAVE_PTS; i++) {
        wavePos[i] *= 0.84;
        waveNeg[i] *= 0.84;
      }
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

    const lv = latest?.bandLevels;
    const ll = latest?.leftBands;
    const lr = latest?.rightBands;
    const wf = latest?.waveform;
    const wfNeg = latest?.waveformNeg;

    for (let i = 0; i < BANDS; i++) {
      const target = lv ? (lv[i] ?? 0) : 0;
      displayed[i] += (target - displayed[i]) * 0.38;
      if (displayed[i] >= peakCaps[i]) {
        peakCaps[i] = displayed[i];
      } else {
        peakCaps[i] = Math.max(displayed[i], peakCaps[i] - 0.015);
      }

      const tl = ll ? (ll[i] ?? target) : target;
      const tr = lr ? (lr[i] ?? target) : target;
      displayedL[i] += (tl - displayedL[i]) * 0.38;
      displayedR[i] += (tr - displayedR[i]) * 0.38;
    }
    if (wf && wf.length > 0 && latest && latest.sequence !== lastWaveSeq) {
      if (waveLastPushAt > 0) {
        const dt = ts - waveLastPushAt;
        if (dt >= 12 && dt <= 120) {
          waveStepMs = waveStepMs * 0.8 + dt * 0.2;
        }
      }
      waveLastPushAt = ts;
      lastWaveSeq = latest.sequence;
      const len = Math.min(WAVE_PTS, wf.length);
      waveCount = len;
      for (let i = 0; i < len; i++) {
        const p = Math.abs(wf[i] ?? 0);
        const n = wfNeg && wfNeg.length === wf.length ? Math.abs(wfNeg[i] ?? p) : p;
        wavePos[i] = p;
        waveNeg[i] = n;
      }
      for (let i = len; i < WAVE_PTS; i++) {
        wavePos[i] = 0;
        waveNeg[i] = 0;
      }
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

    if (bgOpacity > 0.005) {
      ctx.fillStyle = `rgba(6, 9, 16, ${Math.min(0.85, Math.max(0, bgOpacity)).toFixed(2)})`;
      ctx.fillRect(0, 0, w, h);
    }

    if (!latest) return;

    const pulse = latest.beatPulse ?? 0;
    const [r1, g1, b1] = palette.c1;
    const [r2, g2, b2] = palette.c2;

    if (mode === 'bars') {
      const gap = 3;
      const bw = Math.max(2, (w - gap * (BANDS - 1)) / BANDS);
      const radius = Math.min(bw / 2, 3);
      for (let i = 0; i < BANDS; i++) {
        const v = Math.min(1, Math.max(0, displayed[i]));
        const bh = Math.max(2, v * (h - 4));
        const x = i * (bw + gap);
        const y = h - bh;
        ctx.fillStyle = barGradients[i];
        ctx.beginPath();
        ctx.roundRect(x, y, bw, bh, [radius, radius, 1, 1]);
        ctx.fill();

        const capV = Math.min(1, Math.max(0, peakCaps[i]));
        if (capV > 0.04) {
          const capY = Math.max(1, h - capV * (h - 4) - 2);
          ctx.fillStyle = palette.prefixes[i] + '0.95)';
          ctx.fillRect(x, capY, bw, 1.8);
        }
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
    } else if (mode === 'line') {
      // ---- 连续曲线 (Line RTA)：纯空心霓虹折线 + 顶部虚线峰值保持包络 + 专业频率参考网格，绝不填充实心色块 ----
      if (h >= 84) {
        ctx.save();
        ctx.strokeStyle = 'rgba(148,163,184,0.13)';
        ctx.lineWidth = 1;
        ctx.setLineDash([3, 4]);
        for (const frac of [0.25, 0.5, 0.75]) {
          const gy = Math.round(h * frac) + 0.5;
          ctx.beginPath();
          ctx.moveTo(0, gy);
          ctx.lineTo(w, gy);
          ctx.stroke();
        }
        ctx.setLineDash([]);
        ctx.font = '500 9px system-ui, sans-serif';
        ctx.fillStyle = 'rgba(148,163,184,0.52)';
        const marks: [number, string][] = [
          [0.18, '100Hz'],
          [0.52, '1kHz'],
          [0.86, '10kHz'],
        ];
        for (const [fx, label] of marks) {
          const gx = Math.round(w * fx) + 0.5;
          ctx.beginPath();
          ctx.strokeStyle = 'rgba(148,163,184,0.11)';
          ctx.moveTo(gx, 0);
          ctx.lineTo(gx, h - 13);
          ctx.stroke();
          ctx.fillText(label, gx - 12, h - 3);
        }
        ctx.restore();
      }

      const bottomPad = h >= 84 ? 14 : 4;
      const plotH = Math.max(12, h - bottomPad - 6);
      const step = w / (BANDS - 1);
      const yOf = (val: number) => h - bottomPad - Math.min(1, Math.max(0, val)) * plotH;

      // 1. 顶部虚线峰值保持包络轨迹（Peak-Hold Envelope）
      ctx.save();
      ctx.beginPath();
      ctx.moveTo(0, yOf(peakCaps[0]));
      for (let i = 1; i < BANDS; i++) {
        const cx = (i - 0.5) * step;
        ctx.quadraticCurveTo(cx, yOf(peakCaps[i - 1]), i * step, yOf(peakCaps[i]));
      }
      ctx.setLineDash([4, 4]);
      ctx.strokeStyle = `rgba(${r2},${g2},${b2},0.52)`;
      ctx.lineWidth = 1.2;
      ctx.stroke();
      ctx.restore();

      // 2. 主连续频响曲线（纯空心高亮发光线条）
      ctx.save();
      ctx.beginPath();
      ctx.moveTo(0, yOf(displayed[0]));
      for (let i = 1; i < BANDS; i++) {
        const cx = (i - 0.5) * step;
        ctx.quadraticCurveTo(cx, yOf(displayed[i - 1]), i * step, yOf(displayed[i]));
      }
      ctx.shadowColor = `rgba(${r1},${g1},${b1},0.75)`;
      ctx.shadowBlur = 10;
      if (fluidStrokeGrad) ctx.strokeStyle = fluidStrokeGrad;
      ctx.lineWidth = 2.6;
      ctx.lineJoin = 'round';
      ctx.lineCap = 'round';
      ctx.stroke();
      ctx.restore();

      // 3. 采样控制点空心圆环标记
      for (let i = 0; i < BANDS; i += 4) {
        const v = displayed[i];
        if (v > 0.05) {
          ctx.beginPath();
          ctx.arc(i * step, yOf(v), 2.5, 0, Math.PI * 2);
          ctx.fillStyle = 'rgba(10,14,24,0.9)';
          ctx.fill();
          ctx.strokeStyle = palette.prefixes[i] + '0.95)';
          ctx.lineWidth = 1.4;
          ctx.stroke();
        }
      }
    } else if (mode === 'filled' || mode === 'fluid') {
      // ---- 填充频谱 (Filled Area)：饱满高饱和度双层渐变色块山峰 + 柔光峰值幕布 ----
      const step = w / (BANDS - 1);
      const yOf = (val: number) => h - Math.max(2, Math.min(1, Math.max(0, val)) * (h - 6));

      // 1. 背景层：峰值保持半透明色幕
      ctx.beginPath();
      ctx.moveTo(0, h);
      ctx.lineTo(0, yOf(peakCaps[0]));
      for (let i = 1; i < BANDS; i++) {
        const cx = (i - 0.5) * step;
        ctx.quadraticCurveTo(cx, yOf(peakCaps[i - 1]), i * step, yOf(peakCaps[i]));
      }
      ctx.lineTo(w, h);
      ctx.closePath();
      ctx.fillStyle = `rgba(${r2},${g2},${b2},0.22)`;
      ctx.fill();

      // 2. 前景层：鲜明饱满实心渐变山峰（主渐变色块 + 纵向亮度叠加，即使中等能量也饱满可见）
      ctx.beginPath();
      ctx.moveTo(0, h);
      ctx.lineTo(0, yOf(displayed[0]));
      for (let i = 1; i < BANDS; i++) {
        const cx = (i - 0.5) * step;
        ctx.quadraticCurveTo(cx, yOf(displayed[i - 1]), i * step, yOf(displayed[i]));
      }
      ctx.lineTo(w, h);
      ctx.closePath();
      if (fluidFillGrad) {
        ctx.fillStyle = fluidFillGrad;
        ctx.fill();
      }
      if (filledDepthGrad) {
        ctx.fillStyle = filledDepthGrad;
        ctx.fill();
      }

      // 3. 顶部纤细高光边缘线
      ctx.beginPath();
      ctx.moveTo(0, yOf(displayed[0]));
      for (let i = 1; i < BANDS; i++) {
        const cx = (i - 0.5) * step;
        ctx.quadraticCurveTo(cx, yOf(displayed[i - 1]), i * step, yOf(displayed[i]));
      }
      ctx.strokeStyle = 'rgba(255,255,255,0.72)';
      ctx.lineWidth = 1.6;
      ctx.stroke();
    } else if (mode === 'waveform') {
      // ---- 实时波形 (Sampled Rolling Waveform)：时域等距采样包络滚动条带（平滑、沉稳、保留真实正负半周起伏） ----
      const midY = Math.round(h * 0.5) + 0.5;
      const amp = h * (h >= 84 ? 0.41 : 0.45);
      const rightX = w - 6;
      const pts = Math.max(8, waveCount);
      const step = rightX / (pts - 1);
      // 帧间 60fps 亚像素平滑左移，避免按后端 30fps 节拍出现跳格感
      const scrollFrac =
        waveLastPushAt > 0 && currentFrameTs >= waveLastPushAt
          ? Math.min(1, Math.max(0, (currentFrameTs - waveLastPushAt) / Math.max(16, waveStepMs)))
          : 0;
      const xAt = (i: number) => rightX - (pts - 1 - i + scrollFrac) * step;

      // 1. 极淡时间刻度网格与中心零轴
      ctx.save();
      ctx.strokeStyle = 'rgba(148,163,184,0.11)';
      ctx.lineWidth = 1;
      for (const f of [0.25, 0.5, 0.75]) {
        const gx = Math.round(rightX * f) + 0.5;
        ctx.beginPath();
        ctx.moveTo(gx, 4);
        ctx.lineTo(gx, h - (h >= 84 ? 14 : 4));
        ctx.stroke();
      }
      ctx.strokeStyle = 'rgba(226,232,240,0.22)';
      ctx.beginPath();
      ctx.moveTo(0, midY);
      ctx.lineTo(rightX, midY);
      ctx.stroke();
      if (h >= 84) {
        ctx.font = '500 9px monospace';
        ctx.fillStyle = 'rgba(148,163,184,0.58)';
        const secSpan = ((pts * waveStepMs) / 1000).toFixed(1);
        ctx.fillText(`-${secSpan}s`, 4, h - 3);
        ctx.fillText(`-${(Number(secSpan) * 0.5).toFixed(1)}s`, rightX * 0.5 - 12, h - 3);
        ctx.fillStyle = `rgba(${r2},${g2},${b2},0.88)`;
        ctx.fillText('LIVE SAMPLE', rightX - 66, 11);
      }

      // 裁切至有效时间槽，使最左/最右滑动边缘平滑无锯齿
      ctx.beginPath();
      ctx.rect(0, 0, rightX + 2, h);
      ctx.clip();

      // 2. 柔光采样包络丝带（上下正负包络合围，从左淡入到右渐亮）
      ctx.beginPath();
      ctx.moveTo(xAt(0), midY - wavePos[0] * amp);
      for (let i = 1; i < pts; i++) {
        const x0 = xAt(i - 1);
        const x1 = xAt(i);
        ctx.quadraticCurveTo((x0 + x1) * 0.5, midY - wavePos[i - 1] * amp, x1, midY - wavePos[i] * amp);
      }
      ctx.lineTo(rightX, midY - wavePos[pts - 1] * amp);
      ctx.lineTo(rightX, midY + waveNeg[pts - 1] * amp);
      for (let i = pts - 1; i >= 1; i--) {
        const x1 = xAt(i);
        const x0 = xAt(i - 1);
        ctx.quadraticCurveTo((x1 + x0) * 0.5, midY + waveNeg[i] * amp, x0, midY + waveNeg[i - 1] * amp);
      }
      ctx.closePath();
      if (waveRibbonGrad) {
        ctx.fillStyle = waveRibbonGrad;
        ctx.fill();
      }

      // 3. 离散采样竖丝（直观呈现以固定时间窗采样近似实时声波的颗粒质感）
      const stemW = Math.max(1.5, Math.min(3.0, step * 0.46));
      ctx.lineCap = 'round';
      ctx.lineWidth = stemW;
      for (let i = 0; i < pts; i++) {
        const x = xAt(i);
        if (x < -4 || x > rightX + 2) continue;
        const p = wavePos[i];
        const n = waveNeg[i];
        if (p < 0.01 && n < 0.01) continue;
        const ageFade = 0.16 + 0.80 * (i / (pts - 1));
        const t = i / (pts - 1);
        const sr = Math.round(r1 + (r2 - r1) * t);
        const sg = Math.round(g1 + (g2 - g1) * t);
        const sb = Math.round(b1 + (b2 - b1) * t);
        ctx.strokeStyle = `rgba(${sr},${sg},${sb},${ageFade.toFixed(2)})`;
        ctx.beginPath();
        ctx.moveTo(x, midY - Math.max(1.2, p * amp));
        ctx.lineTo(x, midY + Math.max(1.2, n * amp));
        ctx.stroke();
      }

      // 4. 上下包络平滑轮廓线
      ctx.lineWidth = 1.5;
      if (waveEdgeGrad) ctx.strokeStyle = waveEdgeGrad;
      ctx.beginPath();
      ctx.moveTo(xAt(0), midY - wavePos[0] * amp);
      for (let i = 1; i < pts; i++) {
        const x0 = xAt(i - 1);
        const x1 = xAt(i);
        ctx.quadraticCurveTo((x0 + x1) * 0.5, midY - wavePos[i - 1] * amp, x1, midY - wavePos[i] * amp);
      }
      ctx.stroke();

      ctx.beginPath();
      ctx.moveTo(xAt(0), midY + waveNeg[0] * amp);
      for (let i = 1; i < pts; i++) {
        const x0 = xAt(i - 1);
        const x1 = xAt(i);
        ctx.quadraticCurveTo((x0 + x1) * 0.5, midY + waveNeg[i - 1] * amp, x1, midY + waveNeg[i] * amp);
      }
      ctx.stroke();
      ctx.restore();

      // 5. 右侧实时采样游标线与发光端头
      const liveP = wavePos[pts - 1] ?? 0;
      const liveN = waveNeg[pts - 1] ?? 0;
      ctx.save();
      ctx.strokeStyle = `rgba(${r2},${g2},${b2},0.48)`;
      ctx.lineWidth = 1.2;
      ctx.beginPath();
      ctx.moveTo(rightX + 0.5, 4);
      ctx.lineTo(rightX + 0.5, h - 4);
      ctx.stroke();

      ctx.fillStyle = 'rgba(240,250,255,0.95)';
      ctx.shadowColor = `rgba(${r2},${g2},${b2},0.9)`;
      ctx.shadowBlur = 8;
      ctx.beginPath();
      ctx.arc(rightX + 0.5, midY - liveP * amp, 2.4, 0, Math.PI * 2);
      ctx.fill();
      ctx.beginPath();
      ctx.arc(rightX + 0.5, midY + liveN * amp, 2.4, 0, Math.PI * 2);
      ctx.fill();
      ctx.restore();
    } else if (mode === 'stereo') {
      const midY = h * 0.5;
      const halfH = midY - 3;
      const gap = 3;
      const bw = Math.max(2, (w - gap * (BANDS - 1)) / BANDS);
      const radius = Math.min(bw / 2, 2.5);

      ctx.strokeStyle = 'rgba(255,255,255,0.14)';
      ctx.lineWidth = 1;
      ctx.beginPath();
      ctx.moveTo(0, midY);
      ctx.lineTo(w, midY);
      ctx.stroke();

      for (let i = 0; i < BANDS; i++) {
        const x = i * (bw + gap);
        const vl = Math.min(1, Math.max(0, displayedL[i]));
        const vr = Math.min(1, Math.max(0, displayedR[i]));
        const hl = Math.max(1.5, vl * halfH);
        const hr = Math.max(1.5, vr * halfH);

        // 左声道向上延伸
        if (stereoTopGrad) ctx.fillStyle = stereoTopGrad;
        ctx.beginPath();
        ctx.roundRect(x, midY - hl - 1, bw, hl, [radius, radius, 0, 0]);
        ctx.fill();

        // 右声道向下镜像延伸
        if (stereoBottomGrad) ctx.fillStyle = stereoBottomGrad;
        ctx.beginPath();
        ctx.roundRect(x, midY + 1, bw, hr, [0, 0, radius, radius]);
        ctx.fill();
      }

      ctx.font = '600 9px system-ui, sans-serif';
      ctx.fillStyle = `rgba(${r1},${g1},${b1},0.85)`;
      ctx.fillText('L', 4, 11);
      ctx.fillStyle = `rgba(${r2},${g2},${b2},0.85)`;
      ctx.fillText('R', 4, h - 4);
    } else {
      // circular 环形频谱
      const cx = w / 2;
      const cy = h / 2;
      const r0 = Math.min(w, h) * 0.28;
      const rMax = Math.min(w, h) * 0.48 * (1 + pulse * 0.06);
      ctx.lineWidth = Math.max(1.5, (Math.PI * 2 * r0) / BANDS / 2);
      ctx.lineCap = 'round';
      for (let i = 0; i < BANDS; i++) {
        const v = Math.min(1, Math.max(0, displayed[i]));
        const a = (i / BANDS) * Math.PI * 2 - Math.PI / 2;
        const r1rad = r0 + Math.max(2, v * (rMax - r0));
        ctx.beginPath();
        ctx.strokeStyle = palette.prefixes[i] + (0.38 + v * 0.6).toFixed(2) + ')';
        ctx.moveTo(cx + Math.cos(a) * r0, cy + Math.sin(a) * r0);
        ctx.lineTo(cx + Math.cos(a) * r1rad, cy + Math.sin(a) * r1rad);
        ctx.stroke();
      }
      ctx.beginPath();
      ctx.arc(cx, cy, r0 - 2, 0, Math.PI * 2);
      ctx.strokeStyle = `rgba(${r1},${g1},${b1},0.22)`;
      ctx.lineWidth = 1;
      ctx.stroke();
    }
  }

  onMount(() => {
    let disposed = false;
    const [c1, c2] = resolveColors();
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

    if (enabled) {
      invoke('set_spectrum_enabled', { enabled: true }).catch(() => {});
      start();
    }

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
    if (canvas) {
      canvas.width = 0;
      canvas.height = 0;
    }
    ctx = null;
    latest = null;
    barGradients = [];
    fluidStrokeGrad = null;
    fluidFillGrad = null;
    filledDepthGrad = null;
    waveRibbonGrad = null;
    waveEdgeGrad = null;
    stereoTopGrad = null;
    stereoBottomGrad = null;
    cachedW = 0;
    cachedH = 0;
    if (!keepBackendAlive) {
      invoke('set_spectrum_enabled', { enabled: false }).catch(() => {});
    }
  });
</script>

<canvas bind:this={canvas} class="viz" style="height:{height}px" aria-hidden="true"></canvas>

<style>
  .viz {
    width: 100%;
    display: block;
    pointer-events: none;
    border-radius: 8px;
  }
</style>
