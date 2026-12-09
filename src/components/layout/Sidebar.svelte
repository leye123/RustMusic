<script lang="ts">
  import type { Component } from 'svelte';
  import {
    House, Library, History, Clock3, Heart, ListMusic, Cloud, Settings as SettingsIcon,
    Music2, ChevronLeft, ChevronRight,
  } from '@lucide/svelte';

  interface NavItem {
    id: string;
    label: string;
    icon: Component;
  }
  interface Group {
    title: string;
    items: NavItem[];
  }

  interface Props {
    current: string;
    onnavigate: (id: string) => void;
    version?: string;
    collapsed?: boolean;
    ontoggle?: () => void;
  }
  let {
    current,
    onnavigate,
    version = '',
    collapsed = false,
    ontoggle,
  }: Props = $props();

  const groups: Group[] = [
    { title: '发现', items: [{ id: 'home', label: '首页', icon: House }] },
    {
      title: '我的音乐',
      items: [
        { id: 'local', label: '本地音乐', icon: Library },
        { id: 'recent', label: '最近播放', icon: History },
        { id: 'new', label: '最近添加', icon: Clock3 },
        { id: 'favorites', label: '我的收藏', icon: Heart },
        { id: 'playlists', label: '我的歌单', icon: ListMusic },
      ],
    },
    { title: '在线音乐', items: [{ id: 'kugou', label: '酷狗音乐', icon: Cloud }] },
    { title: '其他', items: [{ id: 'settings', label: '设置', icon: SettingsIcon }] },
  ];

  function isActive(id: string) {
    if (id === current) return true;
    // 搜索结果页归属到「本地音乐」的导航上下文
    if (id === 'local' && current === 'search') return true;
    return false;
  }
</script>

<aside class="sidebar" class:collapsed>
  <div class="brand">
    <div class="logo"><Music2 size={17} strokeWidth={2.1} /></div>
    <div class="brand-text">
      <span class="brand-name">RustMusic</span>
      <span class="brand-sub">本地优先</span>
    </div>
  </div>

  <nav class="nav">
    {#each groups as group (group.title)}
      <div class="nav-group">
        <p class="nav-group-title">{group.title}</p>
        {#each group.items as item (item.id)}
          <button
            class="nav-item"
            class:active={isActive(item.id)}
            onclick={() => onnavigate(item.id)}
            aria-current={isActive(item.id) ? 'page' : undefined}
            title={collapsed ? item.label : undefined}
          >
            <item.icon size={19} strokeWidth={1.8} />
            <span class="nav-label">{item.label}</span>
          </button>
        {/each}
      </div>
    {/each}
  </nav>

  <div class="foot">
    <span class="foot-dot"></span>
    <span class="foot-text">{version ? `v${version}` : 'Rust 核心'}</span>
    <button
      class="collapse-btn"
      onclick={() => ontoggle?.()}
      title={collapsed ? '展开导航栏' : '折叠导航栏'}
      aria-label={collapsed ? '展开导航栏' : '折叠导航栏'}
    >
      {#if collapsed}<ChevronRight size={16} />{:else}<ChevronLeft size={16} />{/if}
    </button>
  </div>
</aside>

<style>
  .sidebar {
    width: var(--sidebar-w);
    flex-shrink: 0;
    display: flex;
    flex-direction: column;
    background: var(--sidebar);
    border-right: 1px solid var(--border-soft);
    padding: 0 10px;
    transition: width var(--t-base) var(--ease);
  }
  /* 折叠态：窄图标栏（参考图 1 的左侧形态） */
  .sidebar.collapsed {
    width: 68px;
    padding: 0 8px;
  }
  /* 折叠后用细线分隔分组，替代被隐藏的分组标题 */
  .sidebar.collapsed .nav-group + .nav-group {
    margin-top: 10px;
    padding-top: 10px;
    border-top: 1px solid var(--border-soft);
  }
  .sidebar.collapsed .nav-item {
    height: 42px;
    border-radius: var(--r-md);
  }
  /* 折叠态悬停：图标略放大，配合 title 提示功能名 */
  .sidebar.collapsed .nav-item:hover :global(svg) {
    transform: scale(1.08);
  }
  .sidebar.collapsed .nav-item :global(svg) {
    transition: transform var(--t-fast) var(--ease);
  }
  .sidebar.collapsed .brand-text,
  .sidebar.collapsed .nav-label,
  .sidebar.collapsed .foot-text,
  .sidebar.collapsed .foot-dot,
  .sidebar.collapsed .nav-group-title {
    display: none;
  }

  .sidebar.collapsed .brand,
  .sidebar.collapsed .nav-item,
  .sidebar.collapsed .foot {
    justify-content: center;
    padding-left: 0;
    padding-right: 0;
  }
  .collapse-btn {
    margin-left: auto;
    display: grid;
    place-items: center;
    width: 28px;
    height: 28px;
    flex-shrink: 0;
    border: none;
    border-radius: var(--r-sm);
    background: transparent;
    color: var(--text-faint);
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease);
  }
  .collapse-btn:hover {
    background: var(--panel-hover);
    color: var(--text);
  }
  .sidebar.collapsed .collapse-btn {
    margin-left: 0;
  }

  .brand {
    display: flex;
    align-items: center;
    gap: 10px;
    height: var(--topbar-h);
    padding: 0 8px;
    flex-shrink: 0;
  }
  .logo {
    display: grid;
    place-items: center;
    width: 32px;
    height: 32px;
    border-radius: var(--r-md);
    background: var(--accent);
    color: var(--accent-contrast);
    flex-shrink: 0;
  }
  .brand-text {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .brand-name {
    font-size: 15px;
    font-weight: 650;
    letter-spacing: -0.01em;
    line-height: 1.2;
  }
  .brand-sub {
    font-size: 10.5px;
    color: var(--text-faint);
    letter-spacing: 0.02em;
  }

  .nav {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 6px 0 12px;
  }
  .nav-group + .nav-group {
    margin-top: 16px;
  }
  .nav-group-title {
    margin: 0 0 4px;
    padding: 0 12px;
    font-size: 10.5px;
    font-weight: 600;
    letter-spacing: 0.08em;
    text-transform: uppercase;
    color: var(--text-faint);
  }

  .nav-item {
    display: flex;
    align-items: center;
    gap: 10px;
    width: 100%;
    height: 40px;
    padding: 0 12px;
    border: none;
    border-radius: var(--r-md);
    background: transparent;
    color: var(--text-muted);
    font-size: 14px;
    text-align: left;
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease);
  }
  .nav-item:hover {
    background: var(--panel-hover);
    color: var(--text);
  }
  .nav-item.active {
    background: var(--accent-soft);
    color: var(--accent);
    font-weight: 600;
  }
  .nav-item.active :global(svg) {
    color: var(--accent);
  }

  .foot {
    display: flex;
    align-items: center;
    gap: 7px;
    height: 44px;
    padding: 0 12px;
    border-top: 1px solid var(--border-soft);
    flex-shrink: 0;
  }
  .foot-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--success);
    flex-shrink: 0;
  }
  .foot-text {
    font-size: 11px;
    color: var(--text-faint);
  }
</style>
