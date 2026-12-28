# RustMusic Engineering Reviewer & Optimization Baseline

> 本文档面向后续接手 **RustMusic** 代码审查、架构重构与性能优化的 AI Agent 与工程师。
> 所有数据均来自仓库实测（基线版本 **`v0.9.0`**，最新校准日期 `2026-12-28`），严禁凭猜测修改未验证的业务逻辑或突破下述工程红线。

---

## 1. Agent 接手工作流（执行前必读）

1. **先读基线，再定方案**：优先核对第 2 节实测基线、第 4 节代码热点与第 6 节工程红线，避免重复踩已修复的 Windows / WebView2 / 音频引擎坑。
2. **严守功能与兼容约束**：
   - 不删除或弱化既有核心功能、快捷键、设置项或数据迁移兼容路径。
   - 不随意更改已注册 Tauri 命令的入参/出参结构与事件名；新增字段务必保持反序列化向后兼容（`#[serde(default)]`）。
   - 本项目常在离线/受限网络下构建（见第 8 节），**禁止随意引入重型新 crate 或 npm 依赖**；若确需新增依赖，须先确认是否已在 `Cargo.lock` 中或取得用户确认。
3. **修改后必须过门禁**：所有代码改动完成后至少执行第 8 节的三项静态/单测检查（`pnpm run check`、`pnpm build`、`cargo test --lib --offline`），涉及窗口/透明/渲染/系统集成的改动必须明确提示需要 Windows 真机验证的项目。

---

## 2. 项目基线快照（v0.9.0 实测）

### 2.1 运行环境与核心技术栈

| 维度 | 实测版本 / 配置 |
| --- | --- |
| 应用版本 | `0.9.0`（`package.json` / `src-tauri/Cargo.toml` / `src-tauri/tauri.conf.json` 三处保持同步） |
| 目标平台 | Windows 10 / 11（x64），NSIS `currentUser` LZMA 安装包，Windows 专有代码以 `#[cfg(windows)]` 隔离 |
| 前端栈 | Svelte `5.59.1`（Runes）+ TypeScript `5.x` + Vite `8.3.8` + Tailwind CSS `4.3.5` + `@lucide/svelte 1.77.0` |
| 桌面壳 | Tauri `2`（CLI `2.12.6`，插件：`global-shortcut 2.4.1`、`single-instance 2`、`updater 2`） |
| 音频与解析 | `symphonia 0.6`（`all`）+ `cpal 0.18` + `windows 0.62` 原生 WASAPI 独占 COM + 纯 Rust 零依赖 DSP 链（EQ/9大音效/EBU R128/Crossfade/BS.775-3/4档Kaiser重采样）+ `rustfft 6.4` + `lofty 0.25` + `flate2 1` |
| 存储与网络 | `rusqlite 0.43`（bundled SQLite，WAL + 5s `busy_timeout`）+ `reqwest 0.12` + `tokio 1` + `notify 8` |
| Windows 原生 | `windows 0.62`（含 WASAPI Audio/MMDevice/SMTC/Taskbar/Shell）+ `windows-sys 0.61` + `webview2-com 0.39`（必须与 Tauri 传递版本一致） |

### 2.2 代码规模与质量基线

| 指标 | 实测数值 |
| --- | --- |
| Rust 源码（`src-tauri/src/`） | **125** 个 `.rs` 文件 / **44,562** 行 |
| 前端源码（`src/`：`.ts`/`.svelte`/`.css`） | **74** 个文件 / **30,950** 行（另含 `public/theme-init.js` 零内联脚本主题初始化） |
| 源码合计 | **199** 个文件 / **75,512** 行 |
| 已注册 `#[tauri::command]` | **222** 个（含 `commands/audio_center.rs` 新增 40 个，与 `lib.rs` `generate_handler![]` 一致） |
| SQLite Schema | **v11**，共 **21** 张业务表（含 `audio_loudness_cache`）、**15** 个显式索引 |
| WebView / Vite HTML 入口 | **3** 个（`index.html`、`mini.html`、`desktop-lyrics.html`，已启用严格 `script-src 'self'` CSP） |
| 前端静态检查（`pnpm run check`） | `svelte-check` + `tsc --noEmit`：**0 errors, 0 warnings** |
| Rust 单元测试（`cargo test --lib --offline`） | **367 passed, 0 failed, 3 ignored**，**0 编译器与 Clippy 警告**（`cargo clippy --all-targets -- -D warnings`） |
| 前端单元测试 | **暂无**（当前无 Vitest/Playwright，见第 7 节 P1 待办） |
| 生产构建耗时（`pnpm build`） | 约 **5.4s** |
| 签名 NSIS 安装包体积 | `RustMusic_0.9.0_x64-setup.exe`（约 **7.49 MiB**）；`.sig` = 440 B；`latest.json` ≈ 6 KB |

### 2.3 Vite 生产包体基线（`dist/assets/`）

> 用于衡量前端拆包、懒加载与样式瘦身优化前后的实际收益。

| 产物 Chunk | 原始大小 | Gzip 大小 | 备注 |
| --- | ---: | ---: | --- |
| `main` (JS) | 114.77 kB | 37.73 kB | 主窗口主包（含公共运行时、8 方向缩放与核心布局） |
| `app` (JS) | 85.02 kB | 30.08 kB | 跨入口共享公共层 |
| `SettingsPage` (JS) | 75.37 kB | 24.19 kB | 路由懒加载页，当前最大单页 chunk |
| `LyricsPanel` (JS) | 53.77 kB | 18.07 kB | 沉浸封面 + 歌词面板 + 频谱 + 导出控制 |
| `Favorites` (JS) | 24.56 kB | 7.96 kB | 收藏页 |
| `LocalMusic` (JS) | 19.48 kB | 7.11 kB | 本地音乐页（歌曲/专辑/艺术家） |
| `Playlists` (JS) | 17.86 kB | 6.40 kB | 自建歌单页 |
| `mini` (JS) | 15.69 kB | 5.61 kB | 灵动岛迷你播放器入口（胶囊 + 展开卡片双态） |
| `desktopLyrics` (JS) | 14.76 kB | 5.31 kB | 独立桌面悬浮歌词入口（极轻量） |
| `main` (CSS) | 56.72 kB | 9.16 kB | 主窗口聚合样式 |
| `app` (CSS) | 35.83 kB | 8.68 kB | 全局 Token、6 套皮肤、主题与窗口透明豁免 |
| `LyricsPanel` (CSS) | 27.03 kB | 5.23 kB | 沉浸封面与同步歌词样式 |
| `SettingsPage` (CSS) | 25.90 kB | 4.40 kB | 设置页样式 |
| `mini` (CSS) | 12.18 kB | 2.49 kB | 灵动岛胶囊与展开卡片样式 |

---

## 3. 系统架构、多窗口拓扑与通信边界

### 3.1 后端分层模块分布（`src-tauri/src/`）

| 目录 | 文件数 | 核心职责 |
| --- | ---: | --- |
| `audio/` | 16 | Symphonia 流式解码（含 Gapless 元数据裁剪）、CPAL 共享 + Windows WASAPI 独占输出（`wasapi_exclusive.rs`）、无锁环形缓冲、统一 DSP 架构与遥测（`dsp.rs`）、1–32 段 RBJ 参数/图形 EQ（`eq.rs`）、9 大可重排 DSP 音效链（`effects.rs`）、12 套等响度内置预设（`presets.rs`）、ITU-R BS.1770-4 / EBU R128 + 4× True Peak（`loudness.rs`、`replaygain.rs`）、PCM 淡化与双流 Crossfade（`fade.rs`）、BS.775-3 多声道混音（`channel.rs`）、4 档 Kaiser 多相 FIR 重采样（`resampler.rs`）、输出设备管理（`output.rs`）及 `AudioEngine` |
| `commands/` | 14 | Tauri IPC 薄边界层（共 214 个命令；外加 `lib.rs` 1 个、`system/mini.rs` 7 个，总计 222）：`audio_center.rs`(40)、`player.rs`(30)、`system.rs`(29)、`manage.rs`(19)、`auth.rs`(18)、`lyrics.rs`(17)、`library.rs`(15)、`media.rs`(14)、`sync.rs`(9)、`visual.rs`(7)、`updater.rs`(6)、`provider.rs`(5)、`storage.rs`(5) |
| `database/` | 14 | SQLite 连接池管理（`connection.rs`）、顺序迁移脚本（`migrations.rs`, v11）与 10 个仓储（新增 `loudness_repo.rs` 供 EBU R128 扫描缓存） |
| `lyrics/` | 12 | 统一模型 `model.rs`(360)、插件化注册表 `parser.rs`(192)、LRC/ELRC `lrc.rs`(514)、纯 Rust XML/TTML `ttml.rs`(989)、网易云 YRC `yrc.rs`(361)、酷狗 KRC 解密 `krc.rs`(361)、双语自适应对齐 `bilingual.rs`(263)、O(log n) 同步引擎 `sync.rs`(189)、Lofty 只读标签 `tags.rs`(106)、多格式本地查找 `finder.rs`(233)、平台优先缓存编排 `manager.rs`(992) |
| `providers/` | — | 抽象 `MusicProvider` trait + `kugou/`（原生协议、二维码登录、云歌单、KRC/音频解析与缓存）+ `netease/`（AES-128-ECB `eapi`、二维码登录、`/api/song/lyric/v1`、30s 试听拦截） |
| `services/` | — | `player_controller`、`queue_health`（跨平台队列自愈）、队列持久化、`sync_service`、`cloud_shuffle`（跨平台云随机抽选）、`export`（MP3+LRC 导出、魔数检测与 Win32 Explorer 原生高亮定位） |
| `system/` | 15 | `updater.rs`(1014)、`lifecycle.rs`(832)、`desktop_lyrics.rs`(709)、`hotkey.rs`(570)、`window_shape.rs`(406)、`taskbar.rs`(403)、`state_sync.rs`(302)、`media_controls.rs`(276)、`mini.rs`(274)、`tray.rs`(202)、`sleep_timer.rs`(100)、`secure.rs`(98)、`window.rs`(67)、`events.rs`(33) |
| `visual/` | — | 专辑主色调提取、本地背景图片缩放与预渲染模糊（避免 WebView2 实时 `backdrop-filter` 显存暴涨） |
| `library/` | — | 增量扫描器（`is_busy` CAS 防并发）、`notify` 3 秒去抖目录监听、Lofty 元数据读取 |
| `storage/` & `cache/` | — | 数据目录解析（含 `RUSTMUSIC_DATA_DIR` 覆盖与 `storage.json` 迁移）、封面缓存 |
| `domain/` | — | `Song`、`RemoteTrack`、`PlaybackState` 等领域结构体 |

### 3.2 三窗口拓扑（关键架构事实）

| 窗口 Label | HTML / TS 入口 | 特性与 Win32 样式 | 设计边界 |
| --- | --- | --- | --- |
| `main` | `index.html` → `src/main.ts` | 无原生装饰、最小 `460×500`、8 方向 `WindowResizeHandles`、Win11 DWM 圆角 / Win10 GDI 裁剪、`WS_CLIPCHILDREN` + 主题同色 `WM_ERASEBKGND` + `SetDefaultBackgroundColor`、`SetWindowSubclass` 接管 `WM_NCCALCSIZE` | 主应用；响应式折叠侧栏/队列；支持最小化托盘与可选 `TrySuspend` 挂起（悬浮歌词或灵动岛可见时自动降级防连带冻结）；软件模式下还原零闪屏 |
| `mini` | `mini.html` → `src/mini.ts` | 透明无边框置顶、`background_color(0,0,0,0)`、`WS_EX_TOOLWINDOW`（**禁用 `WS_EX_NOACTIVATE`** 以支持自由拖动）、胶囊 `296×58` ↔ 展开 `396×224` | 灵动岛迷你播放器（默认关闭且不创建进程；托盘悬停弹出默认关闭）；隐藏超 60s 自动销毁回收内存；`app.css` 豁免不透明底色 |
| `desktop-lyrics` | `desktop-lyrics.html` → `src/desktop-lyrics.ts` | 透明无边框置顶、`background_color(0,0,0,0)`、`WS_EX_TOOLWINDOW`（**禁用 `WS_EX_NOACTIVATE`**）、支持 `set_ignore_cursor_events` 鼠标穿透 | 桌面悬浮歌词；**必须在后台线程/async 创建**避免主线程卡死；横屏顶部工具条 / 竖屏左侧 32px 窄竖条；整面拖动 + 右下角缩放 |

### 3.3 Tauri 事件总线（后端 → 前端）

| 事件名 | 投递范围 | 触发时机与消费方 |
| --- | --- | --- |
| `player-state` | 全局 + 定向 `mini` / `desktop-lyrics` | 播放态/进度/切歌变化，所有窗口共享单一播放进度真相 |
| `player-error` | 全局 | 音频/网络/权益错误，统一进入 `noticeStore` 提示条 |
| `spectrum-frame` | 定向 `main` | FFT 实时频谱帧（仅主窗可见且频谱开启时消费） |
| `desktop-lyrics-config` | 全局 + 定向 `desktop-lyrics` | 桌面悬浮歌词样式/锁定/穿透/横竖屏配置变更 |
| `lyric-display-settings` | 全局 | 歌词双语模式、逐字动画、字号/间距等展示配置变更 |
| `lyrics-updated` | 全局 | 歌词导入/重新拉取/手动译文编辑后通知主窗与悬浮窗刷新 |
| `scan-progress` / `library-changed` | 全局 | 本地扫描进度与曲库增量变化 |
| `sleep-timer` | 全局 | 睡眠定时器剩余秒数与触发状态 |
| `nav-request` | 全局 | 托盘/任务栏/悬浮歌词请求主窗口跳转到 `queue` 或 `settings` |
| `window-restored` | 定向 `main` | Win11 从最小化/挂起/休眠恢复后通知前端重同步播放状态 |
| `window-visibility` | 定向 `main` | 基于 Win32 `IsIconic` 的真实可见性变化广播（最小化/隐藏时立即停帧并暂停全站 CSS 动画） |
| `mini-mode` | 定向 `mini` | 灵动岛模式与胶囊/展开卡片双态同步（`{ island, expanded }`） |

### 3.4 前端状态层与服务层（`src/`）

- **Stores（Svelte 5 runes，`src/stores/`，7 个文件）**：
  `lyrics.svelte.ts`(259)、`updater.svelte.ts`(212)、`background.svelte.ts`(210)、`visual.svelte.ts`(108)、`theme.svelte.ts`(95)、`player.svelte.ts`(84)、`notice.svelte.ts`(35)。
- **Services（IPC 封装与纯逻辑，`src/services/`，15 个文件）**：
  `audioCenter.ts`(445，统一音频处理中心 40 个命令契约)、`lyricSync.ts`(283，纯前端高精度逐字/逐行同步计算与插值)、`player.ts`(213)、`background.ts`(208)、`export.ts`(140)、`lyrics.ts`(128)、`system.ts`(123)、`manage.ts`(115)、`auth.ts`(108)、`updater.ts`(106)、`media.ts`(103)、`provider.ts`(102)、`library.ts`(88)、`storage.ts`(59)、`visual.ts`(28)。

---

## 4. 代码热点与重构优先地图

> 以下为当前代码库中行数最高、职责最集中的 Top 10 后端/前端热点文件，是后续可维护性与性能优化的主要目标。

### 4.1 后端 Top 10 大文件

| 排名 | 文件路径 | 行数 | 当前职责概况 | 优化 / 拆分方向 |
| ---: | --- | ---: | --- | --- |
| 1 | `src-tauri/src/audio/engine.rs` | 3,107 | 解码线程、CPAL 输出重建、队列调度、预取、取消抢占、音量/EQ/ReplayGain | **高优先拆分**：按 `playback_loop.rs` / `output_stream.rs` / `prefetch.rs` / `remote_resolver.rs` 拆解，保持 `AudioEngine` 对外 API 不变 |
| 2 | `src-tauri/src/providers/kugou/playback.rs` | 1,886 | 音频直链解析、多音质降级、KRC 候选评分与拉取、真 LRU 下载缓存 | 拆出 `krc_fetch.rs` 与 `audio_cache.rs`，统一 HTTP 重试器 |
| 3 | `src-tauri/src/providers/kugou/cloud.rs` | 1,614 | 云歌单翻页、我喜欢同步、搜索、去重与权益识别 | 提取公共分页与 DTO 映射辅助函数，减少重复解析逻辑 |
| 4 | `src-tauri/src/providers/kugou/community_auth.rs` | 1,604 | 二维码登录协议、加密签名、DPAPI 会话读写 | 清理早期短信/密码路径的历史冗余（保留签名与会话兼容） |
| 5 | `src-tauri/src/lyrics/manager.rs` | 979 | 平台优先拉取、本地回退、导入/绑定/目录迁移路径自愈/搜索/译文编辑 | 可按 `platform_fetch.rs` 与 `local_manage.rs` 拆分；优化本地搜索扫描上限 |
| 6 | `src-tauri/src/database/repositories/song_repo.rs` | 955 | 歌曲 CRUD、专辑/艺术家聚合、分块级联与孤儿清理、搜索 | 评估大曲库（>1万首）`LIKE '%...%'` FTS5 或前缀索引优化 |
| 7 | `src-tauri/src/system/lifecycle.rs` | 952 | WebView2 低内存参数注入、主/副窗生命周期状态机、表面恢复 | 保持 Win11 子类化与单渲染进程降级契约稳定 |
| 8 | `src-tauri/src/system/updater.rs` | 940 | 代理节点测速、稳定性评分、Minisign 验签更新安装 | 测速策略与安装包执行拆分为独立子模块，增加纯逻辑单测覆盖 |
| 9 | `src-tauri/src/lyrics/ttml.rs` | 924 | 零依赖 XML 分词/DOM + W3C/Apple TTML 解析与单测 | 将通用微型 XML 读取器与 TTML 语义映射分层，便于复用 |
| 10 | `src-tauri/src/commands/player.rs` | 877 | 30 个播放/队列/模式/云随机相关命令（已全链路异步化与三窗定向广播） | 将 `cloud_shuffle` 相关命令拆入 `commands/cloud_shuffle.rs` |

### 4.2 前端 Top 10 大文件

| 排名 | 文件路径 | 行数 | 当前职责概况 | 优化 / 拆分方向 |
| ---: | --- | ---: | --- | --- |
| 1 | `src/components/LyricsPanel.svelte` | 1,870 | 沉浸封面、黑胶旋转/3D 倾斜、FFT 频谱、同步歌词、双语控制、收藏联动、导出 | **高优先拆分**：拆出 `ImmersiveCoverPane.svelte` 与 `LyricsHeaderToolbar.svelte`，缩小状态响应式依赖范围 |
| 2 | `src/pages/SettingsPage.svelte` | 1,748 | 音频/EQ/音质/外观/背景/歌词/托盘/快捷键/更新/存储全部设置 | **高优先拆分**：沿用 `LyricsSettingsCard` / `CustomBackgroundCard` 模式，继续抽出 `AudioSettingsCard`、`EqSettingsCard`、`SystemSettingsCard`、`UpdaterSettingsCard` |
| 3 | `src/components/PlayerBar.svelte` | 1,324 | 底栏三段式播放控制、进度气泡、音量、模式、收藏同步、桌面歌词/导出入口 | 拆出 `SeekProgressBar.svelte` 与 `VolumeControl.svelte` |
| 4 | `src/components/MiniPlayer.svelte` | 1,294 | 灵动岛胶囊 + 展开卡片双态迷你播放器 UI 与交互 | 审视样式与交互逻辑，保持低内存占用与 `mini` chunk 轻量 |
| 5 | `src/app.css` | 1,275 | 全局设计 Token、6 套皮肤明暗变量、通用组件类、透明窗豁免 | 按 `styles/tokens.css`、`styles/skins.css`、`styles/surfaces.css` 分层组织，清理未用样式类 |
| 6 | `src/components/CloudShuffleModal.svelte` | 1,188 | 跨平台云随机配置、实时预览列表、入歌单动作 | 拆分配置面板与预览列表，降低弹窗首次挂载开销 |
| 7 | `src/pages/Favorites.svelte` | 1,181 | 本地收藏 + 云端收藏分栏、批量操作、搜索过滤 | 与 `LocalMusic` / `Playlists` 提炼公共多选工具条组件 |
| 8 | `src/components/settings/CustomBackgroundCard.svelte` | 1,112 | 渐变/本地图片/纯色自定义背景编辑器 | 拆出预设色板与图片上传预览子组件 |
| 9 | `src/pages/LocalMusic.svelte` | 1,066 | 歌曲/专辑/艺术家三视图、目录管理、扫描进度、移除确认弹窗 | 抽出专辑/艺术家网格视图组件 |
| 10 | `src/pages/Playlists.svelte` | 1,017 | 自建歌单管理、曲目拖拽/多选/导出 | 复用统一歌单头与多选操作栏 |

---

## 5. 数据持久化、缓存配额与运行时性能特征

### 5.1 SQLite Schema v10（20 张表 + 14 个索引）

- **本地库与播放**：`songs`（索引：`source_type`, `title`, `artist`, `created_at`, unique `local_path`, unique `remote_key`）、`music_directories`、`playlists`、`playlist_songs`（索引：order）、`favorites`、`recent_plays`（索引：`last_played`）、`hidden_paths`、`track_positions`。
- **云端同步**：`platform_accounts`、`remote_tracks`（索引：`provider_id`）、`remote_playlists`、`remote_playlist_tracks`、`remote_favorites`、`remote_recent_plays`（索引：`played_at DESC`）、`sync_history`。
- **歌词生态（v10 新增 `lyric_bindings`、`lyric_translations`）**：`lyric_offsets`、`lyric_bindings`（索引：`song_id`）、`lyric_translations`（索引：`song_key`）。
- **系统元信息**：`settings`（KV 配置，含 `desktop_lyrics_config`、`lyric_display_settings`、音质/EQ/背景/更新线路等）、`schema_meta`。
- **潜在 SQL 性能排查点**：
  - `remote_playlist_tracks`、`remote_favorites`、`songs(album, artist)` 在超大型云曲库（>10,000 首）下的关联/聚合查询值得用 `EXPLAIN QUERY PLAN` 核验。
  - 搜索接口若大量使用前导通配符 `LIKE '%kw%'`，未来可评估 FTS5（需确认 bundled rusqlite 是否开启 fts5 特性）或内存前缀索引。

### 5.2 磁盘缓存与文件布局（`%APPDATA%\com.rustmusic.app\`）

| 目录 / 文件 | 用途 | 清理 / 安全策略 |
| --- | --- | --- |
| `rustmusic.db` | 主 SQLite 数据库 | WAL 模式 + `busy_timeout(5000ms)` |
| `remote_audio/` | 云端音频分音质缓存 | 上限 **2 GiB**，命中刷新 `mtime` 真 LRU 自动淘汰；下载先写唯一 `.part` 文件校验 Symphonia 可解码后再原子改名 |
| `remote_lyrics/` | 平台歌词缓存（酷狗 `<hash>.krc.txt`/`.lrc`、网易云 `ne_<id>.bundle.json` v2、本地曲平台匹配 `local_<hash>.*`） | 失败查询写入 **24h 负缓存** 避免重复请求上游；换源/手动刷新会覆盖旧缓存 |
| `imported_lyrics/` | 用户导入的 `.lrc`/`.elrc`/`.ttml`/`.yrc`/`.krc` 及伴随译文 | 通过 `lyric_bindings` 表按稳定 `song_key` 关联，目录迁移后自动自愈托管路径，清缓存时保留 |
| `covers/` & `remote_covers/` | 本地与云端封面缓存 | 通过 Tauri `assetProtocol`（`convertFileSrc`）直读，不经 Base64 IPC；`remote_covers/` 上限 **512 MiB** LRU 淘汰且唯一 `.part` 原子落盘 |
| `backgrounds/` | 自定义背景原图 + Rust 预渲染模糊图 | 前端仅渲染 `<img>`，**禁止全屏实时 CSS `backdrop-filter`**；清缓存时保留 |
| `kugou_session.bin` / `netease_session.json` | 平台登录态（含 `token_refreshed_at`） | Windows **DPAPI** 加密（仅当前用户可解密）；后台每 12 小时巡检、满 3 天自动静默续期，网易云自动回写 `Set-Cookie` 轮换的新 `MUSIC_U` / `__csrf` |
| `storage.json` | 数据目录迁移指针 | 迁移完整覆盖 6 类数据目录与 4 个核心数据库/DPAPI 会话文件，带一致性拷贝 + 可写探针 |

### 5.3 渲染、内存与音频实时性设计

- **实测内存基线（Windows 11 + RTX 3050 2K 100Hz / Intel UHD 1080p 144Hz 双屏）**：
  - 仅主窗口前台静置：合计 Private WS **215.54 MB**（Rust 宿主机 **14.21 MB** / 主 Renderer **40.38 MB** / WV2 Browser **24.98 MB** / WV2 GPU **125.10 MB** / Network+Storage+Crashpad **10.87 MB**）；
  - 沉浸逐字歌词 + 桌面悬浮歌词播放中：优化前 **324.23 MB**（`WV2 GPU` 179.8 MB、`主 Renderer` 67.1 MB）→ 优化后首轮 **289.99 MB**（`WV2 GPU` 140.2 MB `-38 MB`）；
  - 后台托盘播放 + 关闭桌面歌词 60s 自动回收后：合计 Private WS **67.08 MB**（`WV2 GPU` **24.63 MB**、`Host Rust` **15.68 MB**、`WV2 Browser` **14.43 MB**、`主 Renderer` **3.39 MB**、`Mini Renderer` **3.56 MB**、`Network/Storage/Crashpad` **5.39 MB**），桌面歌词独立进程彻底销毁归零，主窗与 Rust 宿主机 CPU 均 **0%**。
- **音频回调硬实时要求**：CPAL 输出回调内仅做无锁环形缓冲读取 + 原子 seqlock RBJ EQ 滤波，**严禁分配堆内存、严禁 `Mutex::lock()`、严禁磁盘/网络 I/O**。FFT 频谱计算在独立线程完成。
- **WebView2 内存与 GPU 渲染预算**：
  - 长歌词列表采用 `content-visibility: auto` 与单行隔离传参（`LyricsPanel.svelte` 仅向 `i === activeIndex` 传 `effectiveTimeMs`，非当前行恒为 `0`）；
  - 逐字 `requestAnimationFrame` 统一封顶 **~30 FPS（33ms）**，高清频谱封顶 **60 FPS（16ms）**，并在 `document.hidden` / 窗口隐藏时立即停帧，杜绝 100Hz/144Hz 高刷屏空耗 GPU；
  - 逐字卡拉 OK 仅对当前演唱的 **1 个字**启用 `background-clip: text` 梯度，描边/阴影采用整句静态 `.wl-underlay` 底层渲染，**全程零 `filter: drop-shadow` 离屏 GPU 纹理 pass**；
  - 桌面悬浮歌词隐藏后立即切入 `LOW` 内存目标级别，持续隐藏 **60 秒**后自动销毁独立 WebView 回收 ~27–55 MB 进程与透明 GPU 交换链；
  - 启动前通过 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` 默认注入单渲染进程共享（`--renderer-process-limit=1`）、缓存限额、V8 `--optimize-for-size` 与 `--disable-gpu --disable-gpu-compositing`（极致低内存默认开启，设置页可关闭以恢复 GPU 硬件加速并一键重启）；软件渲染模式下最小化恢复不做 `SetIsVisible` 翻转与 1px 抖动，彻底消除还原闪屏；
  - 网易云封面统一按展示尺寸补齐 `?param=180y180`/`320y320`/`400y400` 裁切；歌词页仅当前高亮行挂载 `<WordLyricLine>`，非当前行采用纯轻量 HTML；沉浸页自动卸载背后被遮挡的 `CustomBackdrop` 并收起释放 `SideQueue`。
  - 视觉性能支持 3 档（高清 / 均衡 / 省电），隐藏主窗口时可选调用 `ICoreWebView2_3::TrySuspend()` 释放显存。

---

## 6. 不可破坏的工程红线与历史踩坑录（必读）

> 以下 12 条均来自真实用户真机崩溃、卡死或视觉回归修复，**任何优化都不得违反**：

1. **禁止在 Windows Tauri 主 UI 线程同步调用 `WebviewWindowBuilder::build()` 或 `with_webview()`**
   - 原因：会与 WebView2 STA 消息泵死锁，导致窗口首次打开假死/卡死（v0.8.0 桌面悬浮歌词真机修复）。所有副窗口创建/重建命令必须是 `async` 并在 `spawn_blocking` / 后台线程执行。
2. **禁止给需要鼠标拖动/缩放的透明窗（`desktop-lyrics` / `mini`）附加 `WS_EX_NOACTIVATE`**
   - 原因：Windows 下 `WS_EX_NOACTIVATE` 会阻断 `startDragging()` 的窗口捕获并影响首击按钮响应。`desktop-lyrics` 与 `mini`（灵动岛）均只用 `WS_EX_TOOLWINDOW` + `.focused(false)`。
   - 同时因为 `--renderer-process-limit=1` 共享渲染进程，`lifecycle.rs::suspend()` 必须在 `desktop_lyrics::is_visible()` 或 `mini::is_island_mode(app)` 为真时降级为 `enter_low` 而不调用 `TrySuspend`，防止隐藏主窗连带冻结悬浮窗。
3. **新增透明副窗口必须同时满足两处透明配置**
   - 后端：`WebviewWindowBuilder::transparent(true).background_color(Color(0, 0, 0, 0))`；
   - 前端：`src/app.css` 明确豁免该窗口根 class（如 `:not(.desktop-lyrics-window)`），防止 `html, body, #app { background: var(--shell-solid); }` 染成不透明黑/白底。
4. **Chromium / WebView2 中禁止给 `background-clip: text; color: transparent` 的逐字卡拉 OK 元素直接加 `text-shadow`，亦禁止对其叠加多层 `filter: drop-shadow(...)`**
   - 原因：直接加 `text-shadow` 会穿透透明填充导致字形发灰发脏；而多层 `filter: drop-shadow` 在高刷屏逐字动画下会触发每帧多 pass 离屏 GPU 重光栅化，导致 `WV2 GPU` 暴涨 50+ MB 且 CPU 飙升。必须采用 `WordLyricLine.svelte` 的**静态 `.wl-underlay` 底层描边/阴影 + 仅当前演唱字 `.singing` 使用 `background-clip: text`** 方案（零 GPU filter pass 且描边锐利不穿透）。
5. **更新副窗口样式配置时严禁使用前端缓存的旧 `x/y/width/height` 覆盖窗口实况位置**
   - 原因：用户手动拖动或缩放窗口后，前端 store 里的坐标可能滞后。后端 `desktop_lyrics::update_config` 必须以实况 `outer_position()` / `outer_size()`（按 `scale_factor` 折算逻辑像素）为准，且仅当显式 `apply_size == true`（如横竖屏切换或手动改宽/高滑块）时才调整窗口尺寸。
6. **Windows 打开目录并高亮选中文件禁止用 `Command::new("explorer").arg("/select,<path>")`**
   - 原因：路径含空格时 Rust 会自动为整个参数加引号（`"/select,C:\..."`），导致 `explorer.exe` 解析失败并打开空目录。必须复用 Win32 `SHOpenFolderAndSelectItems`（独立 STA 线程 + RAII COM/PIDL 释放，兜底 `raw_arg`）。
7. **`PlaybackCancel` 代际取消必须用 `watch::Sender::send_replace()`**
   - 原因：无接收者时 `watch::Sender::send()` 会返回 `Err` 且不更新值；`send_replace` 保证新播放/切歌命令永远抢占旧远端下载。
8. **Win11 无边框窗口子类化必须坚持 `SetWindowSubclass` + 正确处理 `WM_NCCALCSIZE`、`WM_ERASEBKGND` 与 `IsIconic`**
   - 原因：禁止在 `WM_NCCALCSIZE` 中对最小化态调用 `GetWindowRect`（会写入 `(-32000, -32000)` 导致恢复后黑框占位）；`WS_CLIPCHILDREN` + 主题同色 `WM_ERASEBKGND` + `SetDefaultBackgroundColor` 联合消除自由缩放时的黑白闪烁框；软件渲染模式下恢复时禁用 `SetIsVisible(false→true)` 翻转与 1px 尺寸抖动以消除还原闪屏。
9. **音频元数据读写保持严格只读**
   - `lyrics/tags.rs` 与 `library/metadata.rs` 使用 `lofty` 仅做只读解析，**禁止写回/修改用户的原始本地音频文件**。
10. **严格拦截非 VIP 试听片段，不得污染音频缓存**
    - 网易云 `freeTrialInfo != null && payed == 0` 的 30 秒试听片段与酷狗加密/试听返回必须被判为 `BlockReason::VipRequired` 跳过，绝不写入 `remote_audio/` 缓存。
11. **`webview2-com` crate 版本必须与当前 `tauri` 传递依赖版本完全一致**
    - 当前为 `0.39`，升级 Tauri 时必须同步核对 `Cargo.lock`，否则 COM 接口类型不匹配无法编译。
12. **敏感凭据与私钥绝对禁区**
    - 严禁读取、打印、日志输出或提交 Minisign 私钥（`%USERPROFILE%\.tauri\rustmusic.key`）以及任何 DPAPI 会话文件、Cookie、Token。
13. **全局快捷键严禁依赖 `Shortcut::to_string()` 做原始配置串匹配，且必须逐条独立容错注册**
    - 原因：`global-hotkey` 的 `Display` 固定输出小写 `shift+control+alt+<Code>`，与 `"Ctrl+Alt+..."` 比对会 100% 失配；同时 Windows `RegisterHotKey` 全局排他，整组 `on_shortcuts([...])?` 遇到任一被核显驱动/微信等占用的热键会连坐中断其余所有热键。必须保持 `system/hotkey.rs` 按强类型 `HotkeyAction` 逐条 `on_shortcut` 独立注册并保留冲突诊断状态。
14. **音频实时回调零分配 / 零阻塞与 Svelte 5 `$state` 克隆约束**
    - `audio_callback_f32` 内（EQ / EffectsChain / Channel / FadeEnvelope / 遥测 / 频谱分流）必须 100% 零堆分配、零 `Mutex::lock()`、零文件或网络 I/O；频谱与滚动采样波形必须在主音量滑块之前分流（静音或 0 音量才清零）。
    - 前端凡需深拷贝 Svelte 5 `$state` 响应式对象（如切换 DSP 开关、保存 EQ 曲线对比快照），必须先经 `$state.snapshot(...)` 脱壳再传 `structuredClone`，禁止直接对 `$state` Proxy 调用 `structuredClone`（会抛出 `DataCloneError`）。

---

## 7. 分优先级优化待办清单（供后续 Agent 直接认领）

### P0 — 架构可维护性与核心热点解耦

1. **拆分 `src-tauri/src/audio/engine.rs`（3,107 行）**
   - 目标：拆分为引擎核心循环、CPAL 输出流自愈模块、云端预取/解析模块、状态快照构造模块，单文件控制在 700 行以内。
   - 验收：不改变任何公开方法签名与事件契约，334+ Rust 单测全绿。
2. **拆分 `src/pages/SettingsPage.svelte`（1,748 行）与 `src/components/LyricsPanel.svelte`（1,870 行）**
   - 目标：按功能卡片抽离子组件（均衡器卡片、音频输出卡片、系统/快捷键卡片、沉浸封面区、歌词工具栏），减少单次设置修改引发的整页响应式重算，并观察 `SettingsPage` / `LyricsPanel` JS chunk 体积变化。
3. **[已完成] 下沉 `src-tauri/src/commands/media.rs` 中的导出与 Shell 定位业务逻辑**
   - 现状：已拆入 `src-tauri/src/services/export.rs`（685 行），`commands/media.rs` 精简至 363 行纯 IPC 薄封装。

### P1 — 质量防线、运行时性能与存储查询优化

4. **补齐前端纯逻辑单元测试（Vitest）**
   - 目标：优先覆盖 `src/services/lyricSync.ts`（二分定位、边界/空行、倍速插值、跳进度）、`src/stores/lyrics.svelte.ts`（双语模式切换、预设应用不丢坐标）和 `src/services/export.ts`；在引入测试依赖前先向用户确认联网安装。
5. **大曲库（10,000+ 首）SQLite 搜索与查询基准压测**
   - 目标：v0.8.1 已补齐 `idx_songs_local_album_artist`、`idx_remote_playlist_tracks_track`、`idx_remote_favorites_track` 索引；后续可对 `song_repo.rs`、`sync_repo.rs`、`cloud_shuffle.rs` 运行 `EXPLAIN QUERY PLAN` 压测，并评估 FTS5 或内存前缀索引以优化前导通配符 `LIKE '%kw%'` 搜索延迟。
6. **大列表与歌词面板渲染压测优化**
   - 目标：审计 `SongList.svelte` 虚拟滚动（当前阈值 >80 行）的 DOM 节点回收、封面 `convertFileSrc` 并发解码峰值、以及 `app.css`（1,320 行）拆分与冗余规则清理，进一步降低主窗口与歌词页 WebView2 内存占用。
7. **HTTP 客户端与下载重试公共抽象**
   - 目标：收拢 `providers/kugou/` 与 `providers/netease/` 中重复的超时、连接池保活、陈旧连接重试与 `.part` 原子下载逻辑至 `providers/http.rs`。

### P2 — 能力补齐与生态扩展

8. **`AudioEngine` 真倍速播放支持（`0.5x – 2.0x`）**
   - 现状：当前引擎固定 `1.0x`，但 `lyrics/sync.rs` 与前端 `lyricSync.ts` 已完整预留 `playbackRate` 同步插值接口。接入时只需在重采样/时间拉伸链路打通速率并广播至 `player-state`。
9. **歌词多格式导出扩展**
   - 现状：一键导出支持 `.lrc`（含偏移应用）与纯文本复制；可扩展导出增强 LRC / 原始 KRC 解密文本 / TTML / 双语合并 LRC。
10. **本地歌词全局搜索索引优化**
    - 现状：`lyrics/manager.rs` 的本地搜索按需遍历缓存/曲库文件；曲库庞大时可增加轻量内存缓存或按需增量索引。
11. **目录监听与跨平台演进**
    - 目录监听对“重命名/移动整个目录”目前触发整体增量重扫，可优化为路径前缀批量更新；macOS / Linux 系统媒体控制、透明点击穿透能力已留好 `#[cfg]` 隔离边界，待跨平台需求时补齐。

---

## 8. 验证、打包与真机回归门禁（Playbook）

> **Shell 提示**：本机默认 **Windows PowerShell 5.1**，命令串联使用分号 `;`（禁用 bash 的 `&&` / `||`）。

### 8.1 每次代码改动必跑自动化检查

```powershell
# 1. 前端 Svelte 5 + TypeScript 类型检查（目标：0 errors, 0 warnings）
pnpm run check

# 2. 前端三入口生产构建（目标：index.html / mini.html / desktop-lyrics.html 全部生成）
pnpm build

# 3. Rust 离线单元测试与零警告 Clippy 检查（目标：367 passed, 0 failed, 0 warnings）
Push-Location src-tauri; cargo clippy --all-targets --offline -- -D warnings; cargo test --lib --offline; Pop-Location
```

### 8.2 本地签名打包（NSIS + Minisign + `latest.json`）

- 本机签名脚本：`scripts/release.ps1`（自动串联 check → test → NSIS 打包 → Minisign 签名 → 生成无 BOM UTF-8 `latest.json`）。
- 打包目标目录固定为 `src-tauri\target-bundle\`（与开发 `target\` 分离），产物位于 `src-tauri\target-bundle\release\bundle\nsis\`。
- **离线构建命令**（推荐，无需拉取 crates.io）：

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\release.ps1 -Offline
```

- 仅当用户明确要求发布 GitHub Release 时再追加 `-Publish -NotesFile .\release-notes.md`。

### 8.3 Windows 真机回归清单（无法被单测覆盖的项）

涉及以下领域改动后，须向用户明确说明并在真机逐项核对：

- **主窗口自由缩放与 Win11 生命周期**：8 方向边缘/四角自由缩放至最小 `460×500` 无黑白闪烁框，侧边栏与队列随宽度自动折叠；最小化任务栏后双击/托盘恢复无闪屏、无黑框占位；高 DPI 缩放/多屏拖移无裁切；关闭到托盘与单实例唤回正常。
- **灵动岛迷你播放器（`mini`）**：默认启动不创建迷你窗、悬停托盘不自动弹出；点击标题栏「迷你播放器」按钮隐藏主窗并居中显示顶部灵动岛胶囊，胶囊内点击播放/暂停不误触展开、按住拖动可自由移位并记忆锚点、点击 `⌄` 对称展开完整卡片、双击或点击返回按钮恢复主窗口、隐藏 60 秒后进程自动销毁回收内存。
- **桌面悬浮歌词（`desktop-lyrics`）**：
  - 首次打开零卡顿；默认 0% 透明底、高对比度逐字高亮无重影发脏；
  - 整面左键可拖动、右下角可缩放、切换样式预设/字体/透明度/阴影时窗口位置**绝不漂移跳回**；
  - 竖排模式工具条切到左侧 32px 窄竖条，按钮全正向完整不裁切、不遮挡歌词；
  - 锁定/鼠标穿透可由托盘右键或全局快捷键 `Ctrl+Alt+Shift+L` 恢复，`Ctrl+Alt+L` 正常显隐；双屏位置边界自动夹紧。
- **平台歌词与音频播放**：
  - 酷狗 KRC 逐字 + 中文译文自动拉取并落盘 `remote_lyrics/`，二次播放直接命中本地缓存；
  - 网易云 `/api/song/lyric/v1` YRC + 译文拉取与落盘，非 VIP 遇到 30s 试听自动跳过且不写入 `remote_audio/`；
  - 连续多首不可播曲目后快速点击任意可播歌曲能毫秒级切播不锁死。
- **一键导出与定位**：导出含空格/括号/分号/中文的曲目后点击「打开位置」，资源管理器直接打开 `下载\RustMusic` 并高亮选中目标文件。
