<script lang="ts">
  import {
    SlidersHorizontal,
    Sparkles,
    Gauge,
    GitMerge,
    Split,
    Activity,
    Speaker,
    Download,
    Upload,
  } from '@lucide/svelte';
  import { audioCenterApi } from '../../../services/audioCenter';
  import EqTab from './EqTab.svelte';
  import EffectsPresetsTab from './EffectsPresetsTab.svelte';
  import LoudnessTab from './LoudnessTab.svelte';
  import TransitionTab from './TransitionTab.svelte';
  import ChannelTab from './ChannelTab.svelte';
  import VisualizerTab from './VisualizerTab.svelte';
  import OutputPipelineTab from './OutputPipelineTab.svelte';

  interface Props {
    onsaved?: () => void;
  }
  let { onsaved }: Props = $props();

  type TabId = 'eq' | 'effects' | 'loudness' | 'transition' | 'channel' | 'visualizer' | 'output';

  const TABS: { id: TabId; label: string; icon: typeof SlidersHorizontal }[] = [
    { id: 'eq', label: '均衡器', icon: SlidersHorizontal },
    { id: 'effects', label: '音效与预设', icon: Sparkles },
    { id: 'loudness', label: '音量标准化', icon: Gauge },
    { id: 'transition', label: '播放增强', icon: GitMerge },
    { id: 'channel', label: '声道设置', icon: Split },
    { id: 'visualizer', label: '频谱可视化', icon: Activity },
    { id: 'output', label: '音频设备', icon: Speaker },
  ];

  let activeTab = $state<TabId>('eq');
  let eqReloadVersion = $state(0);
  let importOpen = $state(false);
  let importText = $state('');
  let msg = $state<{ kind: 'ok' | 'err'; text: string } | null>(null);

  async function exportAll() {
    msg = null;
    try {
      const json = await audioCenterApi.exportMasterAudioConfig();
      await navigator.clipboard.writeText(json);
      msg = { kind: 'ok', text: '已将完整音频中心配置包（含全部 7 个模块与设备档案）复制到剪贴板' };
      setTimeout(() => (msg = null), 3200);
    } catch (e) {
      msg = { kind: 'err', text: String(e) };
    }
  }

  async function importAll() {
    msg = null;
    try {
      await audioCenterApi.importMasterAudioConfig(importText);
      importOpen = false;
      importText = '';
      eqReloadVersion += 1;
      onsaved?.();
      msg = { kind: 'ok', text: '完整音频配置包已导入并实时生效' };
      setTimeout(() => (msg = null), 3200);
    } catch (e) {
      msg = { kind: 'err', text: String(e) };
    }
  }
</script>

<section class="card audio-center">
  <div class="center-head">
    <div class="title-grp">
      <span class="head-ico tone-indigo"><SlidersHorizontal size={16} /></span>
      <div>
        <h3>专业音频处理与音质增强中心</h3>
        <p class="muted">统一无锁实时 DSP 处理链 · 全模块独立旁路与持久化</p>
      </div>
    </div>
    <div class="master-actions">
      <button class="tool-btn" onclick={exportAll} title="导出全部 7 大音频模块配置 JSON">
        <Download size={13} /> 导出总配置
      </button>
      <button class="tool-btn" onclick={() => (importOpen = !importOpen)} title="导入音频中心配置 JSON">
        <Upload size={13} /> 导入总配置
      </button>
    </div>
  </div>

  {#if msg}
    <div class="tip" class:ok={msg.kind === 'ok'} class:err={msg.kind === 'err'}>{msg.text}</div>
  {/if}

  {#if importOpen}
    <div class="import-box">
      <textarea bind:value={importText} rows="3" placeholder="粘贴之前导出的完整音频中心 JSON 配置包…"></textarea>
      <div class="master-actions">
        <button class="tool-btn active" onclick={importAll} disabled={!importText.trim()}>确认导入并生效</button>
        <button class="tool-btn" onclick={() => (importOpen = false)}>取消</button>
      </div>
    </div>
  {/if}

  <div class="tabs" role="tablist" aria-label="音频处理中心分类">
    {#each TABS as t (t.id)}
      {@const Icon = t.icon}
      <button
        role="tab"
        aria-selected={activeTab === t.id}
        class="tab"
        class:active={activeTab === t.id}
        onclick={() => (activeTab = t.id)}
      >
        <Icon size={13} />
        <span>{t.label}</span>
      </button>
    {/each}
  </div>

  <div class="panel">
    {#if activeTab === 'eq'}
      <EqTab {onsaved} externalVersion={eqReloadVersion} />
    {:else if activeTab === 'effects'}
      <EffectsPresetsTab {onsaved} onpresetApplied={() => (eqReloadVersion += 1)} />
    {:else if activeTab === 'loudness'}
      <LoudnessTab {onsaved} />
    {:else if activeTab === 'transition'}
      <TransitionTab {onsaved} />
    {:else if activeTab === 'channel'}
      <ChannelTab {onsaved} />
    {:else if activeTab === 'visualizer'}
      <VisualizerTab {onsaved} />
    {:else if activeTab === 'output'}
      <OutputPipelineTab {onsaved} ondeviceswitched={() => (eqReloadVersion += 1)} />
    {/if}
  </div>
</section>

<style>
  .audio-center {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .center-head {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 10px;
    flex-wrap: wrap;
  }
  .title-grp {
    display: flex;
    align-items: center;
    gap: 10px;
  }
  .title-grp h3 {
    margin: 0;
    font-size: 15px;
  }
  .title-grp .muted {
    margin: 2px 0 0;
    font-size: 12px;
    color: var(--text-3);
  }
  .head-ico {
    width: 32px;
    height: 32px;
    border-radius: var(--r-sm);
    display: grid;
    place-items: center;
    flex-shrink: 0;
    background: var(--accent-soft);
    color: var(--accent);
  }
  .master-actions {
    display: flex;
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
    background: var(--surface-2);
    color: var(--text-2);
    cursor: pointer;
  }
  .tool-btn.active {
    background: var(--accent-soft);
    color: var(--accent);
    border-color: var(--accent);
    font-weight: 600;
  }
  .tabs {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
    padding: 4px;
    background: var(--surface-2);
    border: 1px solid var(--border);
    border-radius: var(--r-md);
  }
  .tab {
    flex: 1 1 auto;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 5px;
    padding: 7px 10px;
    font-size: 12px;
    border: none;
    border-radius: var(--r-sm);
    background: transparent;
    color: var(--text-2);
    cursor: pointer;
    transition: all 0.15s;
    white-space: nowrap;
  }
  .tab:hover {
    color: var(--text);
  }
  .tab.active {
    background: var(--surface);
    color: var(--accent);
    font-weight: 600;
    box-shadow: 0 1px 4px rgba(0, 0, 0, 0.18);
  }
  .panel {
    min-height: 240px;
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
