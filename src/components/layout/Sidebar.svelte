<script lang="ts">
  import type { Component } from 'svelte';
  import {
    House, Library, History, Clock3, Heart, ListMusic, Cloud, Disc3, Settings as SettingsIcon,
    PanelLeftClose, PanelLeftOpen,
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
    updateVersion?: string | null;
    updateReady?: boolean;
    onopenUpdate?: () => void;
  }
  let {
    current,
    onnavigate,
    version = '',
    collapsed = false,
    ontoggle,
    updateVersion = null,
    updateReady = false,
    onopenUpdate,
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
    {
      title: '在线平台',
      items: [
        { id: 'kugou', label: '酷狗音乐', icon: Cloud },
        { id: 'netease', label: '网易云音乐', icon: Disc3 },
      ],
    },
    { title: '偏好', items: [{ id: 'settings', label: '设置', icon: SettingsIcon }] },
  ];

  function isActive(id: string) {
    if (id === current) return true;
    if (id === 'local' && current === 'search') return true;
    return false;
  }
</script>

<aside class="sidebar" class:collapsed>
  <nav class="nav" aria-label="主导航">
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
            <span class="nav-ico">
              <item.icon size={18} strokeWidth={isActive(item.id) ? 2.15 : 1.75} />
              {#if item.id === 'settings' && updateVersion}
                <span class="nav-badge-dot" aria-hidden="true"></span>
              {/if}
            </span>
            <span class="nav-label">{item.label}</span>
          </button>
        {/each}
      </div>
    {/each}
  </nav>

  <div class="foot">
    {#if updateVersion}
      <button
        type="button"
        class="ver-badge has-update"
        onclick={() => onopenUpdate?.()}
        title={updateReady ? `v${updateVersion} 已就绪，点击重启更新` : `发现新版本 v${updateVersion}，点击查看`}
      >
        <span class="foot-dot update"></span>
        <span class="foot-text t-num">{updateReady ? '重启更新' : `新版 v${updateVersion}`}</span>
      </button>
    {:else}
      <div class="ver-badge">
        <span class="foot-dot"></span>
        <span class="foot-text t-num">{version ? `v${version}` : 'Rust 核心'}</span>
      </div>
    {/if}
    <button
      class="collapse-btn"
      onclick={() => ontoggle?.()}
      title={collapsed ? '展开导航栏' : '折叠导航栏'}
      aria-label={collapsed ? '展开导航栏' : '折叠导航栏'}
    >
      {#if collapsed}<PanelLeftOpen size={16} />{:else}<PanelLeftClose size={16} />{/if}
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
    border: 1px solid var(--border-soft);
    border-radius: var(--r-lg);
    box-shadow: var(--rim), var(--shell-shadow);
    padding: 6px 10px;
    overflow: hidden;
    transition: width var(--t-base) var(--ease);
  }
  .sidebar.collapsed {
    width: 66px;
    padding: 6px 8px;
  }
  @media (max-width: 620px) {
    .sidebar.collapsed {
      width: 52px;
      padding: 6px 5px;
    }
    .sidebar.collapsed .nav-item {
      height: 36px;
    }
  }
  .sidebar.collapsed .nav-group + .nav-group {
    margin-top: 10px;
    padding-top: 10px;
    border-top: 1px solid var(--divider);
  }
  .sidebar.collapsed .nav-item {
    height: 42px;
    padding: 0;
    justify-content: center;
  }
  .sidebar.collapsed .nav-item:hover .nav-ico {
    transform: scale(1.08);
  }
  .sidebar.collapsed .nav-label,
  .sidebar.collapsed .ver-badge,
  .sidebar.collapsed .nav-group-title {
    display: none;
  }
  .sidebar.collapsed .foot {
    justify-content: center;
    padding: 6px 0 4px;
  }
  .sidebar.collapsed .collapse-btn {
    margin-left: 0;
  }

  .nav {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 8px 0;
  }
  .nav-group + .nav-group {
    margin-top: 16px;
  }
  .nav-group-title {
    margin: 0 0 6px;
    padding: 0 11px;
    font-size: 10.5px;
    font-weight: 650;
    letter-spacing: 0.08em;
    text-transform: uppercase;
    color: var(--text-faint);
  }

  .nav-item {
    position: relative;
    display: flex;
    align-items: center;
    gap: 11px;
    width: 100%;
    height: 38px;
    padding: 0 11px;
    margin-bottom: 2px;
    border: 1px solid transparent;
    border-radius: var(--r-md);
    background: transparent;
    color: var(--text-muted);
    font-size: 13.5px;
    font-weight: 500;
    text-align: left;
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease),
      border-color var(--t-fast) var(--ease), transform var(--t-fast) var(--ease);
  }
  .nav-ico {
    position: relative;
    display: grid;
    place-items: center;
    flex-shrink: 0;
    transition: transform var(--t-fast) var(--ease);
  }
  .nav-badge-dot {
    position: absolute;
    top: -2px;
    right: -3px;
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--accent);
    box-shadow: 0 0 0 2px var(--sidebar);
  }
  .nav-item:hover {
    background: var(--panel-hover);
    color: var(--text);
  }
  .nav-item:active {
    transform: scale(0.97);
  }
  .nav-item.active {
    background: linear-gradient(
      90deg,
      var(--accent-soft-2) 0%,
      color-mix(in srgb, var(--accent-soft) 55%, transparent) 100%
    );
    border-color: color-mix(in srgb, var(--accent) 22%, transparent);
    color: var(--accent);
    font-weight: 650;
  }
  .nav-item.active::before {
    content: '';
    position: absolute;
    left: 3px;
    top: 9px;
    bottom: 9px;
    width: 3px;
    border-radius: var(--r-full);
    background: linear-gradient(180deg, var(--accent), var(--accent-2));
    box-shadow: 0 0 10px var(--accent-glow);
  }
  .sidebar.collapsed .nav-item.active::before {
    left: 2px;
    top: 11px;
    bottom: 11px;
  }
  .nav-item.active :global(svg) {
    color: var(--accent);
  }
  .nav-label {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .foot {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 10px 6px 6px;
    border-top: 1px solid var(--divider);
    flex-shrink: 0;
  }
  .ver-badge {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: 24px;
    padding: 0 9px;
    border-radius: var(--r-full);
    background: var(--panel-hover);
    border: 1px solid var(--border-soft);
  }
  .ver-badge.has-update {
    background: var(--accent-soft);
    border-color: var(--accent-border);
    color: var(--accent);
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), transform var(--t-fast) var(--ease);
  }
  .ver-badge.has-update:hover {
    background: var(--accent-soft-2);
    transform: translateY(-1px);
  }
  .ver-badge.has-update .foot-text {
    color: var(--accent);
    font-weight: 650;
  }
  .foot-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--success);
    box-shadow: 0 0 8px color-mix(in srgb, var(--success) 65%, transparent);
    flex-shrink: 0;
  }
  .foot-dot.update {
    background: var(--accent);
    box-shadow: 0 0 10px var(--accent-glow);
  }
  .foot-text {
    font-size: 11px;
    font-weight: 550;
    color: var(--text-muted);
  }
  .collapse-btn {
    margin-left: auto;
    display: grid;
    place-items: center;
    width: 30px;
    height: 30px;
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
</style>
