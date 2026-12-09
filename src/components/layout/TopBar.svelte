<script lang="ts">
  import { Search, X, Sun, Moon, ListMusic } from '@lucide/svelte';

  interface Props {
    title: string;
    desc?: string;
    query?: string;
    onsearch?: (query: string) => void;
    theme?: 'light' | 'dark';
    ontoggleTheme?: () => void;
    showSearch?: boolean;
    /// 右侧播放队列面板是否展开
    sideQueueOpen?: boolean;
    ontoggleSideQueue?: () => void;
  }

  let {
    title,
    desc = '',
    query = $bindable(''),
    onsearch,
    theme = 'dark',
    ontoggleTheme,
    showSearch = true,
    sideQueueOpen = false,
    ontoggleSideQueue,
  }: Props = $props();

  let inputEl: HTMLInputElement | null = $state(null);

  function submit(e: Event) {
    e.preventDefault();
    const value = query.trim();
    if (value) onsearch?.(value);
  }

  function clear() {
    query = '';
    inputEl?.focus();
  }
</script>

<header class="topbar">
  <div class="title-wrap">
    <h1 class="title">{title}</h1>
    {#if desc}<p class="desc">{desc}</p>{/if}
  </div>

  <div class="actions">
    {#if showSearch}
      <form class="search" onsubmit={submit} role="search">
        <Search size={16} class="search-icon" />
        <input
          bind:this={inputEl}
          bind:value={query}
          type="search"
          placeholder="搜索本地与酷狗歌曲 / 歌手 / 专辑"
          aria-label="搜索本地音乐与酷狗歌曲"
        />
        {#if query}
          <button type="button" class="clear" onclick={clear} title="清空搜索" aria-label="清空搜索">
            <X size={14} />
          </button>
        {/if}
      </form>
    {/if}

    {#if ontoggleSideQueue}
      <button
        class="icon-btn"
        class:is-active={sideQueueOpen}
        onclick={ontoggleSideQueue}
        title={sideQueueOpen ? '收起播放队列' : '展开播放队列'}
        aria-label={sideQueueOpen ? '收起播放队列' : '展开播放队列'}
      >
        <ListMusic size={17} />
      </button>
    {/if}

    {#if ontoggleTheme}
      <button
        class="icon-btn theme-btn"
        onclick={ontoggleTheme}
        title={theme === 'dark' ? '切换到浅色主题' : '切换到深色主题'}
        aria-label="切换主题"
      >
        {#if theme === 'dark'}<Sun size={17} />{:else}<Moon size={17} />{/if}
      </button>
    {/if}
  </div>
</header>

<style>
  .topbar {
    height: var(--topbar-h);
    flex-shrink: 0;
    display: flex;
    align-items: center;
    gap: 16px;
    padding: 0 24px;
    border-bottom: 1px solid var(--border-soft);
  }
  .title-wrap {
    min-width: 0;
  }
  .title {
    margin: 0;
    font-size: 22px;
    font-weight: 650;
    letter-spacing: -0.015em;
    line-height: 1.2;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .desc {
    margin: 3px 0 0;
    font-size: 11.5px;
    color: var(--text-faint);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .actions {
    margin-left: auto;
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .search {
    display: flex;
    align-items: center;
    gap: 8px;
    width: 360px;
    height: 42px;
    padding: 0 12px;
    border: 1px solid var(--border);
    border-radius: var(--r-md);
    background: var(--input-bg);
    color: var(--text-faint);
    transition: border-color var(--t-base) var(--ease), box-shadow var(--t-base) var(--ease),
      background var(--t-base) var(--ease);
  }
  .search:hover {
    border-color: var(--text-faint);
  }
  .search:focus-within {
    border-color: var(--accent);
    box-shadow: 0 0 0 3px var(--accent-soft);
    color: var(--accent);
  }
  .search input {
    flex: 1;
    min-width: 0;
    border: none;
    outline: none;
    background: transparent;
    color: var(--text);
    font-size: 13px;
  }
  .search input::-webkit-search-cancel-button {
    display: none;
  }
  .search input::placeholder {
    color: var(--text-faint);
  }
  .clear {
    display: grid;
    place-items: center;
    width: 20px;
    height: 20px;
    border: none;
    border-radius: var(--r-full);
    background: var(--panel-hover);
    color: var(--text-muted);
    cursor: pointer;
  }
  .clear:hover {
    color: var(--text);
  }

  @media (max-width: 1180px) {
    .search {
      width: 280px;
    }
    .desc {
      display: none;
    }
  }
  @media (max-width: 1040px) {
    .search {
      width: 220px;
    }
  }
</style>
