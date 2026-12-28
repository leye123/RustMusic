<script lang="ts">
  import { onMount } from 'svelte';
  import {
    ArrowUp,
    ArrowDown,
    Copy,
    Trash2,
    Save,
    Download,
    Upload,
    RotateCcw,
    Link2,
    AlertTriangle,
    Edit3,
  } from '@lucide/svelte';
  import {
    audioCenterApi,
    type AudioPreset,
    type AudioPresetStore,
    type ConvolutionModel,
    type EffectDescriptor,
    type EffectId,
    type EffectsChainSettings,
  } from '../../../services/audioCenter';
  import { playerStore } from '../../../stores/player.svelte';

  interface Props {
    onsaved?: () => void;
    onpresetApplied?: () => void;
  }
  let { onsaved, onpresetApplied }: Props = $props();

  let fx = $state<EffectsChainSettings | null>(null);
  let descriptors = $state<EffectDescriptor[]>([]);
  let presets = $state<AudioPreset[]>([]);
  let store = $state<AudioPresetStore | null>(null);
  let currentDeviceId = $state('');
  let currentDeviceName = $state('');
  let newPresetName = $state('');
  let newPresetDesc = $state('');
  let importOpen = $state(false);
  let importText = $state('');
  let notice = $state<string | null>(null);
  let err = $state<string | null>(null);
  let saveTimer: ReturnType<typeof setTimeout> | null = null;

  const CONV_MODELS: { id: ConvolutionModel; label: string }[] = [
    { id: 'studioRoom', label: '监听录音棚 (Studio Room)' },
    { id: 'concertHall', label: '交响音乐厅 (Concert Hall)' },
    { id: 'warmTube', label: '温暖胆机谐波 (Warm Tube)' },
    { id: 'acousticBody', label: '木箱共鸣腔 (Acoustic Body)' },
    { id: 'customWav', label: '外部 WAV 脉冲响应文件' },
  ];

  async function loadAll() {
    err = null;
    try {
      const [fxCfg, descs, cat, pipe] = await Promise.all([
        audioCenterApi.getEffectsSettings(),
        audioCenterApi.getEffectDescriptors(),
        audioCenterApi.getPresetCatalog(),
        audioCenterApi.getAudioPipelineStatus().catch(() => null),
      ]);
      fx = fxCfg;
      descriptors = descs;
      presets = cat.presets;
      store = cat.store;
      if (pipe) {
        currentDeviceId = pipe.outputDeviceId;
        currentDeviceName = pipe.outputDeviceName;
      }
    } catch (e) {
      err = String(e);
    }
  }

  function flash(msg: string) {
    notice = msg;
    setTimeout(() => {
      if (notice === msg) notice = null;
    }, 2600);
  }

  function pushEffects(next: EffectsChainSettings, immediate = false) {
    fx = next;
    if (saveTimer) clearTimeout(saveTimer);
    saveTimer = setTimeout(async () => {
      try {
        const saved = await audioCenterApi.setEffectsSettings(next);
        fx = saved;
        descriptors = await audioCenterApi.getEffectDescriptors();
        onsaved?.();
      } catch (e) {
        err = String(e);
      }
    }, immediate ? 0 : 90);
  }

  function moveEffect(idx: number, delta: -1 | 1) {
    if (!fx) return;
    const to = idx + delta;
    if (to < 0 || to >= fx.order.length) return;
    const order = [...fx.order];
    [order[idx], order[to]] = [order[to], order[idx]];
    pushEffects({ ...fx, order }, true);
  }

  function isEnabled(id: EffectId): boolean {
    if (!fx) return false;
    switch (id) {
      case 'bassBoost': return fx.bassBoost.enabled;
      case 'loudnessCompensation': return fx.loudness.enabled;
      case 'stereoWidener': return fx.stereoWidener.enabled;
      case 'crossfeed': return fx.crossfeed.enabled;
      case 'virtualSurround': return fx.virtualSurround.enabled;
      case 'compressor': return fx.compressor.enabled;
      case 'convolution': return fx.convolution.enabled;
      case 'reverb': return fx.reverb.enabled;
      case 'limiter': return fx.limiter.enabled;
    }
  }

  function toggleEffect(id: EffectId) {
    if (!fx) return;
    const on = !isEnabled(id);
    const next = structuredClone($state.snapshot(fx));
    switch (id) {
      case 'bassBoost': next.bassBoost.enabled = on; break;
      case 'loudnessCompensation': next.loudness.enabled = on; break;
      case 'stereoWidener': next.stereoWidener.enabled = on; break;
      case 'crossfeed': next.crossfeed.enabled = on; break;
      case 'virtualSurround': next.virtualSurround.enabled = on; break;
      case 'compressor': next.compressor.enabled = on; break;
      case 'convolution': next.convolution.enabled = on; break;
      case 'reverb': next.reverb.enabled = on; break;
      case 'limiter': next.limiter.enabled = on; break;
    }
    pushEffects(next, true);
  }

  function descriptorOf(id: EffectId): EffectDescriptor | undefined {
    return descriptors.find((d) => d.id === id);
  }

  async function applyPreset(id: string) {
    err = null;
    try {
      const res = await audioCenterApi.applyAudioPreset(id);
      fx = res.effects;
      const cat = await audioCenterApi.getPresetCatalog();
      presets = cat.presets;
      store = cat.store;
      descriptors = await audioCenterApi.getEffectDescriptors();
      onpresetApplied?.();
      onsaved?.();
      flash(`已应用预设「${res.preset.name}」`);
    } catch (e) {
      err = String(e);
    }
  }

  async function saveAsPreset() {
    if (!newPresetName.trim()) return;
    err = null;
    try {
      const cat = await audioCenterApi.saveCustomPreset({
        name: newPresetName.trim(),
        description: newPresetDesc.trim() || '自定义均衡器与 DSP 音效组合',
      });
      presets = cat.presets;
      store = cat.store;
      newPresetName = '';
      newPresetDesc = '';
      flash('自定义预设已保存');
      onsaved?.();
    } catch (e) {
      err = String(e);
    }
  }

  async function duplicatePreset(p: AudioPreset) {
    try {
      const cat = await audioCenterApi.duplicateAudioPreset(p.id, `${p.name} (副本)`);
      presets = cat.presets;
      store = cat.store;
      flash(`已复制预设「${p.name}」`);
    } catch (e) {
      err = String(e);
    }
  }

  async function renamePreset(p: AudioPreset) {
    const nextName = prompt('请输入新的预设名称：', p.name);
    if (!nextName || !nextName.trim()) return;
    try {
      const cat = await audioCenterApi.renameCustomPreset(p.id, nextName.trim());
      presets = cat.presets;
      store = cat.store;
      flash('预设已重命名');
    } catch (e) {
      err = String(e);
    }
  }

  async function deletePreset(p: AudioPreset) {
    if (!confirm(`确定删除自定义预设「${p.name}」？`)) return;
    try {
      const cat = await audioCenterApi.deleteCustomPreset(p.id);
      presets = cat.presets;
      store = cat.store;
      flash('已删除自定义预设');
    } catch (e) {
      err = String(e);
    }
  }

  async function bindDevice(presetId: string | null) {
    if (!currentDeviceId) return;
    try {
      const cat = await audioCenterApi.bindPresetToDevice(currentDeviceId, presetId);
      presets = cat.presets;
      store = cat.store;
      flash(presetId ? `已将该预设绑定到设备「${currentDeviceName}」` : '已解除当前设备的预设绑定');
    } catch (e) {
      err = String(e);
    }
  }

  async function bindCurrentSong(presetId: string | null) {
    const sid = playerStore.state.currentSongId;
    if (sid === null || sid === undefined) return;
    try {
      const cat = await audioCenterApi.bindPresetToSong(sid, presetId);
      presets = cat.presets;
      store = cat.store;
      flash(presetId ? '已将该预设绑定到当前播放歌曲' : '已解除当前歌曲的预设绑定');
    } catch (e) {
      err = String(e);
    }
  }

  async function exportPresets() {
    try {
      const json = await audioCenterApi.exportAudioPresets();
      await navigator.clipboard.writeText(json);
      flash('已复制预设库 JSON 到剪贴板');
    } catch (e) {
      err = String(e);
    }
  }

  async function importPresets() {
    try {
      const cat = await audioCenterApi.importAudioPresets(importText);
      presets = cat.presets;
      store = cat.store;
      importOpen = false;
      importText = '';
      flash('预设导入成功');
    } catch (e) {
      err = String(e);
    }
  }

  async function resetPresets() {
    if (!confirm('恢复默认预设将清空自定义预设并重置 EQ 与音效链为 Flat，继续吗？')) return;
    try {
      const cat = await audioCenterApi.resetAudioPresets();
      presets = cat.presets;
      store = cat.store;
      await loadAll();
      onpresetApplied?.();
      flash('已恢复默认预设与直通状态');
    } catch (e) {
      err = String(e);
    }
  }

  onMount(() => {
    void loadAll();
    return () => {
      if (saveTimer) clearTimeout(saveTimer);
    };
  });

  function presetDspBadges(p: AudioPreset): string[] {
    const out: string[] = [];
    if (p.eq.enabled) out.push('10段EQ');
    const f = p.effects;
    if (f.bassBoost.enabled) out.push('低音谐振');
    if (f.reverb.enabled) out.push('空间混响');
    if (f.stereoWidener.enabled) out.push('声场扩展');
    if (f.virtualSurround.enabled) out.push('虚拟环绕');
    if (f.convolution.enabled) out.push('脉冲卷积');
    if (f.compressor.enabled) out.push('动态压缩');
    if (f.crossfeed.enabled) out.push('bs2b交叉馈送');
    if (f.limiter.enabled) out.push('限幅保护');
    return out.length ? out : ['原音直通'];
  }

  const activePresetId = $derived(store?.activePresetId ?? null);
  const boundDevicePresetId = $derived(currentDeviceId ? store?.deviceBindings[currentDeviceId] ?? null : null);
  const currentSongId = $derived(playerStore.state.currentSongId);
  const boundSongPresetId = $derived(
    currentSongId !== null && currentSongId !== undefined
      ? store?.songBindings[String(currentSongId)] ?? null
      : null,
  );
  const enabledCount = $derived(fx ? fx.order.filter((id) => isEnabled(id)).length : 0);
</script>

<div class="fx-wrap">
  {#if notice}<div class="tip ok">{notice}</div>{/if}
  {#if err}<div class="tip err">{err}</div>{/if}

  <!-- 第一部分：12 套内置专业预设 + 自定义预设管理 -->
  <div class="subcard">
    <div class="subhead">
      <div>
        <h4>音效预设库（{presets.length} 套）</h4>
        <p class="hint">每套预设均由真实多段 EQ 与 DSP 效果器参数驱动；支持按输出设备或单曲自动切换。</p>
      </div>
      <div class="grp">
        <button class="tool-btn" onclick={exportPresets}><Download size={13} /> 导出</button>
        <button class="tool-btn" onclick={() => (importOpen = !importOpen)}><Upload size={13} /> 导入</button>
        <button class="tool-btn" onclick={resetPresets}><RotateCcw size={13} /> 恢复默认</button>
      </div>
    </div>

    {#if importOpen}
      <div class="import-box">
        <textarea bind:value={importText} rows="3" placeholder="粘贴导出的预设 JSON…"></textarea>
        <div class="grp">
          <button class="tool-btn active" onclick={importPresets} disabled={!importText.trim()}>确认导入</button>
          <button class="tool-btn" onclick={() => (importOpen = false)}>取消</button>
        </div>
      </div>
    {/if}

    <div class="preset-grid">
      {#each presets as p (p.id)}
        <div class="preset-card" class:active={activePresetId === p.id}>
          <button class="preset-main" onclick={() => applyPreset(p.id)}>
            <div class="p-title">
              <span>{p.name}</span>
              {#if !p.builtin}<span class="badge custom">自定义</span>{/if}
              {#if boundDevicePresetId === p.id}<span class="badge dev">当前设备</span>{/if}
              {#if boundSongPresetId === p.id}<span class="badge song">当前曲</span>{/if}
            </div>
            <p class="p-desc">{p.description}</p>
            <div class="p-tags">
              {#each presetDspBadges(p) as tag (tag)}
                <span class="dsp-tag">{tag}</span>
              {/each}
            </div>
          </button>
          <div class="p-actions">
            <button class="icon-btn" title="复制为自定义预设" onclick={() => duplicatePreset(p)}><Copy size={12} /></button>
            {#if currentDeviceId}
              <button
                class="icon-btn"
                class:lit={boundDevicePresetId === p.id}
                title={boundDevicePresetId === p.id ? '解除设备绑定' : `绑定到当前设备（${currentDeviceName}）`}
                onclick={() => bindDevice(boundDevicePresetId === p.id ? null : p.id)}
              ><Link2 size={12} /></button>
            {/if}
            {#if !p.builtin}
              <button class="icon-btn" title="重命名" onclick={() => renamePreset(p)}><Edit3 size={12} /></button>
              <button class="icon-btn danger" title="删除" onclick={() => deletePreset(p)}><Trash2 size={12} /></button>
            {/if}
          </div>
        </div>
      {/each}
    </div>

    <!-- 保存当前 EQ + 音效链为新预设 & 绑定当前歌曲 -->
    <div class="save-row">
      <input class="inp" type="text" placeholder="将当前 EQ + 音效存为新预设名称…" bind:value={newPresetName} />
      <input class="inp desc" type="text" placeholder="可选说明" bind:value={newPresetDesc} />
      <button class="tool-btn active" onclick={saveAsPreset} disabled={!newPresetName.trim()}>
        <Save size={13} /> 保存预设
      </button>
      {#if currentSongId !== null && currentSongId !== undefined && activePresetId}
        <button
          class="tool-btn"
          onclick={() => bindCurrentSong(boundSongPresetId === activePresetId ? null : activePresetId)}
        >
          <Link2 size={13} />
          {boundSongPresetId === activePresetId ? '解绑当前曲' : '绑定当前曲'}
        </button>
      {/if}
    </div>
  </div>

  <!-- 第二部分：9 大可编排实时 DSP 音效链 -->
  {#if fx}
    <div class="subcard">
      <div class="subhead">
        <div>
          <h4>模块化实时 DSP 音效链（已启用 {enabledCount}/9）</h4>
          <p class="hint">按从上到下的信号串联顺序逐样本处理，默认全部关闭；建议将「前瞻砖墙限制器」保持在最末端防削波。</p>
        </div>
        <button
          class="tool-btn"
          class:active={fx.masterEnabled}
          onclick={() => pushEffects({ ...fx!, masterEnabled: !fx!.masterEnabled }, true)}
        >
          {fx.masterEnabled ? '音效链总开' : '音效链全局旁路'}
        </button>
      </div>

      {#if enabledCount >= 4}
        <div class="warn-bar">
          <AlertTriangle size={14} />
          <span>同时开启多个增益/空间类效果会显著抬高峰值并改变相位，建议开启末端的「前瞻砖墙限制器 (Limiter)」防止数字削波。</span>
        </div>
      {/if}

      <div class="chain-list" class:bypassed={!fx.masterEnabled}>
        {#each fx.order as id, idx (id)}
          {@const desc = descriptorOf(id)}
          {@const on = isEnabled(id)}
          <div class="fx-item" class:enabled={on}>
            <div class="fx-head">
              <div class="fx-title-grp">
                <span class="step-idx t-num">{idx + 1}</span>
                <button class="sw" class:on onclick={() => toggleEffect(id)} aria-label={desc?.label ?? id}>
                  {on ? '开' : '关'}
                </button>
                <span class="fx-name">{desc?.label ?? id}</span>
                {#if desc && desc.latencyFrames > 0}
                  <span class="lat-badge t-num">延迟 {desc.latencyMs.toFixed(2)} ms ({desc.latencyFrames} 帧)</span>
                {/if}
              </div>
              <div class="grp">
                <button class="icon-btn" disabled={idx === 0} onclick={() => moveEffect(idx, -1)} title="在信号链中前移">
                  <ArrowUp size={13} />
                </button>
                <button class="icon-btn" disabled={idx === fx.order.length - 1} onclick={() => moveEffect(idx, 1)} title="在信号链中后移">
                  <ArrowDown size={13} />
                </button>
              </div>
            </div>

            {#if desc}
              <p class="fx-note">{desc.note}</p>
            {/if}

            {#if on}
              <div class="fx-params">
                {#if id === 'bassBoost'}
                  <label class="param">
                    <span>中心频率 ({Math.round(fx.bassBoost.freqHz)} Hz)</span>
                    <input type="range" min="35" max="180" step="1" value={fx.bassBoost.freqHz}
                      oninput={(e) => pushEffects({ ...fx!, bassBoost: { ...fx!.bassBoost, freqHz: Number((e.currentTarget as HTMLInputElement).value) } })} />
                  </label>
                  <label class="param">
                    <span>低频增益 (+{fx.bassBoost.gainDb.toFixed(1)} dB)</span>
                    <input type="range" min="0" max="12" step="0.5" value={fx.bassBoost.gainDb}
                      oninput={(e) => pushEffects({ ...fx!, bassBoost: { ...fx!.bassBoost, gainDb: Number((e.currentTarget as HTMLInputElement).value) } })} />
                  </label>
                  <label class="param">
                    <span>斜率 Q ({fx.bassBoost.q.toFixed(2)})</span>
                    <input type="range" min="0.4" max="2.0" step="0.05" value={fx.bassBoost.q}
                      oninput={(e) => pushEffects({ ...fx!, bassBoost: { ...fx!.bassBoost, q: Number((e.currentTarget as HTMLInputElement).value) } })} />
                  </label>
                {:else if id === 'loudnessCompensation'}
                  <label class="param">
                    <span>ISO 226 等响度补偿强度 ({Math.round(fx.loudness.amount * 100)}%)</span>
                    <input type="range" min="0" max="1" step="0.05" value={fx.loudness.amount}
                      oninput={(e) => pushEffects({ ...fx!, loudness: { ...fx!.loudness, amount: Number((e.currentTarget as HTMLInputElement).value) } })} />
                  </label>
                {:else if id === 'stereoWidener'}
                  <label class="param">
                    <span>声场宽度 ({Math.round(fx.stereoWidener.width * 100)}%)</span>
                    <input type="range" min="0" max="2.2" step="0.05" value={fx.stereoWidener.width}
                      oninput={(e) => pushEffects({ ...fx!, stereoWidener: { ...fx!.stereoWidener, width: Number((e.currentTarget as HTMLInputElement).value) } })} />
                  </label>
                  <label class="param">
                    <span>低频单声道锚定截止 ({Math.round(fx.stereoWidener.bassMonoHz)} Hz)</span>
                    <input type="range" min="40" max="250" step="5" value={fx.stereoWidener.bassMonoHz}
                      oninput={(e) => pushEffects({ ...fx!, stereoWidener: { ...fx!.stereoWidener, bassMonoHz: Number((e.currentTarget as HTMLInputElement).value) } })} />
                  </label>
                {:else if id === 'crossfeed'}
                  <label class="param">
                    <span>交叉低通截止 ({Math.round(fx.crossfeed.cutoffHz)} Hz)</span>
                    <input type="range" min="300" max="1600" step="20" value={fx.crossfeed.cutoffHz}
                      oninput={(e) => pushEffects({ ...fx!, crossfeed: { ...fx!.crossfeed, cutoffHz: Number((e.currentTarget as HTMLInputElement).value) } })} />
                  </label>
                  <label class="param">
                    <span>馈送衰减 ({fx.crossfeed.feedDb.toFixed(1)} dB，越小交叉越强)</span>
                    <input type="range" min="1" max="15" step="0.5" value={fx.crossfeed.feedDb}
                      oninput={(e) => pushEffects({ ...fx!, crossfeed: { ...fx!.crossfeed, feedDb: Number((e.currentTarget as HTMLInputElement).value) } })} />
                  </label>
                {:else if id === 'virtualSurround'}
                  <label class="param">
                    <span>环绕纵深 ({Math.round(fx.virtualSurround.depth * 100)}%)</span>
                    <input type="range" min="0" max="1" step="0.05" value={fx.virtualSurround.depth}
                      oninput={(e) => pushEffects({ ...fx!, virtualSurround: { ...fx!.virtualSurround, depth: Number((e.currentTarget as HTMLInputElement).value) } })} />
                  </label>
                  <label class="param">
                    <span>侧向声场宽度 ({Math.round(fx.virtualSurround.roomWidth * 100)}%)</span>
                    <input type="range" min="0" max="1" step="0.05" value={fx.virtualSurround.roomWidth}
                      oninput={(e) => pushEffects({ ...fx!, virtualSurround: { ...fx!.virtualSurround, roomWidth: Number((e.currentTarget as HTMLInputElement).value) } })} />
                  </label>
                {:else if id === 'compressor'}
                  <label class="param">
                    <span>阈值 ({fx.compressor.thresholdDb.toFixed(1)} dB)</span>
                    <input type="range" min="-48" max="0" step="1" value={fx.compressor.thresholdDb}
                      oninput={(e) => pushEffects({ ...fx!, compressor: { ...fx!.compressor, thresholdDb: Number((e.currentTarget as HTMLInputElement).value) } })} />
                  </label>
                  <label class="param">
                    <span>压缩比 ({fx.compressor.ratio.toFixed(1)}:1)</span>
                    <input type="range" min="1" max="20" step="0.5" value={fx.compressor.ratio}
                      oninput={(e) => pushEffects({ ...fx!, compressor: { ...fx!.compressor, ratio: Number((e.currentTarget as HTMLInputElement).value) } })} />
                  </label>
                  <label class="param">
                    <span>起音 ({fx.compressor.attackMs.toFixed(1)} ms)</span>
                    <input type="range" min="1" max="80" step="1" value={fx.compressor.attackMs}
                      oninput={(e) => pushEffects({ ...fx!, compressor: { ...fx!.compressor, attackMs: Number((e.currentTarget as HTMLInputElement).value) } })} />
                  </label>
                  <label class="param">
                    <span>释放 ({Math.round(fx.compressor.releaseMs)} ms)</span>
                    <input type="range" min="20" max="600" step="10" value={fx.compressor.releaseMs}
                      oninput={(e) => pushEffects({ ...fx!, compressor: { ...fx!.compressor, releaseMs: Number((e.currentTarget as HTMLInputElement).value) } })} />
                  </label>
                  <label class="param">
                    <span>补偿增益 ({fx.compressor.makeupDb >= 0 ? '+' : ''}{fx.compressor.makeupDb.toFixed(1)} dB)</span>
                    <input type="range" min="-6" max="12" step="0.5" value={fx.compressor.makeupDb}
                      oninput={(e) => pushEffects({ ...fx!, compressor: { ...fx!.compressor, makeupDb: Number((e.currentTarget as HTMLInputElement).value) } })} />
                  </label>
                {:else if id === 'convolution'}
                  <label class="param">
                    <span>声学脉冲响应模型</span>
                    <select
                      value={fx.convolution.model}
                      onchange={(e) => pushEffects({ ...fx!, convolution: { ...fx!.convolution, model: (e.currentTarget as HTMLSelectElement).value as ConvolutionModel } }, true)}
                    >
                      {#each CONV_MODELS as m (m.id)}
                        <option value={m.id}>{m.label}</option>
                      {/each}
                    </select>
                  </label>
                  <label class="param">
                    <span>干湿混合比 ({Math.round(fx.convolution.mix * 100)}%)</span>
                    <input type="range" min="0" max="1" step="0.05" value={fx.convolution.mix}
                      oninput={(e) => pushEffects({ ...fx!, convolution: { ...fx!.convolution, mix: Number((e.currentTarget as HTMLInputElement).value) } })} />
                  </label>
                  {#if fx.convolution.model === 'customWav'}
                    <label class="param wide">
                      <span>外部脉冲响应 WAV 绝对路径</span>
                      <input class="inp" type="text" value={fx.convolution.customIrPath ?? ''} placeholder="例如 D:\IR\hall_48k.wav"
                        onchange={(e) => pushEffects({ ...fx!, convolution: { ...fx!.convolution, customIrPath: (e.currentTarget as HTMLInputElement).value.trim() || null } }, true)} />
                    </label>
                  {/if}
                {:else if id === 'reverb'}
                  <label class="param">
                    <span>房间大小 ({Math.round(fx.reverb.roomSize * 100)}%)</span>
                    <input type="range" min="0.1" max="0.95" step="0.02" value={fx.reverb.roomSize}
                      oninput={(e) => pushEffects({ ...fx!, reverb: { ...fx!.reverb, roomSize: Number((e.currentTarget as HTMLInputElement).value) } })} />
                  </label>
                  <label class="param">
                    <span>高频阻尼 ({Math.round(fx.reverb.damping * 100)}%)</span>
                    <input type="range" min="0" max="1" step="0.05" value={fx.reverb.damping}
                      oninput={(e) => pushEffects({ ...fx!, reverb: { ...fx!.reverb, damping: Number((e.currentTarget as HTMLInputElement).value) } })} />
                  </label>
                  <label class="param">
                    <span>湿声混响量 ({Math.round(fx.reverb.wet * 100)}%)</span>
                    <input type="range" min="0" max="0.8" step="0.02" value={fx.reverb.wet}
                      oninput={(e) => pushEffects({ ...fx!, reverb: { ...fx!.reverb, wet: Number((e.currentTarget as HTMLInputElement).value) } })} />
                  </label>
                  <label class="param">
                    <span>立体声宽度 ({Math.round(fx.reverb.width * 100)}%)</span>
                    <input type="range" min="0" max="1" step="0.05" value={fx.reverb.width}
                      oninput={(e) => pushEffects({ ...fx!, reverb: { ...fx!.reverb, width: Number((e.currentTarget as HTMLInputElement).value) } })} />
                  </label>
                {:else if id === 'limiter'}
                  <label class="param">
                    <span>输出天花板 ({fx.limiter.ceilingDb.toFixed(1)} dBFS)</span>
                    <input type="range" min="-6" max="0" step="0.1" value={fx.limiter.ceilingDb}
                      oninput={(e) => pushEffects({ ...fx!, limiter: { ...fx!.limiter, ceilingDb: Number((e.currentTarget as HTMLInputElement).value) } })} />
                  </label>
                  <label class="param">
                    <span>前瞻缓冲 ({fx.limiter.lookaheadMs.toFixed(1)} ms)</span>
                    <input type="range" min="0" max="5" step="0.5" value={fx.limiter.lookaheadMs}
                      oninput={(e) => pushEffects({ ...fx!, limiter: { ...fx!.limiter, lookaheadMs: Number((e.currentTarget as HTMLInputElement).value) } })} />
                  </label>
                  <label class="param">
                    <span>恢复释放 ({Math.round(fx.limiter.releaseMs)} ms)</span>
                    <input type="range" min="15" max="300" step="5" value={fx.limiter.releaseMs}
                      oninput={(e) => pushEffects({ ...fx!, limiter: { ...fx!.limiter, releaseMs: Number((e.currentTarget as HTMLInputElement).value) } })} />
                  </label>
                {/if}
              </div>
            {/if}
          </div>
        {/each}
      </div>
    </div>
  {/if}
</div>

<style>
  .fx-wrap {
    display: flex;
    flex-direction: column;
    gap: 14px;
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
  .subhead {
    display: flex;
    justify-content: space-between;
    align-items: flex-start;
    gap: 10px;
    flex-wrap: wrap;
  }
  .subhead h4 {
    margin: 0;
    font-size: 13.5px;
  }
  .hint {
    margin: 2px 0 0;
    font-size: 11.5px;
    color: var(--text-3);
  }
  .grp {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
  }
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
  .tool-btn.active {
    background: var(--accent-soft);
    color: var(--accent);
    border-color: var(--accent);
    font-weight: 600;
  }
  .preset-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(220px, 1fr));
    gap: 8px;
  }
  .preset-card {
    display: flex;
    align-items: stretch;
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: var(--r-sm);
    overflow: hidden;
    transition: border-color 0.15s;
  }
  .preset-card.active {
    border-color: var(--accent);
    box-shadow: 0 0 0 1px var(--accent-soft);
  }
  .preset-main {
    flex: 1;
    text-align: left;
    background: transparent;
    border: none;
    padding: 8px 10px;
    cursor: pointer;
    color: var(--text);
  }
  .p-title {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 4px;
    font-size: 12.5px;
    font-weight: 600;
  }
  .p-desc {
    margin: 3px 0 0;
    font-size: 11px;
    color: var(--text-3);
    line-height: 1.35;
  }
  .p-tags {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
    margin-top: 5px;
  }
  .dsp-tag {
    font-size: 10px;
    padding: 1px 6px;
    border-radius: 4px;
    background: var(--surface-2);
    color: var(--text-2);
    border: 1px solid var(--border);
  }
  .p-actions {
    display: flex;
    flex-direction: column;
    justify-content: center;
    padding: 4px;
    gap: 2px;
    border-left: 1px solid var(--border);
  }
  .icon-btn {
    width: 24px;
    height: 24px;
    display: grid;
    place-items: center;
    border: none;
    border-radius: 4px;
    background: transparent;
    color: var(--text-3);
    cursor: pointer;
  }
  .icon-btn:hover:not(:disabled) {
    background: var(--surface-2);
    color: var(--text);
  }
  .icon-btn.lit {
    color: var(--accent);
  }
  .icon-btn.danger:hover {
    color: #fb7185;
  }
  .icon-btn:disabled {
    opacity: 0.3;
    cursor: default;
  }
  .badge {
    font-size: 10px;
    padding: 1px 5px;
    border-radius: 99px;
    font-weight: 500;
  }
  .badge.custom {
    background: var(--accent-soft);
    color: var(--accent);
  }
  .badge.dev {
    background: rgba(16, 185, 129, 0.16);
    color: #34d399;
  }
  .badge.song {
    background: rgba(245, 158, 11, 0.16);
    color: #fbbf24;
  }
  .save-row {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    padding-top: 6px;
    border-top: 1px dashed var(--border);
  }
  .inp {
    flex: 1 1 160px;
    background: var(--surface);
    color: var(--text);
    border: 1px solid var(--border);
    border-radius: var(--r-sm);
    padding: 6px 9px;
    font-size: 12px;
  }
  .inp.desc {
    flex: 1 1 130px;
  }
  .warn-bar {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 11.5px;
    padding: 7px 10px;
    border-radius: var(--r-sm);
    background: rgba(245, 158, 11, 0.14);
    color: #fbbf24;
  }
  .chain-list {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .chain-list.bypassed {
    opacity: 0.55;
  }
  .fx-item {
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: var(--r-sm);
    padding: 8px 10px;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .fx-item.enabled {
    border-color: var(--accent);
  }
  .fx-head {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 8px;
  }
  .fx-title-grp {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }
  .step-idx {
    width: 18px;
    height: 18px;
    border-radius: 50%;
    background: var(--surface-2);
    font-size: 10.5px;
    display: grid;
    place-items: center;
    color: var(--text-3);
  }
  .sw {
    padding: 2px 9px;
    border-radius: 99px;
    font-size: 11px;
    border: 1px solid var(--border);
    background: var(--surface-2);
    color: var(--text-3);
    cursor: pointer;
  }
  .sw.on {
    background: var(--accent);
    color: #fff;
    border-color: var(--accent);
  }
  .fx-name {
    font-size: 12.5px;
    font-weight: 600;
  }
  .lat-badge {
    font-size: 10.5px;
    padding: 1px 6px;
    border-radius: 4px;
    background: rgba(56, 189, 248, 0.14);
    color: #38bdf8;
  }
  .fx-note {
    margin: 0;
    font-size: 11px;
    color: var(--text-3);
  }
  .fx-params {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(185px, 1fr));
    gap: 8px 12px;
    padding-top: 6px;
    border-top: 1px dashed var(--border);
  }
  .param {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 11.5px;
    color: var(--text-2);
  }
  .param.wide {
    grid-column: 1 / -1;
  }
  .param input[type='range'] {
    accent-color: var(--accent);
  }
  .param select {
    background: var(--surface-2);
    color: var(--text);
    border: 1px solid var(--border);
    border-radius: var(--r-sm);
    padding: 4px 8px;
    font-size: 12px;
  }
  .import-box {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .import-box textarea {
    width: 100%;
    background: var(--surface);
    color: var(--text);
    border: 1px solid var(--border);
    border-radius: var(--r-sm);
    padding: 8px;
    font-family: monospace;
    font-size: 11.5px;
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
