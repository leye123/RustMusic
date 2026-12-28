<script lang="ts">
  import { onMount } from 'svelte';
  import { RotateCcw, Plus, Trash2, Download, Upload, GitCompare } from '@lucide/svelte';
  import {
    audioCenterApi,
    type EqBand,
    type EqBandChannel,
    type EqFilterType,
    type EqFrequencyResponse,
    type EqMode,
    type FullEqSettings,
  } from '../../../services/audioCenter';

  interface Props {
    onsaved?: () => void;
    externalVersion?: number;
  }
  let { onsaved, externalVersion = 0 }: Props = $props();

  let eq = $state<FullEqSettings | null>(null);
  let resp = $state<EqFrequencyResponse | null>(null);
  let compareResp = $state<EqFrequencyResponse | null>(null);
  let selectedIdx = $state(0);
  let draggingIdx = $state<number | null>(null);
  let err = $state<string | null>(null);
  let importOpen = $state(false);
  let importText = $state('');
  let exportMsg = $state<string | null>(null);
  let canvas: HTMLCanvasElement | null = $state(null);

  let saveTimer: ReturnType<typeof setTimeout> | null = null;
  let respTimer: ReturnType<typeof setTimeout> | null = null;

  const MODES: { id: EqMode; label: string }[] = [
    { id: 'graphic5', label: '5 段' },
    { id: 'graphic10', label: '10 段' },
    { id: 'graphic15', label: '15 段' },
    { id: 'graphic31', label: '31 段' },
    { id: 'parametric', label: '参数 EQ' },
  ];

  const FILTER_TYPES: { id: EqFilterType; label: string }[] = [
    { id: 'peaking', label: 'Peaking (钟形)' },
    { id: 'lowShelf', label: 'Low Shelf (低架)' },
    { id: 'highShelf', label: 'High Shelf (高架)' },
    { id: 'lowPass', label: 'Low Pass (低通)' },
    { id: 'highPass', label: 'High Pass (高通)' },
    { id: 'notch', label: 'Notch (陷波)' },
  ];

  const CHANNELS: { id: EqBandChannel; label: string }[] = [
    { id: 'stereo', label: 'L+R 联动' },
    { id: 'left', label: '仅左 (L)' },
    { id: 'right', label: '仅右 (R)' },
  ];

  const F_MIN = 20;
  const F_MAX = 20000;
  const DB_MAX = 18;
  const PAD = { l: 38, r: 16, t: 14, b: 24 };

  function freqToX(freq: number, w: number): number {
    const inner = w - PAD.l - PAD.r;
    const clamped = Math.max(F_MIN, Math.min(F_MAX, freq));
    const norm = Math.log(clamped / F_MIN) / Math.log(F_MAX / F_MIN);
    return PAD.l + norm * inner;
  }

  function xToFreq(x: number, w: number): number {
    const inner = w - PAD.l - PAD.r;
    const norm = Math.max(0, Math.min(1, (x - PAD.l) / inner));
    return Math.round(F_MIN * Math.pow(F_MAX / F_MIN, norm));
  }

  function dbToY(db: number, h: number): number {
    const inner = h - PAD.t - PAD.b;
    const clamped = Math.max(-DB_MAX, Math.min(DB_MAX, db));
    return PAD.t + ((DB_MAX - clamped) / (2 * DB_MAX)) * inner;
  }

  function yToDb(y: number, h: number): number {
    const inner = h - PAD.t - PAD.b;
    const norm = Math.max(0, Math.min(1, (y - PAD.t) / inner));
    return Math.round((DB_MAX - norm * 2 * DB_MAX) * 10) / 10;
  }

  function fmtHz(hz: number): string {
    return hz >= 1000 ? `${(hz / 1000).toFixed(hz % 1000 === 0 ? 0 : 1)}k` : `${Math.round(hz)}`;
  }

  async function loadEq() {
    err = null;
    try {
      const cur = await audioCenterApi.getEqSettings();
      eq = cur;
      if (selectedIdx >= cur.bands.length) selectedIdx = Math.max(0, cur.bands.length - 1);
      resp = await audioCenterApi.getEqFrequencyResponse(cur, 180);
      drawCurve();
    } catch (e) {
      err = String(e);
    }
  }

  $effect(() => {
    void externalVersion;
    void loadEq();
  });

  function scheduleSync(next: FullEqSettings, immediate = false) {
    eq = next;
    if (respTimer) clearTimeout(respTimer);
    respTimer = setTimeout(async () => {
      try {
        resp = await audioCenterApi.getEqFrequencyResponse(next, 180);
        drawCurve();
      } catch {
        /* 忽略瞬态响应刷新错误 */
      }
    }, immediate ? 0 : 40);

    if (saveTimer) clearTimeout(saveTimer);
    saveTimer = setTimeout(async () => {
      try {
        const saved = await audioCenterApi.setEqSettings(next);
        eq = saved;
        onsaved?.();
      } catch (e) {
        err = String(e);
      }
    }, immediate ? 0 : 120);
  }

  async function switchMode(mode: EqMode) {
    err = null;
    try {
      const next = await audioCenterApi.setEqMode(mode, eq?.enabled ?? true);
      eq = next;
      selectedIdx = 0;
      resp = await audioCenterApi.getEqFrequencyResponse(next, 180);
      drawCurve();
      onsaved?.();
    } catch (e) {
      err = String(e);
    }
  }

  function updateBand(idx: number, patch: Partial<EqBand>, immediate = false) {
    if (!eq) return;
    const bands = eq.bands.map((b, i) => (i === idx ? { ...b, ...patch } : b));
    scheduleSync({ ...eq, bands }, immediate);
  }

  function resetBand(idx: number) {
    updateBand(idx, { gain: 0, q: eq?.mode === 'graphic31' ? 4.3 : 1.41, enabled: true }, true);
  }

  function resetAllBands() {
    if (!eq) return;
    const bands = eq.bands.map((b) => ({ ...b, gain: 0, enabled: true }));
    scheduleSync({ ...eq, preampDb: 0, bands }, true);
  }

  function addParametricBand() {
    if (!eq || eq.bands.length >= 32) return;
    const newBand: EqBand = {
      freq: 1000,
      gain: 0,
      q: 1.41,
      enabled: true,
      filterType: 'peaking',
      channel: 'stereo',
    };
    const bands = [...eq.bands, newBand];
    selectedIdx = bands.length - 1;
    scheduleSync({ ...eq, mode: 'parametric', bands }, true);
  }

  function removeBand(idx: number) {
    if (!eq || eq.bands.length <= 1) return;
    const bands = eq.bands.filter((_, i) => i !== idx);
    selectedIdx = Math.min(selectedIdx, bands.length - 1);
    scheduleSync({ ...eq, mode: 'parametric', bands }, true);
  }

  function toggleCompare() {
    if (compareResp) {
      compareResp = null;
    } else if (resp) {
      compareResp = structuredClone($state.snapshot(resp));
    }
    drawCurve();
  }

  async function doExport() {
    exportMsg = null;
    try {
      const json = await audioCenterApi.exportEqConfig();
      await navigator.clipboard.writeText(json);
      exportMsg = '已将当前 EQ 配置 JSON 复制到剪贴板';
      setTimeout(() => (exportMsg = null), 2600);
    } catch (e) {
      err = String(e);
    }
  }

  async function doImport() {
    err = null;
    try {
      const imported = await audioCenterApi.importEqConfig(importText);
      eq = imported;
      selectedIdx = 0;
      importOpen = false;
      importText = '';
      resp = await audioCenterApi.getEqFrequencyResponse(imported, 180);
      drawCurve();
      onsaved?.();
    } catch (e) {
      err = String(e);
    }
  }

  // ---- HiDPI 真实传递函数频响曲线绘制 ----
  function drawCurve() {
    if (!canvas || !eq) return;
    const ctx = canvas.getContext('2d');
    if (!ctx) return;
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const w = canvas.clientWidth || 640;
    const h = canvas.clientHeight || 220;
    if (canvas.width !== Math.round(w * dpr) || canvas.height !== Math.round(h * dpr)) {
      canvas.width = Math.round(w * dpr);
      canvas.height = Math.round(h * dpr);
    }
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, w, h);

    const styles = getComputedStyle(document.documentElement);
    const accent = styles.getPropertyValue('--accent').trim() || '#8b88f5';
    const accent2 = styles.getPropertyValue('--accent-2').trim() || '#22d3ee';
    const text3 = styles.getPropertyValue('--text-3').trim() || '#8892a8';

    // 1. 网格线（对数频率 + 分贝刻度）
    ctx.strokeStyle = 'rgba(148,163,184,0.13)';
    ctx.lineWidth = 1;
    ctx.font = '10px system-ui, sans-serif';
    ctx.fillStyle = text3;

    const dbTicks = [18, 12, 6, 0, -6, -12, -18];
    for (const db of dbTicks) {
      const y = dbToY(db, h);
      ctx.beginPath();
      ctx.strokeStyle = db === 0 ? 'rgba(148,163,184,0.35)' : 'rgba(148,163,184,0.12)';
      ctx.moveTo(PAD.l, y);
      ctx.lineTo(w - PAD.r, y);
      ctx.stroke();
      ctx.fillText(db > 0 ? `+${db}` : `${db}`, 4, y + 3);
    }

    const freqTicks = [31, 63, 125, 250, 500, 1000, 2000, 4000, 8000, 16000];
    for (const f of freqTicks) {
      const x = freqToX(f, w);
      ctx.beginPath();
      ctx.strokeStyle = 'rgba(148,163,184,0.11)';
      ctx.moveTo(x, PAD.t);
      ctx.lineTo(x, h - PAD.b);
      ctx.stroke();
      ctx.fillText(fmtHz(f), x - 10, h - 7);
    }

    const plotCurve = (
      freqs: number[],
      vals: number[],
      stroke: string,
      fill: string | null,
      dashed = false,
      lineWidth = 2.2,
    ) => {
      if (freqs.length < 2) return;
      ctx.save();
      if (dashed) ctx.setLineDash([5, 4]);
      ctx.beginPath();
      for (let i = 0; i < freqs.length; i++) {
        const x = freqToX(freqs[i], w);
        const y = dbToY(vals[i], h);
        if (i === 0) ctx.moveTo(x, y);
        else ctx.lineTo(x, y);
      }
      ctx.strokeStyle = stroke;
      ctx.lineWidth = lineWidth;
      ctx.stroke();
      if (fill) {
        const zeroY = dbToY(0, h);
        ctx.lineTo(freqToX(freqs[freqs.length - 1], w), zeroY);
        ctx.lineTo(freqToX(freqs[0], w), zeroY);
        ctx.closePath();
        ctx.fillStyle = fill;
        ctx.fill();
      }
      ctx.restore();
    };

    // 2. 参考对比曲线（虚线）
    if (compareResp) {
      plotCurve(compareResp.freqsHz, compareResp.leftDb, 'rgba(251,191,36,0.75)', null, true, 1.6);
    }

    // 3. 真实传递函数曲线 H(e^jw)（L/R 独立时分别绘制）
    if (resp) {
      const hasSplit = eq.bands.some((b) => b.enabled && b.channel !== 'stereo');
      const alphaFill = eq.enabled ? 'rgba(139,136,245,0.14)' : 'rgba(148,163,184,0.06)';
      const mainColor = eq.enabled ? accent : 'rgba(148,163,184,0.5)';
      plotCurve(resp.freqsHz, resp.leftDb, mainColor, alphaFill, false, 2.3);
      if (hasSplit) {
        plotCurve(resp.freqsHz, resp.rightDb, eq.enabled ? accent2 : 'rgba(148,163,184,0.4)', null, false, 2.0);
      }
    }

    // 4. 可拖拽频段控制点
    eq.bands.forEach((b, idx) => {
      const x = freqToX(b.freq, w);
      const y = dbToY(b.gain, h);
      const isSel = idx === selectedIdx;
      const color = !b.enabled
        ? '#64748b'
        : b.channel === 'right'
          ? accent2
          : accent;

      ctx.beginPath();
      ctx.arc(x, y, isSel ? 7 : eq!.bands.length > 16 ? 4.2 : 5.5, 0, Math.PI * 2);
      ctx.fillStyle = isSel ? color : 'rgba(15,23,42,0.85)';
      ctx.fill();
      ctx.lineWidth = isSel ? 2.5 : 1.8;
      ctx.strokeStyle = color;
      ctx.stroke();

      if (isSel) {
        ctx.fillStyle = color;
        ctx.font = '600 10px system-ui, sans-serif';
        ctx.fillText(
          `#${idx + 1} ${fmtHz(b.freq)}Hz ${b.gain >= 0 ? '+' : ''}${b.gain.toFixed(1)}dB`,
          Math.min(w - 125, Math.max(PAD.l + 4, x - 36)),
          Math.max(PAD.t + 12, y - 11),
        );
      }
    });
  }

  function findHitBand(clientX: number, clientY: number): number | null {
    if (!canvas || !eq) return null;
    const rect = canvas.getBoundingClientRect();
    const mx = clientX - rect.left;
    const my = clientY - rect.top;
    let best: number | null = null;
    let bestDist = 18;
    eq.bands.forEach((b, i) => {
      const dx = freqToX(b.freq, rect.width) - mx;
      const dy = dbToY(b.gain, rect.height) - my;
      const d = Math.hypot(dx, dy);
      if (d < bestDist) {
        bestDist = d;
        best = i;
      }
    });
    return best;
  }

  function onPointerDown(e: PointerEvent) {
    const hit = findHitBand(e.clientX, e.clientY);
    if (hit !== null) {
      selectedIdx = hit;
      draggingIdx = hit;
      (e.currentTarget as HTMLCanvasElement).setPointerCapture(e.pointerId);
      drawCurve();
    }
  }

  function onPointerMove(e: PointerEvent) {
    if (draggingIdx === null || !canvas || !eq) return;
    const rect = canvas.getBoundingClientRect();
    const my = e.clientY - rect.top;
    const mx = e.clientX - rect.left;
    const gain = yToDb(my, rect.height);
    const patch: Partial<EqBand> = { gain };
    if (eq.mode === 'parametric') {
      patch.freq = xToFreq(mx, rect.width);
    }
    updateBand(draggingIdx, patch, false);
    drawCurve();
  }

  function onPointerUp(e: PointerEvent) {
    if (draggingIdx !== null) {
      draggingIdx = null;
      try {
        (e.currentTarget as HTMLCanvasElement).releasePointerCapture(e.pointerId);
      } catch {
        /* 忽略 */
      }
    }
  }

  function onCanvasWheel(e: WheelEvent) {
    if (!eq) return;
    const hit = findHitBand(e.clientX, e.clientY) ?? selectedIdx;
    if (hit === null || !eq.bands[hit]) return;
    e.preventDefault();
    selectedIdx = hit;
    const band = eq.bands[hit];
    const dir = e.deltaY < 0 ? 1 : -1;
    if (e.shiftKey) {
      const nextQ = Math.round(Math.max(0.2, Math.min(12, band.q + dir * 0.15)) * 100) / 100;
      updateBand(hit, { q: nextQ }, false);
    } else {
      const nextGain = Math.round(Math.max(-18, Math.min(18, band.gain + dir * 0.5)) * 10) / 10;
      updateBand(hit, { gain: nextGain }, false);
    }
  }

  function onCanvasDblClick(e: MouseEvent) {
    const hit = findHitBand(e.clientX, e.clientY);
    if (hit !== null) resetBand(hit);
  }

  onMount(() => {
    void loadEq();
    let ro: ResizeObserver | null = null;
    if (canvas && typeof ResizeObserver !== 'undefined') {
      ro = new ResizeObserver(() => drawCurve());
      ro.observe(canvas);
    }
    return () => {
      ro?.disconnect();
      if (saveTimer) clearTimeout(saveTimer);
      if (respTimer) clearTimeout(respTimer);
    };
  });

  const selBand = $derived(eq?.bands[selectedIdx] ?? null);
</script>

{#if eq}
  <div class="eq-wrap">
    <!-- 顶部主控栏 -->
    <div class="bar">
      <div class="grp">
        <button
          class="pill"
          class:active={eq.enabled}
          onclick={() => scheduleSync({ ...eq!, enabled: !eq!.enabled }, true)}
        >
          {eq.enabled ? '均衡器已启用' : '均衡器旁路'}
        </button>
        <div class="seg">
          {#each MODES as m (m.id)}
            <button
              class="seg-btn"
              class:active={eq.mode === m.id}
              onclick={() => switchMode(m.id)}
            >{m.label}</button>
          {/each}
        </div>
      </div>

      <div class="grp">
        <button
          class="tool-btn"
          class:active={eq.autoGain}
          title="根据真实传递函数峰值自动预衰减，防止多频段叠加削波"
          onclick={() => scheduleSync({ ...eq!, autoGain: !eq!.autoGain }, true)}
        >
          自动增益补偿 {resp ? `(${resp.autoCompensationDb.toFixed(1)} dB)` : ''}
        </button>
        <button class="tool-btn" class:active={!!compareResp} onclick={toggleCompare} title="锁定当前响应曲线作虚线对比">
          <GitCompare size={13} /> {compareResp ? '清除对比' : '曲线对比'}
        </button>
        <button class="tool-btn" onclick={doExport} title="复制 EQ JSON"><Download size={13} /> 导出</button>
        <button class="tool-btn" onclick={() => (importOpen = !importOpen)} title="粘贴导入 EQ JSON"><Upload size={13} /> 导入</button>
        <button class="tool-btn" onclick={resetAllBands} title="全部频段归零"><RotateCcw size={13} /> 重置</button>
      </div>
    </div>

    {#if exportMsg}<div class="tip ok">{exportMsg}</div>{/if}
    {#if err}<div class="tip err">{err}</div>{/if}

    {#if importOpen}
      <div class="import-box">
        <textarea bind:value={importText} rows="3" placeholder="粘贴之前导出的 EQ JSON 配置…"></textarea>
        <div class="import-actions">
          <button class="tool-btn active" onclick={doImport} disabled={!importText.trim()}>确认导入</button>
          <button class="tool-btn" onclick={() => (importOpen = false)}>取消</button>
        </div>
      </div>
    {/if}

    <!-- 真实传递函数对数频响曲线画布 -->
    <div class="curve-card">
      <div class="curve-meta">
        <span>真实 IIR Biquad 复传递函数响应 |H(e^jω)| · 对数频率轴 (20Hz – 20kHz)</span>
        <span class="t-num">
          输出采样率 {resp?.sampleRate ?? 48000} Hz · 净前置 {resp ? `${resp.preampDb >= 0 ? '+' : ''}${resp.preampDb.toFixed(1)} dB` : '0.0 dB'}
        </span>
      </div>
      <canvas
        bind:this={canvas}
        class="eq-canvas"
        onpointerdown={onPointerDown}
        onpointermove={onPointerMove}
        onpointerup={onPointerUp}
        onwheel={onCanvasWheel}
        ondblclick={onCanvasDblClick}
      ></canvas>
      <div class="curve-hint">
        拖拽圆点调增益{eq.mode === 'parametric' ? '与中心频率' : ''} · 滚轮微调增益 · Shift+滚轮调 Q 值 · 双击圆点单段归零
      </div>
    </div>

    <!-- 选中频段精细参数面板 + 手动 Preamp -->
    {#if selBand}
      <div class="inspector">
        <div class="insp-head">
          <strong>频段 #{selectedIdx + 1} 精细调节</strong>
          <div class="grp">
            {#if eq.mode === 'parametric'}
              <button class="tool-btn" onclick={addParametricBand} disabled={eq.bands.length >= 32}>
                <Plus size={13} /> 新增频段 ({eq.bands.length}/32)
              </button>
              <button class="tool-btn" onclick={() => removeBand(selectedIdx)} disabled={eq.bands.length <= 1}>
                <Trash2 size={13} /> 删除
              </button>
            {/if}
            <button class="tool-btn" onclick={() => resetBand(selectedIdx)}>单段归零</button>
          </div>
        </div>

        <div class="insp-grid">
          <label class="ctrl">
            <span>启用状态</span>
            <button
              class="tool-btn"
              class:active={selBand.enabled}
              onclick={() => updateBand(selectedIdx, { enabled: !selBand.enabled }, true)}
            >{selBand.enabled ? '已启用' : '已旁路'}</button>
          </label>

          <label class="ctrl">
            <span>滤波器类型</span>
            <select
              value={selBand.filterType}
              onchange={(e) => updateBand(selectedIdx, { filterType: (e.currentTarget as HTMLSelectElement).value as EqFilterType }, true)}
            >
              {#each FILTER_TYPES as ft (ft.id)}
                <option value={ft.id}>{ft.label}</option>
              {/each}
            </select>
          </label>

          <label class="ctrl">
            <span>作用声道</span>
            <select
              value={selBand.channel}
              onchange={(e) => updateBand(selectedIdx, { channel: (e.currentTarget as HTMLSelectElement).value as EqBandChannel }, true)}
            >
              {#each CHANNELS as ch (ch.id)}
                <option value={ch.id}>{ch.label}</option>
              {/each}
            </select>
          </label>

          <label class="ctrl">
            <span>中心频率 (Hz)</span>
            <input
              type="number"
              min="20"
              max="20000"
              step="1"
              value={Math.round(selBand.freq)}
              onchange={(e) => updateBand(selectedIdx, { freq: Number((e.currentTarget as HTMLInputElement).value) }, true)}
            />
          </label>

          <label class="ctrl">
            <span>增益 (dB)</span>
            <input
              type="number"
              min="-18"
              max="18"
              step="0.1"
              value={Number(selBand.gain.toFixed(1))}
              onchange={(e) => updateBand(selectedIdx, { gain: Number((e.currentTarget as HTMLInputElement).value) }, true)}
            />
          </label>

          <label class="ctrl">
            <span>品质因数 Q</span>
            <input
              type="number"
              min="0.1"
              max="18"
              step="0.05"
              value={Number(selBand.q.toFixed(2))}
              onchange={(e) => updateBand(selectedIdx, { q: Number((e.currentTarget as HTMLInputElement).value) }, true)}
            />
          </label>

          <label class="ctrl">
            <span>手动前置增益 ({eq.preampDb >= 0 ? '+' : ''}{eq.preampDb.toFixed(1)} dB)</span>
            <input
              type="range"
              min="-12"
              max="12"
              step="0.5"
              value={eq.preampDb}
              oninput={(e) => scheduleSync({ ...eq!, preampDb: Number((e.currentTarget as HTMLInputElement).value) })}
            />
          </label>
        </div>
      </div>
    {/if}

    <!-- 紧凑竖向推子排（支持 5/10/15/31 段平滑横向滚动） -->
    <div class="faders-scroll" class:bypassed={!eq.enabled}>
      {#each eq.bands as b, i (i)}
        <div
          class="fader-col"
          class:selected={i === selectedIdx}
          class:muted={!b.enabled}
          onclick={() => (selectedIdx = i)}
          onkeydown={(e) => (e.key === 'Enter' || e.key === ' ') && (selectedIdx = i)}
          role="button"
          tabindex="0"
        >
          <span class="f-db t-num" class:pos={b.gain > 0.05} class:neg={b.gain < -0.05}>
            {b.gain > 0 ? '+' : ''}{b.gain.toFixed(1)}
          </span>
          <input
            class="v-range"
            type="range"
            min="-18"
            max="18"
            step="0.5"
            value={b.gain}
            aria-label={`${fmtHz(b.freq)}Hz 增益`}
            oninput={(e) => updateBand(i, { gain: Number((e.currentTarget as HTMLInputElement).value) })}
            ondblclick={() => resetBand(i)}
          />
          <span class="f-hz t-num">{fmtHz(b.freq)}</span>
          {#if b.channel !== 'stereo'}
            <span class="ch-tag">{b.channel === 'left' ? 'L' : 'R'}</span>
          {/if}
        </div>
      {/each}
    </div>
  </div>
{:else}
  <p class="loading">加载均衡器引擎参数…</p>
{/if}

<style>
  .eq-wrap {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .bar {
    display: flex;
    flex-wrap: wrap;
    justify-content: space-between;
    align-items: center;
    gap: 8px;
  }
  .grp {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
  }
  .seg {
    display: inline-flex;
    background: var(--surface-2);
    border: 1px solid var(--border);
    border-radius: var(--r-sm);
    padding: 2px;
    gap: 2px;
  }
  .seg-btn,
  .tool-btn,
  .pill {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    padding: 5px 10px;
    font-size: 12px;
    border-radius: var(--r-sm);
    border: 1px solid var(--border);
    background: var(--surface-2);
    color: var(--text-2);
    cursor: pointer;
    transition: all 0.15s;
  }
  .seg-btn {
    border: none;
    background: transparent;
    padding: 4px 9px;
  }
  .seg-btn.active,
  .tool-btn.active,
  .pill.active {
    background: var(--accent-soft);
    color: var(--accent);
    border-color: var(--accent);
    font-weight: 600;
  }
  .curve-card {
    background: var(--surface-2);
    border: 1px solid var(--border);
    border-radius: var(--r-md);
    padding: 10px 12px 8px;
  }
  .curve-meta {
    display: flex;
    justify-content: space-between;
    font-size: 11px;
    color: var(--text-3);
    margin-bottom: 6px;
    flex-wrap: wrap;
    gap: 6px;
  }
  .eq-canvas {
    width: 100%;
    height: 215px;
    display: block;
    cursor: crosshair;
    touch-action: none;
  }
  .curve-hint {
    margin-top: 4px;
    font-size: 11px;
    color: var(--text-3);
    text-align: right;
  }
  .inspector {
    background: var(--surface-2);
    border: 1px solid var(--border);
    border-radius: var(--r-md);
    padding: 10px 12px;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .insp-head {
    display: flex;
    justify-content: space-between;
    align-items: center;
    font-size: 12.5px;
  }
  .insp-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(150px, 1fr));
    gap: 10px;
  }
  .ctrl {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 11.5px;
    color: var(--text-2);
  }
  .ctrl select,
  .ctrl input[type='number'] {
    background: var(--surface);
    color: var(--text);
    border: 1px solid var(--border);
    border-radius: var(--r-sm);
    padding: 5px 8px;
    font-size: 12px;
  }
  .faders-scroll {
    display: flex;
    gap: 4px;
    overflow-x: auto;
    padding: 8px 6px 10px;
    background: var(--surface-2);
    border: 1px solid var(--border);
    border-radius: var(--r-md);
  }
  .faders-scroll.bypassed {
    opacity: 0.55;
  }
  .fader-col {
    flex: 1 0 42px;
    min-width: 42px;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 4px;
    padding: 5px 2px;
    border-radius: var(--r-sm);
    cursor: pointer;
    border: 1px solid transparent;
  }
  .fader-col.selected {
    background: var(--accent-soft);
    border-color: var(--accent);
  }
  .fader-col.muted {
    opacity: 0.45;
  }
  .v-range {
    writing-mode: vertical-lr;
    direction: rtl;
    height: 92px;
    width: 20px;
    accent-color: var(--accent);
    cursor: ns-resize;
  }
  .f-db {
    font-size: 10px;
    color: var(--text-3);
  }
  .f-db.pos {
    color: var(--accent);
    font-weight: 600;
  }
  .f-db.neg {
    color: var(--teal);
    font-weight: 600;
  }
  .f-hz {
    font-size: 10.5px;
    color: var(--text-2);
  }
  .ch-tag {
    font-size: 9px;
    padding: 0 4px;
    border-radius: 3px;
    background: var(--accent-soft);
    color: var(--accent);
  }
  .import-box {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .import-box textarea {
    width: 100%;
    background: var(--surface-2);
    color: var(--text);
    border: 1px solid var(--border);
    border-radius: var(--r-sm);
    padding: 8px;
    font-family: monospace;
    font-size: 11.5px;
  }
  .import-actions {
    display: flex;
    gap: 6px;
  }
  .tip {
    font-size: 12px;
    padding: 6px 10px;
    border-radius: var(--r-sm);
  }
  .tip.ok {
    background: rgba(16, 185, 129, 0.14);
    color: #34d399;
  }
  .tip.err {
    background: rgba(244, 63, 94, 0.14);
    color: #fb7185;
  }
  .loading {
    font-size: 12.5px;
    color: var(--text-3);
  }
</style>
