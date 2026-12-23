# RustMusic

轻量级 Windows 桌面音乐播放器：**Rust 负责业务、音频引擎与云端协议直连，Svelte 5 负责现代界面**。
本地优先，同时原生直连**酷狗音乐**与**网易云音乐**（零 Node.js 依赖），支持扫码登录、歌单与收藏同步、跨平台搜索与多档音质在线播放；
支持 6 套视觉皮肤、自定义背景、主题联动沉浸封面与实时频谱，以及基于 GitHub Releases + Minisign 验签的多线路自动更新；
提供托盘悬浮迷你播放器、任务栏缩略图与 Windows 系统媒体控制（SMTC）三套系统级入口，隐藏主窗口后仍可完整控制播放。

- 当前版本：**0.7.4**
- 平台：Windows 10 / 11（x64）
- 仓库：https://github.com/leye123/RustMusic
- 许可：仅供学习与研究使用（酷狗与网易云接口均为社区协议，非官方授权）

---

## 功能特性

### 本地音乐

- 目录管理、后台增量扫描、Lofty 元数据解析、SQLite 持久化
- 目录监听：文件增删改后 3 秒去抖自动增量扫描（可在设置里关闭）
- 专辑 / 艺术家视图：按专辑（同名按艺术家区分）与艺术家聚合浏览
- 分页浏览、关键词搜索、批量多选与批量收藏 / 入歌单 / 入队
- 从音乐库移除：可仅删记录（保留磁盘文件，自动写入隐藏路径防止重扫回填）或连文件一起删除（删除前校验路径位于音乐目录内）
- 最近播放（播放满 5 秒计入，兼容本地与多平台云曲目）、最近添加

### 音频引擎与播放

- Symphonia 流式解码 + CPAL 输出 + 无锁有界 PCM 环形缓冲 + 有状态多相 FIR 重采样器（64 抽头 × 128 相位，零漂移）
- 输出设备可选（枚举系统输出设备并持久化，播放中切换自动从原位置续播）
- 响度归一化（ReplayGain）：按标签执行单曲 / 专辑增益并带峰值保护，可随时开关
- 10 段均衡器（31Hz–16kHz，±12dB）：8 套预设、可旁路；音频回调内逐样本零分配无锁滤波
- 音量平方感知曲线（50 ≈ −12dB），低音量段调节更细腻
- 播放模式：列表循环、顺序播放、单曲循环、随机播放（Fisher-Yates 洗牌）
- 云端预取：切歌时后台预缓存队列下一首云端歌曲，减少切歌等待
- 续播上次进度：点播单曲自动跳回上次位置（听过 30 秒以上生效，距结尾 15 秒内重头播）
- 播放队列：查看、切歌、上移 / 下移、移除、清空；支持本地 / 酷狗 / 网易云混排队列健康校验与重启恢复（不自动播放）
- 智能跳过：不可播曲目（版权受限、链接失效）及非 VIP 账号遇到 VIP / 付费 / 30 秒试听歌曲时，一路自动顺延至下一首可播歌曲，直到歌单结束
- 睡眠定时器：15 / 30 / 60 / 90 分钟可选，到点自动暂停并实时显示剩余时间
- 单实例：再次启动仅唤回已有窗口（最小化或挂起态同样恢复），不抢占音频设备

### 云音乐平台（酷狗 / 网易云，纯 Rust 原生直连）

- **纯 Rust 原生协议实现**：无需额外安装 Node.js 或本地 API 服务，开箱即用
- **统一二维码扫码登录**：酷狗与网易云均采用手机 App 扫码确认登录，凭据经 Windows DPAPI 加密落盘（`kugou_session.bin` / `netease_session.json`），仅当前 Windows 用户可解密
- **收藏与云歌单同步**：完整翻页同步「我喜欢 / 我喜欢的音乐」与全部云歌单，展示实时同步进度，单个歌单异常不影响其余数据
- **权益识别与独立音质选择**：
  - 准确区分免费 / VIP / 付费曲目，严格拦截网易云 30 秒 `freeTrialInfo` 试听片段，不污染完整曲目缓存
  - 酷狗曲库与网易云曲库各自提供独立的 4 档云端播放音质（**标准 128k / 高品质·极高 320k / 无损 FLAC / Hi-Res**），权益不足时自动平滑降级，不同音质独立缓存
  - 可在「设置 → 音频输出」统一管理，网易云音质亦可在「网易云音乐」页面直接快捷切换
- **跨平台搜索与歌单联动**：全局搜索并发检索本地库 + 酷狗 + 网易云；云端歌单支持免展开直接播放 / 入队 / 存到本地歌单，支持多选批量操作；云端歌词与封面按需缓存
- **高稳定性网络与缓存**：短空闲连接回收、陈旧连接/5xx 自动重试、45 秒大文件下载保护、独立 `.part` 原子写入、Symphonia 真解码校验与 2 GiB LRU 音频缓存淘汰

### 外观样式、沉浸封面与自定义背景

- **明暗模式与 6 套视觉皮肤**：支持浅色 / 深色 / 跟随系统，自由组合 **曜石霓虹 / 午夜极光 / 黑胶暖棕 / 翠玉松林 / 玫瑰鎏金 / 极简纯黑** 6 套皮肤，主窗口、沉浸播放页、实时频谱与迷你播放器实时联动
- **自定义背景**：内置精选渐变，支持上传本地图片（由 Rust 后端预渲染模糊图，全程零实时 `backdrop-filter` GPU 显存负担）与自定义纯色/双色渐变；提供自适应明暗遮罩、卡片通透度、填充模式及是否同步应用到沉浸歌词页开关
- **沉浸封面与同步歌词**：
  - 支持「沉浸封面」与双栏「同步歌词」切换，当前行平滑居中、点击跳转、歌词时间轴微调（−0.5s / +0.5s / 归零，按歌曲持久化）
  - 实时 FFT 音频频谱（柱状 / 环形 / 流体 / 多频段），配色实时跟随当前主题与皮肤
  - 黑胶唱片旋转与 3D 鼠标倾斜分图层解耦，悬停与暂停均保持顺滑不回弹
  - 视觉性能 3 档可调（高清 / 均衡 / 省电），长歌词采用 `content-visibility: auto` 与合成器缩放，显著压低 WebView2 内存占用

### 在线自动更新（无服务器方案）

- 基于 `tauri-plugin-updater` + GitHub Releases，所有更新包强制通过 **Ed25519（Minisign）** 非对称数字签名校验
- 内置多国内代理节点 + GitHub 官方直连 + 可选自定义 HTTPS 镜像前缀，支持并发双轮测速与抖动/稳定性综合择优（智能测速择优 / 国内代理优先 / GitHub 直连），任一线路故障自动回退
- 支持启动静默检查、侧栏与设置页更新提示、一键下载验签与重启安装

### 系统集成

- **系统托盘与悬浮迷你播放器**：左键单击显示/隐藏主窗口，右键动态菜单控制播放与导航，鼠标悬浮托盘图标弹出无黑边现代迷你播放器（进度拖动、切歌、模式、收藏、音量与桌面固定）
- **任务栏缩略图按钮**：悬停任务栏图标提供原生「上一首 / 播放暂停 / 下一首」按钮
- **Windows SMTC**：原生接入系统音量浮层、锁屏与蓝牙耳机按键，同步曲目信息、封面与时间轴
- **窗口与内存管理**：默认关闭最小化到托盘；可选「隐藏时挂起 WebView2」以进一步释放后台显存与内存
- **全局快捷键**：`Ctrl+Alt+Space` 播放/暂停，`Ctrl+Alt+←/→` 切歌，`Ctrl+Alt+↑/↓` 音量

---

## 技术栈

| 层 | 选型 |
| --- | --- |
| 前端 | Svelte 5（runes）+ TypeScript + Vite 8 + Tailwind CSS v4 + `@lucide/svelte` |
| 桌面壳 | Tauri 2（NSIS 打包，`currentUser` 安装，`tauri-plugin-updater` / `global-shortcut` / `single-instance`） |
| 音频 | CPAL 输出 + Symphonia 解码 + 自研无锁环形缓冲 + 自研多相 FIR 重采样器 + RBJ 10 段 EQ + RustFFT 频谱 |
| 数据与缓存 | SQLite（`rusqlite` bundled）+ 本地音频 / 封面 / 歌词 / 预模糊背景缓存 |
| 元数据与监听 | `lofty` + `notify` |
| 网络与协议 | `reqwest` + `aes` / `rsa` / `md-5` / `sha1` / `qrcode`（酷狗与网易云社区协议原生直连） |
| Windows 集成 | `windows 0.62`（`ITaskbarList3`、WinRT SMTC）+ `windows-sys`（窗口圆角与无边框样式）+ DPAPI 凭据加密 |

分层架构：Presentation（Svelte 5）/ Application（`commands`、`services`）/ Domain / Infrastructure / Provider。

---

## 安装与更新

1. 从 [Releases](https://github.com/leye123/RustMusic/releases/latest) 下载最新的 `RustMusic_<版本>_x64-setup.exe`；
2. 双击安装（默认安装到 `%LOCALAPPDATA%\RustMusic`，无需管理员权限）；
3. 首次运行若遇到 Windows SmartScreen 拦截：右键安装包 → 属性 → 勾选「解除锁定」，或在提示框中点击「更多信息 → 仍要运行」；
4. 安装完成后，后续新版本可直接在应用内「设置 → 在线更新与加速线路 → 检查更新」完成测速、验签与升级。

> 说明：程序未使用商业 Authenticode 证书做 Windows 安装包签名，这是 SmartScreen 提示的唯一原因；应用内在线更新独立使用 Ed25519（Minisign）验签确保分发安全。

---

## 开发、测试与签名打包

环境要求：

- Node.js 20+、`pnpm`
- Rust 1.77.2+（stable，MSVC 工具链）
- WebView2 Runtime（Windows 10/11 通常已内置）

常用命令：

```bash
pnpm install          # 安装前端依赖
pnpm tauri dev        # 开发模式
pnpm run check        # 前端 svelte-check + tsc 类型检查
pnpm build            # 构建前端产物
cargo test --lib      # 在 src-tauri 下运行 Rust 单元测试（284 passed）
pnpm tauri build      # 本地构建 NSIS 安装程序
```

### 一键签名构建与发布脚本

仓库提供 [`scripts/release.ps1`](scripts/release.ps1)，自动完成 `pnpm run check`、`cargo test --lib`、NSIS 打包、Minisign 签名、生成无 BOM UTF-8 的 `latest.json`，并可选通过 `gh` 上传至 GitHub Releases：

```powershell
# 仅本地签名构建并生成 latest.json（默认读取 %USERPROFILE%\.tauri\rustmusic.key）
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\release.ps1 -Offline

# 本地签名构建并上传至 GitHub Releases（需先 gh auth login）
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\release.ps1 -Offline -Publish -NotesFile .\release-notes.md
```

构建产物位于 `src-tauri/target-bundle/release/bundle/nsis/`（含 `RustMusic_<版本>_x64-setup.exe`、`.exe.sig` 与 `latest.json`）。

---

## 数据目录

默认：`%APPDATA%\com.rustmusic.app\`（可在「设置 → 存储位置」一键迁移至其他磁盘并自动重启）

| 内容 | 路径 |
| --- | --- |
| 数据库（歌曲、歌单、队列、设置） | `rustmusic.db` |
| 本地封面缓存 | `covers/` |
| 云端封面 / 歌词 / 音频缓存 | `remote_covers/`、`remote_lyrics/`、`remote_audio/`（音频缓存上限 2 GiB，LRU 自动淘汰） |
| 自定义背景原图与预模糊缓存 | `backgrounds/` |
| 酷狗登录会话 | `kugou_session.bin`（DPAPI 加密，仅当前 Windows 用户可解开） |
| 网易云登录会话 | `netease_session.json`（DPAPI 加密，仅当前 Windows 用户可解开） |
| 数据目录指针（迁移后） | `storage.json` |

---

## 文档

| 文档 | 内容 |
| --- | --- |
| [`docs/UPDATES.md`](docs/UPDATES.md) | 功能更新与发展记录：完整版本演进、系统集成实现细节、重构记录与已知限制 |
| [`docs/MIGRATION-REFERENCE.md`](docs/MIGRATION-REFERENCE.md) | 早期架构移植评估与合规参考记录（v0.6.3 基线） |

---

## 已知限制

- 酷狗与网易云均为社区（逆向）协议，非官方授权，上游接口与版权/VIP 策略可能随时变更；
- 未做 Windows Authenticode 代码签名，首次手动运行安装包会出现 SmartScreen 提示；
- 未实现 macOS / Linux 的系统媒体控制（Windows 专属代码已用 `#[cfg(windows)]` 隔离）；
- 酷狗「收藏的他人歌单」服务端最多返回前 600 首（平台限制）；
- 前端未引入单元测试框架，界面改动以 `pnpm run check`、`pnpm build` 与真机桌面实测为准；
- 酷狗登录与音频 ID 解析部分主机因上游 HTTPS 证书与主机名不匹配仍走受白名单约束的 HTTP（网易云全链路走 HTTPS）。

---

## 版本记录

- **0.7.4**：修复连续多首不可播触发暂停后切歌锁死的问题——为音频引擎引入 `PlaybackCancel` 代际抢占取消与命令队列合并，毫秒级中止陈旧远端解析/下载；移除冗余二次 `Play` 并将 `play_index` 异步化以消除 UI 阻塞；补齐 CPAL 音频输出流致命错误自动重建、远端失效缓存路径自愈、登录/换音质/单曲重试自动清理失败缓存与网易云 `301/-462/-110` 精细分类；修复 Windows 11 长时间最小化后恢复出现黑框占位的问题——改用可组合 `SetWindowSubclass` 并修正 `WM_NCCALCSIZE` 不再覆盖目标矩形，将任务栏最小化（`IsIconic`）纳入生命周期可见性判定，在恢复及系统休眠/显示变更后自动刷新 WebView2 合成表面与边界。
- **0.7.3**：新增**网易云音乐**纯 Rust 原生直连支持（扫码登录、歌单/收藏同步、搜索、歌词、多档音质与 30 秒试听严格拦截）；酷狗/网易云统一精简为二维码扫码登录；非 VIP 自动顺延跳过连续 VIP 曲目直至可播歌曲或歌单结束；新增**网易云独立云端播放音质选项**（设置页 + 网易云页同步可控）；修复切换明暗模式与 6 套皮肤时沉浸封面及频谱未联动问题；将 3D 悬停倾斜与黑胶旋转解耦修复悬停回弹；加固云端连接池重试、大文件下载超时与多平台队列健康校验/重启恢复。
- **0.7.1**：新增**自定义背景**系统——支持精选渐变、本地图片上传（Rust 预渲染模糊图、零实时模糊显存开销）、纯色/双色渐变、自适应明暗遮罩、界面通透度滑块与同步应用到沉浸歌词页。
- **0.7.0**：新增**无服务器在线自动更新**——接入 `tauri-plugin-updater` + Ed25519（Minisign）验签，内置多国内代理与 GitHub 直连双轮并发测速择优、支持自定义 HTTPS 镜像与一键签名发布脚本 `scripts/release.ps1`。
- **0.6.9**：现代界面视觉重构（Obsidian Studio & Luminous Silk）与 6 套可切换皮肤；修复均衡器滑块错位；优化酷狗 VIP / 免费权益判定与云端 4 档音质选择；新增歌单多选批量操作；升级托盘悬浮迷你播放器并消除黑边；大幅优化歌词页 WebView2 内存占用。
- **0.6.4**：视觉与窗口——发丝线 + 层级替代全站实色描边；自绘标题栏；Win11 DWM 原生圆角 / Win10 区域裁剪。
- **0.6.3**：云端歌单操作免展开——播放/入队/存到歌单按需拉取曲目直接执行。
- **0.6.2**：云平台收藏按云端歌单维度分组展示，支持同名歌单独立、跨歌单重复曲目各归其位。
- **0.6.1**：统一本地收藏/最近添加/本地音乐数据来源，清理历史遗留云端收藏行。
- **0.6.0**：收藏系统重构，彻底分离本地收藏与云平台只读收藏。
- **0.5.0**：云端歌曲与播放器支持直接「存到本地歌单」，省去中转步骤。
- **0.4.0**：列表右键收藏/入歌单、多选批量收藏与歌单选择弹窗。
- **0.3.0**：本地收藏支持保存云端歌曲并保留平台/远端映射。
- **0.2.3**：修复首页最近播放封面为空，批量补全云端封面本地路径。
- **0.2.2**：曲目可播性精细归因（版权 / VIP / 频控 / 登录失效 / 加密格式）。
- **0.2.1**：解除酷狗歌单数量截断，支持按云端总数翻页与同步进度展示。
- **0.2.0**：统一播放控制器、系统托盘动态菜单、任务栏缩略图三按钮与 Windows SMTC 集成。
- **0.1.0**：本地音乐库、音频引擎、歌词封面、酷狗基础接入与 NSIS 打包。

---

## 许可

本项目采用 [Apache License 2.0](LICENSE)。

部分实现参考了 [LingyunStudio/RustMusic](https://github.com/LingyunStudio/RustMusic)（同为 Apache-2.0），
相关派生文件会在文件头注明来源与修改，汇总见 [NOTICE](NOTICE)。

早期移植评估见 [docs/MIGRATION-REFERENCE.md](docs/MIGRATION-REFERENCE.md)。
