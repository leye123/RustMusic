<script lang="ts">
  import { onMount } from 'svelte';
  import { RefreshCw, Cpu, CheckCircle2, Info, Save, ArrowRight } from '@lucide/svelte';
  import {
    audioCenterApi,
    type AudioOutputMode,
    type AudioPipelineStatus,
    type OutputSettings,
    type PlatformBackendCapability,
    type ResampleQuality,
    type RichOutputDevice,
  } from '../../../services/audioCenter';

  interface Props {
    onsaved?: () => void;
    ondeviceswitched?: () => void;
  }
  let { onsaved, ondeviceswitched }: Props = $props();

  let devices = $state<RichOutputDevice[]>([]);
  let settings = $state<OutputSettings | null>(null);
  let caps = $state<PlatformBackendCapability[]>([]);
  let pipe = $state<AudioPipelineStatus | null>(null);
  let switching = $state(false);
  let notice = $state<string | null>(null);
  let err = $state<string | null>(null);

  const SAMPLE_RATES: { rate: number; label: string }[] = [
    { rate: 0, label: '跟随设备默认' },
    { rate: 1, label: '智能跟随源文件' },
    { rate: 44100, label: '44.1 kHz' },
    { rate: 48000, label: '48 kHz' },
    { rate: 88200, label: '88.2 kHz' },
    { rate: 96000, label: '96 kHz' },
    { rate: 176400, label: '176.4 kHz' },
    { rate: 192000, label: '192 kHz' },
  ];

  const QUALITIES: { id: ResampleQuality; label: string; desc: string }[] = [
    { id: 'fastLinear', label: '快速线性', desc: '极低 CPU 占用，1 帧群延迟' },
    { id: 'balanced32', label: '均衡 32-Tap Sinc', desc: 'Kaiser 窗 -68 dB 阻带' },
    { id: 'high64', label: '高精度 64-Tap Sinc', desc: '推荐默认，-81 dB 阻带' },
    { id: 'ultra128', label: '母带 128-Tap Sinc', desc: '256 相位超低混叠，> 100 dB 阻带' },
  ];

  function fmtSr(sr: number): string {
    if (!sr) return '—';
    return sr >= 1000 ? `${(sr / 1000).toFixed(sr % 1000 === 0 ? 0 : 1)} kHz` : `${sr} Hz`;
  }

  async function loadAll() {
    err = null;
    try {
      const [devs, outCfg, backendCaps, status] = await Promise.all([
        audioCenterApi.listRichOutputDevices(),
        audioCenterApi.getOutputSettings(),
        audioCenterApi.getPlatformOutputCapabilities(),
        audioCenterApi.getAudioPipelineStatus().catch(() => null),
      ]);
      devices = devs;
      settings = outCfg;
      caps = backendCaps;
      pipe = status;
    } catch (e) {
      err = String(e);
    }
  }

  async function applyOutput(patch: Partial<OutputSettings>) {
    if (!settings) return;
    switching = true;
    err = null;
    notice = null;
    const next = { ...settings, ...patch };
    try {
      const res = await audioCenterApi.setOutputSettings(next);
      settings = res.settings;
      pipe = await audioCenterApi.getAudioPipelineStatus().catch(() => pipe);
      ondeviceswitched?.();
      onsaved?.();
      notice = `输出流已切换：${res.device.name} (${pipe?.outputMode ?? ''}, ${fmtSr(pipe?.outputSampleRate ?? 0)})`;
    } catch (e) {
      err = String(e);
      settings = await audioCenterApi.getOutputSettings().catch(() => settings);
      pipe = await audioCenterApi.getAudioPipelineStatus().catch(() => pipe);
    } finally {
      switching = false;
    }
  }

  async function saveProfileForCurrentDevice() {
    if (!pipe?.outputDeviceId) return;
    err = null;
    try {
      await audioCenterApi.saveDeviceAudioProfile(pipe.outputDeviceId);
      notice = `已将当前 EQ、音效、声道与输出配置保存为设备「${pipe.outputDeviceName}」专属档案，下次切回该设备时自动恢复`;
    } catch (e) {
      err = String(e);
    }
  }

  onMount(() => {
    let alive = true;
    void loadAll();
    const timer = setInterval(async () => {
      try {
        const s = await audioCenterApi.getAudioPipelineStatus();
        if (alive) pipe = s;
      } catch {
        /* 忽略 */
      }
    }, 600);
    return () => {
      alive = false;
      clearInterval(timer);
    };
  });
</script>

<div class="out-wrap">
  {#if notice}<div class="tip ok">{notice}</div>{/if}
  {#if err}<div class="tip err">{err}</div>{/if}

  <!-- 1. 完整实时音频处理信号链路状态（严格区分源文件规格 vs 硬件输出规格） -->
  {#if pipe}
    <div class="subcard">
      <div class="row">
        <div>
          <h4>实时音频信号链路拓扑</h4>
          <p class="hint">严格区分「音频源文件原始参数」与「最终硬件输出参数」，不伪装重采样后的输出规格。</p>
        </div>
        <div class="perf-pills t-num">
          <span class="p-pill"><Cpu size={12} /> 回调 {pipe.telemetry.callbackProcessUs.toFixed(0)} µs ({pipe.telemetry.realtimeCpuPct.toFixed(1)}%)</span>
          <span class="p-pill">缓冲 {pipe.bufferFillPct.toFixed(0)}%</span>
          <span class="p-pill">链路延迟 {pipe.totalLatencyMs.toFixed(1)} ms</span>
        </div>
      </div>

      <div class="chain-flow">
        <div class="node">
          <span class="n-tag">1. 源文件原始规格</span>
          <strong>{pipe.sourceCodec || '空闲 / 待播'}</strong>
          <span class="n-sub t-num">
            {pipe.sourceSampleRate ? `${fmtSr(pipe.sourceSampleRate)} · ${pipe.sourceBitsPerSample || 16}-bit` : '未解码'}
          </span>
          <span class="n-sub">{pipe.sourceChannelLayout}</span>
        </div>

        <ArrowRight size={15} class="arrow" />

        <div class="node">
          <span class="n-tag">2. DSP 实时处理链</span>
          <strong>
            {pipe.eqEnabled ? `EQ (${pipe.eqBandCount}段)` : 'EQ 旁路'}
            · 音效 {pipe.activeEffects.length} 项
          </strong>
          <span class="n-sub t-num">
            ReplayGain：{pipe.replaygainMode === 'off' ? '关闭' : `${pipe.replaygainAppliedDb >= 0 ? '+' : ''}${pipe.replaygainAppliedDb.toFixed(2)} dB (${pipe.replaygainSource})`}
          </span>
          <span class="n-sub">
            {pipe.resamplingActive ? `重采样已启用 (${pipe.resampleQuality})` : '采样率直通（零重采样）'}
          </span>
        </div>

        <ArrowRight size={15} class="arrow" />

        <div class="node out">
          <span class="n-tag">3. 硬件输出规格</span>
          <strong>{pipe.outputDeviceName || '系统默认设备'}</strong>
          <span class="n-sub t-num">
            {fmtSr(pipe.outputSampleRate)} · {pipe.outputChannels} ch · {pipe.outputSampleFormat}
          </span>
          <span class="n-sub">{pipe.outputMode}</span>
        </div>
      </div>
    </div>
  {/if}

  <!-- 2. 输出模式与平台能力矩阵 -->
  {#if settings}
    <div class="subcard">
      <div class="row">
        <div>
          <h4>输出模式与高级驱动能力</h4>
          <p class="hint">Windows 支持 WASAPI 共享模式与原生硬件独占直通模式（绕过系统混音器）。</p>
        </div>
        <div class="chips">
          <button
            class="chip"
            class:active={settings.outputMode === 'shared'}
            disabled={switching}
            onclick={() => applyOutput({ outputMode: 'shared' as AudioOutputMode })}
          >WASAPI 共享模式</button>
          {#if caps.some((c) => c.id === 'wasapiExclusive' && c.supported)}
            <button
              class="chip"
              class:active={settings.outputMode === 'wasapiExclusive'}
              disabled={switching}
              onclick={() => applyOutput({ outputMode: 'wasapiExclusive' as AudioOutputMode })}
            >WASAPI 独占硬件直通</button>
          {/if}
        </div>
      </div>

      <div class="cap-list">
        {#each caps as c (c.id)}
          <div class="cap-row" class:unsupported={!c.supported}>
            <span class="cap-status">
              {#if c.supported}<CheckCircle2 size={13} />{:else}<Info size={13} />{/if}
            </span>
            <div>
              <strong>{c.name}</strong>
              <span class="cap-badge">{c.supported ? '已原生支持' : '未内置'}</span>
              <p>{c.reason}</p>
            </div>
          </div>
        {/each}
      </div>
    </div>

    <!-- 3. 重采样与输出采样率配置 -->
    <div class="subcard">
      <h4>输出采样率与多相 Sinc 重采样质量</h4>
      <div class="ctrl">
        <span>目标输出采样率（共享模式下由 Windows 混音器决定；独占模式可直接切换声卡硬件时钟）</span>
        <div class="chips">
          {#each SAMPLE_RATES as sr (sr.rate)}
            <button
              class="chip"
              class:active={settings.targetSampleRate === sr.rate}
              disabled={switching}
              onclick={() => applyOutput({ targetSampleRate: sr.rate })}
            >{sr.label}</button>
          {/each}
        </div>
      </div>

      <div class="ctrl">
        <span>重采样插值滤波器质量</span>
        <div class="q-grid">
          {#each QUALITIES as q (q.id)}
            <button
              class="q-card"
              class:active={settings.resampleQuality === q.id}
              disabled={switching}
              onclick={() => applyOutput({ resampleQuality: q.id })}
            >
              <strong>{q.label}</strong>
              <span>{q.desc}</span>
            </button>
          {/each}
        </div>
      </div>
    </div>

    <!-- 4. 系统可用输出设备卡片列表 -->
    <div class="subcard">
      <div class="row">
        <div>
          <h4>系统音频输出设备（{devices.length} 台在线）</h4>
          <p class="hint">设备拔出时在 250ms 内自动切回系统默认并续播，重新插回后自动无感恢复首选设备。</p>
        </div>
        <div class="chips">
          <button class="tool-btn" onclick={saveProfileForCurrentDevice} disabled={!pipe?.outputDeviceId}>
            <Save size={13} /> 保存当前设备专属配置档案
          </button>
          <button class="tool-btn" onclick={loadAll} disabled={switching}>
            <RefreshCw size={13} /> 刷新设备
          </button>
        </div>
      </div>

      <div class="dev-list">
        <button
          class="dev-card"
          class:active={settings.deviceId === ''}
          disabled={switching}
          onclick={() => applyOutput({ deviceId: '' })}
        >
          <div class="d-top">
            <strong>跟随系统默认输出设备</strong>
            <span class="d-tag">自动路由</span>
          </div>
          <span class="d-sub">随 Windows 默认播放设备自动切换</span>
        </button>

        {#each devices as dev (dev.id)}
          <button
            class="dev-card"
            class:active={settings.deviceId === dev.id || (settings.deviceId === '' && pipe?.outputDeviceId === dev.id)}
            disabled={switching}
            onclick={() => applyOutput({ deviceId: dev.id })}
          >
            <div class="d-top">
              <strong>{dev.name}</strong>
              <div class="d-badges">
                {#if dev.isDefault}<span class="d-tag">系统默认</span>{/if}
                <span class="d-tag online">{dev.status === 'online' ? '在线' : dev.status}</span>
              </div>
            </div>
            <div class="d-sub">
              {dev.deviceType} · {dev.interfaceType} · 最高 {dev.maxChannels} 声道 · 默认 {fmtSr(dev.defaultSampleRate)}
            </div>
            <div class="d-rates t-num">
              支持采样率：{dev.supportedSampleRates.map(fmtSr).join(' / ')} · 格式：{dev.supportedFormats.join(' / ')}
            </div>
          </button>
        {/each}
      </div>
    </div>
  {/if}
</div>

<style>
  .out-wrap {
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
  .perf-pills {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .p-pill {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 3px 8px;
    font-size: 11px;
    border-radius: 99px;
    background: var(--surface);
    border: 1px solid var(--border);
    color: var(--text-2);
  }
  .chain-flow {
    display: grid;
    grid-template-columns: 1fr auto 1fr auto 1fr;
    align-items: center;
    gap: 8px;
  }
  @media (max-width: 720px) {
    .chain-flow {
      grid-template-columns: 1fr;
    }
  }
  .node {
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: var(--r-sm);
    padding: 9px 10px;
    display: flex;
    flex-direction: column;
    gap: 3px;
  }
  .node.out {
    border-color: var(--accent);
  }
  .n-tag {
    font-size: 10px;
    color: var(--accent);
    font-weight: 600;
    text-transform: uppercase;
  }
  .node strong {
    font-size: 12.5px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .n-sub {
    font-size: 11px;
    color: var(--text-3);
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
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
  .chip.active {
    background: var(--accent-soft);
    color: var(--accent);
    border-color: var(--accent);
    font-weight: 600;
  }
  .cap-list {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .cap-row {
    display: flex;
    gap: 8px;
    padding: 7px 9px;
    border-radius: var(--r-sm);
    background: var(--surface);
    border: 1px solid var(--border);
    font-size: 11.5px;
  }
  .cap-row.unsupported {
    opacity: 0.78;
  }
  .cap-status {
    color: #34d399;
    margin-top: 2px;
  }
  .cap-row.unsupported .cap-status {
    color: #fbbf24;
  }
  .cap-row p {
    margin: 2px 0 0;
    color: var(--text-3);
    line-height: 1.4;
  }
  .cap-badge {
    margin-left: 6px;
    font-size: 10px;
    padding: 1px 6px;
    border-radius: 99px;
    background: var(--surface-2);
    color: var(--text-2);
  }
  .ctrl {
    display: flex;
    flex-direction: column;
    gap: 6px;
    font-size: 11.5px;
    color: var(--text-2);
  }
  .q-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(175px, 1fr));
    gap: 8px;
  }
  .q-card {
    text-align: left;
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: var(--r-sm);
    padding: 8px 10px;
    display: flex;
    flex-direction: column;
    gap: 3px;
    cursor: pointer;
    color: var(--text);
  }
  .q-card.active {
    border-color: var(--accent);
    background: var(--accent-soft);
  }
  .q-card strong {
    font-size: 12px;
  }
  .q-card span {
    font-size: 11px;
    color: var(--text-3);
  }
  .dev-list {
    display: flex;
    flex-direction: column;
    gap: 7px;
  }
  .dev-card {
    text-align: left;
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: var(--r-sm);
    padding: 9px 11px;
    display: flex;
    flex-direction: column;
    gap: 4px;
    cursor: pointer;
    color: var(--text);
  }
  .dev-card.active {
    border-color: var(--accent);
    box-shadow: 0 0 0 1px var(--accent-soft);
  }
  .d-top {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 8px;
  }
  .d-badges {
    display: flex;
    gap: 4px;
  }
  .d-tag {
    font-size: 10px;
    padding: 1px 6px;
    border-radius: 99px;
    background: var(--accent-soft);
    color: var(--accent);
  }
  .d-tag.online {
    background: rgba(16, 185, 129, 0.16);
    color: #34d399;
  }
  .d-sub {
    font-size: 11.5px;
    color: var(--text-2);
  }
  .d-rates {
    font-size: 10.5px;
    color: var(--text-3);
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
</style>
