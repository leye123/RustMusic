<script lang="ts">
  import { onMount } from 'svelte';
  import { X, Plus, ListMusic, Loader2, Check } from '@lucide/svelte';
  import { manageApi, type Playlist } from '../../services/manage';
  import type { Song } from '../../types/music';

  interface Props {
    songs: Song[];
    onclose: () => void;
    /// 结果回调：页面用它显示统一的成功/失败提示
    ondone: (text: string, ok: boolean) => void;
  }
  let { songs, onclose, ondone }: Props = $props();

  let playlists = $state<Playlist[]>([]);
  let newName = $state('');
  let loading = $state(true);
  let busyId = $state<number | null>(null);
  let creating = $state(false);
  let errorMsg = $state('');

  const total = $derived(songs.length);

  async function loadPlaylists() {
    loading = true;
    try {
      playlists = await manageApi.listPlaylists();
    } catch (e) {
      errorMsg = String(e);
    } finally {
      loading = false;
    }
  }

  async function createAndAdd() {
    const name = newName.trim();
    if (!name) {
      errorMsg = '请输入歌单名称';
      return;
    }
    creating = true;
    try {
      const id = await manageApi.createPlaylist(name);
      newName = '';
      await loadPlaylists();
      await addTo(id);
    } catch (e) {
      errorMsg = String(e);
    } finally {
      creating = false;
    }
  }

  /** 本地/已物化歌曲直接加；未物化的云端歌曲先物化再加，重复由主键去重 */
  async function addTo(playlistId: number) {
    if (songs.length === 0) {
      ondone('没有可添加的歌曲', false);
      onclose();
      return;
    }
    busyId = playlistId;
    errorMsg = '';
    try {
      const direct = songs.filter((s) => s.id > 0).map((s) => s.id);
      const remoteByProvider = new Map<string, string[]>();
      for (const s of songs) {
        if (s.id <= 0 && s.remoteId) {
          const pid = s.providerId || 'kugou';
          const bucket = remoteByProvider.get(pid) ?? [];
          bucket.push(s.remoteId);
          remoteByProvider.set(pid, bucket);
        }
      }
      let added = 0;
      if (direct.length > 0) added += await manageApi.addToPlaylist(playlistId, direct);
      for (const [pid, rids] of remoteByProvider) {
        added += await manageApi.addRemoteToPlaylist(playlistId, rids, pid);
      }

      const skipped = total - added;
      const name = playlists.find((p) => p.id === playlistId)?.name ?? '歌单';
      ondone(
        skipped > 0
          ? `已加入「${name}」${added} 首，${skipped} 首已在歌单中`
          : `已加入「${name}」${added} 首`,
        true,
      );
      onclose();
    } catch (e) {
      errorMsg = String(e);
    } finally {
      busyId = null;
    }
  }

  onMount(loadPlaylists);
</script>

<svelte:window onkeydown={(e) => { if (e.key === 'Escape') onclose(); }} />

<div
  class="backdrop"
  onclick={(e) => { if (e.target === e.currentTarget) onclose(); }}
  role="presentation"
>
  <div class="picker" role="dialog" aria-modal="true" aria-label="加入歌单">
    <div class="head">
      <h3>加入歌单</h3>
      <span class="chip">{total} 首</span>
      <button class="icon-btn" onclick={onclose} title="关闭" aria-label="关闭"><X size={15} /></button>
    </div>

    <div class="create">
      <input
        class="field"
        bind:value={newName}
        placeholder="新建歌单并加入"
        onkeydown={(e) => { if (e.key === 'Enter') createAndAdd(); }}
      />
      <button class="btn primary" onclick={createAndAdd} disabled={creating || !newName.trim()}>
        {#if creating}<Loader2 size={13} class="rm-spin" />{:else}<Plus size={13} />{/if}
        新建
      </button>
    </div>

    {#if errorMsg}<p class="err">{errorMsg}</p>{/if}

    <div class="list">
      {#if loading}
        <div class="empty"><Loader2 size={14} class="rm-spin" /> 加载歌单…</div>
      {:else if playlists.length === 0}
        <div class="empty">还没有歌单，先在上方新建一个</div>
      {:else}
        {#each playlists as pl (pl.id)}
          <button class="row" onclick={() => addTo(pl.id)} disabled={busyId !== null}>
            <ListMusic size={14} />
            <span class="name">{pl.name}</span>
            <span class="n">{pl.songCount}</span>
            {#if busyId === pl.id}<Loader2 size={13} class="rm-spin" />{:else}<Check size={13} />{/if}
          </button>
        {/each}
      {/if}
    </div>

    <div class="foot">
      <button class="btn" onclick={onclose}>取消</button>
    </div>
  </div>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    background: rgba(0, 0, 0, 0.48);
    display: grid;
    place-items: center;
    z-index: 60;
    animation: modal-fade var(--t-fast) var(--ease);
  }
  .picker {
    width: min(430px, calc(100vw - 32px));
    max-height: 70vh;
    display: flex;
    flex-direction: column;
    gap: 12px;
    padding: 18px 20px;
    border-radius: var(--r-lg);
    background: var(--panel);
    border: 1px solid var(--border);
    box-shadow: var(--shadow-lg);
    animation: modal-pop var(--t-base) var(--ease);
  }
  .head {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .head h3 {
    margin: 0;
    font-size: 15px;
    font-weight: 600;
  }
  .head .icon-btn {
    margin-left: auto;
  }
  .create {
    display: flex;
    gap: 8px;
  }
  .create .field {
    flex: 1;
    min-width: 0;
    height: 34px;
    font-size: 12.5px;
  }
  .list {
    flex: 1;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: 2px 0;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 9px;
    padding: 9px 10px;
    font-size: 13px;
    border-radius: var(--r-sm);
    border: none;
    background: transparent;
    color: var(--text);
    cursor: pointer;
    text-align: left;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease);
  }
  .row:hover:not(:disabled) {
    background: var(--panel-hover);
  }
  .row:active:not(:disabled) {
    background: var(--selected);
  }
  .row .name {
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-weight: 500;
  }
  .row .n {
    font-size: 11px;
    color: var(--text-faint);
    font-variant-numeric: tabular-nums;
  }
  .empty {
    padding: 26px 8px;
    text-align: center;
    font-size: 12px;
    color: var(--text-muted);
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 6px;
  }
  .err {
    margin: 0;
    padding: 8px 10px;
    border-radius: var(--r-sm);
    background: var(--danger-soft);
    border: 1px solid var(--danger-border);
    font-size: 12px;
    color: var(--danger-text);
  }
  .foot {
    display: flex;
    justify-content: flex-end;
    padding-top: 4px;
    border-top: 1px solid var(--divider);
  }
</style>
