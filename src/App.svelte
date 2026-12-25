<script lang="ts">
  import { onMount, type Component } from 'svelte';
  import { invoke } from '@tauri-apps/api/core';
  import { listen } from '@tauri-apps/api/event';
  import { X, Info, Loader2 } from '@lucide/svelte';

  import TitleBar from './components/layout/TitleBar.svelte';
  import WindowResizeHandles from './components/layout/WindowResizeHandles.svelte';
  import Sidebar from './components/layout/Sidebar.svelte';
  import TopBar from './components/layout/TopBar.svelte';
  import CustomBackdrop from './components/layout/CustomBackdrop.svelte';
  import PlayerBar from './components/PlayerBar.svelte';
  import SideQueue from './components/SideQueue.svelte';
  import UpdateModal from './components/UpdateModal.svelte';
  import CloudShuffleModal from './components/CloudShuffleModal.svelte';
  import Home from './pages/Home.svelte';

  import { playerApi } from './services/player';
  import { systemApi } from './services/system';
  import { playerStore } from './stores/player.svelte';
  import { noticeStore } from './stores/notice.svelte';
  import { visualStore } from './stores/visual.svelte';
  import { updaterStore } from './stores/updater.svelte';
  import { backgroundStore } from './stores/background.svelte';
  import { themeStore } from './stores/theme.svelte';
  import { lyricsStore } from './stores/lyrics.svelte';

  type NavId =
    | 'home'
    | 'local'
    | 'recent'
    | 'new'
    | 'favorites'
    | 'playlists'
    | 'kugou'
    | 'netease'
    | 'settings'
    | 'search';

  interface AppInfo {
    name: string;
    version: string;
    phase: string;
  }

  const pageInfo: Record<NavId, { title: string; desc: string }> = {
    home: { title: '首页', desc: '最近听过、最近添加与收藏' },
    local: { title: '本地音乐', desc: '目录、扫描与本地歌曲库' },
    recent: { title: '最近播放', desc: '按时间倒序的真实播放记录' },
    new: { title: '最近添加', desc: '最近扫描入库的歌曲' },
    favorites: { title: '我的收藏', desc: '本地收藏与酷狗 / 网易云端收藏' },
    playlists: { title: '我的歌单', desc: '自建歌单与曲目管理' },
    kugou: { title: '酷狗音乐', desc: '二维码登录、同步与在线搜索' },
    netease: { title: '网易云音乐', desc: '原生直连、二维码登录与云端歌单' },
    settings: { title: '设置', desc: '外观、播放、存储与快捷键' },
    search: { title: '搜索', desc: '同时搜索本地音乐库、酷狗与网易云曲库' },
  };

  // 非首屏页面与全屏播放页按需加载：减小启动包体积，首次加载后缓存模块引用
  type LazyKey = Exclude<NavId, 'home' | 'new'> | 'lyrics';
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  type AnyComponent = Component<any>;
  const lazyLoaders: Record<LazyKey, () => Promise<{ default: AnyComponent }>> = {
    local: () => import('./pages/LocalMusic.svelte'),
    recent: () => import('./pages/RecentPage.svelte'),
    favorites: () => import('./pages/Favorites.svelte'),
    playlists: () => import('./pages/Playlists.svelte'),
    kugou: () => import('./pages/KugouPage.svelte'),
    netease: () => import('./pages/NeteasePage.svelte'),
    settings: () => import('./pages/SettingsPage.svelte'),
    search: () => import('./pages/SearchPage.svelte'),
    lyrics: () => import('./components/LyricsPanel.svelte'),
  };
  let loadedViews = $state<Partial<Record<LazyKey, AnyComponent>>>({});
  const inflightLoads = new Map<LazyKey, Promise<void>>();

  function ensureLoaded(key: LazyKey) {
    if (loadedViews[key] || inflightLoads.has(key)) return;
    const p = lazyLoaders[key]()
      .then((mod) => {
        loadedViews = { ...loadedViews, [key]: mod.default };
      })
      .catch((err) => {
        console.error(`[app] 加载页面 ${key} 失败`, err);
        noticeStore.show('页面加载失败，请重试', 4000);
      })
      .finally(() => {
        inflightLoads.delete(key);
      });
    inflightLoads.set(key, p);
  }

  let currentPage = $state<NavId>('home');
  let globalQuery = $state('');
  let searchQuery = $state('');
  let showNowPlaying = $state(false);
  const theme = $derived(themeStore.resolved);
  let sidebarCollapsed = $state(true);
  let showSideQueue = $state(true);
  let showCloudShuffle = $state(false);
  let appInfo = $state<AppInfo | null>(null);
  let viewportWidth = $state(typeof window !== 'undefined' ? window.innerWidth : 1200);
  // 窗口拉窄至 <= 860px 时自动收起侧栏为图标轨，拉宽后自动恢复用户偏好
  const effectiveSidebarCollapsed = $derived(sidebarCollapsed || viewportWidth <= 860);

  const notice = noticeStore;
  const queueCount = $derived(playerStore.state.queueLen);
  let queueSignal = $state(0);

  function showPlayerError(msg: string) {
    noticeStore.show(msg, 6000);
  }

  function navigate(id: string) {
    if (id === currentPage && !showNowPlaying) return;
    currentPage = id as NavId;
    showNowPlaying = false;
  }

  function runSearch(query: string) {
    searchQuery = query;
    currentPage = 'search';
    showNowPlaying = false;
  }

  function toggleTheme() {
    const next = themeStore.toggleLightDark();
    void systemApi.setTheme(next).catch(() => {});
  }

  function toggleSidebar() {
    sidebarCollapsed = !sidebarCollapsed;
    localStorage.setItem('rustmusic-sidebar-collapsed', sidebarCollapsed ? '1' : '0');
  }

  function closeSideQueue() {
    showSideQueue = false;
    localStorage.setItem('rustmusic-side-queue', '0');
  }

  function toggleSideQueue() {
    showSideQueue = !showSideQueue;
    localStorage.setItem('rustmusic-side-queue', showSideQueue ? '1' : '0');
  }

  $effect(() => {
    if (showNowPlaying) {
      ensureLoaded('lyrics');
      return;
    }
    if (currentPage === 'home') return;
    const key: LazyKey = currentPage === 'new' ? 'recent' : currentPage;
    ensureLoaded(key);
  });

  // 主画布动态氛围背景：跟随当前播放专辑色板，无播放时回退至克制的品牌星云光晕
  const ambience = $derived(visualStore.backdrop ? visualStore.current : null);
  const ambienceStyle = $derived(
    ambience
      ? `--amb-1:${ambience.primary}; --amb-2:${ambience.secondary}; --amb-bg:${ambience.background}`
      : '',
  );

  onMount(() => {
    let disposed = false;
    let unlistenPlayer: (() => void) | null = null;
    let unlistenPlayerError: (() => void) | null = null;
    let unlistenNav: (() => void) | null = null;
    let unlistenRestored: (() => void) | null = null;
    let unlistenVisibility: (() => void) | null = null;
    let restoreRaf = 0;
    let vpResizeRaf = 0;
    let prevNarrowQueue = typeof window !== 'undefined' ? window.innerWidth <= 960 : false;
    const onViewportResize = () => {
      if (vpResizeRaf) return;
      vpResizeRaf = requestAnimationFrame(() => {
        vpResizeRaf = 0;
        if (disposed) return;
        const w = window.innerWidth;
        viewportWidth = w;
        // 首次从宽窗缩窄到 <= 960px 时自动收起右侧队列，避免挡住主内容区（随时可点顶栏队列按钮以抽屉形式弹出）
        const narrowNow = w <= 960;
        if (narrowNow && !prevNarrowQueue && showSideQueue) {
          showSideQueue = false;
        }
        prevNarrowQueue = narrowNow;
      });
    };
    window.addEventListener('resize', onViewportResize);
    const stopUpdater = updaterStore.init();
    void backgroundStore.init();
    void lyricsStore.init();

    sidebarCollapsed = localStorage.getItem('rustmusic-sidebar-collapsed') === '1';
    showSideQueue = localStorage.getItem('rustmusic-side-queue') !== '0';

    systemApi
      .getSettings()
      .then((s) => {
        if (!disposed && s.theme) {
          themeStore.setMode(s.theme);
        }
      })
      .catch(() => {});

    invoke<AppInfo>('get_app_info')
      .then((info) => {
        if (!disposed) appInfo = info;
      })
      .catch(() => {});

    playerApi
      .onState((s) => {
        playerStore.update(s);
        void visualStore.load(s.currentSongId ?? null);
      })
      .then((un) => {
        if (disposed) un();
        else unlistenPlayer = un;
      })
      .catch(() => {});

    playerApi
      .getState()
      .then((s) => {
        if (!disposed) playerStore.update(s);
      })
      .catch(() => {});

    listen<string>('player-error', (e) => showPlayerError(e.payload))
      .then((un) => {
        if (disposed) un();
        else unlistenPlayerError = un;
      })
      .catch(() => {});

    listen<string>('nav-request', (e) => {
      const page = e.payload;
      if (page === 'queue') {
        showNowPlaying = false;
        queueSignal += 1;
      } else {
        navigate(page);
      }
    })
      .then((un) => {
        if (disposed) un();
        else unlistenNav = un;
      })
      .catch(() => {});

    // 接收后端基于 Win32 IsIconic 的真实可见性通知：主窗口最小化/隐藏到托盘时
    // 立即暂停全站 CSS 无限循环动画，避免 Chromium 后台空转合成帧
    listen<boolean>('window-visibility', (e) => {
      if (disposed) return;
      document.documentElement.classList.toggle('win-hidden', !e.payload);
    })
      .then((un) => {
        if (disposed) un();
        else unlistenVisibility = un;
      })
      .catch(() => {});

    // 从长时间最小化 / 托盘隐藏 / 休眠恢复后同步最新播放状态并触发一帧合成器重绘
    listen('window-restored', () => {
      if (disposed) return;
      document.documentElement.classList.remove('win-hidden');
      playerApi
        .getState()
        .then((s) => {
          if (!disposed) {
            playerStore.update(s);
            void visualStore.load(s.currentSongId ?? null);
          }
        })
        .catch(() => {});
      cancelAnimationFrame(restoreRaf);
      restoreRaf = requestAnimationFrame(() => {
        if (disposed) return;
        window.dispatchEvent(new Event('resize'));
      });
    })
      .then((un) => {
        if (disposed) un();
        else unlistenRestored = un;
      })
      .catch(() => {});

    return () => {
      disposed = true;
      cancelAnimationFrame(restoreRaf);
      if (vpResizeRaf) cancelAnimationFrame(vpResizeRaf);
      window.removeEventListener('resize', onViewportResize);
      document.documentElement.classList.remove('win-hidden');
      stopUpdater();
      unlistenPlayer?.();
      unlistenPlayerError?.();
      unlistenNav?.();
      unlistenRestored?.();
      unlistenVisibility?.();
      noticeStore.clear();
      lyricsStore.dispose();
    };
  });
</script>

<div class="app">
  <WindowResizeHandles />
  <!-- 沉浸播放页自带全屏 AlbumBackdrop，进入沉浸页时卸载背后完全被遮挡的自定义背景，避免同时解码两份 1080p 位图 -->
  {#if !showNowPlaying}
    <CustomBackdrop />
  {/if}
  <TitleBar />
  <div class="app-body">
    <Sidebar
      current={currentPage}
      onnavigate={navigate}
      version={appInfo?.version ?? ''}
      collapsed={effectiveSidebarCollapsed}
      ontoggle={toggleSidebar}
      updateVersion={updaterStore.hasAvailableUpdate ? (updaterStore.checkResult?.version ?? null) : null}
      updateReady={updaterStore.readyToInstall}
      onopenUpdate={() => updaterStore.openModal()}
    />

    <main class="main" class:is-immersive={showNowPlaying} style={ambienceStyle}>
      <!-- 专辑驱动的大面积氛围光晕：沉浸歌词页或已启用自定义背景时卸载，避免双层重叠 -->
      {#if !showNowPlaying && !backgroundStore.active}
        <div class="app-ambience" class:has-album={!!ambience} aria-hidden="true"></div>
      {/if}

      {#if !showNowPlaying}
        <TopBar
          title={pageInfo[currentPage].title}
          desc={pageInfo[currentPage].desc}
          bind:query={globalQuery}
          onsearch={runSearch}
          {theme}
          ontoggleTheme={toggleTheme}
          sideQueueOpen={showSideQueue}
          ontoggleSideQueue={toggleSideQueue}
          {queueCount}
        />
      {/if}

      <div class="page-scroll" class:is-now-playing={showNowPlaying}>
        {#if showNowPlaying}
          {#if loadedViews.lyrics}
            {@const LyricsView = loadedViews.lyrics}
            <div class="fade-in">
              <LyricsView onclose={() => (showNowPlaying = false)} />
            </div>
          {:else}
            <div class="loading-state"><Loader2 size={16} class="rm-spin" /> 加载沉浸播放页…</div>
          {/if}
        {:else if currentPage === 'home'}
          <Home
            onnavigate={navigate}
            onopenNowPlaying={() => (showNowPlaying = true)}
            onopenCloudShuffle={() => (showCloudShuffle = true)}
          />
        {:else if currentPage === 'local'}
          {#if loadedViews.local}
            {@const LocalView = loadedViews.local}
            <LocalView />
          {:else}
            <div class="loading-state"><Loader2 size={16} class="rm-spin" /> 加载中…</div>
          {/if}
        {:else if currentPage === 'recent'}
          {#if loadedViews.recent}
            {@const RecentView = loadedViews.recent}
            <RecentView kind="played" />
          {:else}
            <div class="loading-state"><Loader2 size={16} class="rm-spin" /> 加载中…</div>
          {/if}
        {:else if currentPage === 'new'}
          {#if loadedViews.recent}
            {@const RecentView = loadedViews.recent}
            <RecentView kind="added" />
          {:else}
            <div class="loading-state"><Loader2 size={16} class="rm-spin" /> 加载中…</div>
          {/if}
        {:else if currentPage === 'favorites'}
          {#if loadedViews.favorites}
            {@const FavView = loadedViews.favorites}
            <FavView onnavigate={navigate} />
          {:else}
            <div class="loading-state"><Loader2 size={16} class="rm-spin" /> 加载中…</div>
          {/if}
        {:else if currentPage === 'playlists'}
          {#if loadedViews.playlists}
            {@const PlaylistsView = loadedViews.playlists}
            <PlaylistsView onopenCloudShuffle={() => (showCloudShuffle = true)} />
          {:else}
            <div class="loading-state"><Loader2 size={16} class="rm-spin" /> 加载中…</div>
          {/if}
        {:else if currentPage === 'kugou'}
          {#if loadedViews.kugou}
            {@const KugouView = loadedViews.kugou}
            <KugouView />
          {:else}
            <div class="loading-state"><Loader2 size={16} class="rm-spin" /> 加载中…</div>
          {/if}
        {:else if currentPage === 'netease'}
          {#if loadedViews.netease}
            {@const NeteaseView = loadedViews.netease}
            <NeteaseView />
          {:else}
            <div class="loading-state"><Loader2 size={16} class="rm-spin" /> 加载中…</div>
          {/if}
        {:else if currentPage === 'settings'}
          {#if loadedViews.settings}
            {@const SettingsView = loadedViews.settings}
            <SettingsView />
          {:else}
            <div class="loading-state"><Loader2 size={16} class="rm-spin" /> 加载中…</div>
          {/if}
        {:else if currentPage === 'search'}
          {#if loadedViews.search}
            {@const SearchView = loadedViews.search}
            <SearchView query={searchQuery} />
          {:else}
            <div class="loading-state"><Loader2 size={16} class="rm-spin" /> 加载中…</div>
          {/if}
        {/if}
      </div>
    </main>

    <SideQueue
      open={showSideQueue && !showNowPlaying}
      onclose={closeSideQueue}
      onopenCloudShuffle={() => (showCloudShuffle = true)}
    />
  </div>

  {#if notice.message}
    <div class="toast" role="status">
      <Info size={15} />
      <span>{notice.message}</span>
      {#if notice.action}
        <button
          class="toast-action"
          onclick={() => {
            const fn = notice.action?.run;
            notice.clear();
            fn?.();
          }}
        >
          {notice.action.label}
        </button>
      {/if}
      <button class="toast-close" onclick={() => notice.clear()} title="关闭" aria-label="关闭提示">
        <X size={14} />
      </button>
    </div>
  {/if}

  <PlayerBar
    onLyrics={() => (showNowPlaying = !showNowPlaying)}
    lyricsActive={showNowPlaying}
    {queueSignal}
    queueOpen={showSideQueue}
    ontogglequeue={toggleSideQueue}
  />

  <UpdateModal />

  {#if showCloudShuffle}
    <CloudShuffleModal
      onclose={() => (showCloudShuffle = false)}
      onnavigate={navigate}
    />
  {/if}
</div>

<style>
  .app {
    position: relative;
    display: flex;
    flex-direction: column;
    height: 100vh;
    background: var(--shell);
    color: var(--text);
  }
  .app > :global(.titlebar),
  .app-body {
    position: relative;
    z-index: 1;
  }
  .app-body {
    display: flex;
    min-height: 0;
    flex: 1;
    gap: var(--shell-gap);
    padding: 0 var(--shell-gap);
  }
  .main {
    position: relative;
    display: flex;
    flex-direction: column;
    min-width: 0;
    flex: 1;
    overflow: hidden;
    border-radius: var(--r-lg);
    background: var(--bg);
    border: 1px solid var(--border-soft);
    box-shadow: var(--rim), var(--shell-shadow);
  }
  .main.is-immersive {
    background: var(--bg);
  }
  /*
   * 专辑驱动的顶部氛围光幕：仅用径向渐变平滑过渡，不加 filter: blur()，保持零 GPU 负担。
   */
  .app-ambience {
    position: absolute;
    inset: -8%;
    z-index: 0;
    pointer-events: none;
    opacity: 0.42;
    background:
      radial-gradient(52% 40% at 18% 0%, var(--amb-1, #7c75ff) 0%, transparent 66%),
      radial-gradient(48% 38% at 84% 6%, var(--amb-2, #38bdf8) 0%, transparent 64%),
      radial-gradient(64% 45% at 50% 100%, var(--amb-bg, #151924) 0%, transparent 72%);
    transition: background 900ms var(--ease), opacity 700ms var(--ease);
  }
  .app-ambience:not(.has-album) {
    opacity: 0.16;
  }
  :global([data-theme='light']) .app-ambience {
    opacity: 0.14;
  }
  :global([data-theme='light']) .app-ambience:not(.has-album) {
    opacity: 0.08;
  }
  .main > :global(.topbar),
  .page-scroll {
    position: relative;
    z-index: 1;
  }
  .page-scroll {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 8px 26px 20px;
  }
  @media (max-width: 780px) {
    .page-scroll {
      padding: 6px 14px 16px;
    }
  }
  @media (max-width: 560px) {
    .page-scroll {
      padding: 4px 10px 14px;
    }
  }
  .page-scroll.is-now-playing {
    overflow: hidden;
    padding: 0;
  }

  .fade-in {
    animation: page-in var(--t-page) var(--ease);
    height: 100%;
  }

  .toast {
    position: fixed;
    right: 22px;
    bottom: calc(var(--player-h) + 22px);
    z-index: 95;
    display: flex;
    align-items: center;
    gap: 10px;
    max-width: 480px;
    padding: 10px 14px;
    border: 1px solid var(--border);
    border-radius: var(--r-md);
    background: var(--panel-elevated);
    color: var(--text);
    font-size: 12.5px;
    line-height: 1.5;
    box-shadow: var(--rim), var(--shadow-lg);
    animation: menu-in var(--t-base) var(--ease);
  }
  .toast :global(svg) {
    flex-shrink: 0;
    color: var(--accent);
  }
  .toast-action {
    flex-shrink: 0;
    height: 24px;
    padding: 0 9px;
    border: 1px solid var(--accent-border);
    border-radius: var(--r-sm);
    background: var(--accent-soft);
    color: var(--accent);
    font-size: 11.5px;
    font-weight: 600;
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease);
  }
  .toast-action:hover {
    background: var(--accent-soft-2);
  }
  .toast-close {
    margin-left: auto;
    display: grid;
    place-items: center;
    width: 22px;
    height: 22px;
    flex-shrink: 0;
    border: none;
    border-radius: var(--r-xs);
    background: transparent;
    color: var(--text-muted);
    cursor: pointer;
    transition: background var(--t-fast) var(--ease), color var(--t-fast) var(--ease);
  }
  .toast-close:hover {
    background: var(--panel-hover);
    color: var(--text);
  }
</style>
