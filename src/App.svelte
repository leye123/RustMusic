<script lang="ts">
  import { onMount } from 'svelte';
  import { invoke } from '@tauri-apps/api/core';
  import { listen } from '@tauri-apps/api/event';
  import { X, Info } from '@lucide/svelte';

  import TitleBar from './components/layout/TitleBar.svelte';
  import Sidebar from './components/layout/Sidebar.svelte';
  import TopBar from './components/layout/TopBar.svelte';
  import PlayerBar from './components/PlayerBar.svelte';
  import SideQueue from './components/SideQueue.svelte';
  import LyricsPanel from './components/LyricsPanel.svelte';

  import Home from './pages/Home.svelte';
  import LocalMusic from './pages/LocalMusic.svelte';
  import RecentPage from './pages/RecentPage.svelte';
  import Favorites from './pages/Favorites.svelte';
  import Playlists from './pages/Playlists.svelte';
  import KugouPage from './pages/KugouPage.svelte';
  import SettingsPage from './pages/SettingsPage.svelte';
  import SearchPage from './pages/SearchPage.svelte';

  import { playerApi } from './services/player';
  import { playerStore } from './stores/player.svelte';
  import { noticeStore } from './stores/notice.svelte';
  import { visualStore } from './stores/visual.svelte';

  type NavId =
    | 'home'
    | 'local'
    | 'recent'
    | 'new'
    | 'favorites'
    | 'playlists'
    | 'kugou'
    | 'settings'
    | 'search';
  type Theme = 'light' | 'dark';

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
    favorites: { title: '我的收藏', desc: '本地收藏与酷狗云端收藏' },
    playlists: { title: '我的歌单', desc: '自建歌单与曲目管理' },
    kugou: { title: '酷狗音乐', desc: '账号、同步与在线搜索' },
    settings: { title: '设置', desc: '外观、播放、存储与快捷键' },
    search: { title: '搜索', desc: '同时搜索本地音乐库与酷狗曲库' },
  };

  let currentPage = $state<NavId>('home');
  let globalQuery = $state('');
  let searchQuery = $state('');
  let showNowPlaying = $state(false);
  let theme = $state<Theme>('dark');
  /// 默认折叠成窄图标栏（对齐参考图的主界面结构），用户展开后会被记住
  let sidebarCollapsed = $state(true);
  /// 右侧常驻播放队列（参考图的主界面结构），默认开启，可关闭并持久化
  let showSideQueue = $state(true);
  let appInfo = $state<AppInfo | null>(null);

  // 统一提示条：播放错误 + 点播/队列操作失败（"点了没反应"类问题）
  const notice = noticeStore;
  let unlistenPlayer: (() => void) | null = null;
  let unlistenPlayerError: (() => void) | null = null;
  let unlistenNav: (() => void) | null = null;
  /// 托盘"播放队列"通过该计数通知播放栏打开队列面板
  let queueSignal = $state(0);

  function showPlayerError(msg: string) {
    noticeStore.show(msg, 6000);
  }

  function navigate(id: string) {
    if (id === currentPage) return;
    currentPage = id as NavId;
    showNowPlaying = false;
  }

  function runSearch(query: string) {
    searchQuery = query;
    currentPage = 'search';
    showNowPlaying = false;
  }

  function toggleTheme() {
    theme = theme === 'dark' ? 'light' : 'dark';
    document.documentElement.dataset.theme = theme;
    localStorage.setItem('rustmusic-theme', theme);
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

  // 主内容区的大面积氛围背景：跟随当前歌曲的专辑配色。
  // 没有在播歌曲时退回品牌紫的极淡氛围，避免整片死黑。
  const ambience = $derived(visualStore.backdrop ? visualStore.current : null);
  const ambienceStyle = $derived(
    ambience
      ? `--amb-1:${ambience.primary}; --amb-2:${ambience.secondary}; --amb-bg:${ambience.background}`
      : '',
  );

  onMount(() => {
    const saved = localStorage.getItem('rustmusic-theme');
    if (saved === 'light' || saved === 'dark') {
      theme = saved;
    }
    document.documentElement.dataset.theme = theme;
    sidebarCollapsed = localStorage.getItem('rustmusic-sidebar-collapsed') === '1';
    showSideQueue = localStorage.getItem('rustmusic-side-queue') !== '0';

    invoke<AppInfo>('get_app_info')
      .then((info) => (appInfo = info))
      .catch(() => {});

    playerApi.onState((s) => {
      playerStore.update(s);
      // 播放状态变化时同步加载专辑氛围（store 内部有切歌竞态保护）
      void visualStore.load(s.currentSongId ?? null);
    }).then((un) => (unlistenPlayer = un));
    playerApi.getState().then((s) => playerStore.update(s)).catch(() => {});

    listen<string>('player-error', (e) => showPlayerError(e.payload))
      .then((un) => (unlistenPlayerError = un))
      .catch(() => {});

    // 托盘菜单 / 系统入口发来的页面跳转请求
    listen<string>('nav-request', (e) => {
      const page = e.payload;
      if (page === 'queue') {
        showNowPlaying = false;
        queueSignal += 1;
      } else {
        navigate(page);
      }
    })
      .then((un) => (unlistenNav = un))
      .catch(() => {});

    return () => {
      if (unlistenPlayer) unlistenPlayer();
      if (unlistenPlayerError) unlistenPlayerError();
      if (unlistenNav) unlistenNav();
      noticeStore.clear();
    };
  });
</script>

<div class="app">
  <TitleBar />
  <div class="app-body">
    <Sidebar
      current={currentPage}
      onnavigate={navigate}
      version={appInfo?.version ?? ''}
      collapsed={sidebarCollapsed}
      ontoggle={toggleSidebar}
    />

    <main class="main" style={ambienceStyle}>
      <!-- 大面积动态氛围背景：颜色来自当前专辑封面，纯装饰 -->
      <div class="app-ambience" class:has-album={!!ambience} aria-hidden="true"></div>
      <TopBar
        title={pageInfo[currentPage].title}
        desc={pageInfo[currentPage].desc}
        bind:query={globalQuery}
        onsearch={runSearch}
        {theme}
        ontoggleTheme={toggleTheme}
        sideQueueOpen={showSideQueue}
        ontoggleSideQueue={toggleSideQueue}
      />

      <div class="page-scroll" class:is-now-playing={showNowPlaying}>
        {#if showNowPlaying}
          <div class="fade-in">
            <LyricsPanel onclose={() => (showNowPlaying = false)} />
          </div>
        {:else}
          <!-- 不再用 {#key currentPage} 强制整页重挂载：
               同组件换 prop（如 RecentPage played→added）现在由页面自己响应，
               入场动画移到全局 .page 上，页面挂载时自然重播。 -->
          {#if currentPage === 'home'}
            <Home onnavigate={navigate} />
          {:else if currentPage === 'local'}
            <LocalMusic />
          {:else if currentPage === 'recent'}
            <RecentPage kind="played" />
          {:else if currentPage === 'new'}
            <RecentPage kind="added" />
          {:else if currentPage === 'favorites'}
            <Favorites onnavigate={navigate} />
          {:else if currentPage === 'playlists'}
            <Playlists />
          {:else if currentPage === 'kugou'}
            <KugouPage />
          {:else if currentPage === 'settings'}
            <SettingsPage />
          {:else if currentPage === 'search'}
            <SearchPage query={searchQuery} />
          {/if}
        {/if}
      </div>
    </main>

    <SideQueue open={showSideQueue} onclose={closeSideQueue} />
  </div>

  {#if notice.message}
    <div class="toast" role="status">
      <Info size={15} />
      <span>{notice.message}</span>
      <button onclick={() => notice.clear()} title="关闭" aria-label="关闭提示">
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
</div>

<style>
  .app {
    display: flex;
    flex-direction: column;
    height: 100vh;
    background: var(--bg);
    color: var(--text);
  }
  .app-body {
    display: flex;
    min-height: 0;
    flex: 1;
  }
  .main {
    position: relative;
    display: flex;
    flex-direction: column;
    min-width: 0;
    flex: 1;
    overflow: hidden;
  }
  /*
   * 大面积氛围背景：两块超大径向渐变 + 强模糊，铺满整个内容区。
   * 用 transform 而不是改尺寸来做模糊扩散，避免触发大面积重排。
   */
  .app-ambience {
    position: absolute;
    /* 原来超出容器四周各 20%（总面积 196%），三块径向渐变全都要栅格化；收到 6% 足够藏住边缘 */
    inset: -6%;
    z-index: 0;
    pointer-events: none;
    opacity: 0.5;
    background:
      radial-gradient(46% 42% at 24% 18%, var(--amb-1, #6d6cf5) 0%, transparent 68%),
      radial-gradient(50% 46% at 78% 26%, var(--amb-2, #3a3f6b) 0%, transparent 66%),
      radial-gradient(60% 50% at 50% 96%, var(--amb-bg, #1a1e26) 0%, transparent 72%);
    /*
     * 刻意不加 filter: blur()：径向渐变本身已经是平滑过渡，模糊几乎看不出差别，
     * 却要对一个超出容器 40% 的面积做实时模糊——纯开销。
     */
    transition: background 800ms var(--ease), opacity 800ms var(--ease);
  }
  /* 没有在播歌曲时更淡，避免抢内容 */
  .app-ambience:not(.has-album) {
    opacity: 0.22;
  }
  /* 浅色主题：整页氛围只是"脏灰"，压到几乎看不出，保持白底通透 */
  :global([data-theme='light']) .app-ambience {
    opacity: 0.16;
  }
  /* 顶栏与滚动区必须压在背景之上 */
  .main > :global(.topbar),
  .page-scroll {
    position: relative;
    z-index: 1;
  }
  .page-scroll {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 22px 28px 10px;
  }
  .page-scroll.is-now-playing {
    overflow: hidden;
    padding: 0;
  }

  .fade-in {
    animation: page-in var(--t-page) var(--ease);
    height: 100%;
  }
  @keyframes page-in {
    from {
      opacity: 0;
      transform: translateY(4px);
    }
    to {
      opacity: 1;
      transform: none;
    }
  }

  .toast {
    position: fixed;
    right: 20px;
    bottom: calc(var(--player-h) + 14px);
    z-index: 80;
    display: flex;
    align-items: center;
    gap: 8px;
    max-width: 420px;
    padding: 10px 12px;
    border: 1px solid var(--border);
    border-radius: var(--r-md);
    background: var(--panel);
    color: var(--text);
    font-size: 12px;
    line-height: 1.5;
    box-shadow: 0 12px 30px rgba(0, 0, 0, 0.26);
  }
  .toast :global(svg) {
    flex-shrink: 0;
    color: var(--accent);
  }
  .toast button {
    margin-left: auto;
    display: grid;
    place-items: center;
    width: 20px;
    height: 20px;
    border: none;
    border-radius: var(--r-xs);
    background: transparent;
    color: var(--text-muted);
    cursor: pointer;
  }
  .toast button:hover {
    background: var(--panel-hover);
    color: var(--text);
  }
</style>
