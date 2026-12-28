<script lang="ts">
  import { onMount } from 'svelte';
  import { RotateCcw } from '@lucide/svelte';
  import AudioVisualizer from '../../visualizer/AudioVisualizer.svelte';
  import type { SpectrumMode } from '../../../types/visualizer';
  import {
    audioCenterApi,
    type FftWindowType,
    type SpectrumAnalyzerConfig,
  } from '../../../services/audioCenter';

  interface Props {
    onsaved?: () => void;
  }
  let { onsaved }: Props = $props();

  let cfg = $state<SpectrumAnalyzerConfig | null>(null);
  let enabled = $state(true);
  let err = $state<string | null>(null);
  let saveTimer: ReturnType<typeof setTimeout> | null = null;

  const MODES: { id: SpectrumMode; label: string; hint: string }[] = [
    { id: 'bars', label: '柱状频谱 (Bar)', hint: '频域 48 段对数柱状能量 + 顶部峰值保持帽' },
    { id: 'line', label: '连续曲线 (Line)', hint: '频域空心霓虹 RTA 频响曲线 + 虚线峰值保持包络与频率网格' },
    { id: 'filled', label: '填充频谱 (Filled)', hint: '频域高饱和双层渐变实心山峰面积 + 半透明峰值幕布' },
    { id: 'circular', label: '圆形频谱 (Circular)', hint: '频域 360° 放射状圆环能量 + 节拍脉冲扩张' },
    { id: 'waveform', label: '实时波形 (Waveform)', hint: '时域采样近似滚动波形（按每帧新增 PCM 切片提取正/负包络 + 慢速 AGC，60fps 丝滑左滚）' },
    { id: 'stereo', label: '立体声独立 (Stereo L/R)', hint: '左右声道独立 FFT 上下镜像柱状频谱（上 L / 下 R）' },
  ];

  const activeModeHint = $derived(
    MODES.find((m) => m.id === cfg?.displayMode)?.hint ?? '',
  );

  const FFT_SIZES = [2048, 4096, 8192];

  const WINDOWS: { id: FftWindowType; label: string }[] = [
    { id: 'hann', label: 'Hann 窗' },
    { id: 'hamming', label: 'Hamming 窗' },
    { id: 'blackman', label: 'Blackman 窗' },
    { id: 'blackmanHarris', label: 'Blackman-Harris 窗' },
  ];

  const FPS_OPTIONS = [15, 30, 45, 60];

  function update(patch: Partial<SpectrumAnalyzerConfig>, immediate = false) {
    if (!cfg) return;
    const next = { ...cfg, ...patch };
    cfg = next;
    if (patch.displayMode) {
      try {
        localStorage.setItem('rustmusic-spectrum-mode', patch.displayMode);
      } catch {
        /* 忽略 */
      }
    }
    if (saveTimer) clearTimeout(saveTimer);
    saveTimer = setTimeout(async () => {
      try {
        cfg = await audioCenterApi.setSpectrumConfig(next);
        onsaved?.();
      } catch (e) {
        err = String(e);
      }
    }, immediate ? 0 : 100);
  }

  async function toggleEnabled(on: boolean) {
    enabled = on;
    await audioCenterApi.setSpectrumEnabled(on).catch((e) => (err = String(e)));
  }

  function resetColors() {
    update({ primaryColor: '', secondaryColor: '', bgOpacity: 0.12 }, true);
  }

  onMount(() => {
    Promise.all([audioCenterApi.getSpectrumConfig(), audioCenterApi.isSpectrumEnabled()])
      .then(([c, isOn]) => {
        cfg = c;
        enabled = true;
        if (!isOn) {
          void audioCenterApi.setSpectrumEnabled(true).catch(() => {});
        }
      })
      .catch((e) => (err = String(e)));
    return () => {
      if (saveTimer) clearTimeout(saveTimer);
    };
  });
</script>

{#if cfg}
  <div class="vz-wrap">
    {#if err}<div class="tip err">{err}</div>{/if}

    <!-- 实时预览舞台 -->
    <div class="subcard stage-card">
      <div class="row">
        <div>
          <h4>实时频谱与示波器预览</h4>
          <p class="hint">
            独立分析线程从真实播放 PCM 无锁采样，与音频输出线程完全解耦；UI 渲染绝不阻塞音频回调。
          </p>
        </div>
        <button
          class="pill"
          class:active={enabled}
          onclick={() => toggleEnabled(!enabled)}
        >{enabled ? '频谱分析运行中' : '频谱分析已关闭'}</button>
      </div>

      <div class="stage">
        <AudioVisualizer
          mode={cfg.displayMode as SpectrumMode}
          {enabled}
          height={146}
          primaryColor={cfg.primaryColor}
          secondaryColor={cfg.secondaryColor}
          bgOpacity={cfg.bgOpacity}
          keepBackendAlive={enabled}
        />
      </div>

      <div class="chips">
        {#each MODES as m (m.id)}
          <button
            class="chip"
            class:active={cfg.displayMode === m.id}
            onclick={() => update({ displayMode: m.id }, true)}
          >{m.label}</button>
        {/each}
      </div>
      {#if activeModeHint}
        <p class="hint">当前模式：{activeModeHint}</p>
      {/if}
    </div>

    <!-- FFT 与声学分析参数 -->
    <div class="subcard">
      <h4>FFT 引擎与频域映射参数</h4>
      <div class="opt-row">
        <div class="ctrl">
          <span>FFT 窗口点数（分辨率越高低频越精细）</span>
          <div class="chips">
            {#each FFT_SIZES as sz (sz)}
              <button class="chip" class:active={cfg.fftSize === sz} onclick={() => update({ fftSize: sz }, true)}>
                FFT {sz}
              </button>
            {/each}
          </div>
        </div>

        <div class="ctrl">
          <span>加窗函数（含相干增益归一化）</span>
          <div class="chips">
            {#each WINDOWS as w (w.id)}
              <button class="chip" class:active={cfg.window === w.id} onclick={() => update({ window: w.id }, true)}>
                {w.label}
              </button>
            {/each}
          </div>
        </div>

        <div class="ctrl">
          <span>后端分析刷新率 (FPS)</span>
          <div class="chips">
            {#each FPS_OPTIONS as fps (fps)}
              <button class="chip" class:active={cfg.fps === fps} onclick={() => update({ fps }, true)}>
                {fps} FPS
              </button>
            {/each}
          </div>
        </div>
      </div>

      <div class="sliders">
        <label class="ctrl">
          <span>频谱灵敏度 ({cfg.sensitivity.toFixed(2)}×)</span>
          <input type="range" min="0.3" max="2.5" step="0.05" value={cfg.sensitivity}
            oninput={(e) => update({ sensitivity: Number((e.currentTarget as HTMLInputElement).value) })} />
        </label>
        <label class="ctrl">
          <span>平滑度 / 衰减阻尼 ({Math.round(cfg.smoothing * 100)}%)</span>
          <input type="range" min="0" max="0.95" step="0.05" value={cfg.smoothing}
            oninput={(e) => update({ smoothing: Number((e.currentTarget as HTMLInputElement).value) })} />
        </label>
        <label class="ctrl">
          <span>dBFS 动态范围 (-{Math.round(cfg.dynamicRangeDb)} ~ 0 dBFS)</span>
          <input type="range" min="40" max="100" step="2" value={cfg.dynamicRangeDb}
            oninput={(e) => update({ dynamicRangeDb: Number((e.currentTarget as HTMLInputElement).value) })} />
        </label>
        <label class="ctrl">
          <span>最低显示频率 ({Math.round(cfg.minFreqHz)} Hz)</span>
          <input type="range" min="20" max="300" step="5" value={cfg.minFreqHz}
            oninput={(e) => update({ minFreqHz: Number((e.currentTarget as HTMLInputElement).value) })} />
        </label>
        <label class="ctrl">
          <span>最高显示频率 ({Math.round(cfg.maxFreqHz)} Hz)</span>
          <input type="range" min="4000" max="22000" step="500" value={cfg.maxFreqHz}
            oninput={(e) => update({ maxFreqHz: Number((e.currentTarget as HTMLInputElement).value) })} />
        </label>
      </div>
    </div>

    <!-- 外观渐变色与背景透明度 -->
    <div class="subcard">
      <div class="row">
        <h4>频谱色彩与背景样式</h4>
        <button class="tool-btn" onclick={resetColors}><RotateCcw size={12} /> 跟随当前主题色</button>
      </div>
      <div class="style-grid">
        <label class="color-ctrl">
          <span>渐变主色（左 / 低频）</span>
          <input type="color" value={cfg.primaryColor || '#8b88f5'}
            oninput={(e) => update({ primaryColor: (e.currentTarget as HTMLInputElement).value })} />
        </label>
        <label class="color-ctrl">
          <span>渐变辅色（右 / 高频）</span>
          <input type="color" value={cfg.secondaryColor || '#22d3ee'}
            oninput={(e) => update({ secondaryColor: (e.currentTarget as HTMLInputElement).value })} />
        </label>
        <label class="ctrl">
          <span>画布背景不透明度 ({Math.round(cfg.bgOpacity * 100)}%)</span>
          <input type="range" min="0" max="0.85" step="0.05" value={cfg.bgOpacity}
            oninput={(e) => update({ bgOpacity: Number((e.currentTarget as HTMLInputElement).value) })} />
        </label>
      </div>
    </div>
  </div>
{/if}

<style>
  .vz-wrap {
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
  .stage {
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: var(--r-sm);
    padding: 8px;
  }
  .row {
    display: flex;
    justify-content: space-between;
    align-items: flex-start;
    gap: 10px;
    flex-wrap: wrap;
  }
  h4 {
    margin: 0;
    font-size: 13.5px;
  }
  .hint {
    margin: 3px 0 0;
    font-size: 11.5px;
    color: var(--text-3);
  }
  .opt-row {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .pill,
  .chip,
  .tool-btn {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    padding: 5px 10px;
    font-size: 12px;
    border-radius: var(--r-sm);
    border: 1px solid var(--border);
    background: var(--surface);
    color: var(--text-2);
    cursor: pointer;
  }
  .pill.active,
  .chip.active {
    background: var(--accent-soft);
    color: var(--accent);
    border-color: var(--accent);
    font-weight: 600;
  }
  .sliders {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(210px, 1fr));
    gap: 10px 14px;
  }
  .style-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(180px, 1fr));
    gap: 12px;
    align-items: center;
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
  .color-ctrl {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    font-size: 12px;
    color: var(--text-2);
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: var(--r-sm);
    padding: 6px 10px;
  }
  .color-ctrl input[type='color'] {
    width: 30px;
    height: 24px;
    border: none;
    background: transparent;
    cursor: pointer;
  }
  .tip.err {
    font-size: 12px;
    padding: 6px 10px;
    border-radius: var(--r-sm);
    background: rgba(244, 63, 94, 0.14);
    color: #fb7185;
  }
</style>
