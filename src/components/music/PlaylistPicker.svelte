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
      const remote = songs
        .filter((s) => s.id <= 0 && s.remoteId)
        .map((s) => s.remoteId as string);
      let added = 0;
      if (direct.length > 0) added += await manageApi.addToPlaylist(playlistId, direct);
      if (remote.length > 0) added += await manageApi.addRemoteToPlaylist(playlistId, remote);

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

<div
  class="backdrop"
  onclick={(e) => { if (e.target === e.currentTarget) onclose(); }}
  onkeydown={(e) => { if (e.key === 'Escape') onclose(); }}
  role="presentation"
>
  <div class="picker" role="dialog" aria-label="加入歌单">
    <div class="head">
      <h3>加入歌单</h3>
      <span class="count">{total} 首</span>
      <button class="icon-btn" onclick={onclose} title="关闭" aria-label="关闭"><X size={15} /></button>
    </div>

    <div class="create">
      <input
        bind:value={newName}
        placeholder="新建歌单并加入"
        onkeydown={(e) => { if (e.key === 'Enter') createAndAdd(); }}
      />
      <button class="btn" onclick={createAndAdd} disabled={creating || !newName.trim()}>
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
  .backdrop { position: fixed; inset: 0; background: rgba(0, 0, 0, 0.42); display: grid; place-items: center; z-index: 60; }
  .picker { width: 420px; max-height: 70vh; display: flex; flex-direction: column; gap: 10px; padding: 16px; border-radius: 14px; background: var(--panel); border: 1px solid var(--border); }
  .head { display: flex; align-items: center; gap: 8px; }
  .head h3 { margin: 0; font-size: 15px; }
  .count { font-size: 11px; color: var(--text-muted); }
  .head .icon-btn { margin-left: auto; }
  .create { display: flex; gap: 6px; }
  .create input { flex: 1; min-width: 0; padding: 7px 9px; font-size: 12px; border-radius: 7px; border: 1px solid var(--border); background: var(--bg); color: var(--text); }
  .list { flex: 1; overflow-y: auto; display: flex; flex-direction: column; gap: 2px; }
  .row { display: flex; align-items: center; gap: 8px; padding: 8px 9px; font-size: 12.5px; border-radius: 7px; border: none; background: transparent; color: var(--text); cursor: pointer; text-align: left; }
  .row:hover:not(:disabled) { background: var(--panel-hover); }
  .row .name { flex: 1; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .row .n { font-size: 11px; color: var(--text-muted); }
  .empty { padding: 22px 8px; text-align: center; font-size: 12px; color: var(--text-muted); display: flex; align-items: center; justify-content: center; gap: 6px; }
  .err { margin: 0; font-size: 12px; color: #b91c1c; }
  .foot { display: flex; justify-content: flex-end; }
</style>
