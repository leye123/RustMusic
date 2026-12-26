<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import {
    Keyboard,
    RotateCcw,
    AlertTriangle,
    Check,
    X,
  } from '@lucide/svelte';
  import {
    systemApi,
    type GlobalShortcutsStatus,
    type HotkeyBindingStatus,
  } from '../../services/system';

  interface Props {
    onsaved?: () => void;
  }
  let { onsaved }: Props = $props();

  let status = $state<GlobalShortcutsStatus | null>(null);
  let busy = $state(false);
  let recordingId = $state<string | null>(null);
  let liveMods = $state('');
  let localError = $state<string | null>(null);

  const conflictCount = $derived(
    status && status.enabled
      ? status.items.filter((item) => item.accelerator !== '' && !item.registered).length
      : 0,
  );

  const MODIFIER_CODES = new Set([
    'ControlLeft',
    'ControlRight',
    'AltLeft',
    'AltRight',
    'ShiftLeft',
    'ShiftRight',
    'MetaLeft',
    'MetaRight',
    'OSLeft',
    'OSRight',
  ]);

  function extractErrorMessage(err: unknown): string {
    if (!err) return '操作失败';
    if (typeof err === 'string') return err;
    if (typeof err === 'object') {
      const obj = err as Record<string, unknown>;
      if (typeof obj.message === 'string' && obj.message.trim()) return obj.message;
    }
    return String(err);
  }

  async function refresh() {
    try {
      status = await systemApi.getGlobalShortcuts();
    } catch (e) {
      localError = extractErrorMessage(e);
    }
  }

  async function toggleMaster() {
    if (!status || busy) return;
    localError = null;
    if (recordingId) await cancelRecording();
    busy = true;
    try {
      status = await systemApi.setGlobalShortcutsEnabled(!status.enabled);
      onsaved?.();
    } catch (e) {
      localError = extractErrorMessage(e);
    } finally {
      busy = false;
    }
  }

  async function resetAll() {
    if (busy) return;
    localError = null;
    if (recordingId) await cancelRecording();
    busy = true;
    try {
      status = await systemApi.resetGlobalShortcuts();
      onsaved?.();
    } catch (e) {
      localError = extractErrorMessage(e);
    } finally {
      busy = false;
    }
  }

  async function startRecording(item: HotkeyBindingStatus) {
    if (busy) return;
    localError = null;
    if (recordingId === item.id) {
      await cancelRecording();
      return;
    }
    recordingId = item.id;
    liveMods = '';
    await systemApi.setGlobalShortcutsRecording(true).catch(() => {});
  }

  async function cancelRecording() {
    if (!recordingId) return;
    recordingId = null;
    liveMods = '';
    await systemApi.setGlobalShortcutsRecording(false).catch(() => {});
  }

  async function applyShortcut(actionId: string, accelerator: string) {
    localError = null;
    busy = true;
    recordingId = null;
    liveMods = '';
    try {
      status = await systemApi.updateGlobalShortcut(actionId, accelerator);
      onsaved?.();
    } catch (e) {
      localError = extractErrorMessage(e);
      await systemApi.setGlobalShortcutsRecording(false).catch(() => {});
    } finally {
      busy = false;
    }
  }

  function formatHeldModifiers(e: KeyboardEvent): string {
    const parts: string[] = [];
    if (e.ctrlKey) parts.push('Ctrl');
    if (e.altKey) parts.push('Alt');
    if (e.shiftKey) parts.push('Shift');
    if (e.metaKey) parts.push('Win');
    return parts.length > 0 ? `${parts.join(' + ')} + …` : '';
  }

  function handleWindowKeyDown(e: KeyboardEvent) {
    if (!recordingId) return;
    e.preventDefault();
    e.stopPropagation();

    const targetId = recordingId;

    if (e.code === 'Escape' && !e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey) {
      void cancelRecording();
      return;
    }

    if (
      (e.code === 'Backspace' || e.code === 'Delete') &&
      !e.ctrlKey &&
      !e.altKey &&
      !e.shiftKey &&
      !e.metaKey
    ) {
      void applyShortcut(targetId, '');
      return;
    }

    if (MODIFIER_CODES.has(e.code)) {
      liveMods = formatHeldModifiers(e);
      return;
    }

    const parts: string[] = [];
    if (e.ctrlKey) parts.push('Ctrl');
    if (e.altKey) parts.push('Alt');
    if (e.shiftKey) parts.push('Shift');
    if (e.metaKey) parts.push('Super');
    parts.push(e.code);

    void applyShortcut(targetId, parts.join('+'));
  }

  function handleWindowKeyUp(e: KeyboardEvent) {
    if (!recordingId) return;
    if (MODIFIER_CODES.has(e.code)) {
      liveMods = formatHeldModifiers(e);
    }
  }

  function handleWindowBlur() {
    if (recordingId) {
      void cancelRecording();
    }
  }

  onMount(() => {
    void refresh();
    window.addEventListener('keydown', handleWindowKeyDown, true);
    window.addEventListener('keyup', handleWindowKeyUp, true);
    window.addEventListener('blur', handleWindowBlur);
  });

  onDestroy(() => {
    window.removeEventListener('keydown', handleWindowKeyDown, true);
    window.removeEventListener('keyup', handleWindowKeyUp, true);
    window.removeEventListener('blur', handleWindowBlur);
    if (recordingId) {
      void systemApi.setGlobalShortcutsRecording(false).catch(() => {});
    }
  });
</script>

<section class="card shortcuts-card">
  <div class="head">
    <span class="head-ico tone-teal"><Keyboard size={16} /></span>
    <h3>全局快捷键</h3>
    <div class="head-actions">
      {#if status}
        <button
          type="button"
          class="pill-btn"
          class:active={status.enabled}
          disabled={busy}
          onclick={toggleMaster}
        >
          {status.enabled ? '已启用' : '已关闭'}
        </button>
      {/if}
      <button
        type="button"
        class="pill-btn ghost"
        disabled={busy}
        title="恢复所有快捷键为默认值"
        onclick={resetAll}
      >
        <RotateCcw size={13} />
        <span>恢复默认</span>
      </button>
    </div>
  </div>

  <p class="muted">
    主窗口隐藏到托盘或处于后台时同样响应；点击任意快捷键即可录制新组合键（录制时按 <code>Esc</code> 取消、<code>Backspace</code> 清空解绑）。
    若当前焦点窗口以「管理员身份」运行，Windows 权限隔离会优先把按键交给高权限窗口。
  </p>

  {#if conflictCount > 0}
    <div class="alert warn">
      <AlertTriangle size={15} />
      <span>
        检测到 <strong>{conflictCount}</strong> 项快捷键被系统或其他软件占用（如 Intel 核显旋转热键、微信/QQ、词典等），其余未冲突快捷键仍正常生效。点击冲突项右侧按钮即可更换按键。
      </span>
    </div>
  {/if}

  {#if localError}
    <div class="alert err">
      <AlertTriangle size={15} />
      <span>{localError}</span>
    </div>
  {/if}

  {#if status}
    <div class="shortcut-list" class:disabled-all={!status.enabled}>
      {#each status.items as item (item.id)}
        {@const isRecording = recordingId === item.id}
        {@const hasConflict = status.enabled && item.accelerator !== '' && !item.registered}
        {@const isCustom = item.accelerator !== item.defaultAccelerator}
        <div class="shortcut-row" class:row-conflict={hasConflict} class:row-recording={isRecording}>
          <div class="row-info">
            <div class="title-line">
              <span class="action-label">{item.label}</span>
              {#if !status.enabled}
                <span class="state-badge muted">已停用</span>
              {:else if !item.accelerator}
                <span class="state-badge muted">未绑定</span>
              {:else if item.registered}
                <span class="state-badge ok"><Check size={11} /> 已生效</span>
              {:else}
                <span class="state-badge conflict"><AlertTriangle size={11} /> 被占用</span>
              {/if}
            </div>
            {#if hasConflict && item.error}
              <p class="conflict-hint">{item.error}</p>
            {/if}
          </div>

          <div class="row-controls">
            <button
              type="button"
              class="kbd-btn"
              class:recording={isRecording}
              class:conflict={hasConflict}
              class:unbound={!item.accelerator}
              disabled={busy}
              title="点击录制自定义快捷键"
              onclick={() => startRecording(item)}
            >
              {#if isRecording}
                {liveMods || '请按下组合键… (Esc 取消)'}
              {:else}
                {item.displayKeys}
              {/if}
            </button>

            {#if isCustom && !isRecording}
              <button
                type="button"
                class="mini-icon-btn"
                disabled={busy}
                title={`恢复默认（${item.defaultDisplayKeys}）`}
                onclick={() => applyShortcut(item.id, item.defaultAccelerator)}
              >
                <RotateCcw size={13} />
              </button>
            {/if}

            {#if item.accelerator && !isRecording}
              <button
                type="button"
                class="mini-icon-btn"
                disabled={busy}
                title="清空解绑此快捷键"
                onclick={() => applyShortcut(item.id, '')}
              >
                <X size={13} />
              </button>
            {/if}
          </div>
        </div>
      {/each}
    </div>
  {/if}
</section>

<style>
  .head {
    display: flex;
    align-items: center;
    gap: 10px;
    margin-bottom: 10px;
  }
  .head h3 {
    margin: 0;
    font-size: 15px;
    font-weight: 600;
  }
  .head-ico {
    width: 30px;
    height: 30px;
    border-radius: var(--r-sm);
    display: grid;
    place-items: center;
    flex-shrink: 0;
  }
  .head-ico.tone-teal {
    background: rgba(20, 184, 166, 0.14);
    color: #14b8a6;
  }
  .head-actions {
    margin-left: auto;
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .pill-btn {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    padding: 5px 11px;
    border-radius: var(--r-sm);
    border: 1px solid var(--border);
    background: var(--panel-hover);
    color: var(--text-muted);
    font-size: 12px;
    font-weight: 500;
    cursor: pointer;
    transition: all 0.16s ease;
  }
  .pill-btn:hover:not(:disabled) {
    color: var(--text);
    border-color: var(--accent);
  }
  .pill-btn.active {
    background: var(--accent-soft);
    border-color: var(--accent);
    color: var(--accent);
    font-weight: 600;
  }
  .pill-btn:disabled {
    opacity: 0.55;
    cursor: not-allowed;
  }
  .muted {
    margin: 0;
    font-size: 12.5px;
    line-height: 1.55;
    color: var(--text-muted);
  }
  .muted code {
    padding: 1px 5px;
    border-radius: 4px;
    background: var(--panel-hover);
    font-size: 11.5px;
  }
  .alert {
    margin-top: 12px;
    padding: 9px 12px;
    border-radius: var(--r-sm);
    display: flex;
    align-items: flex-start;
    gap: 8px;
    font-size: 12px;
    line-height: 1.5;
  }
  .alert :global(svg) {
    flex-shrink: 0;
    margin-top: 2px;
  }
  .alert.warn {
    background: rgba(245, 158, 11, 0.11);
    border: 1px solid rgba(245, 158, 11, 0.3);
    color: #f59e0b;
  }
  .alert.err {
    background: rgba(239, 68, 68, 0.11);
    border: 1px solid rgba(239, 68, 68, 0.3);
    color: #ef4444;
  }
  .shortcut-list {
    margin-top: 14px;
    border: 1px solid var(--border-soft);
    border-radius: var(--r-md);
    overflow: hidden;
  }
  .shortcut-list.disabled-all {
    opacity: 0.68;
  }
  .shortcut-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 10px 14px;
    border-bottom: 1px solid var(--divider);
    font-size: 13px;
    transition: background 0.15s ease;
  }
  .shortcut-row:last-child {
    border-bottom: none;
  }
  .shortcut-row.row-recording {
    background: var(--accent-soft);
  }
  .shortcut-row.row-conflict {
    background: rgba(245, 158, 11, 0.05);
  }
  .row-info {
    min-width: 0;
    flex: 1;
  }
  .title-line {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }
  .action-label {
    font-weight: 500;
    color: var(--text);
  }
  .state-badge {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    padding: 1px 7px;
    border-radius: 999px;
    font-size: 11px;
    font-weight: 500;
  }
  .state-badge.ok {
    background: rgba(16, 185, 129, 0.13);
    color: #10b981;
  }
  .state-badge.conflict {
    background: rgba(245, 158, 11, 0.15);
    color: #f59e0b;
  }
  .state-badge.muted {
    background: var(--panel-hover);
    color: var(--text-muted);
  }
  .conflict-hint {
    margin: 4px 0 0;
    font-size: 11.5px;
    color: #f59e0b;
    line-height: 1.4;
  }
  .row-controls {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
  }
  .kbd-btn {
    padding: 4px 11px;
    border-radius: var(--r-xs);
    background: var(--panel-hover);
    border: 1px solid var(--border);
    font-size: 11.5px;
    font-family: inherit;
    font-weight: 600;
    color: var(--text);
    cursor: pointer;
    transition: all 0.15s ease;
  }
  .kbd-btn:hover:not(:disabled) {
    border-color: var(--accent);
    color: var(--accent);
  }
  .kbd-btn.unbound {
    color: var(--text-muted);
    font-weight: 400;
    border-style: dashed;
  }
  .kbd-btn.conflict {
    border-color: rgba(245, 158, 11, 0.55);
    color: #f59e0b;
  }
  .kbd-btn.recording {
    background: var(--accent);
    border-color: var(--accent);
    color: #fff;
    box-shadow: 0 0 0 2px var(--accent-soft);
  }
  .mini-icon-btn {
    width: 26px;
    height: 26px;
    border-radius: var(--r-xs);
    border: 1px solid transparent;
    background: transparent;
    color: var(--text-muted);
    display: grid;
    place-items: center;
    cursor: pointer;
    transition: all 0.15s ease;
  }
  .mini-icon-btn:hover:not(:disabled) {
    background: var(--panel-hover);
    border-color: var(--border);
    color: var(--text);
  }
</style>
