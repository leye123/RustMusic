<script lang="ts">
  import {
    X, Download, RotateCw, ShieldCheck, Zap, Loader2, CheckCircle2, AlertCircle,
  } from '@lucide/svelte';
  import { updaterStore } from '../stores/updater.svelte';
  import { formatSpeed } from '../services/updater';
  import { formatBytes } from '../services/storage';

  const result = $derived(updaterStore.checkResult);
  const progress = $derived(updaterStore.progress);
  const pct = $derived(Math.min(100, Math.max(0, progress?.percent ?? 0)));

  const formattedDate = $derived.by(() => {
    const raw = result?.pubDate;
    if (!raw) return '';
    const d = new Date(raw);
    return Number.isNaN(d.getTime()) ? raw : d.toLocaleDateString();
  });
</script>

<svelte:window
  onkeydown={(e) => {
    if (e.key === 'Escape' && updaterStore.modalOpen) updaterStore.closeModal();
  }}
/>

{#if updaterStore.modalOpen && result}
  <div
    class="backdrop"
    onclick={(e) => { if (e.target === e.currentTarget) updaterStore.closeModal(); }}
    role="presentation"
  >
    <div class="dialog" role="dialog" aria-modal="true" aria-label="发现新版本">
      <div class="head">
        <span class="emblem"><Download size={18} /></span>
        <div class="head-copy">
          <h3>发现新版本 RustMusic</h3>
          <div class="ver-line t-num">
            <span class="pill muted">v{result.currentVersion}</span>
            <span class="arrow">→</span>
            <span class="pill accent">v{result.version}</span>
            {#if formattedDate}
              <span class="pub-date">{formattedDate}</span>
            {/if}
          </div>
        </div>
        <button
          type="button"
          class="icon-btn"
          onclick={() => updaterStore.closeModal()}
          disabled={updaterStore.installing}
          title="关闭"
          aria-label="关闭"
        >
          <X size={16} />
        </button>
      </div>

      <div class="route-strip">
        <span class="route-pill">
          <Zap size={12} />
          优选线路：{result.selectedRouteLabel}
          {#if result.selectedRouteMs !== null}
            <span class="t-num">· {result.selectedRouteMs}ms</span>
          {/if}
        </span>
        <span class="sig-pill" title="下载后将通过客户端内置 Ed25519 公钥强制验签">
          <ShieldCheck size={12} /> Minisign 签名保护
        </span>
      </div>

      <div class="notes">
        <div class="notes-title">更新日志</div>
        <pre class="notes-body">{result.body?.trim() || '包含性能优化与稳定性改进。'}</pre>
      </div>

      {#if updaterStore.downloading || updaterStore.readyToInstall || progress}
        <div class="progress-box">
          <div class="progress-head">
            <span class="stage">
              {#if updaterStore.readyToInstall}
                <CheckCircle2 size={14} class="ok-ico" /> 签名校验通过，已准备就绪
              {:else if progress?.stage === 'verifying'}
                <Loader2 size={14} class="rm-spin" /> 正在校验 Ed25519 数字签名…
              {:else}
                <Loader2 size={14} class="rm-spin" />
                正在通过 {progress?.routeLabel || result.selectedRouteLabel} 下载…
              {/if}
            </span>
            <span class="pct t-num">{pct.toFixed(0)}%</span>
          </div>
          <div class="bar-track">
            <div class="bar-fill" style="width:{updaterStore.readyToInstall ? 100 : pct}%"></div>
          </div>
          {#if progress && !updaterStore.readyToInstall}
            <div class="progress-meta t-num">
              <span>
                {formatBytes(progress.downloaded)}
                {#if progress.total} / {formatBytes(progress.total)}{/if}
              </span>
              {#if progress.speedBps > 0}
                <span>{formatSpeed(progress.speedBps)}</span>
              {/if}
            </div>
          {/if}
        </div>
      {/if}

      {#if updaterStore.error}
        <div class="err-box">
          <AlertCircle size={14} />
          <span>{updaterStore.error}</span>
        </div>
      {/if}

      <div class="foot">
        {#if updaterStore.readyToInstall}
          <button
            type="button"
            class="btn"
            onclick={() => updaterStore.closeModal()}
            disabled={updaterStore.installing}
          >
            稍后再装
          </button>
          <button
            type="button"
            class="btn primary"
            onclick={() => updaterStore.install()}
            disabled={updaterStore.installing}
          >
            {#if updaterStore.installing}
              <Loader2 size={14} class="rm-spin" /> 正在启动安装…
            {:else}
              <RotateCw size={14} /> 立即重启并安装
            {/if}
          </button>
        {:else if updaterStore.downloading}
          <span class="foot-hint">下载期间不影响正常听歌</span>
          <button type="button" class="btn" onclick={() => updaterStore.closeModal()}>
            后台继续下载
          </button>
        {:else}
          <button
            type="button"
            class="link-skip"
            onclick={() => updaterStore.ignoreCurrentVersion()}
          >
            跳过此版本
          </button>
          <button type="button" class="btn" onclick={() => updaterStore.closeModal()}>
            稍后提醒
          </button>
          <button type="button" class="btn primary" onclick={() => updaterStore.download()}>
            <Download size={14} /> 立即下载更新
          </button>
        {/if}
      </div>
    </div>
  </div>
{/if}

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    background: rgba(0, 0, 0, 0.52);
    display: grid;
    place-items: center;
    z-index: 85;
    animation: modal-fade var(--t-fast) var(--ease);
  }
  .dialog {
    width: min(500px, calc(100vw - 32px));
    max-height: 78vh;
    display: flex;
    flex-direction: column;
    gap: 14px;
    padding: 20px 22px;
    border-radius: var(--r-xl);
    background: var(--panel);
    border: 1px solid var(--border);
    box-shadow: var(--rim), var(--shadow-lg);
    animation: modal-pop var(--t-base) var(--ease);
  }
  .head {
    display: flex;
    align-items: flex-start;
    gap: 12px;
  }
  .emblem {
    width: 40px;
    height: 40px;
    flex-shrink: 0;
    border-radius: var(--r-md);
    display: grid;
    place-items: center;
    background: linear-gradient(135deg, var(--accent) 0%, var(--accent-2) 100%);
    color: var(--accent-contrast);
  }
  .head-copy {
    flex: 1;
    min-width: 0;
  }
  .head-copy h3 {
    margin: 0;
    font-size: 16px;
    font-weight: 700;
  }
  .ver-line {
    display: flex;
    align-items: center;
    gap: 6px;
    margin-top: 5px;
    flex-wrap: wrap;
  }
  .pill {
    font-size: 11px;
    font-weight: 650;
    padding: 2px 8px;
    border-radius: var(--r-full);
  }
  .pill.muted {
    background: var(--panel-hover);
    color: var(--text-muted);
  }
  .pill.accent {
    background: var(--accent-soft);
    border: 1px solid var(--accent-border);
    color: var(--accent);
  }
  .arrow {
    color: var(--text-faint);
    font-size: 11px;
  }
  .pub-date {
    margin-left: 4px;
    font-size: 11px;
    color: var(--text-faint);
  }

  .route-strip {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }
  .route-pill,
  .sig-pill {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    padding: 4px 10px;
    border-radius: var(--r-full);
    font-size: 11px;
    font-weight: 550;
  }
  .route-pill {
    background: var(--accent-soft);
    color: var(--accent);
  }
  .sig-pill {
    background: var(--success-soft);
    color: var(--success-text);
  }

  .notes {
    flex: 1;
    min-height: 80px;
    max-height: 240px;
    display: flex;
    flex-direction: column;
    border-radius: var(--r-md);
    border: 1px solid var(--border-soft);
    background: var(--bg);
    overflow: hidden;
  }
  .notes-title {
    padding: 8px 12px 6px;
    font-size: 11px;
    font-weight: 650;
    color: var(--text-faint);
    letter-spacing: 0.04em;
    border-bottom: 1px solid var(--divider);
  }
  .notes-body {
    margin: 0;
    padding: 10px 12px;
    overflow-y: auto;
    font-family: inherit;
    font-size: 12.5px;
    line-height: 1.65;
    color: var(--text-muted);
    white-space: pre-wrap;
    word-break: break-word;
  }

  .progress-box {
    display: flex;
    flex-direction: column;
    gap: 7px;
    padding: 11px 13px;
    border-radius: var(--r-md);
    border: 1px solid var(--accent-border);
    background: color-mix(in srgb, var(--accent-soft) 50%, var(--panel));
  }
  .progress-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    font-size: 12px;
    font-weight: 550;
  }
  .stage {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .stage :global(.ok-ico) {
    color: var(--success-text);
  }
  .pct {
    font-weight: 700;
    color: var(--accent);
  }
  .bar-track {
    height: 6px;
    border-radius: var(--r-full);
    background: color-mix(in srgb, var(--text-faint) 24%, transparent);
    overflow: hidden;
  }
  .bar-fill {
    height: 100%;
    border-radius: var(--r-full);
    background: linear-gradient(90deg, var(--accent) 0%, var(--accent-2) 100%);
    transition: width 100ms linear;
  }
  .progress-meta {
    display: flex;
    align-items: center;
    justify-content: space-between;
    font-size: 11px;
    color: var(--text-muted);
  }

  .err-box {
    display: flex;
    align-items: flex-start;
    gap: 7px;
    padding: 9px 11px;
    border-radius: var(--r-sm);
    background: var(--danger-soft);
    border: 1px solid var(--danger-border);
    color: var(--danger-text);
    font-size: 12px;
    line-height: 1.5;
  }
  .err-box :global(svg) {
    flex-shrink: 0;
    margin-top: 2px;
  }

  .foot {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: 8px;
    padding-top: 4px;
    border-top: 1px solid var(--divider);
  }
  .foot-hint {
    margin-right: auto;
    font-size: 11.5px;
    color: var(--text-faint);
  }
  .link-skip {
    margin-right: auto;
    padding: 4px 6px;
    border: none;
    background: transparent;
    color: var(--text-faint);
    font-size: 12px;
    cursor: pointer;
    transition: color var(--t-fast) var(--ease);
  }
  .link-skip:hover {
    color: var(--text);
  }
</style>
