<script lang="ts">
  import { onMount } from 'svelte';
  import {
    audioCenterApi,
    type FadeCurve,
    type PlaybackTransitionSettings,
  } from '../../../services/audioCenter';

  interface Props {
    onsaved?: () => void;
  }
  let { onsaved }: Props = $props();

  let cfg = $state<PlaybackTransitionSettings | null>(null);
  let encDelay = $state(0);
  let encPadding = $state(0);
  let cfLive = $state(false);
  let err = $state<string | null>(null);
  let saveTimer: ReturnType<typeof setTimeout> | null = null;

  const CURVES: { id: FadeCurve; label: string; desc: string }[] = [
    { id: 'linear', label: 'Linear (线性)', desc: '均匀斜坡，适合同相关信号' },
    { id: 'equalPower', label: 'Equal Power (等功率)', desc: 'sin/cos 曲线，交叉中点能量恒定无塌陷（推荐）' },
    { id: 'exponential', label: 'Exponential (指数)', desc: '慢起急收，尾音渐弱自然' },
    { id: 'logarithmic', label: 'Logarithmic (对数)', desc: '快速建立响度感知' },
  ];

  function evalFadeIn(curve: FadeCurve, t: number): number {
    const x = Math.max(0, Math.min(1, t));
    switch (curve) {
      case 'linear': return x;
      case 'equalPower': return Math.sin((x * Math.PI) / 2);
      case 'exponential': return x * x;
      case 'logarithmic': return Math.sqrt(1 - (1 - x) * (1 - x)) * 0.5 + Math.sqrt(x) * 0.5;
    }
  }

  function evalFadeOut(curve: FadeCurve, t: number): number {
    const x = Math.max(0, Math.min(1, t));
    switch (curve) {
      case 'linear': return 1 - x;
      case 'equalPower': return Math.cos((x * Math.PI) / 2);
      case 'exponential': return (1 - x) * (1 - x);
      case 'logarithmic': return evalFadeIn('logarithmic', 1 - x);
    }
  }

  function curvePath(curve: FadeCurve, kind: 'in' | 'out'): string {
    const pts: string[] = [];
    for (let i = 0; i <= 40; i++) {
      const t = i / 40;
      const g = kind === 'in' ? evalFadeIn(curve, t) : evalFadeOut(curve, t);
      const x = 8 + t * 224;
      const y = 76 - g * 64;
      pts.push(`${i === 0 ? 'M' : 'L'}${x.toFixed(1)},${y.toFixed(1)}`);
    }
    return pts.join(' ');
  }

  async function loadAll() {
    try {
      const [t, pipe] = await Promise.all([
        audioCenterApi.getTransitionSettings(),
        audioCenterApi.getAudioPipelineStatus().catch(() => null),
      ]);
      cfg = t;
      if (pipe) {
        encDelay = pipe.gaplessEncoderDelay;
        encPadding = pipe.gaplessEncoderPadding;
        cfLive = pipe.crossfadeActiveNow;
      }
    } catch (e) {
      err = String(e);
    }
  }

  function update(patch: Partial<PlaybackTransitionSettings>, immediate = false) {
    if (!cfg) return;
    const next = { ...cfg, ...patch };
    cfg = next;
    if (saveTimer) clearTimeout(saveTimer);
    saveTimer = setTimeout(async () => {
      try {
        cfg = await audioCenterApi.setTransitionSettings(next);
        onsaved?.();
      } catch (e) {
        err = String(e);
      }
    }, immediate ? 0 : 120);
  }

  onMount(() => {
    void loadAll();
    return () => {
      if (saveTimer) clearTimeout(saveTimer);
    };
  });
</script>

{#if cfg}
  <div class="tr-wrap">
    {#if err}<div class="tip err">{err}</div>{/if}

    <!-- 1. Gapless Playback（独立于 Crossfade） -->
    <div class="subcard">
      <div class="row">
        <div>
          <h4>无缝播放（Gapless Playback）</h4>
          <p class="hint">
            自动裁切 MP3（LAME/Xing）/ AAC（iTunSMPB）编码器首尾静音填充，并在换曲时零缓冲清空连续输出 PCM。
            <strong>与交叉淡化完全独立：不会强行让两首歌重叠。</strong>
          </p>
        </div>
        <button
          class="pill"
          class:active={cfg.gaplessEnabled}
          onclick={() => update({ gaplessEnabled: !cfg!.gaplessEnabled }, true)}
        >{cfg.gaplessEnabled ? '已启用' : '已关闭'}</button>
      </div>
      <div class="meta-line t-num">
        当前音频解码层裁切信息：起始编码延迟 <strong>{encDelay}</strong> 帧 · 尾部填充 <strong>{encPadding}</strong> 帧
      </div>
    </div>

    <!-- 2. Crossfade（双音频流同步交叉淡化） -->
    <div class="subcard">
      <div class="row">
        <div>
          <h4>
            双音频流交叉淡化（Crossfade）
            {#if cfLive}<span class="live-badge">正在混音过渡</span>{/if}
          </h4>
          <p class="hint">
            当前曲目渐弱的同时提前启动下一曲解码，两路 PCM 在重叠窗口内按选定包络曲线同步实时混合。
          </p>
        </div>
        <button
          class="pill"
          class:active={cfg.crossfadeEnabled}
          onclick={() => update({ crossfadeEnabled: !cfg!.crossfadeEnabled }, true)}
        >{cfg.crossfadeEnabled ? '已启用' : '已关闭'}</button>
      </div>

      <div class="cf-grid" class:dim={!cfg.crossfadeEnabled}>
        <div class="cf-controls">
          <label class="ctrl">
            <span>自动连播重叠时长（{(cfg.crossfadeMs / 1000).toFixed(1)} 秒）</span>
            <input type="range" min="300" max="12000" step="100" value={cfg.crossfadeMs}
              oninput={(e) => update({ crossfadeMs: Number((e.currentTarget as HTMLInputElement).value) })} />
          </label>

          <div class="ctrl">
            <span>交叉淡化包络曲线</span>
            <div class="chips">
              {#each CURVES as c (c.id)}
                <button
                  class="chip"
                  class:active={cfg.crossfadeCurve === c.id}
                  title={c.desc}
                  onclick={() => update({ crossfadeCurve: c.id }, true)}
                >{c.label}</button>
              {/each}
            </div>
          </div>

          <label class="chk">
            <input type="checkbox" checked={cfg.crossfadeOnManualSkip}
              onchange={(e) => update({ crossfadeOnManualSkip: (e.currentTarget as HTMLInputElement).checked }, true)} />
            <span>用户手动切歌（下一首 / 上一首 / 选曲）时也执行短交叉淡化</span>
          </label>

          {#if cfg.crossfadeOnManualSkip}
            <label class="ctrl">
              <span>手动切歌交叉时长（{cfg.manualCrossfadeMs} ms）</span>
              <input type="range" min="100" max="4000" step="50" value={cfg.manualCrossfadeMs}
                oninput={(e) => update({ manualCrossfadeMs: Number((e.currentTarget as HTMLInputElement).value) })} />
            </label>
          {/if}
        </div>

        <div class="svg-box">
          <span class="svg-title">数学包络预览（{cfg.crossfadeCurve}）</span>
          <svg viewBox="0 0 240 86" class="curve-svg">
            <line x1="8" y1="76" x2="232" y2="76" stroke="rgba(148,163,184,0.25)" stroke-width="1" />
            <line x1="8" y1="12" x2="232" y2="12" stroke="rgba(148,163,184,0.16)" stroke-dasharray="3,3" stroke-width="1" />
            <path d={curvePath(cfg.crossfadeCurve, 'out')} fill="none" stroke="#f43f5e" stroke-width="2.2" />
            <path d={curvePath(cfg.crossfadeCurve, 'in')} fill="none" stroke="#34d399" stroke-width="2.2" />
          </svg>
          <div class="legend">
            <span class="leg out">上一曲淡出</span>
            <span class="leg in">下一曲淡入</span>
          </div>
        </div>
      </div>
    </div>

    <!-- 3. PCM 动作淡入淡出 -->
    <div class="subcard">
      <div class="row">
        <div>
          <h4>PCM 级淡入淡出（Fade In / Fade Out）</h4>
          <p class="hint">
            直接作用于音频帧的平滑包络（绝不改动界面音量滑块），消除暂停、恢复、停止与首尾切点产生的直流阶跃咔哒声。
          </p>
        </div>
        <button
          class="pill"
          class:active={cfg.fadeEnabled}
          onclick={() => update({ fadeEnabled: !cfg!.fadeEnabled }, true)}
        >{cfg.fadeEnabled ? '已启用' : '已关闭'}</button>
      </div>

      <div class="ctrl" class:dim={!cfg.fadeEnabled}>
        <span>动作淡化曲线</span>
        <div class="chips">
          {#each CURVES as c (c.id)}
            <button
              class="chip"
              class:active={cfg.fadeCurve === c.id}
              onclick={() => update({ fadeCurve: c.id }, true)}
            >{c.label}</button>
          {/each}
        </div>
      </div>

      <div class="sliders" class:dim={!cfg.fadeEnabled}>
        <label class="ctrl">
          <span>暂停时淡出 ({cfg.pauseFadeOutMs} ms)</span>
          <input type="range" min="0" max="2000" step="20" value={cfg.pauseFadeOutMs}
            oninput={(e) => update({ pauseFadeOutMs: Number((e.currentTarget as HTMLInputElement).value) })} />
        </label>
        <label class="ctrl">
          <span>恢复播放淡入 ({cfg.resumeFadeInMs} ms)</span>
          <input type="range" min="0" max="2000" step="20" value={cfg.resumeFadeInMs}
            oninput={(e) => update({ resumeFadeInMs: Number((e.currentTarget as HTMLInputElement).value) })} />
        </label>
        <label class="ctrl">
          <span>主动停止淡出 ({cfg.stopFadeOutMs} ms)</span>
          <input type="range" min="0" max="2000" step="20" value={cfg.stopFadeOutMs}
            oninput={(e) => update({ stopFadeOutMs: Number((e.currentTarget as HTMLInputElement).value) })} />
        </label>
        <label class="ctrl">
          <span>歌曲开始淡入 ({cfg.trackStartFadeInMs} ms)</span>
          <input type="range" min="0" max="5000" step="50" value={cfg.trackStartFadeInMs}
            oninput={(e) => update({ trackStartFadeInMs: Number((e.currentTarget as HTMLInputElement).value) })} />
        </label>
        <label class="ctrl">
          <span>歌曲自然结束淡出 ({cfg.trackEndFadeOutMs} ms)</span>
          <input type="range" min="0" max="5000" step="50" value={cfg.trackEndFadeOutMs}
            oninput={(e) => update({ trackEndFadeOutMs: Number((e.currentTarget as HTMLInputElement).value) })} />
        </label>
      </div>
    </div>
  </div>
{/if}

<style>
  .tr-wrap {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .subcard {
    background: var(--surface-2);
    border: 1px solid var(--border);
    border-radius: var(--r-md);
    padding: 12px;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .row {
    display: flex;
    justify-content: space-between;
    align-items: flex-start;
    gap: 10px;
  }
  h4 {
    margin: 0;
    font-size: 13.5px;
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .live-badge {
    font-size: 10.5px;
    padding: 1px 7px;
    border-radius: 99px;
    background: rgba(16, 185, 129, 0.16);
    color: #34d399;
  }
  .hint {
    margin: 3px 0 0;
    font-size: 11.5px;
    color: var(--text-3);
    line-height: 1.45;
  }
  .meta-line {
    font-size: 11.5px;
    color: var(--text-2);
    padding: 6px 10px;
    background: var(--surface);
    border-radius: var(--r-sm);
    border: 1px solid var(--border);
  }
  .pill,
  .chip {
    padding: 5px 11px;
    font-size: 12px;
    border-radius: var(--r-sm);
    border: 1px solid var(--border);
    background: var(--surface);
    color: var(--text-2);
    cursor: pointer;
    flex-shrink: 0;
  }
  .pill.active,
  .chip.active {
    background: var(--accent-soft);
    color: var(--accent);
    border-color: var(--accent);
    font-weight: 600;
  }
  .cf-grid {
    display: grid;
    grid-template-columns: 1fr 240px;
    gap: 14px;
    align-items: start;
  }
  @media (max-width: 720px) {
    .cf-grid {
      grid-template-columns: 1fr;
    }
  }
  .cf-controls {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .svg-box {
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: var(--r-sm);
    padding: 8px;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .svg-title {
    font-size: 11px;
    color: var(--text-3);
  }
  .curve-svg {
    width: 100%;
    height: 86px;
  }
  .legend {
    display: flex;
    justify-content: space-between;
    font-size: 10.5px;
  }
  .leg.out {
    color: #fb7185;
  }
  .leg.in {
    color: #34d399;
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .sliders {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(210px, 1fr));
    gap: 10px 14px;
  }
  .ctrl {
    display: flex;
    flex-direction: column;
    gap: 5px;
    font-size: 11.5px;
    color: var(--text-2);
  }
  .ctrl input[type='range'] {
    accent-color: var(--accent);
  }
  .chk {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 12px;
    color: var(--text-2);
    cursor: pointer;
  }
  .dim {
    opacity: 0.5;
  }
  .tip.err {
    font-size: 12px;
    padding: 6px 10px;
    border-radius: var(--r-sm);
    background: rgba(244, 63, 94, 0.14);
    color: #fb7185;
  }
</style>
