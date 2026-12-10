# 参考实现移植评估

> 评估对象：[LingyunStudio/RustMusic](https://github.com/LingyunStudio/RustMusic) v0.9.1（Apache-2.0）
> 评估日期：2026-12-10 ｜ 本项目基线：v0.6.3（`5b8dcb1`）

## 一、结论

- **后端（Rust）参考价值高**：约 5000 行可直接借鉴的实现，覆盖我们缺失的绝大部分能力。
- **前端（React）只能当设计参考**：我们是 Svelte 5，组件无法复用。
- **音频输出层改造量最大**：参考实现基于 `rodio` 的 `Source` 抽象，我们直接握 CPAL，`eq.rs` / `wasapi_out.rs` 需要重写胶水层。
- **合规已就位**：本仓库已加入 `LICENSE`（Apache-2.0）与 `NOTICE`；后续每个派生文件必须加来源头注并登记。

## 二、技术栈差异（决定"能不能直接用"）

| 维度 | 参考实现 | 本项目 | 影响 |
|---|---|---|---|
| 音频输出 | `rodio 0.22`（含 `wasapi_out.rs` 独占分支） | `cpal` 直连 + 自研多相 FIR 重采样 | EQ / 独占需重写胶水，不能贴代码 |
| 前端框架 | React + TS（1.26 MB） | Svelte 5（runes） | UI 全部不可复用 |
| 数据库 | `rusqlite 0.32`，自有 schema | `rusqlite 0.43`，仓储层分离 | `db.rs`(64 KB) 不可移植 |
| WebView2 | `webview2-com 0.38` | `webview2-com 0.39` | 挂起代码几乎可直接用 |
| 依赖差异 | `flate2 / regex / keyring / wasapi / souvlaki / ed25519-dalek / qrcode / parking_lot / rayon` | 以上均无；已有 `reqwest / image / lofty / rustfft / tokio` | 每阶段需按需新增 |

## 三、模块评估（实测：行数 / 公开接口数 / 关键依赖）

| 模块 | LOC | 关键依赖 | 分级 | 说明 |
|---|---|---|---|---|
| `qrc.rs` | 591 | `flate2` + `regex` | **A** | QRC 解密与解析，纯算法，换我们的类型即可 |
| `lyrics.rs` | 425 | 仅 `crate::models` | **A** | 多平台歌词合并、逐字时间轴；需替换我们的 `Lyrics` 类型 |
| `webview_suspend.rs` | 274 | `tauri` + Win32 | **A** | 与我们的生命周期状态机同类；**含关键时序设计**（见第五节） |
| `credentials.rs` | 129 | `parking_lot` + `crate::db` | **A** | keyring 封装，接口小 |
| `single_instance.rs` | 487 | Win32（5 处） | **A** | 单实例互斥；我们目前没有 |
| `quality_audit.rs` | 212 | 无外部依赖 | **A** | 音质核验（声称 vs 实际） |
| `eq.rs` | 400 | `rodio::Source`（13 处） | **B** | 10 段 RBJ 双二阶 + 预设；DSP 数学标准，需移植到我们的音频回调 |
| `fx.rs` | 438 | `rodio` + `tauri` | **B** | 音效链（含 WebView 联动），同上 |
| `streaming.rs` | 453 | 纯 std + 少量 rodio | **B** | 边下边播缓存；我们已有类似实现（`remote_audio`），可对比借鉴 |
| `updater.rs` | 886 | `tauri` + `ed25519-dalek` | **B** | Release 检查 + SHA-256 + 静默安装；需要签名密钥与 CI 配合 |
| `wasapi_out.rs` | 725 | `rodio::Source` + `wasapi` + `windows 0.51` | **C** | 独占模式核心；与 rodio 强耦合，只能读设计后自行实现 |
| `netease.rs` / `bilibili.rs` / `qq/` / `navidrome.rs` | 73 KB / 68.6 KB / — / 22 KB | 网络协议 | **C** | 纯协议代码，无术可借；移植量等于重写 |
| React UI（`components/`、`views/`、`skins.ts`、`theme.ts`） | ~1.2 MB | React | **不可用** | 仅作交互与视觉设计参考 |
| `db.rs` / `main.rs` | 64.2 / 23.4 KB | 自有 schema 与装配 | **不可用** | 与我们的仓储层/启动流程冲突 |

## 四、分阶段路线

| 阶段 | 内容 | 参考模块 | 新增依赖 | 量级 |
|---|---|---|---|---|
| **P0** ✅ | 挂起时序修正（resume-before-show）—**已完成**，见下方"实施记录" | `webview_suspend.rs` 思路 | 无 | < 1 天 |
| **P1** | 10 段均衡器 + 预设；keyring 存凭据 | `eq.rs`、`credentials.rs` | `keyring` | 1–2 周 |
| **P2** | 逐字歌词（QRC/KRC/YRC）+ 桌面歌词独立窗口 | `qrc.rs`、`lyrics.rs` | `flate2`、`regex` | 2–3 周 |
| **P3** | 音源：网易云 / QQ / B 站 / Navidrome / 直链 | 各 provider | 无（用 `reqwest`） | 3–5 周/个 |
| **P4** | WASAPI 独占；自动更新；皮肤系统 | `wasapi_out.rs`、`updater.rs` | `wasapi`、`ed25519-dalek` | 2–3 周 |

排序理由：P0 立即降低线上风险；P1 自包含、可独立验收；P2 是用户感知最强的缺失；P3 单个体量最大且依赖第三方接口稳定性；P4 风险最高（触碰音频输出与代码签名）。

## 五、立即可采用的两个具体发现

### 1. 挂起必须在 show 之前完成

参考实现的顺序是：**先 `Resume` + `SetIsVisible(true)`，再延迟显示窗口**。
我们当前是"窗口先可见 → 400ms 轮询发现 → 才 Resume"，中间有一段空窗，正是 `Resume()` 报错与界面看起来卡住的相邻成因。P0 就是把唤醒前移。

### 2. EQ 不必依赖 rodio

参考实现把滤波挂在 `rodio::Source` 上，但核心只有两件事：RBJ 双二阶系数设计 + 逐采样级联。这部分是公开标准数学，我们可以直接在 CPAL 回调里做（注意：不得在回调内分配内存或加锁，参数用原子量下发）。

### 实施记录（P0，2026-12-10）

已落地「先唤醒、后显示」：`tray::show_window` / `tray::toggle_window` 统一走
`lifecycle::show_main_window()`。过程中发现并规避了一个真实死锁：

> **不能在主线程上同步调用 `with_webview`。** 它把闭包投递给事件循环执行并等待结果，
> 调用方若本身就是事件循环线程就会自锁。实测表现为日志停在 `-> Resuming`、窗口再也不显示。
> 因此唤醒放在工作线程，完成后再 `run_on_main_thread` 显示窗口。

实测（真实关闭到托盘路径 + 播放中）：
- 挂起开启：隐藏 → `Inactive → Suspended` → 触发显示 → 日志 `显示前唤醒（当前 LowMemory）→ Resuming → Active` → 窗口 358ms 后可见，播放进度连续
- 挂起关闭：隐藏 → `Inactive`（无挂起）→ 显示走直接 show，状态由观察线程补齐

## 六、合规要求（Apache-2.0）

1. 保留 `LICENSE` 与 `NOTICE`；
2. 派生文件头部注明：来源仓库、文件路径、上游 commit、修改摘要；
3. 修改过的文件要明确"已修改"；
4. 不得使用上游作者名/商标暗示背书。

## 七、验收方式（每阶段一致）

- `cargo test` + `cargo clippy --all-targets` + `pnpm check` + `pnpm build` 全绿；
- 触碰音频链路的改动必须有专项回归测试（参考现有 `resampler`/`engine` 测试）；
- 不引入 FFmpeg，不破坏"纯 Rust 解码"这一前提；
- 每个新能力都要有"可关闭"的开关，避免把风险写死。

## 八、风险清单

| 风险 | 影响 | 缓解 |
|---|---|---|
| WASAPI 独占重写输出层 | 可能影响现有播放稳定性 | 独立后端 + 设置项默认关闭 + 失败自动回退 |
| 自动更新签名 | 私钥泄露 = 任意代码执行 | 私钥仅存 CI secret，公钥内置 |
| 第三方音源接口失效 | 功能随时不可用 | 每个 provider 独立降级，不影响本地播放 |
| 逐字歌词格式多样 | 单行畸形导致整首失败 | 逐行容错（现有 LRC 已如此处理） |
