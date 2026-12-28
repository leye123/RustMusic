# RustMusic 功能更新与发展记录

本文档记录 RustMusic 从初版到当前版本的功能演进、关键实现决策与已知限制。
接口细节、UI 规范、依赖清单等零散文档已合并到此，项目只维护这一份更新记录。

- 当前版本：**0.9.0**
- 技术栈：Rust（Tauri 2）+ Svelte 5（runes）+ TypeScript + Vite 8 + Tailwind CSS v4 + CPAL/Symphonia
- 支持平台：Windows 10 / 11（x64）

---

## 1. 版本总览

| 版本 | 主题 | 主要产出 |
| --- | --- | --- |
| 0.1.0 | 可用播放器 | 本地音乐库、音频引擎、歌词封面、酷狗云端、UI 重构、NSIS 打包 |
| 0.2.0 | 系统级集成 | 统一播放控制器、托盘动态菜单、任务栏缩略图按钮、Windows SMTC、状态同步枢纽、音量持久化修复 |
| 0.2.1 | 歌单完整性修复 | 解除歌单数量硬截断、按云端总数翻页、失败歌单不再被丢弃、同步进度与完整性校验 |
| 0.2.2 | 可播性归因 | 区分版权限制与会员权益限制，频控/登录失效/加密格式单独归类，按原因决定跳过或暂停 |
| 0.2.3 | 首页封面修复 | 最近播放/最近添加/收藏轨道补全云端封面路径，封面组件支持本地缓存与加载失败占位 |
| 0.3.0 | 收藏打通云端 | 云端歌曲保存为本地收藏并物化到 songs 表，可加入本地歌单；来源标识、去重与取消收藏 |
| 0.4.0 | 列表内收藏 | 右键单曲收藏/入歌单、多选批量收藏与批量入歌单、歌单选择弹窗、选中态与操作反馈 |
| 0.5.0 | 收藏直连歌单 | 云端歌曲可直接选择目标本地歌单加入；播放器支持收藏/加入歌单，去掉"先收藏再入歌单"的中间步骤 |
| 0.6.0 | 收藏系统重构 | 本地/云端两类彻底分离；修复取消收藏后列表残留；云端收藏只读，收藏入口按来源收敛 |
| 0.6.1 | 数据口径统一 | 本地收藏/最近添加/本地音乐/歌单收藏源统一只读本地歌曲；清理历史云端收藏行 |
| 0.6.2 | 云歌单分组 | 云平台收藏按云端歌单分组展示，处理同名/空歌单/重复歌曲/映射缺失 |
| 0.6.3 | 歌单操作免展开 | 云端歌单的播放/入队/存到歌单按需加载曲目，无需先展开 |
| 0.6.4 | 视觉与窗口 | 发丝线与层级替代全站实色描边；自绘标题栏（去原生装饰 + 窗口 ACL 修复）；圆角窗口 |
| 0.6.9 | 现代重构与体验升级 | 现代界面重塑、6 套皮肤、均衡器对齐修复、酷狗权益精细区分与 4 档音质、歌单多选、托盘迷你播放器升级（去黑边）、歌词页低内存优化 |
| 0.7.0 | 在线自动更新 | `tauri-plugin-updater` + Ed25519（Minisign）验签、多国内代理与 GitHub 直连并发测速择优、自定义镜像、`scripts/release.ps1` 一键签名发布 |
| 0.7.1 | 自定义背景 | 精选渐变、本地图片上传（Rust 预渲染模糊图）、自定义纯色/渐变、自适应明暗遮罩、表面通透度与歌词页联动 |
| 0.7.3 | 网易云直连与沉浸打磨 | 网易云音乐纯 Rust 原生直连（扫码登录、歌单同步、搜索、歌词、独立 4 档音质）、统一扫码登录、非 VIP 顺延跳歌、连接池与队列加固、沉浸封面主题同步与悬停不回弹 |
| 0.7.4 | 播放稳定性与 Win11 恢复修复 | 音频引擎代际抢占取消与命令合并、CPAL 输出流异常自愈、失效缓存与失败缓存自清理、网易云错误码细化、Win11 长时间最小化恢复黑框修复（`WM_NCCALCSIZE` + `SetWindowSubclass` + WebView2 表面重建） |
| 0.7.5 | 跨平台云端随机播放 | 跨多云平台（酷狗/网易云）自定义数量随机抽歌、均衡/比例配比、跳过 VIP 与同名去重、实时预览换一批、一键播队列/存歌单播放、本地歌单云曲目歌词封面补齐、数据库诊断增强 |
| 0.7.6 | 一键导出歌词与 MP3 | 沉浸页/底栏/全局右键菜单/歌单行一键导出 MP3、`.lrc` 歌词或打包导出、纯文本歌词一键复制、真实容器魔数校验、偏移量同步导出与资源管理器高亮定位 |
| 0.8.0 | 歌词生态、桌面悬浮歌词、灵动岛迷你播放器与深度内存优化 | 统一多格式逐字歌词（LRC/ELRC/TTML/YRC/KRC）与平台优先缓存、5 种双语与 3 种逐字动效、独立透明置顶桌面悬浮歌词、顶部灵动岛迷你播放器（默认关闭零常驻内存）、8 方向自由缩放与响应式布局、云平台 3 天静默续期与 Cookie 轮换、默认低内存模式（关 GPU）与零闪屏恢复 |
| 0.8.1 | 存储迁移完整性、多窗口同步、安全与架构加固 | 存储迁移补齐背景/导入歌词/DPAPI 会话与路径自愈、分块删歌与歌词孤儿清理、播放全异步与三窗独立定向广播、桌面歌词拖拽去抖与灵动岛锚点防抖、真 LRU 音频缓存与 512 MiB 封面配额、SQLite 复合索引与分批扫描/音频后缀监听过滤、三窗收藏与平台提示统一、`services/export.rs` 解耦、严格 `script-src 'self'` CSP 与只读目录回退、全仓零 Clippy 警告与 CI 恢复 |
| 0.8.2 | 全局快捷键修复、冲突诊断与录制改键 | 强类型 `HotkeyAction` 闭包逐项独立注册（根治 `Shortcut::to_string()` 大小写失配与单项冲突连坐中断）、设置页实时生效/占用诊断面板、一键按键录制自定义与持久化、录制期临时挂起防误触、热键调音量异步落库与空队列播放兜底 |
| 0.9.0 | 专业音频处理与音质增强系统 | 统一无锁实时 DSP 处理链、1–32 段参数/图形 EQ 与真实传递函数曲线、12 套等响度内置音效预设与 9 大可重排模块化 DSP 效果器、ITU-R BS.1770-4 / EBU R128 + 4× True Peak 只读响度扫描缓存（Schema v11）、真实 PCM 淡入淡出/双流 Crossfade/Gapless、声道平衡与 BS.775-3 5.1/7.1 下混、FFT 2048/4096/8192 多尺度频谱与 60fps 滚动采样波形（6 大模式）、4 档多相 FIR 重采样与 Windows 原生 WASAPI 硬件独占输出及热插拔自愈 |

---

## 近期版本记录（0.6.9 – 0.9.0）

### 0.9.0：专业音频处理与音质增强系统（7 大子系统 + 统一实时 DSP 链路）

1. **统一实时 DSP 架构与无锁回调链路（`src-tauri/src/audio/dsp.rs`、`engine.rs`）**
   - 建立统一 `DspProcessor` trait（`id` / `prepare` / `process` / `reset` / `latency_frames`）、参数平滑器 `ParamSmoother`、实时遥测 `RealtimeAudioTelemetry`（块耗时 μs、估算 CPU%、L/R 峰值/RMS dBFS、削波事件计数与链路延迟）及 `AudioPipelineStatus` 全链路规格对比模型（严格区分源文件解码格式与最终设备输出格式）。
   - `audio_callback_f32` 执行统一实时信号链：`RingBuffer → ReplayGain 实时差值 → 多段 EQ → 9 模块可重排 DSP 音效链 → 声道平衡与路由 → PCM 淡化包络 → 预音量频谱/波形分流 → 音量曲线 → 削波保护与遥测`，全程零堆分配、零阻塞锁、零 I/O。
2. **多段参数与图形均衡器（`src-tauri/src/audio/eq.rs`、`EqTab.svelte`）**
   - 支持 5 / 10 / 15 / 31 段与自定义 1–32 段参数 EQ；完整实现 6 种 RBJ 双二阶滤波器（`Peaking`、`LowShelf`、`HighShelf`、`LowPass`、`HighPass`、`Notch`）、左右声道独立均衡（`Stereo`/`Left`/`Right`）、128 帧系数平滑过渡防爆音，以及 `compute_frequency_response` 基于真实数字传递函数计算的对数频率响应曲线。
   - 前端提供 HiDPI 交互式对数 EQ 画布：支持鼠标拖拽频点、滚轮微调增益/Q 值、输入精确数值、单段/全段重置、曲线对比（修复 Svelte 5 `$state.snapshot` 克隆）与 JSON 导入导出。
3. **12 套内置专业音效预设与 9 大模块化 DSP 效果器（`src-tauri/src/audio/presets.rs`、`effects.rs`、`EffectsPresetsTab.svelte`）**
   - 实现 9 个可独立开关、可调整串联顺序并汇报真实延迟帧数的 DSP 效果器：低音谐振（Bass Boost）、ISO 226 等响度补偿、立体声扩展（带低频单声道锚定）、Bauer bs2b 耳机交叉馈送、虚拟环绕（Haas + Allpass）、软拐点动态压缩器、实时 FIR 脉冲卷积（监听棚 / 音乐厅 / 电子管低通 IR / 归一化木箱共鸣 IR / 外部 WAV IR）、Jezar Freeverb 立体声混响（按 `wet * 2.6` 标定保证清晰残响）及前瞻砖墙限制器。
   - 重构 12 套内置预设（Flat / Bass Boost / Treble Boost / Vocal / Classical / Jazz / Rock / Pop / Electronic / Acoustic / Hip-Hop / Headphone）：关闭单峰暴力回退，改为等响度 `preamp_db` 标定 + 链末 `Limiter`，12 套预设相对 `Flat` 响度统一在 `-1.05..+2.42 dB` 内且频响与空间特征鲜明可辨；支持自定义预设 CRUD、导入导出与按歌曲/输出设备自动切换绑定。
4. **ReplayGain 与 ITU-R BS.1770-4 / EBU R128 响度标准化（`src-tauri/src/audio/loudness.rs`、`replaygain.rs`、`loudness_repo.rs`、`LoudnessTab.svelte`）**
   - 实现精确的 ITU-R BS.1770-4 双级 K-weighting 滤波器（44.1k/48k/88.2k/96k/192kHz 双线性变换系数）、400ms 75% 重叠块双门控（-70 LUFS 绝对门 + -10 LU 相对门）积分响度与 4× 过采样 Kaiser Sinc 真峰值（True Peak）测量。
   - 数据库升级至 **Schema v11**（新增 `audio_loudness_cache` 表与 `loudness_repo.rs`），支持标签优先 + 异步单曲/专辑/全库只读扫描缓存（严格不改动原始音频文件），并提供 Track / Album / Off 模式、目标响度、预放大与防削波峰值保护。
5. **淡入淡出、双流 Crossfade 与 Gapless 无缝播放（`src-tauri/src/audio/fade.rs`、`decoder.rs`、`engine.rs`、`TransitionTab.svelte`）**
   - 支持歌曲起止、暂停、恢复与手动停止的真实 PCM 样本级淡入淡出，内置 Linear / Equal Power / Exponential / Logarithmic 四种曲线。
   - 解码引擎新增独立双流交叉淡化（`CrossfadeMixer`，覆盖连续切歌与手动切歌）与独立 Gapless 无缝播放（`StreamDecoder` 解析 MP3 LAME/Xing/Info/iTunes 编码延迟与尾填充并在切歌时连续衔接 PCM），二者解耦可独立配置。
6. **声道平衡、多声道混音与电平遥测（`src-tauri/src/audio/channel.rs`、`ChannelTab.svelte`）**
   - 支持左右声道平衡、单声道、仅左/仅右声道、静音、左右交换、独立 L/R 增益微调及自定义 2×2 声道混音矩阵；内置符合 ITU-R BS.775-3 的 5.1 / 7.1 多声道下混系数并防削波；提供输入/输出声道布局显示与实时 L/R dBFS 电平表。
7. **多尺度 FFT 频谱分析与 60fps 滚动采样波形（`src-tauri/src/visualizer/`、`AudioVisualizer.svelte`、`VisualizerTab.svelte`）**
   - 独立分析线程支持 FFT 2048 / 4096 / 8192、4 种带相干增益归一化的窗函数（Hann / Hamming / Blackman / Blackman-Harris）、dBFS 动态范围、显示频率区间、灵敏度、平滑度、刷新率（15–60 FPS）及主辅渐变色/背景透明度持久化。
   - 改为在主音量滑块之前分流 PCM（低音量下波形依然饱满，静音或音量 0 自动归零）；实现 6 种视觉差异鲜明的模式：柱状频谱、空心霓虹 RTA 连续曲线（带虚线峰值保持与频率网格）、高饱和双层渐变填充频谱、圆形频谱、60fps 亚像素平滑左滚的时域采样波形（`RollingWaveformSampler` 按每帧新增 PCM 切片计算正/负包络 + 慢速 AGC，消除抖动并完整保留动态）以及 L/R 立体声镜像频谱；同步打通歌词页与设置页模式持久化。
8. **4 档多相 FIR 重采样、Windows 原生 WASAPI 独占模式与输出设备管理（`src-tauri/src/audio/resampler.rs`、`wasapi_exclusive.rs`、`output.rs`、`OutputPipelineTab.svelte`）**
   - 将多相 FIR 重采样器升级为 4 档质量（FastLinear / Standard32 / High64 / Ultra128，128 抽头 Kaiser 窗阻带抑制实测 <-95 dB），支持 44.1k–192kHz 目标采样率配置与自动跟随源文件。
   - 基于 `windows 0.62` 原生 COM 接口实现 Windows WASAPI 硬件独占模式（`AUDCLNT_SHAREMODE_EXCLUSIVE` 事件驱动音频线程，自动探测设备支持位深 `f32`/`i24`/`i32`/`i16`，独占失败温和回退共享模式），配合 250ms 热插拔守护线程实现设备断开自动回退默认设备并续播、重连恢复与按设备自动加载配置档案。
   - `commands/audio_center.rs` 新增 40 个音频中心 IPC 命令，支持全部 7 大模块独立持久化与总配置包版本化 JSON 导入导出；Release 实测 512 帧 @48kHz 全模块单阶段耗时仅 4–57 μs（< 0.6% 实时回调预算）。
   - 验证：`pnpm run check` 0 error / 0 warning；`pnpm build`（3 入口）通过；`cargo clippy --all-targets --offline -- -D warnings` 0 warnings；`cargo test --lib --offline` **367 passed, 0 failed, 3 ignored**；`local_library_integration` 2 passed；Windows 实机覆盖安装完成 12 套预设听感与 6 大频谱/采样波形模式验证。

### 0.8.2：全局快捷键全面修复、冲突诊断与可视化录制自定义

1. **全局快捷键失效根因修复与逐项容错注册（`src-tauri/src/system/hotkey.rs`）**
   - **根除字符串反查失配**：`tauri-plugin-global-shortcut 2.4.1`（底层 `global-hotkey 0.8.0`）的 `Display for HotKey` 固定输出小写完整修饰键（如 `"Ctrl+Alt+Space"` 序列化为 `"control+alt+Space"`，`"Ctrl+Alt+Shift+KeyL"` 序列化为 `"shift+control+alt+KeyL"`），导致旧实现回调中按 `"Ctrl+Alt+..."` 与 `contains("Shift")` 匹配恒失败。重构为定义强类型枚举 `HotkeyAction`（7 项动作），逐条调用 `on_shortcut(shortcut, move |app, _, event| execute_action(app, action))` 在闭包内直接按值捕获动作，底层按整型 `HotKey::id()` 分发，零字符串比对开销且永不失配。
   - **根除单项冲突连坐失败**：废弃整组 `on_shortcuts([...])?` 批量短路注册，改为逐条独立向系统 `RegisterHotKey` 注册并缓存每项的真实注册状态（`HotkeyBindingStatus`）。当某一项（如 `Ctrl+Alt+方向键` 被 Intel 核显控制中心占用，或某组合键被微信/QQ/词典抢占）返回 `ERROR_HOTKEY_ALREADY_REGISTERED` 时，仅将该项标记为冲突并生成中文诊断说明，其余未冲突热键照常注册生效。
   - **交互与实时响应加固**：热键调节音量改为引擎原子步进 + 调大时自动解静音 + 立即向所有可见窗口推送 `player-state` + `spawn_blocking` 异步写库，彻底消除在 Win32 `WM_HOTKEY` 主线程上等待 SQLite 锁的风险；首次启动空队列时按下「播放 / 暂停」热键自动异步载入本地曲库开始播放。
2. **设置页实时冲突诊断与交互式录制自定义（`src/components/settings/GlobalShortcutsCard.svelte` / `commands/system.rs`）**
   - 新增 5 个系统快捷键管理命令（`get_global_shortcuts`、`set_global_shortcuts_enabled`、`update_global_shortcut`、`reset_global_shortcuts`、`set_global_shortcuts_recording`），配置以 JSON 持久化于 SQLite `settings` 表（`global_shortcuts_config`），兼容旧库零迁移成本。
   - 从 `SettingsPage.svelte` 抽离独立设置卡片组件 `GlobalShortcutsCard.svelte`：展示每项快捷键实时状态徽标（`已生效` / `被占用` / `未绑定` / `已停用`）及占用告警横幅；支持全局总开关、点击任意按键直接录制新组合键（进入录制态时自动临时挂起系统热键捕获避免按下已注册键被系统截走，`Esc` 取消、`Backspace/Delete` 清空解绑，失焦或销毁自动恢复）、应用内重键检测、普通打字键无修饰符防呆拦截（放行 `F1–F24` 与多媒体键）及单项/全局一键恢复默认。
   - 验证：`pnpm run check` 0 error / 0 warning；`pnpm build`（3 入口）通过；`cargo clippy --all-targets --offline -- -D warnings` 0 warnings；`cargo test --lib --offline` **338 passed, 0 failed, 3 ignored**（新增 4 项快捷键序列化往返、唯一性与防呆单测），真机 NSIS 安装验证通过。

### 0.8.1：存储迁移完整性、多窗口同步、缓存/数据库性能、安全加固与零警告工程治理

1. **存储迁移闭环、导入歌词路径自愈与分块孤儿清理（`storage.rs` / `commands/storage.rs` / `lyrics/manager.rs` / `song_repo.rs`）**
   - `storage.rs` 明确分离 `CACHE_SUBDIRS`（4 类缓存目录）与 `DATA_SUBDIRS`（6 类完整数据子目录：新增 `backgrounds/` 与 `imported_lyrics/`），并将 `DATA_FILES` 扩充至 `rustmusic.db`、`kugou_session.bin`、`kugou_session.json`、`netease_session.json`；执行「设置 → 存储位置」迁移后，自定义背景、用户手动导入歌词与双平台 DPAPI 登录会话均完整保留，`clear_storage_cache` 仅清理 `CACHE_SUBDIRS` 绝不误删用户导入资产，且完整兼容 `RUSTMUSIC_DATA_DIR` 覆盖。
   - `lyrics/manager.rs` 新增 `resolve_managed_lyric_path`（自动识别历史绝对路径中的 `imported_lyrics/<文件名>` 并重映射至当前数据目录）与 `read_validated_lyric_file`（扩展名白名单 + 2 MiB 体积上限校验），彻底修复数据目录迁移后已绑定导入歌词失效的问题并加固直接路径导入边界。
   - `song_repo.rs` 为 `delete_songs_by_ids` 与 `delete_songs_and_orphans` 引入 500 参数分块事务（规避 SQLite 绑定参数上限），删歌时同步清理 `lyric_bindings` 与 `lyric_translations` 孤儿记录；新增 `list_all_local_songs` 无截断纯本地歌曲查询。
2. **播放异步调度、三窗独立状态广播与副窗口交互竞态修复（`commands/player.rs` / `commands/lyrics.rs` / `system/desktop_lyrics.rs` / `system/mini.rs`）**
   - `commands/player.rs` 将 `play_all`、`play_song`、`play_playlist`、`play_local_ids` 全部升级为 `async` + `spawn_blocking`（并切换至 `list_all_local_songs`，消除 10,000 首上限截断及本地歌单物化云曲目混入「播放全部本地音乐」的问题）；`commands/lyrics.rs` 将 `search_local_lyric_files` 移入 `spawn_blocking`，消除磁盘遍历对主 IPC 线程的阻塞。
   - 重构 `emit_player_state`：由「主窗隐藏即跳过发送」改为按 `main`、`mini`、`desktop-lyrics` 各自实际可见状态独立 `emit_to` 定向投递，修复主窗口隐藏至托盘后桌面悬浮歌词无法及时收到暂停/拖动进度/模式变更的失步问题。
   - `system/desktop_lyrics.rs` 对 `Moved` / `Resized` 事件引入 360ms 后台去抖落盘（`schedule_save_geometry`），内存态实时更新而避免拖拽期间每像素高频写 SQLite；`system/mini.rs` 将灵动岛展开/收起的瞬时布尔标志升级为 160ms 单调时间窗（`SUPPRESS_MOVE_UNTIL_MS`），彻底消除异步 Win32 `WM_MOVE` 覆盖用户拖动锚点的竞态。
3. **真 LRU 缓存配额、SQLite 索引补强与本地扫描/监听提速（`providers/*/playback.rs` / `database/migrations.rs` / `library/scanner.rs` / `library/watcher.rs`）**
   - 酷狗与网易云 `playback.rs` 在音频缓存命中时调用 `touch_cached_file` 刷新修改时间，使 2 GiB 缓存淘汰从 FIFO 升级为**真 LRU**（高频常听曲目不被新歌挤出）；`download_cover` 统一改用含时间戳与线程号的唯一 `.part` 临时文件原子重命名，并新增 512 MiB 云封面缓存配额（`MAX_COVER_CACHE_BYTES`）。
   - `database/migrations.rs` 新增 `idx_songs_local_album_artist`、`idx_remote_playlist_tracks_track`、`idx_remote_favorites_track` 3 个复合/关联索引（显式索引增至 14 个）；`library/scanner.rs` 将逐首独立写入合并为 200 首一批事务提交，并对 Windows 路径做大小写不敏感归一化（`normalize_path_key`）防止盘符大小写差异产生重复记录；`library/watcher.rs` 新增 `event_affects_audio_library` 过滤器，自动忽略音乐目录内导出 `.lrc`、下载封面 `.jpg` 或 `Thumbs.db` 等非音频变更引发的无效重扫。
4. **架构解耦、三窗收藏一致性与安全/工程门禁加固（`services/export.rs` / `src/components/*` / `tauri.conf.json` / `.github/workflows/ci.yml`）**
   - 将原 `commands/media.rs`（1,184 行）中的 MP3/LRC 导出、容器魔数检测、LRC 时间轴偏移重写与 Win32 `SHOpenFolderAndSelectItems` 资源管理器定位完整抽离至 `services/export.rs`（685 行），使 `commands/media.rs` 精简为 363 行纯 IPC 边界层。
   - 统一 `PlayerBar.svelte`、`LyricsPanel.svelte` 与 `MiniPlayer.svelte` 三处收藏按钮的本地收藏状态实时回显/切换、播放模式循环顺序及多平台提示文案，修复 `SongRow.svelte` 网易云 VIP 曲目悬浮误显示「酷狗 VIP」的问题。
   - 抽离 `public/theme-init.js` 移除 `index.html` 内联脚本，在 `tauri.conf.json` 启用严格 `script-src 'self'` CSP；`lib.rs` 在设置便携 `exe_dir/webview-data` 前新增可写探针，遇到 `Program Files` 等只读安装目录自动回退至 `%LOCALAPPDATA%\com.rustmusic.app\webview-data`；清理全仓 26 处 Clippy 告警达成 `cargo clippy --all-targets -- -D warnings` 零警告，并恢复 GitHub Actions CI 工作流。
   - 验证：`pnpm run check` 0 error / 0 warning；`pnpm build`（3 入口）通过；`cargo clippy --all-targets --offline -- -D warnings` 0 warnings；`cargo test --lib --offline` **334 passed, 0 failed, 3 ignored**；`cargo test --test local_library_integration --offline` **2 passed, 0 failed**。

### 0.8.0：逐字双语歌词与标签生态、独立桌面悬浮歌词与 WebView2 深度内存优化

1. **统一歌词数据模型与可插拔多格式解析器（`src-tauri/src/lyrics/`）**
   - 建立统一文档模型 `model.rs`（`Lyrics`、`LyricLine`、`LyricWord`、`LyricMetadata`、`LyricFormat`、`LyricSource`、`LyricSyncSnapshot`、`AudioTagSummary`），保留全部标准与未识别元数据标签，且保持原有前端 IPC 字段向后兼容。
   - 新增插件化 `LyricParser` trait 与 `ParserRegistry`（`parser.rs`），支持内容嗅探与显式 `UnsupportedFormat` / `UnsupportedVariant` 错误报告：
     - `lrc.rs`：标准 LRC + Enhanced LRC（`<mm:ss.xx>` / 内联 `[mm:ss.xx]` 逐字）+ 同时间戳双语配对 + 异常时间容错；
     - `ttml.rs`：纯 Rust 零依赖 XML 分词/DOM 解析器，覆盖 W3C TTML 1/2 及 Apple/AMLL 扩展（`ttm:role="x-translation"`、`x-roman`、`x-bg`、`ttm:agent`、`amll:meta`）；
     - `yrc.rs`：网易云逐字 YRC 解析与 `YrcVariantAdapter` 变体扩展口，未知变体明确拒绝而不误解析；
     - `krc.rs`：酷狗 `krc1` 二进制魔数校验、XOR 解密 + `flate2` zlib 解压、相对字时还原与 `[language:<base64 JSON>]` 内嵌中文译文（`type == 1`）/ 罗马音（`type == 0`）提取。
   - 新增 `bilingual.rs`（±450ms 单调自适应时间轴对齐 + 手动编辑最高优先级覆写 + 可选在线翻译 trait）、`sync.rs`（O(log n) 逐行/逐字定位与受限倍速插值）与 `tags.rs`（`lofty 0.25` 严格只读内嵌歌词与元数据查看）。
2. **平台优先拉取 + 本地持久化缓存与 SQLite Schema v10**
   - `lyrics/manager.rs` + `lyrics/finder.rs` 实现平台优先 → 缓存落盘策略：酷狗曲目优先请求最优候选 KRC（`providers/kugou/playback.rs` 时长统一秒→毫秒并按评分择优）落盘 `<hash>.krc.txt`（失败降级 LRC）；网易云曲目升级 `/api/song/lyric/v1` 组合包（`yrc` / `ytlrc` / `yromalrc` / `lrc` / `tlyric` / `romalrc`）落盘 `ne_<id>.bundle.json` v2；本地歌曲若缺少逐字或译文亦自动向酷狗/网易云拉取并缓存至 `remote_lyrics/local_<hash>.*`（失败记 24 小时负缓存防重复请求）。
   - 数据库迁移升级至 **Schema v10**（新增 `lyric_bindings`、`lyric_translations` 表及索引与 `lyric_binding_repo.rs`），支持稳定 `song_key`（`remote:<pid>:<rid>` / `local:<norm_path>`）绑定导入歌词、伴随译文及逐行手动编辑译文。
   - `commands/lyrics.rs` 新增 17 个歌词与悬浮窗命令（文档加载、同步、导入、绑定、搜索、译文保存、标签查看、平台重拉、展示配置与悬浮窗控制）。
3. **独立透明桌面悬浮歌词窗口与真机问题全修复**
   - 新增 `src-tauri/src/system/desktop_lyrics.rs` 与第三 Vite 入口 `desktop-lyrics.html` / `src/desktop-lyrics.ts` / `src/components/DesktopLyrics.svelte`，以及共享逐字渲染组件 `WordLyricLine.svelte`、4 页签管理弹窗 `LyricManageModal.svelte`、设置卡片 `LyricsSettingsCard.svelte`、前端高精度同步模块 `src/services/lyricSync.ts` 与响应式状态 `src/stores/lyrics.svelte.ts`。
   - **三轮 Windows 真机实测修复**：
     - 首次打开悬浮窗假死：将创建/显示命令改为 `async` 并在后台线程构建 WebView2，彻底消除主 UI 线程 STA 死锁；
     - 透明底与拖动/缩放：`src/app.css` 豁免 `.desktop-lyrics-window`、`background_color(0,0,0,0)`、默认 0% 纯透背景；改用 `WS_EX_TOOLWINDOW`（移除阻断拖动的 `WS_EX_NOACTIVATE`），支持整面 `startDragging()` 与右下角 `startResizeDragging('SouthEast')` 及 HiDPI 逻辑尺寸记忆；
     - 切换样式位置漂移：后端 `update_config` 始终以窗口实况 `outer_position()` 为准，仅在显式 `apply_size == true`（横竖屏或改尺寸滑块）时调整窗口大小；
     - 逐字对比度与描边发脏：初版使用 `filter: drop-shadow` 解决 `background-clip: text` 描边穿透，随后在内存专项优化中进一步升级为静态 `.wl-underlay` 底层描边 + 仅当前单字渐变高亮（零离屏 GPU 滤镜 pass），同时修复浅色主题底色并重做 5 套高对比度桌面预设（默认「冰蓝纯透」）；
     - 竖排工具栏裁切：竖排模式下工具栏自动切换为窗口左侧 32px 窄竖条（正向图标 + 独立拖拽把手），彻底消除旋转后按钮截断与遮挡歌词。
   - 接入托盘右键菜单项与全局快捷键 `Ctrl+Alt+L`（显隐）及 `Ctrl+Alt+Shift+L`（锁定/鼠标穿透切换）。
   - **云平台凭据静默续期与 Cookie 轮换回写**：
     - 酷狗（`providers/kugou/community_auth.rs`）持久化 `token_refreshed_at`，`refresh_token` 保留原昵称/VIP 字段，新增 3 天周期的 `auto_refresh_if_due()`；
     - 网易云（`providers/netease/auth.rs`）在 `eapi_post` 业务 `code=200` 时安全吸收服务端轮换下发的新 `MUSIC_U` / `__csrf` 并 DPAPI 落盘（严格拒绝 `Max-Age=0`、`Expires=1970`、`deleted` 等清空头），新增 `/api/login/token/refresh` 与 3 天周期 `auto_refresh_if_due()`；
     - `lib.rs` 启动延迟 8 秒后在后台每 12 小时巡检并按需静默续期，失败绝不清空本地会话。
   - **WebView2 高刷屏渲染与内存专项优化（基于 2K 100Hz / 1080p 144Hz 真机采样）**：
     - `WordLyricLine.svelte`：用整句静态 `.wl-underlay` 描边/阴影底层 + 非卡拉 OK 原生 `text-shadow` 彻底替代 6 层 `filter: drop-shadow` 离屏 GPU 滤镜；仅对当前正在唱的 1 个字（`.singing`）启用 `background-clip: text` 梯度，并将 `--wp` 按 `1%` 步进量化；
     - `LyricsPanel.svelte` / `DesktopLyrics.svelte` / `visual.svelte.ts`：逐字 `rAF` 统一封顶 30fps（33ms）并接入 `document.hidden` 立即停帧；主窗歌词仅向当前高亮行传 `effectiveTimeMs`（非当前行恒为 `0`，消除每秒上万次无效 prop 传播）；高清频谱封顶 60fps（16ms）；
     - `system/lifecycle.rs` + `system/desktop_lyrics.rs`：桌面悬浮歌词纳入 `LOW` 内存生命周期，隐藏后立刻降级并在持续隐藏 60 秒后自动销毁独立 WebView 彻底回收渲染进程与透明 GPU 交换链；主窗基于 Win32 `IsIconic` 广播 `window-visibility` 暂停后台 CSS 动画与 `rAF`；启动前自动注入 WebView2 单渲染进程共享（`--renderer-process-limit=1`）与内核缓存瘦身参数，并在设置页新增可选「极致低内存模式（禁用 GPU 硬件加速，支持一键重启生效）」；
     - 前台显存与堆瘦身：网易云封面自动按显示尺寸追加 `?param=180y180`/`320y320`/`400y400` 裁切（杜绝 1500–3000px 原图显存黑洞）；`LyricsPanel` 仅当前高亮行实例化 `<WordLyricLine>`、非当前行用纯静态 HTML；沉浸页自动卸载背后被遮挡的 `CustomBackdrop` 并释放 `SideQueue` 内存副本。
   - **8 方向自由缩放、响应式布局与零闪屏恢复**：
     - 窗口最小尺寸降至 `460×500`，新增 8 方向边缘/四角缩放热区（`WindowResizeHandles.svelte`），并通过 `WS_CLIPCHILDREN` + 主题同色 `WM_ERASEBKGND` + `SetDefaultBackgroundColor` 彻底消除缩放黑白框；侧边栏（`<=860px`）、队列面板（`<=960px`）、底栏控件与歌曲列表自动响应折叠。
     - 默认关闭 WebView2 GPU 硬件加速（低内存模式，设置页可一键切回 GPU 并重启生效），软件渲染模式下禁用无意义的可见性翻转，彻底消除最小化还原后的闪屏。
   - **灵动岛迷你播放器（默认不启用）**：
     - 标题栏新增「迷你播放器」按钮及托盘菜单项，点击后隐藏主窗口，仅在屏幕顶部居中保留透明灵动岛胶囊（`296×58`），支持旋转封面、胶囊内直接播放/暂停（悬停不误触展开）、整面拖动与锚点记忆、点击展开按钮对称展开为完整迷你播放器卡片（`396×224`），移开鼠标 650ms 自动收起回胶囊，双击或点击返回按钮随时恢复主界面。
     - 默认不启用迷你播放器且关闭托盘悬停弹出（`mini_hover_enabled = false`，可在设置页手动开启），隐藏 60 秒后自动销毁迷你 WebView 彻底释放内存。
   - 验证：`pnpm run check` 0 error / 0 warning；`pnpm build`（3 入口）通过；`cargo test --lib --offline` **331 passed, 0 failed, 3 ignored**（0 编译警告）。

### 0.7.6：一键导出歌词（LRC / 纯文本）与 MP3

1. **后端导出与音质适配（`src-tauri/src/commands/media.rs`）**
   - 新增 `export_song_lyrics`、`export_song_audio`、`export_song_bundle` 与 `reveal_file_in_explorer` 四个命令：支持当前播放曲目、本地库、自建歌单与未播放云端曲目（酷狗 / 网易云）一键导出至系统 `下载/RustMusic` 目录，按安全清理后的 `歌名 - 歌手` 同名配对保存。
   - 酷狗与网易云缓存链路新增 `ensure_cached_audio_with_quality_async`：优先复用本地缓存，当用户默认音质为无损/Hi-Res 但选择导出 MP3 时自动请求 320k→128k 原生 MP3，并通过文件魔数校验真实容器扩展名，绝不伪造扩展名；复制导出音频后自动刷新修改时间为当前时间，避免沿用旧缓存时间导致按日期排序沉底；歌词导出自动应用用户微调过的 `lyric_offset` 时间轴偏移。
2. **全场景入口与 Windows 原生资源管理器高亮定位**
   - 沉浸播放页/同步歌词页新增 `MP3`、`歌词`、`MP3+词` 快捷胶囊及「复制歌词」「导出 LRC」工具按钮；底栏新增一键打包导出按钮；`SongList` 右键菜单与歌单曲目行同步接入导出动作，由共享模块 `src/services/export.ts` 统一承载交互与提示反馈。
   - 全局 `noticeStore` 扩展可选操作按钮，导出完成后提示条提供 **「打开位置」** 按钮；Windows 下最初使用 `Command::new("explorer").arg("/select,<路径>")` 会因文件名含空格（如 `歌名 - 歌手.mp3`）被 Rust 自动整体加引号导致 `explorer.exe` 解析失败并误开空目录，已重构为在独立 STA 线程调用原生 Win32 Shell API `SHOpenFolderAndSelectItems`（含 RAII COM/PIDL 释放与 `raw_arg` `/select,"..."` 兜底），打包导出时可同时高亮 `.mp3` 与 `.lrc` 两个文件，完整兼容空格、括号、分号、逗号与中日韩字符。
   - 验证：`pnpm run check` 0 error / 0 warning；`cargo test --lib` 299 passed / 0 failed（0 编译警告，新增导出文件名清理、魔数识别、LRC 偏移与 Windows Shell 路径/参数回归单测）；已签名打包并发布至 GitHub Releases `v0.7.6`。

### 0.7.5：跨平台云歌曲随机播放与本地歌单云曲目体验完善

1. **跨平台云歌曲随机抽选服务（`src-tauri/src/services/cloud_shuffle.rs`）**
   - 新增各已同步云平台曲库实时聚合统计（`get_cloud_shuffle_summary`），展示登录/VIP 状态与符合条件的候选池规模。
   - 新增 `preview_cloud_shuffle`：支持多选云平台（酷狗音乐 / 网易云音乐）、自定义抽选数量（1–500）、来源范围（全部云曲库 / 仅云端我喜欢）、配比策略（`Balanced` 各平台均衡补齐 / `Uniform` 按曲库比例）、自动排除下架与付费数字专辑、可选跳过 VIP 曲目与跨平台同名去重。
   - 新增 `play_cloud_tracks_batch`：支持跨平台混排队列一键替换播放、追加到当前队列，以及原子物化并创建新本地歌单或加入已有本地歌单后立即播放。
2. **现代弹窗交互与多处便捷入口**
   - 新增 `src/components/CloudShuffleModal.svelte`，支持预设数量档位 + 自定义输入、抽选结果实时预览 / 「换一批」 / 单曲移出、自动记忆偏好，并在首页主操作区、右侧播放队列顶部与「我的歌单」侧栏提供全局入口。
3. **关联体验补齐与数据库诊断加固**
   - `commands/media.rs` 与 `system/state_sync.rs` 补齐已物化进本地歌单的云端曲目（`id >= 0` + `remote_id`）的在线歌词、专辑封面与 Windows SMTC 封面读取。
   - `database/connection.rs` 与 `lib.rs` 为 `Db::open` 增加 5 秒 `busy_timeout`、底层 Windows I/O 错误诊断（一眼区分杀软/权限拒绝与占用），并支持 `RUSTMUSIC_DATA_DIR` 环境变量覆盖。
   - 验证：`pnpm run check` 0 error / 0 warning；`cargo test --lib` 295 passed / 0 failed（0 编译警告）。

### 0.7.4：播放链路防卡死加固与 Windows 11 最小化黑框修复

1. **连续不可播后切歌锁死彻底修复**
   - 在 `src-tauri/src/audio/engine.rs` 引入 `PlaybackCancel` 代际取消令牌，新播放/切歌/暂停/停止命令入队前立即递增代际并通过 `tokio::select!` 毫秒级中止正在进行的远端解析与下载；`control_loop` 先排空并合并队列中的旧命令，避免 FIFO 积压与 10 秒超时连环卡死。
   - 移除 `commands/player.rs` 与 `commands/system.rs` 在 `PlayQueue`/`PlayIndex` 之后多余的 `PlayerCommand::Play` 二次触发；将 `play_index` 改为异步并通过 `spawn_blocking` 执行，消除点击云端歌曲时的主线程卡顿。
   - 新增 CPAL/WASAPI 音频输出流致命错误自动重建（`ensure_output_stream`，优先恢复所选设备并回退默认设备 + 重发 EQ）；远端歌曲内存缓存路径丢失或损坏时自动清空 `local_path` 并重新解析；登录、切换音质及单曲点击重试时自动清理对应 `failed_cache`；修正网易云 `301`（鉴权）、`-460/-462/405/509`（限流）和 `-110`（VIP）错误分类，新增 `BlockReason::Cancelled` 且不写入失败缓存。
2. **Windows 11 长时间最小化后恢复出现黑框占位修复**
   - 重构 `src-tauri/src/system/window_shape.rs`：改用官方可组合的 `SetWindowSubclass`（与 `wry` / `taskbar` 安全共存）；修复 `WM_NCCALCSIZE` 错误调用 `GetWindowRect` 将最小化离屏坐标 `(-32000, -32000)` 覆写入客户区的问题，常规态直接保留系统建议目标矩形、最大化态按目标矩形所在显示器对齐工作区并留出自动隐藏任务栏热区、最小化态直接透传；同步修复 Win11 高 DPI 下 `SCALE_MILLI` 未更新及退出时最小化坐标覆盖窗口配置的问题。
   - 升级 `src-tauri/src/system/lifecycle.rs`：结合 Win32 `IsIconic` 将任务栏最小化纳入不可见判定；监听 `WM_SIZE`、`WM_SHOWWINDOW`、`WM_ACTIVATE`、`WM_POWERBROADCAST` 与 `WM_DISPLAYCHANGE`，恢复时立即校正宿主子窗口与 WebView2 边界，并在 150ms（还原动画结束后）对长时间最小化/休眠唤醒场景执行 `SetIsVisible(false -> true)` + 1px 内边界轻推以强制重建 DirectComposition 表面（同时保留前台焦点并向前端同步最新播放状态）。
   - 验证：`pnpm run check` 0 error / 0 warning；`cargo test --lib` 291 passed / 0 failed（0 编译警告）。

### 0.7.3：网易云音乐原生直连、独立音质与沉浸体验完善

1. **网易云音乐纯 Rust 原生接入（零 Node.js 依赖）**
   - 新增 `src-tauri/src/providers/netease/`（`crypto.rs` / `auth.rs` / `cloud.rs` / `playback.rs` / `mod.rs`），基于 AES-128-ECB + MD5 的标准 HTTPS `eapi` 协议实现，引入轻量零传递依赖 `qrcode`（SVG 渲染）。
   - 支持手机 App 二维码扫码登录（DPAPI 加密存至 `netease_session.json`）、同步「我喜欢的音乐」与全部云歌单、云端单曲搜索、在线同步歌词与封面缓存。
   - `/api/song/enhance/player/url/v1` 支持 `hires → lossless → exhigh → standard` 4 档平滑回退；严格拦截非 VIP 账号返回的 30 秒试听片段（`freeTrialInfo != null && payed == 0`），绝不将试听片段落盘为完整歌曲缓存。
2. **统一扫码登录与非 VIP 顺延跳过策略**
   - 酷狗与网易云登录面板统一收敛为仅支持二维码扫码登录。
   - `AudioEngine::open_with_skip` 解除对连续 `BlockReason::VipRequired` 曲目的 8 首硬上限，非 VIP 账号在歌单中遇到连续 VIP/试听曲目时可一路顺延至下一首可播歌曲，若全歌单无免费曲目则在歌单末尾优雅停播并复位播放态。
3. **云端连接稳定性与多平台队列修复**
   - 收紧 `NeteaseAuth` 与音频下载客户端的 `pool_idle_timeout`（20s）与 `tcp_keepalive`（15s），对陈旧 keep-alive 重置与 5xx 响应自动重试 1 次；下载超时放宽至 45s，使用唯一 `.part` 临时文件避免并发覆盖。
   - 修复 `queue_health::retain_existing` 硬编码仅查 `kugou` 导致右侧队列点击网易云歌曲被误移除的问题；队列持久化新增 `pid` 字段（兼容旧队列默认 `kugou`），确保多平台混排队列重启后完整恢复。
4. **网易云独立云端音质选项**
   - 后端新增 `netease_audio_quality` 配置项与 `set_netease_audio_quality` 命令（未单独设置时自动继承通用 `audio_quality`）；前端在「设置 → 音频输出」及「网易云音乐」页同步提供 **标准 128k / 极高 320k / 无损 FLAC / Hi-Res** 切换。
5. **沉浸封面主题联动与悬停防回弹**
   - 新增全局响应式外观状态 `src/stores/theme.svelte.ts`，驱动 `AlbumBackdrop`、`LyricsPanel` 与 `AudioVisualizer` 实时跟随明暗模式及 6 套皮肤配色（频谱梯度仅在切换主题/尺寸时重建，绘制阶段仍零分配）。
   - 将沉浸封面的外层 `.art-tilt`（3D 悬停倾斜与稳定阴影）与内层 `.artwork`（黑胶旋转动画，显式声明 `from 0deg → to 360deg`）解耦，根治高清档位下鼠标悬停导致矩阵分解回弹至 0° 的问题。
   - 验证：`pnpm run check` 0 error / 0 warning；`cargo test --lib` 284 passed / 0 failed；本地签名构建 `v0.7.3` 并发布至 GitHub Releases。

### 0.7.1：自定义背景系统

- 新增后端模块 `src-tauri/src/visual/background.rs` 与命令组（`get/set_custom_background`、`import/clear_custom_background_image`），上传本地图片时在 Rust 侧缩放并预渲染模糊版本至 `backgrounds/`，前端通过普通 `<img>` 渲染，避免实时全屏 `backdrop-filter` 引起 WebView2 显存暴涨。
- 新增前端 `CustomBackdrop.svelte`、`CustomBackgroundCard.svelte` 与 `backgroundStore`，支持精选渐变、本地图片、自定义纯色/双色渐变、遮罩浓度、界面通透度、填充模式及同步应用到沉浸歌词页。

### 0.7.0：无服务器在线自动更新

- 接入官方 `tauri-plugin-updater`（`createUpdaterArtifacts: true`），配置 Ed25519（Minisign）公钥强制验签。
- 新增 `src-tauri/src/system/updater.rs` 与前端 `updaterStore` / `UpdateModal.svelte`：并发对多国内代理节点、GitHub 官方直连及可选自定义 HTTPS 镜像执行双轮测速，综合延迟与抖动计算稳定性自动择优，失败按序回退。
- 新增 `scripts/release.ps1`：自动执行前后端检查、NSIS 签名构建、生成无 BOM UTF-8 `latest.json`，并可选通过 `gh` 发布至 GitHub Releases。

### 0.6.9：现代界面重构、多皮肤、迷你播放器与低内存歌词

- 全面重构 UI 设计系统（Obsidian Studio & Luminous Silk），新增 6 套皮肤（曜石霓虹 / 午夜极光 / 黑胶暖棕 / 翠玉松林 / 玫瑰鎏金 / 极简纯黑）。
- 修复 10 段均衡器滑块轨道与手柄错位；修正酷狗 VIP / 免费权益判定规则并新增 4 档云端播放音质设置；歌单页支持多选批量播放与入歌单。
- 重构托盘悬浮迷你播放器并修复无边框透明窗四周黑边问题。
- 优化沉浸歌词页内存占用：移除全屏实时 `filter: blur()`，改用预模糊封面 + 单层多重渐变、长歌词 `content-visibility: auto` 与合成器 `scale` 高亮，并在卸载频谱时归零 Canvas 释放 GPU 纹理。

---

## 优化轮次（0.6.3 之后的改动，随 v0.6.4 发布）

以「代码审查 → 分阶段修复」推进：全部改动叠在 0.6.3 之上，**没有新增依赖、
没有数据库结构变更、没有删除任何已有功能**，每个阶段单独提交。

### 1. 分阶段产出

| 阶段 | 主题 | 关键改动 | 新增测试 |
| --- | --- | --- | --- |
| 1 | P0 数据安全 | 扫描清理只针对本次真正遍历过的根目录（`scanner.rs` 的 `scanned_roots` / `failed_dirs`）；删除 `migrations.rs` 中每次启动无条件删除云端歌曲本地收藏的语句；`list_local_paths_in_dirs` 改为分隔符边界 + `ESCAPE` | 6 |
| 2 | P0 音频核心 | `ring_buffer.rs` 的 `pop_into` 改 `compare_exchange`、`clear()` 单步且不再把序号重置为 0；`resample` 修正单声道→立体声映射；`rebuild_shuffle` 改用 `SliceRandom` 的 Fisher-Yates（旧实现是固定排列，n ≤ 6 时等于没洗牌） | 7 |
| 3 | P1 播放状态 | `queue_clear` 改发 `ReplaceQueue { songs: [], keep_current: false }`；`on_track_finished()` 返回 `None` 时丢弃 decoder（否则顺序播完点播放没反应）；新增 `stream_error_handler`，只有致命错误才停止播放（cpal 0.18 把欠载也走错误回调） | 2 |
| 4 | P1 传输安全 | 实测 10 个酷狗主机：`login.user.kugou.com` 与 `kmr.service.kugou.com` 的 HTTPS 证书与主机名不匹配（`SEC_E_WRONG_PRINCIPAL`），其余 8 个有效；新增 `providers/kugou/mod.rs` 的 `PLAINTEXT_ALLOWED_HOSTS` + `ensure_transport_security(url)`，`client.rs::validate_secure_url` 委托给它 | 4 |
| 5 | P2 性能 | `get_cover` 改单行查询；`PlayerState` 加 `PartialEq` + 状态事件差异检测（无变化不再 `run_on_main_thread`）；扫描进度 100ms 节流；队列恢复与云端入队改批量（`find_remote_tracks`、`get_by_ids` 按 500 分块并保留重复 id）；提取 `row_to_remote_track` 消除 6 处重复列映射 | 3 |
| 6 | P1/P2 云端一致性 | 新增 `sync_repo::upsert_search_results`：只补齐缺失字段（`COALESCE`），不覆盖已有值、不刷新 `synced_at`，命中时撤销失效标记；`find_remote_track(s)` 不再过滤 `is_deleted`（该标记表示「已不在你的云端库中」，不是平台下架） | 2 |
| 7 | 前端 UI/UX 与可访问性 | `index.html` 首屏前注入主题脚本，消除深色用户浅色闪烁；`SongList` 补全表格语义与 `aria-rowcount` / `aria-rowindex`；队列面板、收藏分组头、歌单条目、歌词行全部改为原生按钮（消除嵌套交互元素、补空格键）；进度条 `aria-valuetext`；静音按钮 `aria-label` 随状态变化；`KugouPage` 去掉指向不存在文档的链接 | 0（无前端测试框架） |
| 8 | 解码守卫、封面缓存、CI | 见第 2 节 | 8 |
| 9 | P1 遗留项 | 云端去重保留可播放版本、歌词负缓存带 TTL、音频缓存先查缓存 + 有效性校验 + 2GB 上限 + 流式下载、关闭行为即时生效 | 5 |
| 10 | 重活不阻塞 UI 线程 | `clear_cache` 与 `get_cover` 改 `async` + `spawn_blocking`；`RateLimiter` 休眠期间不持锁 | 2 |
| 11 | 批量写入事务与机械清理 | 10 个批量写库函数/命令包进事务（先删后插不再留下空歌单/空收藏）；时长归一化收敛为 1 处；`read_metadata` 一次 stat | 3 |
| 12 | clippy 机械清理 | 应用 13 处机器可修复的 warning（逐条复核语义等价），lib warning 23 → 10 | 0 |
| 13 | 同步整体超时 | 取数阶段加 10 分钟硬上限，超时中止且不写入任何数据 | 0（依赖真实 HTTP，无法单测） |
| 14 | P2-6 重采样器 Step 1：有状态化 | `resample` 从逐 packet 纯函数改为有状态（新模块 `audio/resampler.rs`）；帧数改用累计目标 `round(源帧数*比率)`，比率用 gcd 化成互质整数比、round 用 u128 整数运算，漂移恒为 0；解码器与重采样器绑成 `PlaybackSource` 同生同灭 | 15 |
| 15 | P2-6 重采样器 Step 2：多相 FIR | 64 抽头 × 128 相位、Kaiser β=8、每相位直流归一化；降采样截止频率按目标奈奎斯特收窄；流末尾 flush 补齐欠着的帧；抽头全在已到达区间时走紧凑点积快速路径（8.1x → 25.1x 实时） | 7 |
| 16 | Stop 后重播一致性 + 性能测试测量有效性 | `Stop` 丢弃播放源并复位失败计数，修复「Stop 后再 Play：音频从歌曲中间继续、进度从 0 起算、时长停在 0」；`tests/performance.rs` 四个吞吐测试改串行（并行测的是 CPU 争用），重采样阈值 20x → 10x | 2 |
| 17 | P2-12：async 命令不再阻塞 tokio 工作线程 | `play_remote_song` / `play_remote_ids` 的阻塞发送（等控制线程 ack，最坏 10 秒）挪进 `spawn_blocking`；契约不变（仍等 ack 才返回）；已核实前端 6 处调用均丢弃返回值 | 0（Tauri 命令需 AppHandle/State，无法单测） |

### 2. 阶段 8 细节

**解码「无进展」守卫（音频引擎核心）**

实测缺陷：截断的 WAV 会让 `decode_next()` 先产出 4 次 `Samples`（共 3989 样本），
之后纯 `Skip` 且永不返回 `EndOfStream`（5000 次调用中 4996 次 Skip）。
旧实现里控制线程的 Skip 分支不休眠、直接回到循环顶部，后果是控制线程 100% 占满一个核、
播放状态永远停在「播放中」、界面卡死且没有任何提示；
Seek 的丢弃循环里更会永久占住控制线程，播放与所有命令全部失去响应。

处理（`audio/engine.rs`）：

- `MAX_CONSECUTIVE_DECODE_SKIPS = 10_000`：单首曲目的连续 Skip 预算，耗尽即判定解码失败；
- `MAX_TOTAL_DECODE_FAILURES = 16`：累计失败上限按队列长度取（每首只试一次），但封顶 16——
  实测截断文件每次 Skip 约 0.14ms（debug 构建），500 首全坏的队列会空转十几分钟，
  界面一直停在「播放中」，等于换了一种形式的卡死；
- 累计失败计数**不能**在 `Samples` 分支清零：坏歌重开时仍会先产出几个样本，清零就永远不触发；
  只在 `EndOfStream`（曲目正常播完）或换解码器 / 换队列时清零；
- 预算耗尽后通过 `error_cb` 通知 UI 并自动跳到下一首；连续失败达上限则停止播放；
- Seek 的丢弃循环单独加 `seek_skips` 预算，超限 `break`。

**封面缓存限额**（`cache/cover.rs::enforce_limits`）：旧实现统计总容量时没有过滤扩展名，
缓存目录里的杂散文件会挤掉真正的封面；每删一个文件就重新 `read_dir` 是 O(n²)。
改为只统计 / 删除 `.jpg`，一次遍历收集后按 mtime 淘汰。

**CI**：新增 `.github/workflows/ci.yml`（Windows runner，与目标平台一致），
依次执行 `pnpm check`、`pnpm build`、`cargo clippy --all-targets`、`cargo test`。
后端任务会先构建前端——`tauri.conf.json` 的 `frontendDist` 是 `../dist`，
`generate_context!` 在编译期嵌入该目录，缺少前端产物时 `cargo test` 会直接编译失败。

### 3. 阶段 9 细节（P1 遗留项）

**云端去重不再替换可播放版本**（`providers/kugou/cloud.rs`）

`dedupe_tracks` 合并「同一首歌的不同 hash」时用 `metadata_score` 决定保留哪一条。
旧实现专辑 / 封面 / `album_audio_id` 三项等权，可能把用户已拥有（带 `album_audio_id`，
能解析出播放地址）的版本替换成只有封面和专辑的版本——替换之后这首歌就播不出来了。
现在 `album_audio_id` 权重为 8（其余各 1），可播放版本永远不会被无 id 的版本覆盖。

**歌词失败不再永久缓存**（`commands/media.rs`）

旧实现把「获取失败」写成一个空 `.lrc`，下次直接命中它，这首歌被永久当成「无歌词」。
现在改为带时间戳的负缓存 `{hash}.lrc.miss`（TTL 24 小时）：有效期内不重复请求，
过期后自动重试；拿到歌词时删除负缓存；上游返回空文本也按失败处理。

**音频缓存：先查缓存、有效性校验、容量上限、流式下载**（`providers/kugou/playback.rs`）

| 问题 | 旧实现 | 现在 |
| --- | --- | --- |
| 每次播放都联网 | 先 `resolve_audio_id` / `resolve_song_url` 再查缓存，命中缓存也要联网；直链有时效性，离线时已缓存的歌也判成不可播 | 先按文件名主干查缓存，命中即返回，不发任何网络请求 |
| 损坏文件永不重下 | 只判断 `len() == 0`，1 字节 / 截断 / 错误页都算有效 | `audio_file_is_valid`：体积 ≥ 1KB 且开头不是 HTML / JSON；无效文件直接删除并重新下载 |
| 整曲进内存 | `resp.bytes()` 读完整响应 | 按块流式写 `.part`，单文件上限 200MB（响应头声明超限直接拒绝），超限中止并清理 |
| 缓存只增不减 | 无淘汰 | 下载成功后 `enforce_audio_cache_limit`：总容量上限 2GB，按修改时间从旧到新淘汰；刚下载的文件与正在播放的文件（Windows 句柄占用）不会被删；超过 24 小时的 `.part` 残留会被清理 |
| 每次下载新建 Client | 每次 `Client::builder()` | `OnceLock` 共享客户端，连接池与 TLS 会话可复用 |

**关闭按钮行为即时生效**（`lib.rs`）

旧实现只在启动时读一次 `minimize_to_tray`，在设置页改完「关闭按钮行为」必须重启才生效。
现在在 `CloseRequested` 事件里读当前设置。

说明：审查报告 P1-7 提到的「窗口位置/尺寸从不持久化」与当前代码不符——
`system/window.rs` 已实现保存/恢复，托盘退出时会保存；本轮只修了「设置需重启才生效」这一半。

### 4. 阶段 10 细节（重活不阻塞 UI 线程）

Tauri 的同步命令跑在主线程，下面两个命令在主线程上做重 I/O，窗口会直接卡住：

| 命令 | 旧实现 | 现在 |
| --- | --- | --- |
| `clear_cache` | 同步命令，删除 GB 级缓存时窗口卡死 | `async` + `spawn_blocking`，UI 保持响应 |
| `get_cover` | 同步命令，提取 / 解码 / 缩放封面都在主线程；列表页并发补齐封面时明显卡顿 | `async` + `spawn_blocking`（`CoverCache` 加 `Clone`，克隆成本只有目录与三个上限） |

`RateLimiter::wait`（`services/sync.rs`）旧实现拿着 `last` 的锁 sleep，并发的节流调用会被一起卡住；
现在先在锁内占位「下一次允许的时刻」，释放锁之后再休眠。
新增 2 个测试：最小间隔仍然生效、休眠期间不持锁。

### 5. 阶段 11 细节（批量写入事务与机械清理）

**批量写库全部包进事务**（此前项目里没有任何事务）

| 位置 | 函数 | 失败时的旧后果 |
| --- | --- | --- |
| `sync_repo` | `set_playlist_tracks` | 先删后插，中途失败整张歌单的歌曲映射被清空 |
| `sync_repo` | `set_remote_favorites` | 先删后插，中途失败「我喜欢」变成空列表 |
| `sync_repo` | `upsert_remote_tracks` / `upsert_search_results` / `upsert_remote_playlists` | 只同步了一半 |
| `playlist_repo` | `add_songs` / `remove_songs` | 歌单只加了一半 / 只删了一半 |
| `playlist_repo` | `move_song` | 重写 position 中途失败，留下重复或跳号 |
| `commands/manage.rs` | `add_favorites_batch` / `favorite_remote_songs` | 只收藏了一半 |

实现用 `conn.unchecked_transaction()` + 显式 `commit()`：函数签名不变（仍接收 `&Connection`），
中途任何 `?` 提前返回都会让事务在 Drop 时回滚。
`add_remote_to_playlist` 故意不额外包事务——它调用的 `add_songs` 已经是事务，嵌套 `BEGIN` 会直接报错。

新增 2 个回滚测试（用 SQLite 触发器在第 2 条插入时 `RAISE(ABORT)` 注入失败），
断言失败后原有数据完好：
`set_remote_favorites_rolls_back_when_insert_fails`、`add_songs_rolls_back_when_insert_fails`。

**机械清理**

- P3-6：时长归一化启发式（大于 10 000 视为毫秒）原先在 4 处重复实现，
  收敛为 `domain::song::normalize_duration_secs` 并加边界测试；
- P3-8：`library::metadata::read_metadata` 由两次 `std::fs::metadata` 改为一次 stat。

### 6. 阶段 12 细节（clippy 机械清理）

用 `cargo clippy --fix --all-targets` 应用了 13 处机器可修复的 warning，逐条复核后确认全部语义等价：

- `StreamConfig` 是 `Copy`，3 处 `.clone()` 去掉；
- `PlayMode` / `ScanProgress` 的手写 `Default` 改为 `#[derive(Default)]`（`PlayMode` 用 `#[default]` 标在 `ListLoop` 上，默认值不变）；
- `KugouAuth` / `CommunityAuth` / `KugouProvider` / `ProviderManager` / `PlayQueue` 补 `Default`（委托 `new()`）；
- `find_array` 生命周期可省略；`io::Error::new(Other, ..)` 改 `io::Error::other`（MSRV 1.77.2 满足）；
- `&[track.remote_id.clone()]` 改 `std::slice::from_ref`。

lib warning 从 23 条降到 10 条（`--all-targets` 共 13 条）。剩余的需要人工判断，本轮没有动：
环形缓冲的下标循环（核心音频路径）、`PlayQueue::next` 与 `Iterator::next` 同名（改名会影响调用方）、
3 处复杂类型建议提取 type 别名、`&mut Vec` 改 `&mut [_]`、2 处测试里的常量断言。
CI 里仍未启用 `-D warnings`。

### 7. 阶段 13 细节（同步整体超时）

P2-10：同步取数没有整体时间上限，接口半死不活时同步会挂几十分钟、界面一直显示「同步中」。
现在 `fetch_cloud_snapshot` 的歌单循环开头检查 `SYNC_FETCH_TIMEOUT`（10 分钟），
超时即返回 `ProviderError::Sync`，提示「本次不写入任何数据，可稍后重试」。

安全性依据：`services::sync::sync_snapshot` 是先 `let data = fetch()?;` 再写库
（`upsert_*` 与 `mark_*_deleted` 都在其后），所以取数阶段中止不会留下半同步状态，
也不会把本次没见到的曲目误标为失效。

说明：这条路径没有自动化测试——`fetch_cloud_snapshot` 依赖真实 HTTP，无法在单测里触发 10 分钟超时；
验证方式是编译通过、全量测试不回归，以及上述写库顺序的代码依据。

### 8. 阶段 14 细节（P2-6 Step 1：有状态重采样器）

**旧实现的两个实测缺陷**

`resample()` 是逐 packet 独立的纯函数：每个 packet 都从源位置 0 重新起算，
并对 packet 末尾做钳位。实测：

- **累计帧数漂移**：每个 packet 独立 `round(源帧数 * 比率)`，非整数比率下取整误差
  同号累加。44.1k→48k 播 10 分钟多出约 2812 帧（约 59 ms），48k→44.1k 多出约 5625 帧
  （约 128 ms）。进度按输出样本推算，于是进度条比实际音频内容跑得快。
  整数比率（8k→48k、96k→48k）不受影响——而旧测试用的恰好都是整数比率，所以测不到；
- **packet 边界相位重置**：跨包插值被钳位到本包最后一帧，边界那一步的源位置跨距是
  1 帧而不是 1/比率 帧。量级很小（44.1k→48k 约 8.9%，持续一个输出样本周期），基本听不出来。

**改法**

- 跨 packet 保留下一个输出帧的源位置与尚未消费的源帧；
- 用**累计目标**决定本包产出多少帧，全流不变量是
  `已产出帧数 == round(已喂入源帧数 * 比率)`，漂移恒为 0；
- 比率用 gcd 化成互质整数比（如 48000/44100 → 160/147），`round` 用 `u128` 整数运算，
  不经过 f64——「总帧数精确」因此是可证明的，而不是「浮点上大概对」；
- 采样率相同时走透传快速路径，不做任何滤波，避免滤波器纹波改变音质；
- `EndOfStream` 时 `flush()` 补齐欠着的输出帧，否则每首歌会少几毫秒；
- `process()` 每次比对源格式：`decode_next()` 每包都可能改写采样率/声道，
  不一致就重新配置并重置。

**结构：把重采样器与解码器绑成 `PlaybackSource`**

换解码器的位置有十来处（RestoreQueue / PlayQueue / Play / ReplaceQueue / PlayIndex /
Next / Previous / Seek / EndOfStream / Skip 预算耗尽）。在这些位置各写一行
`resampler.reset()` 正是最容易漏掉一处的地方，所以改成让两者同生同灭：
`PlaybackSource { decoder, resampler }`，任何换解码器的位置都整体替换这个结构，
「漏掉复位点」在结构上不可能发生。

顺带把 `open_with_skip` 的 `target_sr` 与 `open_current` 的 `_target_sr` 两个死参数
真正用起来（重采样器要按目标格式构造），并把 `PlayQueue` 分支里
「先调用 `open_with_skip` 再刷新 `target_sr`」的顺序调正。

### 9. 阶段 15 细节（P2-6 Step 2：多相 FIR）

**为什么线性插值不够**

线性插值的重建核频响是 `sinc²(f / fs_src)`，降采样时高于目标奈奎斯特的分量几乎原样
折叠回来。实测 96k→48k 输入 30 kHz：

- 线性插值：比率 0.5 时 `frac` 恒为 0，等于**直接抽取**，18 kHz 混叠分量 **0 dB**；
- 多相 FIR：同一测试 **−79 dB**（验收线 −40 dB）。

上采样同样有镜像：8k→48k 输入 3 kHz，旧实现镜像落在 5 kHz 约 −13 dB，
且主音被 `sinc²` 衰减约 4 dB；FIR 的镜像 **−78 dB**、主音 **0 dB**。

**设计参数（按实测指标定，不是拍脑袋）**

- 64 抽头 × 128 相位，Kaiser 窗 β=8（按 `β = 0.1102 × (A − 8.7)` 反推，约 81 dB 阻带）；
- 截止频率 `fc = 0.5 × min(1, 比率)`：降采样按目标奈奎斯特收窄，上采样取源奈奎斯特；
- **每相位系数和归一化到 1**，直流增益精确为 1，音量不随相位抖动；
- 相位在相邻两张表之间线性插值，避免 128 个相位带来的量化误差；
- 系数表 128 × 64 × 4B = 32 KB，每首歌构造一次，不在音频路径上分配；
- 流开头抽头落在 0 之前按 0 处理，流末尾夹到最后一帧。

**性能**

初版吞吐只有 8.1x 实时（debug），低于 20x 阈值——原因是每抽头都要做区间判断。
加快速路径（抽头全部落在已到达的源帧里时做紧凑点积）后实测 **25.1x 实时**
（1,203,023 样本/秒，debug 构建）。

**两处断言按实测修正**

- `resample_mono_to_stereo_with_rate_change` 原断言「所有样本都是 0.5」。
  FIR 在流开头有预热段（流开始之前按 0 处理），稳态才收敛，改为检查稳态；
- 预热段的过冲：带限插值对「信号从无到有」的阶跃必然有 Gibbs 过冲。
  最坏情况是半采样相位落在预热段内（比率恰为 2 的 24k→48k），
  解析值是 `0.5 × (sinc(0.5) + 0.5) = 0.5683`，即 13.66%。
  这不是设计缺陷，只出现在流开头约 1 ms 内；44.1k→48k 只有 3.2%，
  因为它的半采样相位不落在预热段里。

### 10. 阶段 16 细节（Stop 后重播一致性）

**缺陷**

`Stop` 只做四件事：停播、清缓冲、进度与时长清零。它**不丢弃解码器**。
于是 `stop`（可达的 Tauri 命令，`commands/player.rs` 与 `services/player_controller.rs`）之后再点播放，
`Play` 命中 `source.is_some()` 分支只把 `playing` 置 true：
音频从歌曲中间继续，而进度从 0 开始、时长一直停在 0（`Stop` 已把它清零，
而只有 `open_current` 会重新写入）。表现是「进度条和听到的声音对不上，总时长显示为 0」。
`queue_clear` 当初改用 `ReplaceQueue(空)` 规避了同一类问题，但 `stop` 本身没有。

**改法**

`Stop` 里丢弃播放源（`source = None`）并复位 `consecutive_skips` / `decode_failures`：
下一次 `Play` 走「重开当前曲」路径，进度、时长、音频位置三者一致；
显式停止后的重新播放是一次全新尝试，不该继承之前的失败历史。
与「顺序模式播完」的分支是同一个道理——那处早就写了「必须丢弃播放源」。

`Stop` 仍然不清空队列与元数据（那是 `ReplaceQueue(空)` 的职责），`queue_clear` 的行为不变。

**两个回归测试（都不依赖计时）**

- `stop_then_play_reopens_the_stream`：Stop 后再 Play，时长必须恢复成 1000ms。
  只有重新打开解码器才会写回时长，旧实现会一直停在 0；
- `stop_then_play_restarts_audio_from_the_beginning`：用斜坡 WAV（第 i 帧幅度 = i / 总帧数），
  先 `Seek(5.0)` 把解码器**确定性地**挪到中段，再 Stop、Play，读出环形缓冲里的第一段输出，
  断言平均幅度 < 0.05（文件开头）。旧实现会从 5 秒处继续，平均幅度约 0.5。
  用 `Seek` 而不是靠 sleep 制造「停在中段」，因此不会偶发通过；
  环形缓冲容量取 1,000,000（装得下整首 10 秒的输出），否则没有消费者时
  `push_bounded` 每包会空转 200ms，测试会被拖成几十秒。

**顺带修掉阶段 15 留下的测量有效性缺陷**

`tests/performance.rs` 的四个吞吐测试默认并行跑，并行时测到的是 CPU 争用而不是吞吐：
串行 / 单独跑重采样器是 25.2x / 25.4x 实时，并行跑会掉到 20x 以下，
而阶段 15 把阈值定在 20x——只比实测高 25%，于是全量 `cargo test` 偶发失败。
改法：四个测试共用一把 `Mutex` 串行执行；重采样阈值 20x → 10x。
10x 仍能抓住「FIR 快速路径被删掉」这类回退（实测 8.1x），同时给机器负载留出 2.5 倍余量。
代价是性能测试总耗时从约 4.4s 变成约 9s。

### 11. 阶段 17 细节（P2-12：async 命令不再阻塞 tokio 工作线程）

**问题**

`play_remote_song` 与 `play_remote_ids` 是 `async` 命令（跑在 tokio 工作线程上），
却直接调用阻塞的 `send_audio_sync`：它要等控制线程回 ack，最坏等到 `recv_timeout(10s)`。
控制线程对「切歌类」命令是**先回 ack 再做耗时工作**（`engine.rs` 的 `heavy` 分支），
所以通常很快；但引擎正在解析 / 下载云端歌曲时，命令要等控制线程回到「排空命令」那一步，
这段时间 async 工作线程被白白占住，同一个运行时上的其它异步任务
（例如 `play_remote_ids` 里那个 6 秒预缓存 `timeout`）跟着一起被拖住。

**改法：挪到阻塞线程池，而不是改成非阻塞**

原计划是改成非阻塞发送，但那会削弱「返回状态与已应用操作一致」的契约。
改成 `tauri::async_runtime::spawn_blocking` 之后：等待仍然发生、ack 仍然要等、
返回值语义完全不变，只是等待发生在阻塞线程池里，不占 tokio 工作线程。
`set_queue` 一并挪进去，保持「先写队列再发命令」的顺序。

**前端依赖已核实**

`services/player.ts` 的 `playRemote` / `playRemoteIds` 在 6 处调用点
（Home、KugouPage、Favorites、SearchPage、RecentPage）全部 `await` 之后丢弃返回值，
没有任何一处在用返回的 `PlayerState`。本次没有改成非阻塞，契约保持原样。

**顺带发现（未处理）**

同步命令（`play_all` / `play_song` / `play` / `pause` / `stop` / `next` / `previous` /
`seek` / `play_playlist` / `play_local_ids` / `play_index`）同样调用 `send_audio_sync`，
而 Tauri 同步命令跑在主线程：引擎正在解析云端歌曲时，这些命令会卡住 UI 线程直到 ack。
这是「返回状态与已应用操作一致」契约的另一面，改动需要单独评估，本轮未动。

### 12. 验证状态（如实说明）

- `cargo test`：196 项 lib + 2 项集成 + 4 项性能全部通过，0 失败（3 项 ignored 需要真实账号）；
- `cargo clippy --all-targets`：通过（exit 0），仍有 10 条 lib warning（`--all-targets` 共 13 条），未启用 `-D warnings`；
- 阶段 17 只做了编译、全量测试与 clippy 验证：Tauri 命令需要 `AppHandle` 与 `State`，
  无法在单测里构造，因此**没有自动化测试覆盖**；GUI 在本环境无法启动，行为未经真机验证；
- `pnpm check`：0 error / 0 warning；`pnpm build`：通过；
- 解码守卫的端到端测试做过回退验证：临时禁用预算 → 3 项失败；
  临时在 `Samples` 处清零累计计数 → `queue_of_only_bad_songs_stops_instead_of_looping_forever` 失败
  （30 秒内不会停止）；恢复后全部通过；
- 阶段 9 的新测试同样做过回退验证：把 `album_audio_id` 权重改回等权 → 去重测试失败；
  把缓存有效性判断改成「文件存在即有效」→ 2 项失败；恢复后全部通过；
- 阶段 10 的限流器测试做过回退验证：换回持锁 sleep 的旧实现后
  `rate_limiter_does_not_hold_lock_while_sleeping` 失败；恢复后通过；
- 阶段 11 的事务测试做过回退验证：去掉 `set_remote_favorites` 的事务后，
  `set_remote_favorites_rolls_back_when_insert_fails` 以「失败时 DELETE 也必须回滚」失败；恢复后通过；
- 阶段 14/15 的重采样器测试做过回退验证：临时把核换成 `Passthrough`（等于去掉滤波器
  与比率转换）→ 6 项失败，含 `fir_attenuates_alias_band`、`fir_suppresses_upsampling_images`、
  `resample_total_frame_count_has_no_drift`；恢复后全部通过。
  过程中发现 `fir_attenuates_alias_band` 最初**不会**被这个改动抓到
  （输出长度翻倍导致频率测量落空），已补上输出长度断言后复验通过；
- 阶段 16 的两个回归测试做过回退验证：临时去掉 `Stop` 里的 `source = None`
  → 恰好这 2 项失败（时长 `left: 0 / right: 1000`、重播开头平均幅度断言）；恢复后 15 项全过；
- 环形缓冲吞吐实测 32,383,686 样本/秒 ≈ 674.7x 实时@48kHz（debug 构建，串行测量，阈值 10x；
  阶段 16 之前并行测得 33,333,624 ≈ 694.5x，两者都在阈值内，差异来自并行争用）。
  **改动前没有基线数据，因此只报告「仍在阈值内」，不声称性能提升**；
- 重采样器吞吐实测 1,208,380 样本/秒 ≈ 25.2x 实时@48kHz（debug 构建，串行测量，阈值 10x）。
  初版只有 8.1x，加快速路径后到 25.2x——这是**本次改动内部**的前后对比，
  与旧的无状态线性插值没有可比基线（旧实现未测吞吐），不声称相对旧实现更快；
  阶段 16 把阈值从 20x 降到 10x 并让吞吐测试串行，原因是并行时测到的是 CPU 争用（见第 10 节）；
- **未验证**：GUI 交互（开发环境无法启动窗口）；`.github/workflows/ci.yml` 没有在真实 Actions 环境跑过
  （仓库当前没有远程）；前端改动只经过 `pnpm check` + `pnpm build`，没有自动化测试与人工点击测试。

### 13. 待决与遗留

**需要用户决策**

- `tauri.conf.json` 的 `csp` 仍为 `null`：错误的 CSP 会让整个窗口空白，而当前环境无法启动 GUI 验证，
  需要在真机确认后再启用；
- `providers/kugou/community_auth.rs` 的社区登录默认值为 `AtomicBool::new(true)`，
  与设置页文案「需显式启用」矛盾；改默认值会影响已登录用户；
- `exit_behavior` 设置（`set_exit_behavior` 命令与前端 `setExitBehavior`）没有任何调用者，
  属死代码：删除属于「删除功能」，需要批准后再动；
- `set_cover_path` 与 `songs.cover_path` 列（P3-1）：删除列属于数据库迁移，需要批准。

**本轮未处理的审查项（按报告编号）**

- P1-12 `fetch_url_v5` 签名用真实 uid 计算 key、但请求参数不带 token / userid：
  改动会影响逆向接口行为，本地无法验证正确性，需要真实账号验证后再动；
- P2-2 `play_song` / `play_all` 把整库塞进队列，队列面板无虚拟滚动；
- P2-5 Seek 从 0 线性解码丢弃（阶段 8 只加了死循环预算，没有改性能）；
- ~~P2-6 重采样按 packet 独立、边界不连续~~：已按「先出方案再实施」完成（阶段 14/15）；
- ~~P2-12 `play_remote_song` / `play_remote_ids` 这两个 async 命令仍调用阻塞的 `send_audio_sync`~~：
  已在阶段 17 修复（阻塞发送挪进 `spawn_blocking`，契约不变，未改成非阻塞）；
- 同步命令在主线程调用 `send_audio_sync`：引擎解析云端歌曲时会卡 UI 线程（阶段 17 顺带发现，未处理）；
- P3-7 `SUPPORTED_EXTENSIONS` 含 `ape`，但 symphonia 不支持 APE 解码：APE 文件会被扫描进库、
  标签可读，但播放必然失败。从支持列表移除属于「删除功能」，需要批准；当前保持原样；
- P2-15 `{#key currentPage}` 导致整页重挂载、P2-17 任务栏 `CoUninitialize` 可能不配对；
- P3-2 / P3-3 / P3-4 / P3-5 / P3-6 / P3-7 / P3-8 / P3-12 / P3-15 代码质量与死代码项；
- P0-3 的「硬编码密钥」属于逆向协议本身，不破坏兼容性的前提下无法修改。

**阶段 14/15 顺带发现**

- ~~`Stop` 后 `Play` 进度与音频不一致~~：已在阶段 16 修复（`Stop` 丢弃播放源 + 2 个回归测试）；
- 重采样器在流开头有约 1 ms 的预热段（流开始之前的源帧按 0 处理），
  表现为极短的淡入；带限插值对该阶跃有 Gibbs 过冲，最坏相位下约 13.66%。
  听感上不可察觉，但它是可解释的已知特性而不是「无副作用」；

**工程遗留**

- 前端没有测试框架（未引入 vitest，遵守「不引入不必要依赖」），`formatDuration` 等纯函数无测试；
- 项目基线不是 rustfmt 干净的（`cargo fmt --check` 约 395 处差异），本轮没有做全项目格式化，
  新增代码保持 fmt 干净；
- `cargo clippy` 仍有 10 条 lib warning（`--all-targets` 13 条），未启用 `-D warnings`；
- 酷狗登录与音频 ID 解析仍走明文 HTTP（证书与主机名不匹配，改 https 会导致功能失效），
  已用白名单 + 护栏测试约束。


---

## 2. 0.2.0：Windows 系统级迷你播放器

### 2.1 需求落地对照

| 需求 | 实现 |
| --- | --- |
| 统一 PlayerController | `src-tauri/src/services/player_controller.rs` |
| 系统事件统一转发 | `src-tauri/src/system/events.rs`（`SystemCommand` + `dispatch`） |
| 托盘播放器 | `src-tauri/src/system/tray.rs`（动态菜单、单击显示/隐藏、右键菜单） |
| 任务栏缩略图按钮 | `src-tauri/src/system/taskbar.rs`（`ITaskbarList3` + 子类化 + 自绘图标） |
| Windows SMTC | `src-tauri/src/system/media_controls.rs`（按钮、信息、封面、时间轴） |
| 状态同步枢纽 | `src-tauri/src/system/state_sync.rs`（差异检测 + 500ms 时间轴节流） |
| 关闭窗口隐藏到托盘 | `src-tauri/src/lib.rs` 的 `CloseRequested` 处理 + 设置页开关 |
| 平台隔离 | 任务栏与 SMTC 模块整体 `#[cfg(windows)]`，其他平台不参与编译 |

### 2.2 统一控制链路

```
托盘菜单 / 任务栏按钮 / SMTC 事件 / 全局快捷键
                 │
                 ▼
        system::events::dispatch(SystemCommand)
                 │
                 ▼
        services::player_controller
                 │
                 ▼
        AppState::send_audio(PlayerCommand)
                 │
                 ▼
        单个解码控制线程 → 单个 CPAL 输出流
                 │
                 ▼
     250ms 状态事件（player-state / state_sync::notify）
                 │
        ┌────────┴─────────┬──────────────┐
        ▼                  ▼              ▼
   Svelte 前端        系统托盘菜单      SMTC / 任务栏按钮
```

关键约束：

- 系统入口**不复制**播放逻辑，也不创建第二个解码器或输出设备；
- 系统命令使用非阻塞发送（`send_audio`），避免音频线程正在解析云端歌曲时把 UI 卡住；
- 托盘/SMTC 菜单文案与按钮状态由引擎状态推导，不各自维护播放标志。

### 2.3 系统托盘

菜单结构（每次播放状态变化时动态更新）：

```
RustMusic
当前歌曲名称 / 未在播放
艺术家 / —

上一首
播放 / 暂停        （文案随播放状态切换，队列为空时禁用）
下一首

显示主窗口
播放队列           （展开播放栏队列面板）
设置               （跳转设置页）

退出 RustMusic     （退出前保存窗口状态）
```

- 左键单击：显示 / 隐藏主窗口（窗口最小化时先恢复再聚焦）；
- 左键悬浮：仍保留原有的迷你播放器悬浮面板；
- 右键：弹出菜单；
- 托盘提示（tooltip）跟随当前歌曲；
- 托盘句柄托管在 Tauri 状态里（`TrayHandles`），不会重复创建图标。

### 2.4 任务栏缩略图工具栏

- 使用 `ITaskbarList3::ThumbBarAddButtons` 注册三个按钮：上一首 / 播放暂停 / 下一首；
- 通过 `SetWindowSubclass` 子类化主窗口过程，捕获：
  - `TaskbarButtonCreated`（首次显示、资源管理器重启）→ 重建实例与按钮；
  - `WM_COMMAND` + `THBN_CLICKED` → 转成系统命令；
- 其他消息一律 `DefSubclassProc` 转发，不覆盖原窗口过程；
- 播放/暂停图标随状态切换（`ThumbBarUpdateButtons`），队列为空时三个按钮禁用；
- 图标为内置 32×32 PNG（`src-tauri/icons/taskbar/*.png`），运行时转 HICON，
  由 `scripts/gen_taskbar_icons.py` 生成，不依赖网络与外部资源；
- 退出时 `RemoveWindowSubclass`、销毁 HICON、`CoUninitialize`。

### 2.5 Windows SMTC（系统媒体控制）

- 通过 `ISystemMediaTransportControlsInterop::GetForWindow(HWND)` 绑定主窗口；
- 同步内容：标题、歌手、专辑艺术家、专辑名、封面、播放状态、时间轴
  （`StartTime` / `EndTime` / `MinSeekTime` / `MaxSeekTime` / `Position`）；
- 响应事件：`Play`、`Pause`、`Stop`、`Next`、`Previous`、`PlaybackPositionChangeRequested`；
- 事件令牌（`EventRegistrationToken`）保存，退出时 `RemoveButtonPressed` /
  `RemovePlaybackPositionChangeRequested` 反注册；
- 所有 WinRT 调用都在 UI（STA）线程执行；音频回调线程与状态线程不直接触碰 WinRT；
- 封面复用已有缓存：本地歌曲用 `covers/{id}.jpg`，云端歌曲用 `remote_covers/{hash}.jpg`，
  以 `file:///` URI 交给系统读取，不新建图片缓存、不额外联网；
- 无封面/文件缺失/格式不支持时自动跳过缩略图，媒体面板仍显示歌曲信息。

### 2.6 状态同步与性能

- 引擎每 250ms 产生一次状态，`state_sync` 收到后做差异检测：
  - 歌曲变化 → 更新 SMTC 信息、封面、托盘文案、任务栏图标；
  - 播放状态或队列长度变化 → 更新 SMTC 按钮、任务栏按钮、托盘菜单；
  - 时间轴 → 仅在播放中且位置差 ≥ 500ms（或换歌/时长变化）时刷新；
- 系统 UI 更新全部 `run_on_main_thread` 回到 UI 线程，工作线程只做 DB 查询与封面路径解析；
- 不使用定时轮询驱动系统控件，不新增音频线程。

### 2.7 顺带修复：音量"改完又变回去"

排查中发现三个叠加问题，已在 0.2.0 一并修复：

1. 音量滑块完全受控于 250ms 状态广播，命令尚未应用时会把滑块拽回旧值；
   改为本地优先 + 70ms 节流 + 序号只采纳最后一次响应。
2. `Ctrl+Alt+↑/↓` 只发命令不落库，重启必回退；改为原子步进 + `save_volume`。
3. `set_volume` 先等命令成功才保存，音频线程忙碌时会超时丢设置；
   改为先落库、再异步下发，并乐观返回设定值。
4. 启动时用持久化音量直接初始化引擎原子量，首帧即正确。

### 2.8 版本与配置

- `Cargo.toml` / `tauri.conf.json` / `package.json` 版本统一为 **0.2.0**；
- 新增依赖（仅 Windows）：`windows = 0.62`，features：
  `Win32_Foundation`、`Win32_System_Com`、`Win32_System_WinRT`、`Win32_Graphics_Gdi`、
  `Win32_UI_Shell`、`Win32_UI_WindowsAndMessaging`、`Foundation`、`Foundation_Collections`、
  `Media`、`Storage`、`Storage_Streams`；
- 保留 `windows-sys`（迷你播放器窗口样式），二者职责不同、都是微软官方绑定；
- 打包方式不变：NSIS、`installMode = currentUser`，产物
  `src-tauri/target/release/bundle/nsis/RustMusic_0.2.0_x64-setup.exe`。

### 2.9 验证状态（如实说明）

- `cargo test`：128 项全部通过（含音量步进、时间轴节流、封面 URI 等新增单测）；
- `cargo check`：0 warning；
- `pnpm check`：0 error / 0 warning；`pnpm build`、`pnpm tauri build` 通过；
- **原生交互（托盘点击、任务栏按钮、SMTC 面板）需在真实 Windows 桌面上人工验证**：
  当前开发环境的 WebView2 无法启动窗口，无法完成 GUI 层面的点击测试，
  因此不声称这些交互已通过实测。

---

## 3. 0.6.3：云端歌单操作不再要求先展开

### 3.1 问题

0.6.2 的分组把「播放 / 入队 / 存到歌单」做成了 `disabled={!g.loaded || ...}`：
必须先点开分组、等曲目加载完，按钮才可用——多一步操作，也不符合"歌单本身就能播放"的直觉。

### 3.2 修复

- 新增 `ensureTracks(g)`：未加载时先按 `remote_id` 拉取该歌单曲目，拉取成功后再执行操作；
- 「播放」「入队」「存到歌单」直接调用 `playCloudGroup / queueCloudGroup / pickCloudGroup`，
  不需要展开分组；
- 加载期间按钮禁用并显示 header 上的 spinner，避免重复点击；
- 空歌单（`trackCount === 0`）按钮保持禁用；若加载后仍无曲目，给出明确提示，
  不会出现"点了没反应"；
- 操作完成后分组保持原展开状态，不强行改变用户视图。

### 3.3 验证点

1. 收起状态下点某云歌单「播放」→ 直接入队并开始播放，分组无需展开；
2. 收起状态下点「入队」→ 队列追加该歌单曲目，顺序与歌单一致；
3. 收起状态下点「存到歌单」→ 弹出歌单选择器，加入的是该歌单曲目；
4. 空歌单三个按钮禁用；加载失败给出错误提示；
5. 展开与不展开两种路径得到的曲目集合一致（同一次 `remote_id` 查询）。

---

## 3. 0.6.2：云平台收藏按歌单维度展示

### 3.1 排查结论：数据是对的，界面把维度丢了

先核对数据库（真实账号）：

- `remote_playlists`：58 个有效歌单；
- `remote_playlist_tracks`：2322 条映射，**分布在 58 个不同 playlist_id 上**；
- 抽样：`心rosy喜欢的音乐` 604 首、`茶馆轻音乐` 207 首、`那些在记忆深处的90后经典老歌` 192 首。

说明同步写入的「歌曲 → 歌单」映射是正确的，`list_playlist_tracks()` 也按
`playlist_id + provider + remote_id` 精确过滤。问题出在 0.6.0 重写收藏页时：
云端分类只保留了「我喜欢」一个合并列表，**云端歌单没有渲染入口**，
所有云端歌曲看起来就"全进了同一个歌单"。

### 3.2 修复

- 云平台收藏恢复分组：`我喜欢` + 每个云端歌单各一个分组；
- 分组 key 使用 **`remote_id`**（不是名称）：同名歌单各自独立，不会合并；
- 展开时按该歌单的 `remote_id` 调 `remote_playlist_tracks` 懒加载，互不串数据；
- 每组独立提供：播放、入队、存到歌单、曲目数；
- 空歌单：保留分组并显示「该歌单暂无歌曲」，不会被隐藏；
- 跨歌单重复歌曲：允许同一首歌出现在多个歌单（`(playlist_id, track_id)` 主键），
  每个歌单内按自身顺序、独立去重，互不影响；
- 映射缺失：`track_count > 0` 但取不到曲目时提示"本地没有取到映射歌曲，请重新同步"；
  部分缺失时显示「显示 N 首 / 已映射 M 首」，不静默丢数据。

### 3.3 关键逻辑

| 位置 | 规则 |
| --- | --- |
| `sync_repo::set_playlist_tracks` | 先按 `playlist_id` 清空该歌单映射，再按顺序插入；主键去重 |
| `sync_repo::list_playlist_tracks` | 以 `playlist_id + provider_id + remote_id` 过滤，保证只返回本歌单曲目 |
| `services/sync.rs` | 每个歌单按索引取自己的 `playlist_tracks`，失败（None）时保留旧映射 |
| `Favorites.svelte` | `groups` 按 `remote_id` 遍历，懒加载 + 分组内去重 |

### 3.4 验证点

1. 同步后云平台收藏显示「我喜欢」+ 58 个云歌单，数量与酷狗一致；
2. 展开任意两个歌单，曲目集合不同，顺序与云端一致（不再全部相同）；
3. 同名歌单（不同 remote_id）各自独立展开，互不覆盖；
4. 空歌单仍显示分组，展开提示"暂无歌曲"；
5. 同一首歌同时在 A、B 歌单：两边都能看到，A 中移除不影响 B；
6. 歌单显示 100 首但只映射 80 首：出现"已映射 80 首"提示；
7. 重新同步后，各歌单曲目更新且不串组。

---

## 3. 0.6.1：本地收藏/最近添加/歌单收藏源口径统一

### 3.1 现象

- 「本地收藏」列表为空；
- 「最近添加」能看到歌曲；
- 歌单「添加歌曲 → 我的收藏」却能列出歌曲。

### 3.2 根因

同一份数据被三个入口用不同规则读取：

1. `favorites` 表里存在历史遗留的 `source_type='remote'` 行（早期「存到本地」功能写入）；
2. 「本地收藏」在 0.6.0 改为按 `songs.source_type='local'` 过滤 → 云端行被隐藏，列表看起来为空；
3. 歌单「我的收藏」仍调用 `get_favorites` 的**无过滤**分支 → 把云端行也列出来；
   而「最近添加」走 `recently_added`（未过滤）→ 把物化的云端歌曲行也当成"最近添加"。

也就是说：数据库里确实有行，但分类口径不一致，导致"收藏为空、歌单却能选到收藏歌"。

### 3.3 统一规则

| 入口 | 统一后的数据源 |
| --- | --- |
| 本地收藏 | `favorites` JOIN `songs`，且 `songs.source_type='local'`；`source=remote` 显式返回空 |
| 最近添加 | `recently_added_local()`：只取本地歌曲 |
| 本地音乐（列表/搜索/总数） | `query_local_songs()` / `count_local_songs()`：只取本地歌曲 |
| 最近播放 | 保持混合（本地历史 + 云端播放历史），属于"历史"而非"库" |
| 歌单「我的收藏」 | `get_favorites('local')`，与本地收藏页同一查询 |
| 云平台收藏 | `remote_favorites`（平台同步缓存），与本地收藏完全独立 |

播放侧不受影响：`play_song` / `play_all` 仍用全量 `query_songs` 构建队列，
保证歌单里的云端歌曲能按 id 正确定位。

### 3.4 数据清理

迁移中新增一次性清理：

```sql
DELETE FROM favorites
WHERE song_id IN (SELECT id FROM songs WHERE source_type='remote');
```

只删除"本地收藏关系"，不删除任何歌曲行、云端缓存、播放历史或音频文件；
云端收藏本体保存在 `remote_favorites`，不受影响。

### 3.5 需要验证的场景

1. 收藏一首本地歌曲 → 本地收藏立即出现，最近添加/本地音乐口径一致；
2. 取消收藏 → 本地收藏、歌单「我的收藏」同时消失（同一查询）；
3. 收藏云端歌曲（只读）→ 不会出现在本地收藏/本地音乐/最近添加；
4. 歌单里加入云端歌曲 → 「本地音乐」不出现它，但歌单可正常播放；
5. 升级后启动 → 历史遗留的云端收藏行被清理，本地收藏数量与列表一致；
6. 重启应用 → 上述状态保持一致。

---

## 3. 0.6.0：收藏系统重构（本地 / 云平台分离）

### 3.1 根因：取消收藏后歌曲仍在列表里

排查调用链后确认是三个问题叠加，不是"刷新一下就好"的显示问题：

1. **「全部收藏」把两类数据混在一张列表里**：`songs = 本地收藏 + 云端收藏`，
   并且用 `remote_id` 做去重（已保存到本地的云端歌会隐藏云端那条）。
   取消本地收藏后，去重条件失效，同一首歌立刻从云端列表"重新出现"，
   看起来就是"取消了还在"。
2. **删除接口不校验影响行数**：`remove_favorite` 返回 `()`，
   SQL 删了 0 行也向用户报"已取消收藏"。云端行的 id 是负数，走本地删除必然 0 行，
   于是出现"提示成功但数据没变"。
3. **没有并发/竞态保护**：快速点击或列表重载与删除交叉时，旧查询结果可能覆盖新状态。

### 3.2 修复

- 后端 `remove_favorite` 返回 `usize`（实际删除行数），命令层透传；
  `0` 视为"本来就没收藏"（幂等成功），不再谎报删除成功；
- `favorites(Some(Local))` 改为按 **歌曲行自身来源** 过滤（`s.source_type='local'`），
  从查询层保证本地收藏永远不含云端行；
- 前端取消收藏：先乐观移除 → 调接口 → 用序号（`localSeq`）只接受最后一次查询结果；
  失败回滚并提示真实错误；同一首歌用 `removing` 集合防重复提交。

### 3.3 页面重构

- 只保留两类：**本地收藏** / **云平台收藏**，删除「全部收藏」；
- 本地收藏：数量、播放全部、随机播放、搜索、添加到歌单、右键取消收藏（立即移除）；
- 云平台收藏：平台卡片（酷狗）显示账号状态、数量、最近同步时间、同步按钮；
  未登录显示「尚未连接音乐平台」并提供「去连接」；不展示任何伪造数据；
- 云端取消收藏：当前酷狗只提供只读接口，按钮明确禁用并提示
  "云端收藏只读同步，取消请到酷狗客户端操作"，不删除本地缓存冒充成功。

### 3.4 数据模型（复用现有表，无新增）

| 类型 | 存储 | 约束 |
| --- | --- | --- |
| 本地收藏 | `favorites(song_id PK, source_type, created_at)` + `songs` | `song_id` 主键天然去重；只展示 `source_type='local'` 的歌曲行 |
| 云平台收藏 | `remote_favorites(provider_id, track_id, position)` + `remote_tracks` | 主键 `(provider_id, track_id)` 唯一；按平台隔离，不与其他平台 ID 冲突 |

两类关系互不引用；取消本地收藏不触碰 `remote_*`，取消云端也不触碰 `favorites`。

### 3.5 收藏入口收敛

- 歌曲列表右键「添加到收藏」只对本地歌曲出现；云端歌曲只保留「加入歌单…」；
- 播放器心形按钮对云端歌曲给出明确提示（请到酷狗客户端收藏），不再创建不可见的收藏行；
- 之前通过「存到本地」产生的云端收藏行不会删除，只是不再出现在本地收藏分类中。

### 3.6 验证

- 新增单测：`remove_favorite_reports_affected_rows`（1 次真删、2 次幂等返回 0）、
  `local_favorites_exclude_remote_rows`（本地分类不含云端行，取消本地不影响云端）；
- `cargo test --lib` 全绿；`pnpm check` 0/0；`cargo tauri build` 通过；
- 手工：本地收藏取消 → 立即消失、重启后仍不存在；云端收藏页取消按钮为禁用并有说明；
  同一首歌的本地收藏与云端收藏互不影响。

---

## 3. 0.5.0：收藏直连本地歌单

### 3.1 问题

1. 云端歌曲进本地歌单的路径是「存到本地收藏 → 去歌单页添加」，两步且容易忘；
2. 播放器的心形收藏按钮遇到云端歌曲直接 `id < 0` 返回，**点了没反应**；
3. 云平台与播放器的收藏入口行为不一致：一个只能存本地收藏，一个对云端歌曲失效。

### 3.2 改动

**后端**

- 新增 `get_current_song` 命令：从播放队列取出当前歌曲的完整 `Song`
  （含 `sourceType / providerId / remoteId`），供播放器判断来源；
- 复用已有 `add_remote_to_playlist`：云端曲目先物化成 `songs` 行再建立歌单关联，
  **不写入收藏**，因此不再依赖本地收藏作为中间步骤。

**云端入口（我的收藏 → 酷狗）**

- 「我喜欢」与每个云歌单头部新增「存到歌单」：直接打开歌单选择器（可新建并加入）；
- 保留「存到本地」（写入本地收藏）作为另一种整理方式，二者互不依赖；
- 未展开的云歌单会先加载曲目再弹窗，空列表会明确提示。

**播放器（PlayerBar）**

- 心形按钮改为统一收藏入口 `favoriteSongs([currentSong])`：本地歌曲直接收藏，
  云端歌曲自动物化后收藏，不再被 `id < 0` 拦掉；
- 新增「收藏到歌单」按钮（列表图标），弹出同一个歌单选择器，携带当前歌曲；
- 两个按钮都有 toast 反馈（已收藏 / 已在收藏中 / 已加入歌单 N 首 / 失败原因）。

**一致性**

| 入口 | 收藏 | 存到歌单 |
| --- | --- | --- |
| 歌曲列表右键 | `favoriteSongs` | `PlaylistPicker` → `add_remote_to_playlist` |
| 云歌单头部 | 「存到本地」 | 「存到歌单」 |
| 播放器 | 心形按钮 | 列表按钮 |
| 反馈 | 列表/播放栏 toast，格式统一 | 同左 |

### 3.3 验证

- `pnpm check` 0 error / 0 warning；`cargo test --lib` 全绿；`cargo check` 通过；
- 手工路径：
  1. 收藏 → 酷狗 → 展开某云歌单 →「存到歌单」→ 选择/新建歌单 → 提示加入数量；
  2. 打开「我的歌单」确认云端歌已在列表中，本地收藏未增加（证明未走中间步骤）；
  3. 播放一首云端歌曲 → 播放器点「收藏到歌单」→ 选歌单 → 加入成功；
  4. 播放器点心形 → 提示已收藏（云端歌曲同样有效）；重复点击提示「已在收藏中」；
  5. 重复加入同一歌单 → 提示「X 首已在歌单中」。

### 3.4 已知限制

- 「存到歌单」仍受歌单容量与本地库一致性影响：云端曲目被平台下架后仍保留在歌单，
  播放时按失败原因提示；
- 播放器只提供“当前歌曲”入口，不支持在播放栏内多选。

---

## 3. 0.4.0：歌曲列表内收藏与批量操作

### 3.1 需求

- 在任意歌曲列表中直接收藏单曲；
- 多选后批量收藏，或批量加入本地歌单；
- 明确展示选中状态，给出成功/失败反馈；
- 处理重复收藏、空选择，并落库持久化。

### 3.2 实现

**单曲收藏 / 入歌单（所有列表通用）**

- `SongList` 右键菜单新增「添加到收藏」「加入歌单…」；
- 收藏走 `manageApi.favoriteSongs([song])`：本地歌曲批量接口、云端歌曲
  `favorite_remote_songs`（物化 + 收藏），自动区分来源；
- 结果用列表底部轻量 toast 提示：`已收藏` / `已在收藏中` / `收藏失败`；
- 「加入歌单…」打开 `PlaylistPicker`，可直接新建歌单并加入。

**多选批量（本地音乐）**

- 批量工具栏新增「收藏」「加入歌单」，与原有「加入队列 / 播放选中」并列；
- 按钮在未选中时禁用，函数内再做一次空数组保护并提示「请先勾选要收藏的歌曲」；
- 收藏结果按 `已收藏 N 首，跳过 M 首重复` 汇总反馈；
- 选中行增加 `is-selected` 高亮，配合复选框与「已选 N 首」计数。

**歌单选择器 `PlaylistPicker.svelte`**

- 列出本地歌单（名称 + 歌曲数），支持输入名称直接「新建并加入」；
- 本地/已物化歌曲用 `add_to_playlist`；未物化的云端歌曲用新增命令
  `add_remote_to_playlist`（先物化再关联，不写入收藏）；
- 重复条目由 `playlist_songs` 主键去重，返回真实新增数并提示跳过数量。

**后端**

- `add_favorites_batch` 改为返回 `{ added, skipped }`：插入前检查是否已收藏，
  并按歌曲行自身的 `source_type` 记录来源（不再一律标成 local）；
- 新增 `add_remote_to_playlist(playlistId, providerId?, remoteIds)`。

### 3.3 重复与空选择

| 场景 | 行为 |
| --- | --- |
| 重复收藏同一首 | 后端返回 `skipped`，前端提示「跳过 N 首重复」，不产生重复行 |
| 重复加入同一歌单 | `INSERT OR IGNORE` + 主键去重，返回真实新增数 |
| 未选中任何歌曲 | 按钮禁用；即使被调用也会提示并中止 |
| 收藏云端歌曲 | 自动物化成 songs 行并保留 provider/remote 映射，后续可入歌单 |

### 3.4 验证

- `cargo test --lib` 全绿（含 0.3.0 的物化/幂等用例）；
- `pnpm check` 0 error / 0 warning；
- 手工路径：本地音乐 → 批量选择 → 勾选若干 → 「收藏」（提示新增/重复）→「加入歌单」新建并加入；
  任意列表右键单曲 →「添加到收藏」「加入歌单…」；重复点击应提示「已在收藏中」。

### 3.5 已知限制

- 多选批量目前只在「本地音乐」页提供；其他列表支持右键单曲操作；
- 取消收藏入口仍在「我的收藏」右键菜单，列表内只提供添加。

---

## 3. 0.3.0：我的收藏打通云端歌曲

### 3.1 问题

收藏页只有两条互不相通的链路：

- 本地收藏：`favorites → songs(id)`，能进歌单、能播放；
- 云端收藏：`remote_tracks` 单独查询展示，**不能收藏到本地、不能加入本地歌单**，
  因为歌单表只认 `songs.id`，而云端歌曲从未写入 `songs`。

### 3.2 数据模型（对应关系）

```
remote_tracks(provider_id, remote_id)     云端曲目（同步来源）
              │ 物化（幂等）
              ▼
songs(source_type='remote', provider_id, remote_id, local_path=NULL)
              │ song_id
      ┌───────┴────────┐
      ▼                ▼
  favorites        playlist_songs → playlists(local)
```

- `songs` 上的唯一索引 `(provider_id, remote_id)` 保证同一首云端歌曲只有一行；
- `favorites.song_id` 为主键，重复收藏天然幂等；
- 播放时 `local_path` 为空但带 provider/remote，引擎走云端解析器，与本地歌曲共用队列。

### 3.3 新增/修改

后端：

- `song_repo::find_id_by_remote` / `upsert_remote_song`：云端曲目物化（存在则刷新标题/歌手/专辑/时长）；
- `commands/manage.rs`：
  - `favorite_remote_songs(providerId?, remoteIds)` → `{ added, skipped, missing, songIds }`；
  - `unfavorite_remote_song(providerId?, remoteId)`：只删本地收藏，不动酷狗「我喜欢」；
  - `favorite_remote_ids(providerId?)`：已在本地收藏的 remote_id 集合。

前端：

- 收藏页「我喜欢」与各云歌单的头部新增「存到本地」，并显示「已存 X/Y」；
- 「全部」视图按 `remote_id` 去重，已保存的云端歌曲只显示本地那一条；
- 右键菜单新增「取消收藏」（本地/云端通用）；
- 歌单页「添加歌曲」支持切换「本地音乐 / 我的收藏」，收藏里的云端歌曲可直接勾选加入；
- 歌曲行与歌单条目显示来源平台（本地 / 酷狗），不再硬编码文案。

### 3.4 重复收藏处理

| 场景 | 行为 |
| --- | --- |
| 重复点击「存到本地」 | 后端按 `(provider_id, remote_id)` 复用 songs 行，`favorites` 命中主键跳过，返回 `skipped` |
| 同一首歌不同 hash（云端重复条目） | 前端沿用 `dedupeSongs` 合并，只保存一条 |
| 「全部」视图同时有本地/云端两份 | 按 `remote_id` 去重，仅保留本地收藏那条 |
| 歌单重复添加同一首 | `playlist_songs` 主键去重，`add_songs` 返回实际新增数 |

### 3.5 验证

- 单测 `playlist_repo::remote_song_materializes_and_reuses_same_row`：
  同一 hash 二次保存复用同一行、标题刷新、收藏幂等、可入歌单且去重；
- `cargo test --lib` 全绿；`pnpm check` 0 error / 0 warning；
- 手工路径：酷狗页同步 → 收藏页「我喜欢」点「存到本地」→ 切「本地」看到带酷狗标识的条目 →
  歌单页「添加歌曲 → 我的收藏」勾选加入 → 播放该歌单（云端歌曲按需解析缓存）。

### 3.6 已知限制

- 取消本地收藏不会同步取消酷狗云端「我喜欢」（保持只读，避免触发账号风控）；
- 云端曲目若之后被平台下架，本地收藏行仍保留（可手动取消），播放时会按原因提示。

---

## 3. 0.2.3：首页「最近播放」封面为空

### 3.1 原因

- 后端的 `Song` 只有 `cover_path`，云端歌曲在 `remote_track_to_song()` 里被置为 `None`；
- 首页 `Home.svelte` 直接用 `MediaTile` 渲染，**从未调用** `remote_cover_paths` 补全封面路径，
  而最近播放页（`RecentPage.svelte`）是补过的 —— 所以只有首页空白；
- `MediaTile` 只认 `coverUrl`，不认 `coverPath`；`<img>` 也没有 `onerror`，
  地址失效时整块留白，连占位图都不显示。

### 3.2 修改（最小范围）

1. `commands/media.rs::remote_cover_paths` 增加 `prefetch: Option<bool>`：
   默认行为不变（只读磁盘）；`true` 时对缺失封面做一次有界下载（4 并发），
   返回 `{ remote_id: 本地路径 }`，供首页这种"立刻要图"的场景使用；
2. `services/media.ts` 透传 `prefetch`（默认 `false`，其他调用方无需改动）；
3. `pages/Home.svelte`：三条轨道加载后统一补全云端封面路径，按 `remote_id` 合并回 `Song.coverPath`；
4. `components/music/MediaTile.svelte`：
   - 封面优先级 `coverPath`（资源协议）> `coverUrl`（CDN）> 按需 `get_cover`；
   - 加载失败记录 `failedSrc`，自动回退默认占位图；地址变化时自动重新尝试；
   - DOM 结构与 CSS 未变（仍是一个 `.tile` 按钮 + `.art` 方形容器），不影响布局、滚动与点击播放。

### 3.3 验证方式

- `pnpm check` 0 error / 0 warning；`cargo check` 通过；
- 首页断网/无缓存启动：最近播放里的云端歌曲先显示占位图，下载成功后替换为封面，不闪布局；
- 构造无效封面地址（把缓存 jpg 改坏或删除）：`img` 触发 `onerror` 回退占位图，不出现破图；
- 点击卡片仍走原有 `onplay`，与改动前一致；轨道横向滚动位置不变（列表 key 未变，不重建节点）。

---

## 3. 0.2.2：曲目可播性归因（版权 ≠ 会员）

### 3.1 背景

用户反馈"我是 VIP 却无法收听 VIP 歌曲"。排查后发现旧实现把三类完全不同的情况
合并成一句"可能受版权或会员限制"，既误导用户，也无法指导处理：

1. 平台根本没有该曲目的可播地址（未授权/下架）——换任何会员都放不了；
2. 曲目需要会员/付费权益，而当前账号权益不足；
3. 请求被频控（HTTP 502 / 20028）、登录态失效、或只下发 `.mgg` 加密容器。

真实账号抽样 60 首云端曲目：59 首可直接取到 128k 完整直链（3.4–5.5MB），
唯一失败样本是网关 502，与会员身份无关。**大部分 VIP 曲目本身是可以直接播放的**。

### 3.2 判定模型

| 分类 | 判定依据 | 用户提示 | 是否自动跳过 | 失败缓存 |
| --- | --- | --- | --- | --- |
| `Copyright` 版权限制 | 两个地址接口都无 URL，且无会员/付费信号 | 暂无可播版权（未授权/下架），与会员身份无关 | 是 | 10 分钟 |
| `VipRequired` 会员权益 | 文案含会员/购买/付费/试听，或 `free_part=1` | 需要酷狗会员或付费权益 | 是 | 10 分钟 |
| `RateLimited` 频控 | HTTP 429/502/503、网关 HTML、错误码 20028/20016 | 请求过于频繁，已暂停播放 | **否**（暂停，避免加重风控） | 20 秒 |
| `AuthRequired` 登录失效 | 错误码 30010/30020/20017/20018 | 请重新登录 | 否 | 不缓存 |
| `UnsupportedFormat` 加密容器 | 只拿到 `.mgg`（常见于会员/付费曲目） | 仅提供加密格式，本地暂不支持 | 是 | 30 分钟 |
| `Network` / `Unknown` | 网络异常 / 其他 | 按类别提示 | 网络否、未知是 | 10s / 60s |

两路接口都失败时，用"最需要用户处理"的原因作为最终结果（频控 > 登录 > 会员 >
格式 > 版权 > 网络），避免把频控误报成版权缺失。

### 3.3 实现位置

- `src-tauri/src/domain/playback.rs`：`BlockReason` / `PlaybackBlock`，
  统一文案、缓存时长与跳过策略；
- `src-tauri/src/providers/kugou/playback.rs`：HTTP 状态、错误码、
  `free_part`、`.mgg` 的分类，以及 `resolve_song_url` 的原因归并；
- `src-tauri/src/audio/engine.rs`：`open_with_skip` 按原因决定"跳下一首"还是"暂停"，
  文案模板不再出现"版权/会员"混写；
- `src-tauri/src/state.rs`：失败缓存改为 `(原因, 时间)`，按原因设置 TTL；
  会员限制时附带账号会员状态，便于区分"没充会员"与"没版权"；
- `src-tauri/src/providers/kugou/community_auth.rs`：登录后不再丢失 `vip_type`
  （此前 `save_session` 会清零，只能靠 `/v3/get_my_info` 补，而该接口可能失败）。

### 3.4 验证

- 单测：`domain::playback` 覆盖文案区分、跳过策略、TTL、原因优先级；
  `playback::block_classify_tests` 覆盖 502/风控/登录失效/会员文案/`free_part`；
- `cargo test` 全绿（含既有 120+ 项）；
- 真实账号抽样 60 首：59 首 128k 正常，1 首 502 被判为频控而非版权。

### 3.5 已知限制

- 会员身份仍依赖登录返回的 `vip_type` 与 `/v3/get_my_info`，后者在某些网络下返回
  502/status 0，此时提示会注明"当前账号未识别到会员信息"；
- 播放请求目前仍只请求 128k（未做会员音质分级），本次只修正归因与提示，不改请求音质。

---

## 3. 0.2.1：酷狗歌单完整性问题修复

### 3.1 现象

同步后云端歌单不完整：实测账号云端有 **60 个歌单**（`data.list_count=60`，分页可正常翻到
50+10），本地库却只有 **20 个**，其余 38 个从未出现。

### 3.2 定位过程（真实账号验证）

1. 直接调用 `/v8/get_all_list`，逐页打印：`type=2` 第 1 页 50 条、第 2 页 10 条，
   `data.list_count=60`，说明**请求参数、签名与翻页本身没问题**；
2. 请求 `pagesize=100` 一次返回 60 条，进一步确认接口支持大页；
3. 对比数据库：`remote_playlists` 中 `is_deleted=0` 恰好 20 条，且正好是云端顺序的前 20 个；
4. 回到代码发现 `fetch_cloud_snapshot()` 里 `normal_seen >= MAX_PLAYLISTS` 时直接 `continue`，
   而 `MAX_PLAYLISTS = 20` —— 第 21 个及之后的歌单被**静默丢弃**；
5. 由于快照里没有这些歌单，`mark_playlists_deleted` 还会把历史上同步过、但本次"没见到"的歌单
   标记为失效，表现为歌单"消失"。

### 3.3 遗漏清单（38 个，云端顺序第 21–58 位）

战歌、早安，愿所有美好如期而至、德古拉、纯音乐、统治全球商场的欧美单曲、你猜、纯、仙剑、
我的歌单1、恬静轻音：静享一段独处的时光、入耳倾心，触动心扉的日系女声、我的2019年度歌单、
心rosy喜欢的音乐、茶馆轻音乐｜为品茗添一抹悠然、跑步唤醒曲：律动十足的燃脂兴奋剂、
跑步必听｜超燃英文歌，助你轻松奔跑、那些在记忆深处的90后经典老歌、
治愈轻音 : 紫色的温柔萦绕在人间、任、『打游戏必听』节奏控的极致享受、韩剧、我的2021年度歌单、
罗翔人生哲理语录、【怀旧情怀】穿梭于80与90的记忆长廊、学习日常｜自律是人生开挂的开始、
轻快纯音：夏天的正确打开方式、我的2022年度歌单、English、周杰伦、Japan、叶惠美、入眠、
少年，该静下心了、电影解说常用音乐、我的2023年度歌单、silent hill、我的2025年度歌单、
@故里晚风的202602月度歌单。

（「默认收藏」「我喜欢」属于收藏桶，按设计进收藏页，不计入歌单列表。）

### 3.4 根本原因

| # | 根因 | 影响 |
| --- | --- | --- |
| 1 | `MAX_PLAYLISTS = 20` 硬上限，超出直接 `continue` | 第 21 个之后的歌单永远不落库（主因） |
| 2 | 快照缺失 + `mark_playlists_deleted` | 曾同步过的歌单会被标记失效，看起来"消失" |
| 3 | 翻页终止条件只看"本页条数 < pagesize" | 服务端压低单页（如 30 < 100）时会提前收工，只拿到第一页 |
| 4 | 单个歌单歌曲读取失败时 `continue` 丢弃整条 | 一次网络抖动就让该歌单从列表消失并被判定删除 |
| 5 | 云端 `songcount` 被当作准数 | 实测存在 70↔207、3228↔600 的偏差，展示数量误导用户 |

### 3.5 修复后的处理逻辑

1. **以云端总数为准翻页**：读取 `data.list_count`，凑够才停；每页 100 条（实测上限），
   最多 50 页作为防御；未知总数（v7 回退）时只在"空页 / 无新增"时停止，避免单页被压缩导致早停；
2. **每页按 `(list_id, gid)` 去重累加**：服务端若忽略 `page` 一直返回同一页，
   新增数为 0 立即停止，不会死循环；
3. **取消业务性数量上限**：`MAX_PLAYLISTS` 提升到 1000，仅作防御并在触顶时打日志；
4. **失败歌单保留元数据**：歌曲拉取失败时写入歌单但跳过曲目关联（`tracks: None`），
   既不会被误判为"云端已删除"，也不会用空列表覆盖本地已有歌曲；
5. **完整性校验**：拉取结束后对比 `list_count` 与实际数量，不足时输出告警日志；
6. **曲目数用实际值**：歌单 `track_count` 以实际取到的曲目数为准，避免"显示 3228 点开只有 600"；
7. **同步进度**：新增 `sync-progress` 事件，界面显示"同步中 12/60：歌单名"，
   60 个歌单全量同步约 20–40 秒，不再只有一句"正在同步…"。

### 3.6 验证方式

- 单元测试：`page_done` 覆盖"凑够总数 / 单页被压缩 / 服务端忽略 page / 未知总数"四种路径；
  另有上限回归测试（`MAX_PLAYLISTS >= 100`）；
- 真实账号诊断（默认忽略）：
  `cargo test --lib diag_kugou_lists -- --ignored --nocapture`
  会断言 `歌单列表数量 == list_count`，并打印每个歌单的声明/实际曲目数；
- 端到端落库验证（同一诊断内）：把真实数据库复制到临时目录跑一次完整同步，
  断言 `remote_playlists` 有效行数 == 快照歌单数。实测结果：**60 个云端歌单 → 58 个普通歌单
  + 2 个收藏桶 → 落库 58 个**，收藏 1102 首。

### 3.7 仍然存在的平台限制

- 「收藏的他人歌单」酷狗只暴露前 600 首（两个端点都在第 601 首处返回空，`sort` 覆盖 0–599），
  属于服务端限制，无法通过参数绕过；「我喜欢」不受影响（1102/1103，差 1 首为同曲去重）；
- 云端 `songcount` 会过期，界面已改为展示实际同步到的曲目数。

---

## 3. 0.1.0：从零到可用播放器

### 3.1 音乐库

- 目录添加/移除、后台增量扫描（文件 mtime + 大小）、Lofty 元数据解析、SQLite 持久化；
- 分页查询、关键词搜索、批量选择与批量入队；
- 最近播放（真正播放满 5 秒才记录）、最近添加。

### 3.2 音频引擎

- Symphonia 流式解码 + CPAL 输出 + 无锁有界 PCM 环形缓冲（约 1 秒）；
- 常驻解码控制线程；命令带 ack，保证返回状态与操作一致；
- 播放/暂停/切歌/拖动/音量/静音/四种播放模式；
- 打不开的歌曲自动跳过（最多连续 8 首），错误推送前端提示；
- 队列、音量、播放模式持久化，重启恢复但不自动播放；
- seek 用 offset + 消费样本数计算权威进度，避免进度回滚。

### 3.3 歌词与封面

- 本地 `.lrc` 解析与逐行高亮；云端歌词按需搜索并缓存；
- 内嵌封面提取、缩放、磁盘缓存（数量/容量上限）；
- 云端封面批量补齐与预下载，列表优先读本地缓存。

### 3.4 酷狗（社区接口，非官方授权）

- 二维码 / 短信验证码 / 密码登录，本地会话持久化；
- 「我喜欢」与云歌单同步：保留云端顺序（`sort`）、按 gid 补齐分页、去重；
- 云端歌曲解析直链、下载缓存后播放，支持整张歌单连续播放；
- 在线搜索、云端歌词/封面按需获取。

实现过程中修复的代表性问题：

- `album_audio_id` 必须传字符串，否则 `param error, unmarshal failed`；
- 签名 key 与参数 hash 大小写不一致导致 `31833 illegal key`；
- 云端历史记录 `RemoteTrack.id` 恒为 0 造成前端 key 重复崩溃；
- 分页接口返回的是"轮转顺序"，需按 `sort` 重排；
- 收藏只拉到 500 多首（分页上限写死）；
- 同歌不同 hash 造成重复条目，前后端双层去重；
- `assetProtocol` 未开启导致封面 `convertFileSrc` 全部失效。

### 3.5 界面

- Modern Minimal（Apple Music 风格）：深/浅双主题、云母背景、三栏布局；
- 统一设计 Token（圆角、动效、间距、语义色），原子类组件；
- 歌曲列表 62px 行高、悬停操作、当前行均衡器标记、右键菜单、>80 行虚拟滚动；
- 播放栏三段式布局、可拖动进度条（悬停气泡 / 方向键 / aria-slider）、音量本地优先；
- 播放详情页：大封面 + 歌词高亮与自动滚动；
- 托盘悬浮迷你播放器（378×120、`WS_EX_NOACTIVATE`、不抢焦点）；
- 存储目录可迁移（一致性拷贝 + 缓存搬迁 + 可写探针）。

---

## 4. 目录与模块速查

> 更详尽的代码规模基线、包体体积、热点文件清单与工程红线另见仓库根目录 [`reviewer.md`](../reviewer.md)。

```
src-tauri/src/
├── audio/            解码、队列、环形缓冲、重采样、EQ、ReplayGain、FFT 频谱、代际取消与引擎
├── cache/            封面缓存
├── commands/         Tauri 命令（player/media/lyrics/system/auth/library/manage/sync/storage/visual/updater/provider，共 170 端点）
├── database/         SQLite 连接、Schema v10 迁移（20 张表）、9 个仓储（含 lyric_binding_repo / lyric_offset_repo）
├── domain/           领域模型（Song / RemoteTrack 等）
├── library/          扫描、监听与媒体元数据解析
├── lyrics/           统一模型、插件化解析注册表、LRC/ELRC/TTML/YRC/KRC 解析、双语对齐、同步引擎、Lofty 只读标签、平台优先缓存编排
├── providers/
│   ├── kugou/        酷狗原生协议、扫码登录、云端拉取、KRC 逐字歌词与音频缓存
│   └── netease/      网易云原生 eapi 协议、扫码登录、云端拉取、/api/song/lyric/v1 YRC 组合包与音频缓存
├── services/         播放控制器、队列健康与持久化、同步服务、跨平台云随机（cloud_shuffle）
├── storage/          数据目录解析与迁移
├── system/           托盘、任务栏、SMTC、状态同步、快捷键、迷你窗口、桌面悬浮歌词窗口（desktop_lyrics）、窗口圆角/子类化、生命周期、在线更新
└── visual/           专辑色板提取与自定义背景预模糊
```

前端：

```
src/
├── components/
│   ├── lyrics/       WordLyricLine（逐字双语渲染）/ LyricManageModal（导入/搜索/译文编辑/只读标签）
│   ├── settings/     CustomBackgroundCard / LyricsSettingsCard
│   ├── layout/       主窗口框架、侧栏、自绘标题栏
│   ├── music/        SongList / 封面组件 / 歌单弹窗
│   ├── visualizer/   实时 FFT 频谱画布
│   └── ...           PlayerBar / LyricsPanel / DesktopLyrics / MiniPlayer / SideQueue / CloudShuffleModal / UpdateModal
├── pages/            Home / LocalMusic / RecentPage / Favorites / Playlists / KugouPage / NeteasePage / SettingsPage / SearchPage
├── services/         player / media / lyrics / lyricSync / export / provider / manage / system / updater / background / auth / library / storage / visual
├── stores/           player / lyrics / theme / visual / background / updater / notice（Svelte 5 runes）
└── types/            领域类型（含统一歌词文档、同步快照与悬浮窗配置）
```

---

## 5. 已知限制与后续计划

**限制**

- 酷狗为社区（逆向）接口，非官方授权，可能随时变更或失效；
- 「收藏的他人歌单」服务端最多返回前 600 首（平台限制）；
- 未做代码签名，首次安装可能触发 SmartScreen 提示（属性 → 解除锁定，或"更多信息 → 仍要运行"）；
- 任务栏"打开播放队列"通过事件驱动主窗口；若主窗口被完全销毁需重启应用；
- 不支持 macOS/Linux 的系统媒体控制（Windows 专属代码已隔离，但未实现其他平台版本）；
- 原生系统集成的交互效果需在真机验证（见 2.9）。

**后续**

- 播放队列独立页面与更细的排序交互；
- 本地音乐按专辑/艺术家维度浏览（需要后端聚合查询）；
- 音质标签（HR/SQ/320）：需要给 `remote_tracks` 加列并打通 provider 映射；
- 开机自启与"退出时停止播放"开关；
- 代码签名与自动更新。

---

## 6. 批次 1：可用性补强（基线 0.6.3 之后，未发布版本号）

按「同类播放器功能基线 → 本项目缺口 → 快赢优先」筛选出的第一批，五项都已落地并实测。

| 需求 | 实现 | 主要落点 |
| --- | --- | --- |
| 单实例 | 接入 `tauri-plugin-single-instance`（首个注册的插件）。第二实例把启动广播交给已运行进程后静默退出；回调统一走 `lifecycle::show_main_window`，挂起态同样"先唤醒、后显示" | `lib.rs` |
| 睡眠定时器 | 新模块只维护「截止时间 + 设置代号」：重新设置时代号 +1，旧线程下一轮自行退出，不会出现旧定时器把播放停掉；到点调用 `player_controller::pause` 并发 `sleep-timer` 事件；设置页显示剩余时间 | `system/sleep_timer.rs`、`SettingsPage.svelte` |
| 歌词时间轴微调 | 新增 `lyric_offsets` 表（schema v4 → v5）与仓储；详情页歌词顶部 `−0.5s / +0.5s / 归零`，按歌曲持久化，与 LRC 自带 `[offset:]` 叠加（不再重复造一套时间轴语义） | `migrations.rs`、`lyric_offset_repo.rs`、`LyricsPanel.svelte` |
| 迷你面板补全 | 面板加一行「播放模式 + 音量」（378×120 → 420×148），双击空白处打开主窗口并先收起面板 | `MiniPlayer.svelte`、`system/mini.rs`、`commands/system.rs` |
| 登录会话加密 | `system/secure.rs` 封装 Windows DPAPI（`CryptProtectData` / `CryptUnprotectData`，不自己管主密钥）；会话改写 `kugou_session.bin`，旧 `kugou_session.json` 首次读取时自动迁移并删除明文；DPAPI 不可用时回退明文并告警，不让用户丢登录态 | `system/secure.rs`、`kugou/community_auth.rs` |

**实测记录**（真实应用 + CDP 驱动 UI，非单元测试推断）

| 项目 | 结果 |
| --- | --- |
| 单实例 | 第二实例无输出立即退出；主窗口从隐藏变为可见；进程数保持 1 |
| 睡眠定时器 | `set_sleep_timer(1)` 返回 60 → 轮询 42/23/4/0 → `playing=false`，日志 `[sleep] 定时到点，已暂停播放` |
| 歌词偏移 | 界面标签「同步」→ 点击 +0.5s 变「延后 0.5s」；库值 500；`999999` 被限幅为 30000；归零后删行 |
| 迷你面板 | 窗口 148px 高、内容 146px 不溢出；音量提交到 60；模式 listLoop → singleLoop；双击后主窗口可见、面板隐藏（窗口未销毁） |
| DPAPI | 往返单测 + 旧明文迁移单测通过（`cargo test` 232 项） |

**踩到的一个环境细节**：单实例插件会创建一个隐藏消息窗（类名 `com.rustmusic.app-sic`，标题 `com.rustmusic.app-siw`），Windows 会把它当成该进程的"主窗口"。用 `Get-Process | CloseMainWindow()` 做自动化时会打到这个窗口上，而不是主窗口——测隐藏请走应用自己的 `minimize_to_tray` 命令。

---

## 7. 批次 2：音频与曲库能力（基线 0.6.3 之后，未发布版本号）

按「均衡器 → 专辑/艺术家 → 目录监听 → 每曲记忆位置」的顺序落地，四项都在真实应用里验证过。

| 需求 | 实现 | 主要落点 |
| --- | --- | --- |
| 10 段均衡器 | 新模块 `audio/eq.rs`：RBJ 峰值滤波器级联，频率 31Hz–16kHz、Q=1.41、±12dB；系数由命令线程算好后用**序号 seqlock + 原子 f32** 发布，音频回调只读原子量、零分配零加锁；按最大提升量自动预衰减避免削波；bypass 时直接跳过并把滤波器状态清零一次 | `audio/eq.rs`、`audio/engine.rs`、`SettingsPage.svelte` |
| 专辑 / 艺术家视图 | `song_repo` 新增聚合查询（同名专辑按艺术家分开、只统计本地歌曲、封面取该专辑第一首有封面的歌）；前端在「本地音乐」里加 歌曲/专辑/艺术家 三视图，点专辑或艺术家进入过滤后的歌曲列表 | `song_repo.rs`、`commands/library.rs`、`LocalMusic.svelte` |
| 目录监听 | 新模块 `library/watcher.rs`：`notify` 递归监听已添加的音乐目录，事件 3 秒去抖后调用现有 `Scanner` 做增量扫描；扫描器新增 `is_busy` + CAS 保护，杜绝手动扫描与自动扫描并发（并发会把对方刚写入的行判成"已删除"）；设置项可关闭，运行中切换 10 秒内生效 | `library/watcher.rs`、`library/scanner.rs` |
| 每曲记忆位置 | 新表 `track_positions`（schema v5 → v6）；播放中每 5 秒落一次、切歌与退出各补一次；点播某一首时若上次听过 30 秒以上就跳回，离结尾不到 15 秒按从头播并清记录。自动连播与「下一首」不恢复 | `track_position_repo.rs`、`lib.rs`、`commands/player.rs` |

### 实测记录

| 项目 | 结果 |
| --- | --- |
| 均衡器 | 9 项单测全过（1kHz ±6dB 频响实测 1.995/0.501 倍、远离中心频率≈1.0、bypass 逐样本不变、预衰减、seqlock 往返）；点「摇滚」预设后 `get_eq_settings` 返回 `enabled=true, gains=[4,3,1,-1,-1,1,3,4,4,4]`，开启期间播放进度继续推进（40980 → 43490ms） |
| 专辑聚合 | 生成 3 个带 ID3v2.4 标签的 MP3 → `list_albums` 得到 2 张（专辑A 2 首 / 专辑B 1 首），`list_artists` 得到 2 位；界面网格渲染 2 张卡片（「歌手甲 · 2 首」），点开专辑A 列表标题变为「专辑A」、2 行、出现「返回全部歌曲」 |
| 目录监听 | 启动时 0 个目录 → 添加目录后 10 秒内「监听目录已更新为 1 个」；写入新 MP3 后 1.0 秒自动扫描（扫描 4 新增 1）；删除 3 个文件后自动扫描「删除 3」 |
| 续播 | 同一首 299 秒的长音频：播到 156490ms 暂停 → 重新点播 → 154500ms 起播 |

**踩到的坑**：RIFF INFO（WAV 的 INAM/IART/IPRD）lofty 读不出来，歌名只能靠文件名回退、专辑/艺术家为空；换 ID3v2.4 的 MP3 后聚合立即可用。测试造数据时要注意这一点。

**没做的**：均衡器目前只有 10 段图形均衡 + 8 个预设，没有参数式（自选频率/Q）；目录监听对"移动整个目录"这类事件只做整体重扫，没有增量 diff。

---

## 8. 从音乐库移除歌曲（基线 0.6.3 之后，未发布版本号）

| 能力 | 实现 | 落点 |
| --- | --- | --- |
| 移除歌曲 | 单人右键菜单与批量选择都能「从音乐库移除」，弹窗里二选一：**仅移除记录**（文件保留）/ **同时删除文件** | `SongList.svelte`、`LocalMusic.svelte` |
| 删除安全 | 删物理文件前用规范化路径做**目录边界**校验（`/music` 不会误伤 `/music2`），只删已登记音乐目录内的文件；路径不在目录内的一律跳过并在结果里返回原因 | `library/mod.rs`、`commands/library.rs` |
| 关联清理 | 一个事务里删 songs 行（外键级联清歌单/收藏/播放历史）+ 手写清理 `track_positions`、`lyric_offsets` | `song_repo::delete_songs_and_orphans` |
| 防回填 | 新增 `hidden_paths` 表（schema v6 → v7）：只删记录时把路径记下来，扫描器跳过；删文件失败时同样记录 | `hidden_path_repo.rs`、`scanner.rs` |
| 队列同步 | 删掉的歌若在队列里就同步移除；正在播放的那首被删则先 Stop 再替换队列 | `commands/library.rs` |
| 恢复入口 | 设置 → 音乐库 → 「已隐藏的文件（共 N 个）」+「恢复并重新扫描」 | `SettingsPage.svelte` |

### 实测记录

| 场景 | 结果 |
| --- | --- |
| 仅移除记录 | `removed=1, filesDeleted=0`；库内该行消失，磁盘文件仍在；`hidden_paths` +1 |
| 防回填 | 重新扫描后 `scanned=2, added=0`，被移除的歌没有回来 |
| 同时删除文件 | 低完整性环境首次报 `os error 5`（沙箱令牌受限，非代码问题）；把文件调到同一完整性级别后 `filesDeleted=1`，文件确实消失 |
| 删除正在播放的歌 | 队列同步移除该 id，播放落到下一首（不会卡在已删除的曲目上） |
| 界面 | 弹窗文案与三个按钮正确；移除后列表 3 → 2 行，提示「已移除 1 首」，设置页显示「共 3 个」 |

**注意**：只移除记录时文件仍在磁盘上，若用户把文件改名或换目录，会被当作新文件重新导入——这是按路径隐藏的固有限制，已在设置页给出「恢复并重新扫描」的反向入口。
---

## 9. P0：队列自愈与点播定位（基线 0.6.3 之后，未发布版本号）

### 问题

1. **队列里会残留已经不存在的歌曲 id**（实测出现过 `[11,10,3,2,1]`，其中 3/2/1 早已从 songs 删除）。
   队列与 `songs` / `remote_tracks` 之间没有外键，删歌、换盘、旧版本残留都会留下失效条目，
   表现是「点了没反应」或「跳错歌」。
2. **点播找不到歌时静默从第 0 首开始**（`position(...).unwrap_or(0)`）：用户点 A，放的是 B。

### 修复

| 位置 | 改动 |
| --- | --- |
| `services/queue_health.rs`（新增） | `retain_existing`：本地歌曲必须在 `songs` 里，云端歌曲必须能按 `remote_id` 找到 `remote_tracks`；保持原顺序与重复项 |
| `AppState::prune_queue` | 启动恢复队列后、删除歌曲后各校验一次；当前播放曲被剔除时先 Stop 再替换队列，并持久化新队列 |
| `play_song` | 找不到目标 → `该歌曲已不在音乐库中，请刷新列表后重试`（不再静默播第一首） |
| `play_playlist` | 指定了起始歌曲却找不到 → `该歌曲已不在这个歌单里` |
| `play_index` | 越界 → `该曲目已不在播放队列中，请刷新队列`；目标已失效 → 先从队列剔除再报错 |
| `delete_songs` | 队列同步改走 `prune_queue`，顺带清掉历史遗留的失效条目 |
| `stores/notice.svelte.ts`（新增） | 统一提示条：PlayerBar / Home / RecentPage / SideQueue 里原本只进 console 的失败改为可见提示；与引擎的 `player-error` 共用同一个提示条 |

### 实测

| 场景 | 结果 |
| --- | --- |
| 点播不存在的歌 | 返回 `该歌曲已不在音乐库中，请刷新列表后重试`，没有播放任何内容 |
| 删掉队列中的一首 | 队列 `[10,11]` → 删 10 → `[11]`，播放切到 11 |
| 点播越界索引 | 返回 `该曲目已不在播放队列中，请刷新队列` |
| 提示条 | 触发后 DOM 出现 `.toast`，文本与错误一致 |
| 单元测试 | `queue_health` 2 项：失效条目剔除 + 顺序/重复项保持；全量 247 passed |

### 顺带记录

启动自愈那段在本次会话中没有触发（保存的队列本身是合法的）：它是一个防御层，
真正的失效来源是会话内删除，走的是同一条 `prune_queue`。
---

## 10. P1：输出设备、回调零分配、音量曲线（基线 0.6.3 之后，未发布版本号）

| 需求 | 实现 | 落点 |
| --- | --- | --- |
| 输出设备选择 | 枚举设备（cpal 0.18 的 `id()` 作为跨启动稳定主键，`description().name()` 只用于展示）；设置页下拉切换；选择落库，启动时按保存值建流 | `audio/engine.rs`、`commands/system.rs`、`SettingsPage.svelte` |
| 切换安全性 | **先丢旧流再建新流**（两个流同时消费同一环形缓冲会把音频撕碎）；新设备建不起来时回退系统默认；播放中切换 = 暂停 → 换流 → 重开当前曲 → 跳回原位置 | 同上 |
| 回调零分配 | i16/u16 输出分支原本每个音频块 `vec![0.0f32; len]` 分配一次，改为闭包外预分配缓冲、长度不变就不动 | `audio/engine.rs` |
| 音量曲线 | 线性 0-100 改为平方（音频锥形近似）：50 ≈ -12dB，低音量段每一格的变化更细；100 仍是原始增益 | `audio/engine.rs` |

### 实测

| 场景 | 结果 |
| --- | --- |
| 设备枚举 | 6 个设备，默认设备置顶并标记；每个都带 `wasapi:{0.0.0...}` 形式的稳定 id |
| 播放中切到另一设备 | `耳机 (Realtek)` → `CABLE In 16ch (VB-Audio)`，位置 91190ms → 92700ms（1.5 秒后），播放未中断 |
| 重启后保持 | 启动即使用保存的设备，`get_output_device` 回读一致，播放位置 95300 → 96780 正常推进 |
| 切回系统默认 | 返回 `耳机 (Realtek)`，保存值清空为空串 |
| 音量曲线 | 单测：0 → 0、100 → 1.0、50 → 0.25，且单调递增、超过 100 截断 |

### 说明

- 设备切换会改变输出采样率，重采样器必须按新目标重建，所以「暂停 → 重开当前曲 → 跳回原位置」是必须的；
  只换流不重开会变调。切换后还会重算一次均衡器系数（它按采样率算）。
- 前端下拉框以 `get_output_device`（引擎实际生效值）为准，而不是保存值：设备被拔掉时两者会不一致。
---

## 11. P1（续）：ReplayGain 与云端预取（基线 0.6.3 之后，未发布版本号）

| 需求 | 实现 | 落点 |
| --- | --- | --- |
| 响度归一化 | 新模块 `audio/replaygain.rs`：读 `REPLAYGAIN_TRACK/ALBUM_GAIN` 与峰值，按峰值回退避免削波（夹在 0.05–4.0）；开曲时在控制线程读标签，音频回调只做一次乘法；设置页 关闭/单曲/专辑，立即对当前曲生效并落库 | `audio/replaygain.rs`、`audio/engine.rs`、`SettingsPage.svelte` |
| 云端预取下一首 | 切歌时查队列里紧随其后的曲目，若是云端歌就后台解析+缓存（25 秒超时，失败只记日志）；切过去直接命中缓存 | `lib.rs` |

### 实测

| 场景 | 结果 |
| --- | --- |
| ReplayGain | 造了一个带 `REPLAYGAIN_TRACK_GAIN=-6.00 dB`、峰值 0.9 的 MP3；播放时日志 `[audio] ReplayGain(Track) 0.50 倍：…`，与 10^(-6/20) 一致 |
| 单测 | 7 项：0dB/-6dB/+6dB 峰值限制、越界夹取、标签解析（含 `dB` 后缀与坏值）、模式往返、缺失文件 |
| 预取 | 队列下一首是云端曲时日志 `[prefetch] 下一首已就绪（?.?s）：<remote_id>` |

## 12. 无缝播放：尝试后回退（重要记录）

**改动**：给 `open_current` 加 `flush` 参数，EOS 自动连播时不清环形缓冲，让上一首的尾巴播完再接下一首。

**结果（实测）**：1 秒 WAV 队列上出现「秒切自旋」——日志连续打印 `无缝切歌：保留缓冲 262080 样本`，
播放位置反复归零，队列在两首之间高频切换。

**原因**：环形缓冲被上一首占满时，新曲的 packet 在 `push_bounded` 的 200 次自旋窗口内写不进去，
按现有策略被丢弃；新曲随即解码到 EOS，又触发下一次开曲，形成忙循环。
也就是说：**真正的无缝不能只靠「不清缓冲」**，必须先改生产者的写入策略（不丢样本）或引入第二缓冲/交接机制。

**处置**：完整回退（恢复 `ring.clear()` 与原有调用），只保留 ReplayGain 与预取；
回退后复测：两首 WAV 循环播放正常、日志无刷屏、ReplayGain 仍生效（0.50 倍）。

**后续方案**：把「写满即丢」改成「写满就等」，再在 EOS 交接时保留尾巴；
或者给下一首单独一个预读缓冲，解码器交接时把两个缓冲按时间轴拼接。两者都需要动控制循环，单独一轮做。
---

## 13. 修复：单曲循环时播放栏时间越过总时长仍在上加（基线 0.6.3 之后）

### 现象与定位

用户报告：单曲循环时，主窗口播放栏「进度条前的时间」不会更新、只会一直累加。
复现过程中确认了两条事实：

1. **循环重置本身是正常的**：本地 299 秒曲（seek 到 297 秒）与云端 236 秒曲（seek 到 233 秒）
   在单曲循环下都会归零（引擎 296900 → 250ms，DOM `3:54` → `0:00`）；合成 1 秒 WAV 连续循环同样归零。
2. **进度条填充被钳制、时间文本没有**：`progressPct` 用了 `Math.min(100, …)`，
   而 `formatDuration(positionSec)` 直接输出原始位置。

结论：元数据时长比实际音频短（VBR MP3 无 Xing 头、带长尾静音、标签 duration 写错）时，
位置会越过总时长——**进度条卡在 100% 不动，时间文本继续上涨**，正是用户描述的观感。

### 修复

| 位置 | 改动 |
| --- | --- |
| `PlayerBar.svelte` | 新增 `displaySec`（位置钳到总时长），时间文本与 aria 用它；进度条填充逻辑不变 |
| `MiniPlayer.svelte` | 同样加 `displaySec` 钳制 |
| `LyricsPanel.svelte` | 同样加 `displaySec` 钳制 |
| `audio/engine.rs` | 曲末校正时长：从曲首完整播到结尾（`seek_offset == 0`）时，若实际解码长度与元数据差 > 1.5 秒，以实际为准并记日志 |

曲末校正特意只认「从曲首完整播放」的情况：拖过进度条时位置等于拖拽目标，
拿它当总长会把 400 秒的目标当成歌曲长度。

### 验证

- `corrected_duration_ms` 单测：±1.5 秒内不动、真实偏差才改、actual=0 不改；
- 越界 seek（400 秒）后播放器不会把目标位置当总长（日志无「时长以实际解码为准」）；
- 正常播放时时间文本与引擎位置一致（`2:50 / 4:59` 对应 170s/299s）；
- 全量 `cargo test` 257 passed、`svelte-check` 0 错。

**待用户确认**：如果他的文件属于「元数据偏短」，修复后时间会停在总时长处（不再上涨），
完整播完一次后总时长会被校正；若仍表现为「循环后时间不归零」，那是另一条路径，需要按播放日志继续查。
---

## 14. 视觉刷新：从「线框图」到「发丝线 + 层级」（基线 0.6.3 之后）

### 问题

全站每个容器都是 1px 实色描边、零阴影、12px 圆角：卡片、输入框、列表、按钮都用同一种描边，
视觉上没有远近主次，像一张线框图；浅色主题下尤其明显。

### 改动

| 层 | 改动 |
| --- | --- |
| Token | `--border` / `--border-soft` 改为半透明发丝线（浅色 11%/7%，深色 10%/6%）；新增 `--divider`（5%）专门做列表与分区线；新增 `--card-shadow` / `--card-shadow-hover` / `--edge-highlight`（顶部 1px 内高光） |
| 圆角 | `--r-md` 10→12、`--r-lg` 12→16、`--r-xl` 14→20：大面板更从容 |
| 卡片 | 去掉实线感：`border-soft` + 柔和双层投影 + 顶部内高光，padding 16→18 |
| 按钮 | 默认不再是「描边幽灵按钮」，改为柔填充（`panel-hover`），hover 提亮到 `selected`；primary 用 accent + 同色光晕 |
| 输入框 | 发丝线 + hover 加深 + 聚焦 3px accent 光圈（原有） |
| 列表 | 表头与行分隔统一用 `--divider`；行 hover 保持圆角块 |
| 空状态 | 去掉虚线框，改实色柔面板 |
| 布局 | 侧边栏 / 顶栏 / 播放栏的 1px 实线换成 `--divider`；播放栏加一道向上的极轻投影 |
| 首页 | hero 改「accent 光晕 + 冷色渐变」双层；快捷卡片加投影，hover 抬升而不改描边颜色 |
| 设置 | 选项按钮改为柔填充（选中用 45% accent 内描边），行分隔、快捷键、路径框、缓存表统一发丝线 |

### 顺带修掉的对比度问题

播放栏的氛围层是绝对定位的背景色块，但内容没有建立层叠上下文——**氛围层一直盖在文字上面**。
深色主题下观感尚可，浅色主题下深色氛围 + 深色文字直接糊成一片。
修复：内容统一 `position: relative; z-index: 1` 抬到氛围层之上；浅色主题把播放栏氛围降到 14%，
整页氛围压到 16%，保持白底通透。

### 验证

- 深色 / 浅色双主题截图对比（首页、本地音乐、设置页）；
- `svelte-check` 0 错 0 警；未新增依赖，**没有引入 `filter` / `backdrop-filter`**（继续守住 GPU 与内存预算）；
- 只改样式与一处层叠上下文，不动任何业务逻辑。

---

## 15. 自绘标题栏：去掉原生窗口装饰（基线 0.6.3 之后）

### 动机

原生 Windows 标题栏（系统白底、系统字体、和内容零关联）与第 14 节建立的「发丝线 + 层级」语言不搭；
把品牌区从侧边栏搬到顶部，还能把一整行纵向空间还给内容。

### 改动

| 位置 | 改动 |
| --- | --- |
| `src-tauri/tauri.conf.json` | 主窗口 `decorations: false` + `shadow: true`：去掉原生标题栏，保留系统投影与缩放边框 |
| `src/components/layout/TitleBar.svelte`（新） | 38px 高、`data-tauri-drag-region` 拖拽；左侧 accent 方块 logo + RustMusic；右侧 46px 宽三枚按钮（最小化 / 最大化↔还原 / 关闭），关闭 hover `#e5484d` |
| `src/app.css` | 新增 `--titlebar-h: 38px` |
| `src/App.svelte` | `.app-body` 之前渲染 `<TitleBar />` |
| `src/components/layout/Sidebar.svelte` | 删除侧边栏品牌块与其样式、折叠态引用、未使用的 `Music2` 导入；导航上边距改 12px |
| `src-tauri/capabilities/default.json` | 补 6 条窗口权限（下节） |

### 踩到的坑：权限没配，自绘标题栏等于把窗口焊死

组件写完、`svelte-check` 与构建都过、界面看着也对——但**三枚按钮全都没反应，窗口根本拖不动**。
问题不在组件，在 Tauri v2 的 ACL：`core:default` 里的 `core:window:default` 只开放只读接口
（`is_maximized`、`inner_size`、`theme` 等，外加一个 `internal-toggle-maximize`），
`minimize`、`toggle_maximize`、`close`、`start_dragging` 一律拒绝。

在页面里逐条打 IPC 才让问题现形：

| 命令 | 补权限前 |
| --- | --- |
| `is_maximized` | `ok` |
| `toggle_maximize` `maximize` `minimize` `close` `start_dragging` | `ERR: Command plugin:window / … not allowed by ACL` |

`data-tauri-drag-region` 走的正是 `start_dragging`，所以拖拽**从添加起就没生效过**；
原生标题栏一关，窗口既不能移动也不能最大化，而**界面上没有任何报错**（前端 `void` 吞掉了 Promise 拒绝）。
补的权限：`allow-start-dragging`、`allow-minimize`、`allow-toggle-maximize`、`allow-maximize`、
`allow-unmaximize`、`allow-close`；同时给三处窗口操作补了 `catch` 日志，同类问题下次会直接打在控制台。

### 验证

本机无法真实拖动鼠标，改用 Win32 状态 + CDP 合成点击逐项验证：

| 项 | 方法 | 结果 |
| --- | --- | --- |
| 原生标题栏已消失 | 对比 `GetWindowRect` 与 `GetClientRect` | 窗口 1129×916、客户区 1114×908：只差缩放边框的 15×8，没有 38px 的标题栏高度 |
| 边缘可缩放 | `SendMessage(WM_NCHITTEST)` 打四周与左上角 | `HTLEFT`、`HTRIGHT`、`HTTOP`、`HTBOTTOM`、`HTTOPLEFT`，中心 `HTCLIENT`；`WS_THICKFRAME` 仍在 |
| 最大化 / 还原 | 点第 2 枚按钮 | `IsZoomed` false→true→false，尺寸 1129×916 ↔ 2062×1126，图标 最大化↔向下还原 同步 |
| 双击标题栏 | 双击品牌区（不是按钮） | 同样往返，按钮变体随 `onResized` 同步 |
| 最小化 | 点第 1 枚按钮 | `IsIconic` true；`ShowWindow(SW_RESTORE)` 能回来 |
| 关闭到托盘 | 点第 3 枚按钮 | `IsWindowVisible` false、进程存活（`CloseRequested` → `prevent_close` + `hide`） |
| 拖拽 | 页面内直接 invoke `start_dragging`（带 2.5s 竞速保护） | `drag-ok`：不再被 ACL 拒绝，也没有卡住窗口 |
| 回归 | `cargo test` / `svelte-check` | 257 passed、0 错 0 警 |

### 已知限制

- **真实鼠标拖拽与系统阴影（`shadow: true`）未在本机验证**：CDP 合成鼠标事件不会进入系统移动循环，
  托盘图标也无法被 UIA 抓取；需要手动拖一次标题栏、看一次窗口边缘确认。
- 没有原生非客户区按钮，Windows 11「悬停最大化按钮弹出分屏布局」不会出现；
  拖到屏幕边缘的 Aero Snap 由系统移动循环负责，仍然有效。

---

## 16. 圆角窗口与版本号 0.6.4

### 需求

自绘标题栏之后窗口还是方角，跟内部「发丝线 + 大圆角」的语言脱节。

### 实现

| 平台 | 做法 | 效果 |
| --- | --- | --- |
| Windows 11 | `DwmSetWindowAttribute(DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND)` | 系统原生圆角，抗锯齿平滑，最大化/还原由 DWM 收放 |
| Windows 10 | `CreateRoundRectRgn` + `SetWindowRgn` | 没有 DWM 圆角属性（调用返回 `E_INVALIDARG`），用窗口区域裁掉四角；二值裁剪无抗锯齿，半径取 10 逻辑像素 |

- 新模块 `src-tauri/src/system/window_shape.rs`；`windows-sys` 增开 `Win32_Graphics_Dwm` / `Win32_Graphics_Gdi` 两个 feature，**没有新增 crate**。
- 首次调用探测一次能力，结果缓存在 `AtomicU8`：DWM 设成功就永久走系统路径，失败就永久走区域裁剪。
- 半径随 DPI 缩放（1.0 → 10、1.25 → 13、2.0 → 20），夹在 1–48 px；非有限缩放值退回默认半径。
  这里被单测抓到一次：直接 `as i32` 会把 NaN 变成 0 半径，`CreateRoundRectRgn` 于是画出直角，圆角静默消失。
- 最大化 / 全屏清掉区域恢复直角，否则会把屏幕边角裁圆；`Resized` / `ScaleFactorChanged` 里幂等重算，
  尺寸没变直接返回，拖拽缩放不会每帧重建区域。
- `SetWindowRgn` 成功后区域归系统所有不能再释放，失败时必须自己 `DeleteObject`，否则句柄泄漏。

### 验证（Windows 10 19045 / 125% DPI）

| 项 | 方法 | 结果 |
| --- | --- | --- |
| 四个角被裁 | `GetWindowRgn` + `PtInRegion` | `COMPLEXREGION`；(2,2)、(w-3,2)、(2,h-3)、(w-3,h-3) 全部 `inside=False`，上边缘中心与窗口中心 `inside=True` |
| 最大化恢复直角 | 点最大化后重测 | `zoomed=True` 时 `GetWindowRgn` 返回 `ERROR`（无区域），还原后重新变回圆角 |
| 缩放不受影响 | `WM_NCHITTEST` | 左右上下仍 `HTLEFT`/`HTRIGHT`/`HTTOP`/`HTBOTTOM`，最角点仍是 `HTTOPLEFT` |
| 单测 | `cargo test --lib` | 259 passed；新增 2 项（DPI 缩放、脏值夹取） |
| 观感 | 截屏放大 6 倍 | 四角圆弧有 1px 级阶梯（Win10 二值裁剪的必然结果），1:1 下呈现为圆角 |

### 版本号

0.6.3 → 0.6.4：`package.json`、`src-tauri/Cargo.toml`、`src-tauri/tauri.conf.json` 三处同步；
侧边栏版本号读的是 Tauri `getVersion()`，界面直接显示 `v0.6.4`，前端不用改。
README 的安装说明改成不绑版本号（`RustMusic_<版本>_x64-setup.exe`），避免以后每次升版本都要动文档。

### 已知限制

- Windows 10 的圆角是二值裁剪、**没有抗锯齿**；要平滑只能开透明窗口 + CSS 圆角（迷你面板就是这条路），
  但主窗口透明会影响整个渲染管线与系统阴影，收益不抵风险，所以没走。
- Windows 11 的 DWM 分支本机无法验证（这台机器是 19045），只确认了 `DwmSetWindowAttribute` 被拒绝后能正确降级。

---

## 17. 修复：窗口四周那圈浅色边框（深色主题下的「白圈」）

### 现象

深色主题下窗口四周出现一圈浅色边，加上圆角之后更像「应用外面套了个白框」。

### 定位：三次猜测都是错的

| 猜测 | 做法 | 结果 |
| --- | --- | --- |
| 窗口类背景刷是白色 | `SetClassLongPtr(GCLP_HBRBACKGROUND)` 改成主题色、强制重绘 | 无效：句柄读回仍是 0，边缘像素不变 |
| 残留 `WS_CAPTION` 样式位 | 清掉 `WS_BORDER`/`WS_DLGFRAME`（`STYLE` 0x14CF0000 → 0x140F0000） | 无效：客户区内缩还是 L9 T0 R9 B9 |
| DWM 扩展边框（`shadow: true`） | `DwmExtendFrameIntoClientArea(0,0,0,0)` | 无效：外围阴影没了，浅色边照旧 |

真相：`decorations: false` 只去掉标题栏，`WS_THICKFRAME` 留下的**非客户区边框**仍由系统绘制成浅灰色，宽 9px。
量出来的客户区比窗口小 18×9 像素，正好是这条边框；圆角区域把窗口四角裁圆后，这条边框就沿圆弧露了出来。
顺带排除的还有「描边是页面 CSS」和「滚动条」：`document.scrollWidth == clientWidth`，没有滚动条。

### 修复

子类化窗口过程（`SetWindowLongPtrW(GWLP_WNDPROC)`），在 `WM_NCCALCSIZE` 里把客户区直接定成整个窗口：

- 常规：客户区 = 窗口矩形；
- 最大化：客户区 = 显示器工作区（最大化时系统会把窗口向外撑出边框厚度，不校正内容会顶出屏幕）。

边框因此不再被绘制，`WS_THICKFRAME` 保留。代价是系统不再自己划分缩放热区，
所以在同一个窗口过程里补 `WM_NCHITTEST`：贴近四边 8 逻辑像素返回 `HTLEFT`/`HTTOP`/`HTTOPLEFT`…，
最大化时一律 `HTCLIENT`。其余消息原样转给原窗口过程（`CallWindowProcW`）。

### 验证（Windows 10 19045 / 125% DPI）

| 项 | 方法 | 结果 |
| --- | --- | --- |
| 客户区铺满 | `GetWindowRect` 对比 `GetClientRect` | 1411×1145 对 1411×1145，内缩 L0 T0 R0 B0（修复前 L9 T0 R9 B9） |
| 浅色边消失 | 截屏逐像素 | 深色主题下内容直达边界：(20,23,29) / (20,25,28) / (42,57,56) 一直到窗口边缘，边界之外才是桌面 (28,31,36) |
| 圆角仍在 | `GetWindowRgn` + `PtInRegion` | `COMPLEXREGION`；四角 inside=False、中心 inside=True |
| 边缘缩放 | `WM_NCHITTEST`（自绘命中） | `HTLEFT`/`HTRIGHT`/`HTTOP`/`HTBOTTOM`；最大化时全部 `HTCLIENT` |
| 最大化 | 点最大化按钮 | 客户区 2560×1390 @0,0 = 工作区；窗口 2578×1408 @-9,-9（多出的 9px 在屏幕外）；区域清空恢复直角 |
| 回归 | `cargo test --lib` | 259 passed |

### 已知限制

- 标题栏最上方 8 逻辑像素是缩放热区（Windows 标准行为），贴着窗口顶端点击关闭按钮最边缘的几个像素会变成拉伸窗口。
- 窗口过程被替换：`WM_NCCALCSIZE` / `WM_NCHITTEST` 由我们处理，其余消息转给原过程；
  如果以后换窗口实现（或 Tauri 改动窗口过程），这里需要跟着复核。

---

## 18. 修复：云端曲「本地文件损坏或格式不支持」并被永久跳过

### 现象

队列里某一首云端曲（如「为你写的歌」）每次切到都报
「无法播放（本地文件损坏或格式不支持），已自动跳过」，其它歌正常。
用户是在最小化到托盘时注意到的。

### 复现（决定性）

1. 往缓存目录写 8 KB 的 `A` 冒充该曲缓存：`remote_audio/dc8087e99400f25bf1da9d541018cd19.mp3`；
2. 播放该曲，日志：

```
[audio] 打开解码器失败 ...\dc8087e99400f25bf1da9d541018cd19.mp3:
        探测音频格式失败: unsupported feature: core (probe): no suitable format reader found
[audio] 「为你写的歌」无法播放（本地文件损坏或格式不支持），已自动跳过
```

3. 再看缓存文件：**仍然存在**。

### 根因

- 缓存命中判断只有浅校验：体积 ≥ 1 KB、开头不是 `<` / `{`（`audio_file_is_valid`）。
- 能通过浅校验但解不出声的文件（半截下载、以空白开头的错误页、当前解码器不支持的编码）
  会被当成有效缓存**永久保留**；
- 于是这首歌每次开曲都解码失败、每次都被跳过，也不会触发重新下载——
  用户体感就是「只有这首歌坏，而且永远坏」。

### 修复

| 位置 | 改动 |
| --- | --- |
| `providers/kugou/playback.rs` | 新增 `cached_audio_is_decodable`：用真正的解码器（`StreamDecoder::open`）探一次；缓存命中先探测，失败就删掉重新下载 |
| 同上 | 下载完成后同样探测：服务端偶尔用 200 返回不可解码的内容，直接丢弃并报错，不再把坏文件留成缓存 |
| `audio/engine.rs` | 云端曲的措辞改成「云端缓存异常，下次播放会自动重新缓存」，不再说「本地文件损坏」 |

### 验证

| 项 | 结果 |
| --- | --- |
| 修复前（对照） | 同一步骤：报「本地文件损坏…」，坏缓存文件仍在，这首歌永久不可播 |
| 修复后 | 日志 `[cache] 缓存文件无法解码，删除后重新下载：…`；文件被替换为 3,157,459 字节的真实音频；`get_player_state` → `playing=true, position=11170ms, 为你写的歌` |
| 单测 | `probe_rejects_garbage_and_accepts_wav`：8 KB 垃圾文件探测失败、最小可解码 WAV 探测通过、缺失文件失败 |
| 回归 | `cargo test` 260 + 2 + 4 passed；`clippy` 相关模块无新增告警 |

### 为什么看起来跟「最小化到托盘」有关

隐藏时状态事件不发往隐藏的 WebView（避免 IPC 堆积），提示会攒着，恢复窗口时才看到；
故障本身与最小化无关——同一首歌在可见状态下也会失败，只是提示当场就弹出来了。



