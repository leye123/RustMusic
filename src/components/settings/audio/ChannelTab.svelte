<script lang="ts">
  import { onMount } from 'svelte';
  import { RotateCcw, VolumeX, Volume2 } from '@lucide/svelte';
  import {
    audioCenterApi,
    type AudioPipelineStatus,
    type ChannelOutputMode,
    type ChannelSettings,
    type DownmixMode,
  } from '../../../services/audioCenter';

  interface Props {
    onsaved?: () => void;
  }
  let { onsaved }: Props = $props();

  let ch = $state<ChannelSettings | null>(null);
  let pipe = $state<AudioPipelineStatus | null>(null);
  let err = $state<string | null>(null);
  let saveTimer: ReturnType<typeof setTimeout> | null = null;

  const MODES: { id: ChannelOutputMode; label: string }[] = [
    { id: 'stereo', label: '立体声 (Stereo)' },
    { id: 'mono', label: '单声道合并 (Mono)' },
    { id: 'leftOnly', label: '仅左声道' },
    { id: 'rightOnly', label: '仅右声道' },
    { id: 'swapLr', label: '左右声道交换' },
  ];

  const DOWNMIX_MODES: { id: DownmixMode; label: string; desc: string }[] = [
    { id: 'ituBs775', label: 'ITU-R BS.775-3 标准', desc: 'C = -3dB，环绕 = -3dB，LFE 默认静音防低频过载' },
    { id: 'cinemaFold', label: '影院环绕下混', desc: 'C = -3dB，环绕 = -6dB，LFE 轻混 -12dB' },
    { id: 'customMatrix', label: '自定义 2×8 声道矩阵', desc: '手动精细配置 8 个输入声道到左右输出的混音权重' },
  ];

  const CH_LABELS = ['L', 'R', 'C', 'LFE', 'Ls', 'Rs', 'Lrs', 'Rrs'];

  function toDbMeterPct(lin: number): number {
    if (lin <= 0.0005) return 0;
    const db = 20 * Math.log10(Math.min(1.5, lin));
    return Math.max(0, Math.min(100, ((db + 60) / 60) * 100));
  }

  function fmtDb(lin: number): string {
    if (lin <= 0.0005) return '-∞ dB';
    return `${(20 * Math.log10(lin)).toFixed(1)} dB`;
  }

  function update(patch: Partial<ChannelSettings>, immediate = false) {
    if (!ch) return;
    const next = { ...ch, ...patch };
    ch = next;
    if (saveTimer) clearTimeout(saveTimer);
    saveTimer = setTimeout(async () => {
      try {
        ch = await audioCenterApi.setChannelSettings(next);
        onsaved?.();
      } catch (e) {
        err = String(e);
      }
    }, immediate ? 0 : 80);
  }

  function updateMatrix(side: 'left' | 'right', idx: number, val: number) {
    if (!ch) return;
    const arr = side === 'left' ? [...ch.customLeft] : [...ch.customRight];
    arr[idx] = Math.max(-2, Math.min(2, Number.isFinite(val) ? val : 0));
    update(side === 'left' ? { customLeft: arr } : { customRight: arr }, false);
  }

  function resetAll() {
    update(
      {
        enabled: true,
        balance: 0,
        mode: 'stereo',
        muteLeft: false,
        muteRight: false,
        gainLeftDb: 0,
        gainRightDb: 0,
        downmixMode: 'ituBs775',
        centerMixDb: -3,
        surroundMixDb: -3,
        lfeMixDb: -60,
        normalizeDownmix: true,
      },
      true,
    );
  }

  onMount(() => {
    let alive = true;
    audioCenterApi
      .getChannelSettings()
      .then((c) => {
        if (alive) ch = c;
      })
      .catch((e) => (err = String(e)));

    const poll = async () => {
      try {
        const s = await audioCenterApi.getAudioPipelineStatus();
        if (alive) pipe = s;
      } catch {
        /* 忽略 */
      }
    };
    void poll();
    const timer = setInterval(() => void poll(), 90);
    return () => {
      alive = false;
      clearInterval(timer);
      if (saveTimer) clearTimeout(saveTimer);
    };
  });
</script>

{#if ch}
  <div class="ch-wrap">
    {#if err}<div class="tip err">{err}</div>{/if}

    <!-- 实时声道拓扑与左右声道 VU 电平表 -->
    <div class="subcard">
      <div class="row">
        <div>
          <h4>实时声道状态与电平表</h4>
          <p class="hint">
            {#if pipe}
              输入：<strong>{pipe.sourceChannels} 声道</strong>（{pipe.sourceChannelLayout || '2.0 Stereo'}） →
              输出：<strong>{pipe.outputChannels} 声道</strong>
              {#if pipe.channelDownmixed}
                <span class="tag">已启用多声道下混</span>
              {/if}
            {:else}
              读取音频引擎声道拓扑…
            {/if}
          </p>
        </div>
        <button class="tool-btn" onclick={resetAll}><RotateCcw size={13} /> 重置声道</button>
      </div>

      <div class="meters">
        <div class="meter-row">
          <span class="m-ch">L</span>
          <div class="m-bar">
            <div class="m-rms" style="width:{toDbMeterPct(pipe?.telemetry.rmsLeft ?? 0)}%"></div>
            <div class="m-peak" style="left:{toDbMeterPct(pipe?.telemetry.peakLeft ?? 0)}%"></div>
          </div>
          <span class="m-db t-num">{fmtDb(pipe?.telemetry.peakLeft ?? 0)}</span>
        </div>
        <div class="meter-row">
          <span class="m-ch">R</span>
          <div class="m-bar">
            <div class="m-rms r" style="width:{toDbMeterPct(pipe?.telemetry.rmsRight ?? 0)}%"></div>
            <div class="m-peak" style="left:{toDbMeterPct(pipe?.telemetry.peakRight ?? 0)}%"></div>
          </div>
          <span class="m-db t-num">{fmtDb(pipe?.telemetry.peakRight ?? 0)}</span>
        </div>
      </div>
    </div>

    <!-- 左右声道平衡、输出路由与独立声道增益 -->
    <div class="subcard">
      <div class="row">
        <h4>声道平衡与输出路由</h4>
        <button
          class="tool-btn"
          class:active={ch.enabled}
          onclick={() => update({ enabled: !ch!.enabled }, true)}
        >{ch.enabled ? '声道处理已启用' : '直通旁路'}</button>
      </div>

      <div class="chips" class:dim={!ch.enabled}>
        {#each MODES as m (m.id)}
          <button
            class="chip"
            class:active={ch.mode === m.id}
            onclick={() => update({ mode: m.id }, true)}
          >{m.label}</button>
        {/each}
      </div>

      <div class="bal-box" class:dim={!ch.enabled}>
        <div class="bal-head">
          <span>左右声道平衡（{ch.balance === 0 ? '居中 0%' : ch.balance < 0 ? `偏左 ${Math.round(-ch.balance * 100)}%` : `偏右 ${Math.round(ch.balance * 100)}%`}）</span>
          <button class="link-btn" onclick={() => update({ balance: 0 }, true)}>居中归零</button>
        </div>
        <div class="bal-slider">
          <span>L</span>
          <input type="range" min="-1" max="1" step="0.02" value={ch.balance}
            oninput={(e) => update({ balance: Number((e.currentTarget as HTMLInputElement).value) })} />
          <span>R</span>
        </div>
      </div>

      <div class="lr-grid" class:dim={!ch.enabled}>
        <div class="lr-card">
          <div class="lr-head">
            <strong>左声道 (Left)</strong>
            <button
              class="mute-btn"
              class:muted={ch.muteLeft}
              onclick={() => update({ muteLeft: !ch!.muteLeft }, true)}
            >
              {#if ch.muteLeft}<VolumeX size={13} /> 已静音{:else}<Volume2 size={13} /> 正常{/if}
            </button>
          </div>
          <label class="ctrl">
            <span>独立增益 ({ch.gainLeftDb >= 0 ? '+' : ''}{ch.gainLeftDb.toFixed(1)} dB)</span>
            <input type="range" min="-24" max="12" step="0.5" value={ch.gainLeftDb}
              oninput={(e) => update({ gainLeftDb: Number((e.currentTarget as HTMLInputElement).value) })} />
          </label>
        </div>

        <div class="lr-card">
          <div class="lr-head">
            <strong>右声道 (Right)</strong>
            <button
              class="mute-btn"
              class:muted={ch.muteRight}
              onclick={() => update({ muteRight: !ch!.muteRight }, true)}
            >
              {#if ch.muteRight}<VolumeX size={13} /> 已静音{:else}<Volume2 size={13} /> 正常{/if}
            </button>
          </div>
          <label class="ctrl">
            <span>独立增益 ({ch.gainRightDb >= 0 ? '+' : ''}{ch.gainRightDb.toFixed(1)} dB)</span>
            <input type="range" min="-24" max="12" step="0.5" value={ch.gainRightDb}
              oninput={(e) => update({ gainRightDb: Number((e.currentTarget as HTMLInputElement).value) })} />
          </label>
        </div>
      </div>
    </div>

    <!-- 5.1 / 7.1 多声道规范下混矩阵 -->
    <div class="subcard">
      <div class="row">
        <div>
          <h4>多声道下混规则（5.1 / 7.1 → 立体声）</h4>
          <p class="hint">
            针对多声道无损片源自动按规范系数混音并防削波归一化，避免简单声道相加造成中置过曝或 LFE 破音。
          </p>
        </div>
        <label class="chk">
          <input type="checkbox" checked={ch.normalizeDownmix}
            onchange={(e) => update({ normalizeDownmix: (e.currentTarget as HTMLInputElement).checked }, true)} />
          <span>防削波自动归一化</span>
        </label>
      </div>

      <div class="chips">
        {#each DOWNMIX_MODES as dm (dm.id)}
          <button
            class="chip"
            class:active={ch.downmixMode === dm.id}
            title={dm.desc}
            onclick={() => update({ downmixMode: dm.id }, true)}
          >{dm.label}</button>
        {/each}
      </div>

      {#if ch.downmixMode === 'ituBs775'}
        <div class="sliders">
          <label class="ctrl">
            <span>中置声道 Center ({ch.centerMixDb.toFixed(1)} dB)</span>
            <input type="range" min="-18" max="3" step="0.5" value={ch.centerMixDb}
              oninput={(e) => update({ centerMixDb: Number((e.currentTarget as HTMLInputElement).value) })} />
          </label>
          <label class="ctrl">
            <span>环绕声道 Surround ({ch.surroundMixDb.toFixed(1)} dB)</span>
            <input type="range" min="-24" max="3" step="0.5" value={ch.surroundMixDb}
              oninput={(e) => update({ surroundMixDb: Number((e.currentTarget as HTMLInputElement).value) })} />
          </label>
          <label class="ctrl">
            <span>低频效果 LFE ({ch.lfeMixDb <= -48 ? '不混入 (规范推荐)' : `${ch.lfeMixDb.toFixed(1)} dB`})</span>
            <input type="range" min="-60" max="0" step="1" value={ch.lfeMixDb}
              oninput={(e) => update({ lfeMixDb: Number((e.currentTarget as HTMLInputElement).value) })} />
          </label>
        </div>
      {:else if ch.downmixMode === 'customMatrix'}
        <div class="matrix-wrap">
          <table>
            <thead>
              <tr>
                <th>输出 \ 输入</th>
                {#each CH_LABELS as lbl (lbl)}
                  <th>{lbl}</th>
                {/each}
              </tr>
            </thead>
            <tbody>
              <tr>
                <td><strong>Out L</strong></td>
                {#each CH_LABELS as _, i (i)}
                  <td>
                    <input class="m-inp" type="number" min="-2" max="2" step="0.05"
                      value={Number((ch.customLeft[i] ?? 0).toFixed(2))}
                      onchange={(e) => updateMatrix('left', i, Number((e.currentTarget as HTMLInputElement).value))} />
                  </td>
                {/each}
              </tr>
              <tr>
                <td><strong>Out R</strong></td>
                {#each CH_LABELS as _, i (i)}
                  <td>
                    <input class="m-inp" type="number" min="-2" max="2" step="0.05"
                      value={Number((ch.customRight[i] ?? 0).toFixed(2))}
                      onchange={(e) => updateMatrix('right', i, Number((e.currentTarget as HTMLInputElement).value))} />
                  </td>
                {/each}
              </tr>
            </tbody>
          </table>
        </div>
      {/if}
    </div>
  </div>
{/if}

<style>
  .ch-wrap {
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
  .tag {
    margin-left: 6px;
    font-size: 10.5px;
    padding: 1px 6px;
    border-radius: 99px;
    background: var(--accent-soft);
    color: var(--accent);
  }
  .meters {
    display: flex;
    flex-direction: column;
    gap: 7px;
  }
  .meter-row {
    display: grid;
    grid-template-columns: 18px 1fr 58px;
    align-items: center;
    gap: 8px;
  }
  .m-ch {
    font-size: 11.5px;
    font-weight: 700;
    color: var(--text-2);
  }
  .m-bar {
    position: relative;
    height: 10px;
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: 99px;
    overflow: hidden;
  }
  .m-rms {
    height: 100%;
    background: linear-gradient(90deg, #10b981 0%, #8b88f5 75%, #fb7185 100%);
    transition: width 0.08s linear;
  }
  .m-rms.r {
    background: linear-gradient(90deg, #22d3ee 0%, #60a5fa 75%, #fb7185 100%);
  }
  .m-peak {
    position: absolute;
    top: 0;
    bottom: 0;
    width: 2px;
    background: #fff;
    transition: left 0.08s linear;
  }
  .m-db {
    font-size: 11px;
    color: var(--text-3);
    text-align: right;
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
  .chip.active,
  .tool-btn.active {
    background: var(--accent-soft);
    color: var(--accent);
    border-color: var(--accent);
    font-weight: 600;
  }
  .bal-box {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .bal-head {
    display: flex;
    justify-content: space-between;
    font-size: 12px;
    color: var(--text-2);
  }
  .bal-slider {
    display: grid;
    grid-template-columns: 16px 1fr 16px;
    align-items: center;
    gap: 8px;
    font-size: 11.5px;
    color: var(--text-3);
  }
  .bal-slider input,
  .ctrl input[type='range'] {
    accent-color: var(--accent);
  }
  .lr-grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(220px, 1fr));
    gap: 10px;
  }
  .lr-card {
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: var(--r-sm);
    padding: 9px 11px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .lr-head {
    display: flex;
    justify-content: space-between;
    align-items: center;
    font-size: 12px;
  }
  .mute-btn {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 3px 8px;
    font-size: 11px;
    border-radius: var(--r-sm);
    border: 1px solid var(--border);
    background: var(--surface-2);
    color: var(--text-2);
    cursor: pointer;
  }
  .mute-btn.muted {
    background: rgba(244, 63, 94, 0.16);
    color: #fb7185;
    border-color: rgba(244, 63, 94, 0.4);
  }
  .sliders {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(210px, 1fr));
    gap: 10px 14px;
  }
  .ctrl {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 11.5px;
    color: var(--text-2);
  }
  .link-btn {
    border: none;
    background: transparent;
    color: var(--accent);
    font-size: 11.5px;
    cursor: pointer;
  }
  .chk {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 12px;
    color: var(--text-2);
    cursor: pointer;
  }
  .matrix-wrap {
    overflow-x: auto;
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: 11.5px;
  }
  th,
  td {
    padding: 5px;
    text-align: center;
    border-bottom: 1px solid var(--border);
  }
  .m-inp {
    width: 54px;
    background: var(--surface);
    color: var(--text);
    border: 1px solid var(--border);
    border-radius: 4px;
    padding: 3px 4px;
    font-size: 11.5px;
    text-align: center;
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
