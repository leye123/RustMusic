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
    sideQueueOpen?: boolean;
    ontoggleSideQueue?: () => void;
    queueCount?: number;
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
    queueCount = 0,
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
    {#if desc}<span class="sep" aria-hidden="true">/</span><p class="desc">{desc}</p>{/if}
  </div>

  <div class="actions">
    {#if showSearch}
      <form class="search" onsubmit={submit} role="search">
        <Search size={15} class="search-icon" />
        <input
          bind:this={inputEl}
          bind:value={query}
          type="search"
          placeholder="搜索本地、酷狗与网易云歌曲、歌手、专辑…"
          aria-label="搜索本地音乐、酷狗与网易云歌曲"
        />
        {#if query}
          <button type="button" class="clear" onclick={clear} title="清空搜索" aria-label="清空搜索">
            <X size={13} />
          </button>
        {/if}
      </form>
    {/if}

    <div class="tool-group">
      {#if ontoggleSideQueue}
        <button
          class="pill-btn"
          class:is-active={sideQueueOpen}
          onclick={ontoggleSideQueue}
          title={sideQueueOpen ? '收起播放队列' : '展开播放队列'}
          aria-label={sideQueueOpen ? '收起播放队列' : '展开播放队列'}
        >
          <ListMusic size={16} />
          {#if queueCount > 0}
            <span class="q-badge t-num">{queueCount > 99 ? '99+' : queueCount}</span>
          {/if}
        </button>
      {/if}

      {#if ontoggleTheme}
        <button
          class="pill-btn"
          onclick={ontoggleTheme}
          title={theme === 'dark' ? '切换到浅色主题' : '切换到深色主题'}
          aria-label="切换主题"
        >
          {#if theme === 'dark'}<Sun size={16} />{:else}<Moon size={16} />{/if}
        </button>
      {/if}
    </div>
  </div>
</header>

<style>
  .topbar {
    height: var(--topbar-h);
    flex-shrink: 0;
    display: flex;
    align-items: center;
    gap: 16px;
    padding: 0 26px;
  }
  .title-wrap {
    display: flex;
    align-items: baseline;
    gap: 10px;
    min-width: 0;
  }
  .title {
    margin: 0;
    font-size: 20px;
    font-weight: 700;
    letter-spacing: -0.025em;
    line-height: 1.2;
    white-space: nowrap;
  }
  .sep {
    color: var(--border);
    font-size: 13px;
    user-select: none;
  }
  .desc {
    margin: 0;
    font-size: 12px;
    color: var(--text-faint);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .actions {
    margin-left: auto;
    display: flex;
    align-items: center;
    gap: 10px;
  }

  /* Spotlight 胶囊搜索框 */
  .search {
    display: flex;
    align-items: center;
    gap: 9px;
    width: 320px;
    height: 36px;
    padding: 0 13px;
    border: 1px solid var(--border-soft);
    border-radius: var(--r-full);
    background: var(--input-bg);
    color: var(--text-faint);
    box-shadow: inset 0 1px 2px rgba(0, 0, 0, 0.06);
    transition: width var(--t-base) var(--ease), border-color var(--t-fast) var(--ease),
      box-shadow var(--t-fast) var(--ease), background var(--t-fast) var(--ease);
  }
  .search:hover {
    border-color: var(--border);
    background: var(--panel);
  }
  .search:focus-within {
    width: 360px;
    border-color: var(--accent);
    background: var(--panel);
    box-shadow: var(--focus-ring);
    color: var(--accent);
  }
  .search input {
    flex: 1;
    min-width: 0;
    border: none;
    outline: none;
    box-shadow: none;
    background: transparent;
    color: var(--text);
    font-size: 12.5px;
  }
  .search input:focus-visible {
    box-shadow: none;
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
    width: 19px;
    height: 19px;
    border: none;
    border-radius: var(--r-full);
    background: var(--panel-hover);
    color: var(--text-muted);
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease);
  }
  .clear:hover {
    background: var(--selected);
    color: var(--text);
  }

  .tool-group {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 3px;
    border-radius: var(--r-full);
    background: var(--input-bg);
    border: 1px solid var(--border-soft);
  }
  .pill-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 5px;
    height: 30px;
    min-width: 30px;
    padding: 0 9px;
    border: none;
    border-radius: var(--r-full);
    background: transparent;
    color: var(--text-muted);
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease);
  }
  .pill-btn:hover {
    background: var(--panel-hover);
    color: var(--text);
  }
  .pill-btn.is-active {
    background: var(--accent-soft);
    color: var(--accent);
  }
  .q-badge {
    font-size: 10.5px;
    font-weight: 650;
    line-height: 1;
  }

  @media (max-width: 1180px) {
    .search {
      width: 240px;
    }
    .search:focus-within {
      width: 280px;
    }
    .desc,
    .sep {
      display: none;
    }
  }
  @media (max-width: 1020px) {
    .search {
      width: 190px;
    }
    .search:focus-within {
      width: 220px;
    }
  }
  @media (max-width: 820px) {
    .topbar {
      padding: 0 16px;
      gap: 10px;
    }
    .title {
      font-size: 17px;
    }
    .search {
      width: 165px;
      height: 33px;
      padding: 0 10px;
    }
    .search:focus-within {
      width: 195px;
    }
  }
  @media (max-width: 640px) {
    .topbar {
      padding: 0 10px;
      gap: 6px;
    }
    .title {
      font-size: 15px;
    }
    .actions {
      gap: 6px;
    }
    .search {
      width: 120px;
      height: 30px;
      gap: 5px;
      padding: 0 8px;
    }
    .search:focus-within {
      width: 155px;
    }
    .q-badge {
      display: none;
    }
    .pill-btn {
      padding: 0 6px;
      min-width: 28px;
      height: 28px;
    }
  }
</style>
