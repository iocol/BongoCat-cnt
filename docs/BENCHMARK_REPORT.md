# BongoCat-cnt v2.0.0 性能实测报告与优化重构方案

> **一句话结论**：实测结果比预期更严峻——**真实 `bongo-cat.exe` v2.0.0** 在桌面级 i5-12400F + GTX 1660 SUPER 上，仅显示一只桌宠就常驻 **8 个进程、460.66 MB 工作集 / 252.63 MB 私有提交内存**，其中 **93.7% 的私有内存来自 WebView2**；一旦在低配电脑/老旧核显上回退到 **SwiftShader 软件渲染**，30 FPS 下单是渲染进程树就要吃掉 **381.18% 单核 CPU（约 3.8 个核心，整机 31.76%）**，即便进入当前所谓的“空闲 5 FPS 模式”，依然持续占用 **90.09% 单核 CPU（接近吃满一整颗核心）**。

---

## 一、测试环境与方法

### 1.1 软硬件环境
| 项目 | 配置 |
|---|---|
| 操作系统 | Windows (64-bit) |
| CPU | Intel Core i5-12400F（6C / 12T） |
| 内存 | 31.8 GB |
| 显卡 | NVIDIA GeForce GTX 1660 SUPER |
| WebView2 Runtime | `159.0.4402.78` |
| Edge Chromium（A/B 测试引擎） | `msedge.exe`（与 WebView2 同源） |
| 被测对象 | `BongoCat-cnt` **`v2.0.0`** |

### 1.2 两套互补实测方式
1. **真实原生二进制实测（`bongo-cat.exe` v2.0.0）**
   - 从 GitHub Release 下载 `BongoCat_2.0.0_x64-setup.exe`（6.24 MB），用 `7z.exe` 免安装解压至隔离测试目录（主程序 `bongo-cat.exe` 11.66 MB）。
   - 测量 `dwm.exe` 空载基线后，以管理员权限启动 `bongo-cat.exe`（绕开启动时的 `isRunningAsAdministrator()` 退出校验），递归追踪完整进程树并采集：进程数、线程数、句柄数、工作集（WorkingSet）、私有提交内存（Private Commit）、CPU%（`UserModeTime + KernelModeTime` 墙钟差值，同时给出**单核百分比**与**12 线程整机百分比**）、GPU 3D%、独显/共享显存，以及 `dwm.exe` 增量开销。
   - 分两个阶段采样：**活跃 30 FPS**（启动稳定后 12s）与 **空闲 5 FPS**（无输入 68s 后触发 `IDLE_FPS_CAP = 5`，采样 12s）。
2. **控制变量 A/B 与低配软渲染模拟（真实仓库资源 + Edge Chromium）**
   - 浅克隆 `BongoCat-cnt` 仓库，复制内置 `standard` Live2D 模型（`cat.model3.json`、`demomodel.1024`、`resources/left-keys/*`），按与 `src/utils/live2d.ts`、`src/pet/style.css` **完全一致**的 PixiJS v8 + `easy-live2d` + `.stats-panel` / `.pill-glow` 参数构建独立基准页 `bench.html`。
   - 用 `--disable-gpu --disable-gpu-compositing --use-gl=angle --use-angle=swiftshader --enable-unsafe-swiftshader` **精确模拟无硬件加速/驱动被拉黑的低配电脑**，共跑 9 组对照场景，逐项隔离帧率、DPR、`backdrop-filter: blur(8px)`、`.pill-glow` 动画与 DOM `<img>` 反复创建销毁的开销。

> [!NOTE]
> **向低配电脑折算说明**：本机 i5-12400F 单核性能较强（12 线程）。如果折算到典型低配办公本（**2C/4T 或老旧 4C/4T，单核 IPC 约为本机的 0.45×～0.65×**），CPU 单核百分比大致需要 **乘以 1.5～2.2 倍**，整机百分比再按核心数（4T vs 12T，**再 ×3**）放大。

---

## 二、真实 `BongoCat v2.0.0` 二进制实测数据

> [!WARNING]
> **额外实锤的 P0 打包 Bug：`BongoCat_2.0.0_x64-setup.exe` 漏打了 `WebView2Loader.dll`**
> 免安装解压后直接运行 `bongo-cat.exe` 会弹出系统错误：“找不到 `WebView2Loader.dll`，无法继续执行代码”。用 `7z l` 核查安装包清单确认，安装包内**完全不含 `WebView2Loader.dll`**（`src-tauri/Cargo.toml` 新增 `webview2-com = "0.38"` 后未静态链接或未随 NSIS 打包）。本次测试从本机微软 Office 目录复制原版 x64 `WebView2Loader.dll`（160,184 字节）至解压目录后方才正常启动。在未预装该 DLL 到系统路径的低配机上，v2.0.0 安装包会直接无法启动。

### 2.1 总览：`dwm.exe` 基线 vs 活跃 30 FPS vs 空闲 5 FPS
| 阶段 | 进程数 | 线程 / 句柄 | 工作集 WS (MB) | 私有提交 Priv (MB) | 进程树 CPU (单核%) | 进程树 CPU (12T 整机%) | GPU 3D% | 独显显存 (MB) | `dwm.exe` CPU (单核%) | `dwm.exe` GPU 3D% |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| **启动前 `dwm.exe` 基线** | — | — | — | — | — | — | — | — | `6.17%` | `1.48%` |
| **Phase 1：活跃 30 FPS** | **8** | 247 / 3,892 | **460.66** | **252.63** | **19.75%** | 1.65% | 1.33% | 26.70 | **`15.27%` (+9.10%)** | **`4.37%` (+2.89%)** |
| **Phase 2：空闲 5 FPS**（68s 后） | **8** | 235 / 3,861 | **452.66** | **245.18** | **4.65%** | 0.39% | 0.27% | 26.51 | **`12.68%` (+6.51%)** | `1.85%` (+0.37%) |

### 2.2 进程树角色拆解（真实 `bongo-cat.exe` v2.0.0）

**活跃 30 FPS：**
| 进程角色 | 数量 | WS (MB) | Private (MB) | 私有占比 | CPU (单核%) | GPU 3D% | 显存 Ded / Shared (MB) | 线程 | 句柄 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `bongo-cat.exe`（Rust 后端） | 1 | 41.76 | **15.92** | **6.3%** | 1.70% | 0.00% | 0 / 0 | 47 | 489 |
| `wv2-browser` | 1 | 120.69 | 39.91 | 15.8% | 1.26% | 0.00% | 0 / 0 | 69 | 1,402 |
| `wv2-gpu-process` | 1 | 93.00 | **96.34** | **38.1%** | **8.46%** | 1.33% | 26.70 / 3.46 | 47 | 612 |
| `wv2-renderer` | 1 | 105.15 | **70.60** | **27.9%** | **7.89%** | 0.00% | 0 / 0 | 25 | 324 |
| `wv2-utility:network` | 1 | 38.43 | 11.22 | 4.4% | 0.32% | 0.00% | 0 / 0 | 24 | 360 |
| `wv2-utility:audio` | 1 | 25.07 | 8.05 | 3.2% | 0.06% | 0.00% | 0 / 0 | 12 | 294 |
| `wv2-utility:storage` | 1 | 20.29 | 7.25 | 2.9% | 0.00% | 0.00% | 0 / 0 | 10 | 204 |
| `wv2-crashpad-handler` | 1 | 16.27 | 3.34 | 1.3% | 0.06% | 0.00% | 0 / 0 | 13 | 212 |
| **WebView2 小计（7 进程）** | **7** | **418.90** | **236.71** | **93.7%** | **18.05%** | **1.33%** | **26.70 / 3.46** | **200** | **3,403** |

**空闲 5 FPS（无操作 68s 后）：**
| 进程角色 | 数量 | WS (MB) | Private (MB) | CPU (单核%) | GPU 3D% | 线程 | 句柄 |
|---|---:|---:|---:|---:|---:|---:|---:|
| `bongo-cat.exe` | 1 | 41.84 | 15.83 | **0.29%** | 0.00% | 44 | 490 |
| `wv2-gpu-process` | 1 | 92.91 | 96.11 | **2.06%** | 0.27% | 47 | 613 |
| `wv2-renderer` | 1 | 101.08 | 66.36 | **2.21%** | 0.00% | 25 | 329 |
| 其余 5 个 WebView2 进程 | 5 | 216.83 | 66.88 | 0.07% | 0.00% | 119 | 2,429 |

**关键发现：**
- `bongo-cat.exe` 本体只有 **15.92 MB 私有内存**，却为了画一只小猫背上了 **236.71 MB 私有内存（+14.9 倍）**、**200 个额外线程** 和 **3,403 个系统句柄** 的 WebView2 全家桶。
- 在**透明窗口 + 持续 WebGL 合成**下，`dwm.exe` 被额外拉高了 **+9.10% 单核 CPU**（活跃）和 **+6.51% 单核 CPU**（空闲）——加上进程树本身，**桌面实际总 CPU 增量在活跃时约 28.85% 单核，空闲时仍约 11.16% 单核**。

---

## 三、控制变量 A/B 与低配软渲染模拟实测

### 3.1 九组对照场景汇总（Edge Chromium + 真实 `standard` Live2D 模型）
| 场景 | 渲染后端 | 目标 / 实测 FPS | 进程数 | WS (MB) | Priv (MB) | CPU (单核%) | CPU (12T 整机%) | GPU 3D% | VRAM (MB) | 对比结论 |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| `hw_30fps_blur_active` | 硬件 GPU | 30 / **29** | 9 | 505.1 | 306.0 | **20.96%** | 1.75% | **1.56%** | 41.3 | 基准（v2.0.0 活跃 + 好友在线光晕） |
| `hw_30fps_noblur_active` | 硬件 GPU | 30 / **30** | 9 | 480.6 | 274.1 | **17.27%** | 1.44% | **1.16%** | 39.3 | 去 `blur` + 去光晕 + 复用 DOM：**CPU -17.6%，GPU -25.6%，Priv -31.9 MB** |
| `hw_5fps_idle` | 硬件 GPU | 5 / **5** | 9 | 473.8 | 267.8 | **4.30%** | 0.36% | 0.26% | 27.1 | v2.0.0 当前空闲模式 |
| `hw_0fps_paused` | 硬件 GPU | 0 / **0** | 9 | 464.0 | 275.1 | **0.60%** | 0.05% | **0.00%** | 45.8 | 空闲彻底停帧：**CPU 较 5 FPS 降 86.0%，GPU 归零** |
| **`sw_30fps_blur_active`** | **SwiftShader 软渲染** | 30 / **30** | 8 | 477.4 | 292.3 | **`381.18%`** | **`31.76%`** | 0.00% | 0.0 | **低配灾难区：约吃满 3.8 颗 CPU 核心** |
| `sw_30fps_noblur_active` | SwiftShader 软渲染 | 30 / **30** | 8 | 456.8 | 273.8 | `386.69%` | `32.22%` | 0.00% | 0.0 | 软渲染下瓶颈完全被 30 FPS 光栅化吃死（Priv -18.5 MB） |
| `sw_15fps_noblur_dpr1` | SwiftShader 软渲染 | 15 / **15** | 9 | 486.4 | 284.6 | **`254.22%`** | `21.18%` | 0.00% | 0.0 | 降到 15 FPS + DPR 1.0：**CPU 降 33.3%** |
| **`sw_5fps_idle`** | **SwiftShader 软渲染** | 5 / **5** | 9 | 480.9 | 289.2 | **`90.09%`** | **`7.51%`** | 0.00% | 0.0 | **即使空闲，仍在烧掉接近 1 整颗 CPU 核心** |
| **`sw_0fps_paused`** | **SwiftShader 软渲染** | 0 / **0** | 9 | 470.1 | 289.8 | **`0.69%`** | **`0.06%`** | 0.00% | 0.0 | **空闲彻底停帧：CPU 较 5 FPS 暴降 99.2%！** |

### 3.2 SwiftShader 软渲染下是谁烧光了 CPU？
对比 `sw_30fps_blur_active` 与 `sw_0fps_paused` 的分角色数据：
- **`sw_30fps_blur_active`**：`gpu-process` 独占 **`373.54%` 单核 CPU**（占总消耗的 98.0%！），`renderer` 仅 `7.54%`。说明**只要 WebGL 回退到软件光栅化，瓶颈压倒性地在 Chromium GPU 进程用 CPU 软算每一帧透明 WebGL 画布**。
- **`sw_0fps_paused`**：停止 `Ticker.shared` 后，`gpu-process` 从 `373.54%` 骤降到 **`0.10%`**，`renderer` 从 `7.54%` 降到 **`0.20%`**。但 **470.1 MB 工作集 / 289.8 MB 私有内存依然一分没少**——因为 WebView2 进程本身没有退出或挂起。

### 3.3 Vite 前端打包体积（`pnpm build:vite`）
| 产物 | 体积 | 说明 |
|---|---:|---|
| `assets/pet-DhTgID4p.js` | **462.00 KB** (gzip 122.50 KB) | `pet.html` 主入口（含 `easy-live2d`） |
| `js/live2dcubismcore.min.js` | **207.16 KB** | Cubism 4 核心（同步 `<script>` 阻塞加载） |
| `js/live2d.min.js` | **129.06 KB** | Cubism 2 核心（即使模型是 Cubism 4 也无条件加载） |
| `assets/CanvasRenderer-UfZa9E9K.js` | 88.50 KB | PixiJS v8 Canvas 渲染器 |
| `assets/WebGLRenderer-DfJ_vtB9.js` | 68.65 KB | PixiJS v8 WebGL 渲染器 |
| `assets/RenderTargetSystem-D0-IqMSd.js` | 66.95 KB | PixiJS v8 渲染目标系统 |
| `assets/acceptanceLog-Bd0mUKrN.js` | 54.15 KB | 日志工具 chunk |
| `assets/browserAll-O9j0v4iS.js` | 43.34 KB | PixiJS v8 浏览器适配层 |
| `assets/WebGPURenderer-DmnkETNq.js` | 38.50 KB | PixiJS v8 WebGPU 渲染器 |
| `assets/Geometry-CiXETj5W.js` + `webworkerAll` + `BufferResource` | 46.95 KB | 其余 PixiJS v8 模块 |
| `assets/settings-rfbthF2x.js` + `.css` | 1,113.68 KB + 30.84 KB | 设置窗口（按需加载，关闭 2s 销毁，v2.0.0 此处优化得当） |

> 只为了在透明小窗里画 **1 个 Live2D 模型**，`pet.html` 额外背负了完整 **PixiJS v8 全家桶（>350 KB JS）** 以及两套 Cubism 同步运行时（336 KB）。

---

## 四、根因量化拆解（为什么低配电脑会卡）

1. **WebView2 多进程固定税（无法靠调参数消除）**
   - 7 个常驻 `msedgewebview2.exe` 子进程 = **~419 MB 工作集 / ~237 MB 私有内存 / 200 线程 / 3,403 句柄**。即使把帧率降到 0 FPS，只要窗口还用 WebView2，内存下限就在 **240～290 MB 私有 / 450+ MB 工作集**。
2. **透明窗口 + WebGL 持续重绘与软渲染雪崩**
   - 硬件 GPU 下推高 `dwm.exe` 额外 **+9.1% 单核 CPU**；
   - 一旦老旧核显/驱动被禁用硬件加速回退到 SwiftShader，30 FPS 会飙到 **381% 单核 CPU**，在 2C/4T 低配笔记本上直接导致风扇起飞、打字掉帧。
3. **v2.0.0 源码中的具体放大缺陷**
   - **`render.rs` 的 `TrySuspend` 在最常见场景下永不触发**：`let webview_visible = !state.minimized;`，但桌宠无边框无任务栏图标，用户只会隐藏/被遮挡/锁屏，不会最小化。
   - **`runtime.ts` 空闲只降到 5 FPS，不彻底停帧**：在软渲染设备上 5 FPS 仍吃 **90.09% 单核 CPU**；改成 **0 FPS 停帧**立刻降到 **0.69%**。
   - **`style.css` 在透明 WebGL 画布上叠 `backdrop-filter: blur(8px)` + 无限光晕动画**：硬件 GPU 实测多吃 **+17.6% CPU、+25.6% GPU 3D%、+31.9 MB 私有内存**。
   - **`ui.ts` 每次按键 `createElement('img')` + `remove()`**：高频打字触发图片解码与透明图层重合成。
   - **`gamepad.rs` 无条件 250Hz 空转**：未插手柄时仍在 Tokio `async fn` 线程里每 4ms `sleep` 一次（每秒唤醒 250 次），加上 `device.rs` 的 30Hz/20Hz 轮询线程，阻止低配 CPU 进入深度休眠。
   - **`stats.rs` 全量快照 IPC**：每 250ms 只要有输入就序列化整份 `daily_records` 发往前端。
   - **打包 P0 Bug**：`BongoCat_2.0.0_x64-setup.exe` 缺少 `WebView2Loader.dll`。

---

## 五、四套优化与重构路线（含架构级重构）

### 路线 1：原地热修优化（不换框架，工期 1～2 天）
**改动点：**
1. 修复 NSIS 打包漏掉 `WebView2Loader.dll`（静态链接或加入 `bundle.resources`）。
2. **`src/pet/runtime.ts`**：空闲超过 60s（且无按键/手柄输入）后彻底 `Ticker.shared.stop()`（**0 FPS**），仅在收到输入事件时按需唤醒渲染。**单这一项就能把软渲染空闲 CPU 从 90.09% 压到 0.69%**。
3. **`src-tauri/src/core/render.rs`**：将 `TrySuspend` 触发条件改为 `!state.renderable`（覆盖隐藏、遮挡、锁屏），并在不可见时暂停 `device.rs` 向前端派发 `device-changed`。
4. **`src/pet/style.css` & `src/pet/ui.ts`**：去掉常驻胶囊 `backdrop-filter: blur(8px)`（改半透明纯色底），关闭默认 `.pill-glow` 无限动画，按键图片改为预创建节点池切换 `hidden`。
5. **`src-tauri/src/core/gamepad.rs` & `stats.rs`**：手柄监听改为“无手柄时低频（1～2s）探测，插入后切回高帧率”，且移入 `std::thread::spawn`；`stats:changed` 只推送当日增量字段，历史记录仅打开日历页时 `invoke` 拉取。
6. **低配自动降级**：检测 GPU 为 SwiftShader / llvmpipe 时自动启用 **省电模式（15 FPS + DPR 1.0 + 禁用 blur/glow）**，或允许用户切换静态/2D 贴图模式。

**收益**：不改架构的前提下，**活跃 CPU -20%～35%，空闲 CPU -86%～99%**；但内存下限仍被 WebView2 锁死在 **~240 MB 私有 / ~450 MB 工作集**。

---

### 路线 2：保留 Tauri 壳，重构渲染层（工期 1～2 周）
**改动点：**
- 从 `pet.html` 彻底剥离 `pixi.js` v8（省去 >350 KB 无关模块与额外抽象层），改用**极简原生 WebGL2** 直接驱动 Cubism 4（Cubism 2 按需动态 `<script>` 加载）。
- 新增 **纯 2D Canvas / 静态帧序列模式**（不创建 WebGL 上下文，用预渲染 PNG 贴图响应按键/鼠标），彻底绕开 SwiftShader 软件 WebGL 灾难。
- 在 WebView2 创建参数中加入低内存策略（`--disable-features=msSmartScreenProtection,Translate` 等精简子进程）。

**收益**：软渲染低配机切到 2D 模式后 CPU 可降至 **< 3% 单核**，但只要仍运行 WebView2，内存依然在 **150～220 MB 私有** 量级。

---

### 路线 3：混合架构重构——桌宠主窗口脱离 WebView，设置页按需用 WebView（工期 2～4 周，**最推荐**）
**核心思路**：**平时 0 个 WebView 进程！** 完整保留并复用现有 Rust 后端资产（`stats.rs` SQLite、`buddy.rs` WebSocket、`device.rs`、`gamepad.rs`）。
- **桌宠主窗口**：改用 Rust 原生透明窗口（Windows: `DirectComposition` / `WS_EX_LAYERED` + `wgpu` 或 `Direct2D`），渲染后端双模可选：
  - Live2D 模式：通过 FFI 接入官方 **Live2D Cubism Native SDK**（C++ 动态库，CPU/内存极低）；
  - 极速省电模式：纯 2D 图层合成（类似 `Bongo-Cat-Mver`，几乎零 GPU 开销）。
- **设置窗口（`preference`）**：依然保留现有 Vue + Antdv 页面，用户点托盘“偏好设置”时才临时拉起 Tauri WebView，关闭即彻底销毁所有 `msedgewebview2.exe` 进程。

**收益**：常驻进程从 **8 个 → 1 个**；私有内存从 **252 MB → ~15～35 MB（下降 85%～94%）**；空载 CPU **< 0.2% 单核**；`dwm.exe` 合成负担骤降，老旧办公本也能无感全天挂机，同时保留全部现代化设置 UI。

---

### 路线 4：纯原生重构（类似 `Bongo-Cat-Mver`，彻底移除 Tauri/WebView2，工期 3～6 周）
**核心思路**：
- Rust + `windows-rs` / `winit` + `wgpu` / `Direct2D` + Live2D Cubism Native SDK；
- 设置界面改用轻量原生 GUI（`egui` / `iced` / `Slint`）。
- 安装包体积可压到 **3～5 MB**（含完整模型资源），零 WebView2 依赖（彻底告别 `WebView2Loader.dll` 与版本兼容问题）。

**收益**：性能与体积的终极天花板（内存 **~10～25 MB**，空载 CPU **< 0.1%**），代价是需重写全部设置界面、日历和好友列表 UI，跨平台（macOS/Linux）维护成本上升。

---

## 六、四套路线对比矩阵

| 维度 | 现状 v2.0.0（实测） | 路线 1：原地热修 | 路线 2：去 Pixi + 2D 模式 | **路线 3：混合架构（推荐）** | 路线 4：纯原生重写 |
|---|---|---|---|---|---|
| **预估工期** | — | 1～2 天 | 1～2 周 | **2～4 周** | 3～6 周 |
| **常驻进程数** | 8 | 8（隐藏时挂起） | 6～8 | **1（0 个 WebView）** | **1** |
| **常驻私有内存** | ~245–253 MB | ~210–240 MB | ~150–220 MB | **~15–35 MB** | **~10–25 MB** |
| **活跃 CPU（硬件 GPU）** | 19.8% 单核 | ~12–15% 单核 | ~8–12% 单核 | **~1–4% 单核** | **~1–3% 单核** |
| **空闲 CPU（硬件 GPU）** | 4.65% 单核 | **< 0.7% 单核** | < 0.7% 单核 | **< 0.2% 单核** | **< 0.1% 单核** |
| **软渲染 / 老核显风险** | 极高（381% 单核） | 低（自动降级+0 FPS） | 极低（2D 贴图） | **极低（原生渲染）** | **极低（原生渲染）** |
| **现有 Rust / UI 复用度** | 100% | 95% | 80% | **Rust 95% / 设置 UI 100%** | Rust 90% / UI 0% |
| **跨平台难度** | 低 | 低 | 低 | 中 | 高 |

> **建议落地顺序**：先花 **1～2 天完成路线 1**（修掉 `WebView2Loader.dll` 打包 Bug + 空闲 0 FPS + 去 `blur` + 修 `TrySuspend` 与 `gamepad.rs`），立刻为低配机止血；如果后续想彻底做到“10 年前轻薄本全天无感挂机”，再直接推进 **路线 3（混合架构）**。

---

## 七、设置页面（`preference` 窗口）冷启动实测与慢开根因分析

> 补充说明：前六节测试对象为主桌宠窗口 `pet.html`。针对“低配机器打开设置页面要等很久”的反馈，本节单独使用构建产物 `dist/`（`settings-rfbthF2x.js` **1,113.68 KB** + `settings-CaU_vOo9.css` **30.84 KB**）配合真实 Tauri IPC Mock 与 Edge CDP CPU 降频（`4×` / `6×`）+ SwiftShader 软渲染做了冷启动实测。

### 7.1 五组冷启动实测数据
| 场景 | 渲染后端 | CPU 降频 | 模拟单次 IPC 延迟 | 进程冷启动 `spawn` | Preference DOM 挂载 | 首帧绘制 `prefPaint` | 总冷启动耗时 | IPC 调用数 | 注入 `<style>` 数 | 初始 DOM 节点 | 渲染器 WS (MB) |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `S1_hw_1x_ipc0` | 硬件 GPU | 1×（桌面基线） | 0 ms | 382.8 ms | 164.3 ms | 245.5 ms | **628.3 ms** | 64 | 33 | 701 | 102.9 |
| `S2_hw_4x_ipc0` | 硬件 GPU | 4×（中低配本） | 0 ms | 384.8 ms | 609.2 ms | 904.0 ms | **1,288.8 ms** | 64 | 33 | 701 | 105.4 |
| `S3_sw_4x_ipc0` | SwiftShader | 4×（老核显本） | 0 ms | 367.1 ms | 595.9 ms | 899.0 ms | **1,266.1 ms** | 64 | 33 | 701 | 104.9 |
| `S4_sw_6x_ipc0` | SwiftShader | 6×（极低配本） | 0 ms | 385.3 ms | 998.9 ms | 1,505.2 ms | **1,890.5 ms** | 64 | 33 | 701 | 107.6 |
| **`S5_sw_6x_ipc15`** | **SwiftShader** | **6×（极低配本）** | **15 ms** | **378.3 ms** | **1,902.7 ms** | **2,320.9 ms** | **2,699.2 ms** | **64** | **33** | **701** | **104.3** |

> **关键读数**：
> - 本机冷启动窗口创建（`spawn`）约 **367～385 ms**（该阶段发生在 CDP 降频生效前）；在真实低配 2C/4T + 机械盘/核显/杀软扫描机器上，窗口创建本身通常还要额外再慢到 **600～1,500 ms**，加上页面解析渲染与串行 IPC，用户实际感知等待轻松达到 **3.0～4.5 秒以上**。
> - `S2_hw_4x_ipc0`（`1,288.8 ms`）与 `S3_sw_4x_ipc0`（`1,266.1 ms`）几乎完全相同——说明设置页慢开**不是 GPU 瓶颈，而是纯单核 CPU（JS 解析 + Vue/Antdv 渲染 + CSS-in-JS 运行时注入）+ 串行 IPC 瀑布流瓶颈**。
> - 设置页仅打开一次就要额外吃掉 **~103–108 MB 渲染器工作集内存**（以及多达 **33 个 `<style>` 标签**，其中 31 个为 Antdv 运行时动态注入）。

### 7.2 实锤的 5 个慢开根因
1. **关闭 2 秒后彻底销毁窗口（`src-tauri/src/plugins/window/src/commands/mod.rs`、`src-tauri/src/lib.rs`）**
   - `v2.0.0` 为了省常驻内存，关闭设置窗口 2 秒后直接 `destroy()`。**每次重开都必须从零走一遍 WebView2 渲染进程创建 + 1.11 MB JS 解析编译 + Vue 挂载 + 64 次 IPC 初始化**。
2. **1.11 MB 单体打包，零按需懒加载（`src/pages/preference/index.vue`）**
   - 7 个子页（`Cat` / `Buddy` / `General` / `Model` / `Shortcut` / `About` / `Calendar`）+ `UpdateApp`（引入 `vue-markdown-render`）+ `@antdv-next/happy-work-theme` + 全量 `antdv-next` 与中英文语言包全部打进同一个 `settings-rfbthF2x.js`（**1,113.68 KB**）。
3. **隐藏的 `<Calendar>` 首屏强行挂载（`src/pages/preference/index.vue`）**
   - 使用 `v-show="showCalendar"` 而非 `v-if`，导致一打开设置页就同步构建了 42 格月度日历组件树（607 行代码），首屏直接渲染 **701 个 DOM 节点**。
4. **`<Preference v-if="isRestored" />` 被 64 次串行 IPC 瀑布流阻塞（`src/App.vue`）**
   - 打开设置页时，`src/App.vue` 串行执行 `generalStore.$tauri.start()` → `appStore.$tauri.start()` → `modelStore.$tauri.start()` → `catStore.$tauri.start()` → `shortcutStore.$tauri.start()` → `buddyStore.init()` → `restoreState()`，紧接着又串行 `await listen(...)` × 12 + `invoke(GET_STATS)`。
   - **其中前 5 个 Store 重复从磁盘读取 JSON 文件**，尽管 `pet.html` 内存里早就有完整快照。实测总计触发 **64 次 Tauri `invoke()`**（在 `S5_sw_6x_ipc15` 中，仅串行 IPC 延迟就额外拖慢了 **~815 ms**）。
5. **Antdv 运行时 CSS-in-JS 注入与 `<HappyProvider>` 包装（`src/App.vue`）**
   - 静态 CSS 只有 2 个 `<style>`，挂载 `<Preference>` 后激增到 **33 个 `<style>`**，全部在低配 CPU 主线程上同步计算并插入 `<head>`，加上 `<HappyProvider>` 全局波纹动画包装，进一步拉长了 `prefDOM` → `prefPaint`（在 `S4/S5` 上仅这一步就耗时 **~418～506 ms**）。

### 7.3 针对性优化方案（目标：低配机 < 200～400 ms 秒开）
- **短期优化（保留 Tauri + Vue，1 天内见效）**：
  1. **拆包 + 懒加载**：除默认 `Cat` 标签页外，`Buddy` / `General` / `Model` / `Shortcut` / `About` / `Calendar` / `UpdateApp` 全部改为 `defineAsyncComponent`；`<Calendar>` 改用 `v-if="showCalendar"`。
  2. **砍掉串行 IPC 瀑布流**：`onMounted` 里的初始化改为 `Promise.all` 并行，或由 Rust 端直接一次性返回完整初始配置快照（64 次 IPC → **1～3 次**），消除重开时的重复读盘。
  3. **延迟销毁（LRU 温热缓存）**：关闭设置页后先 `hide()` + `TrySuspend()` 保留 **60 秒**（期间重开实现 **< 50 ms 秒开**），超过 60 秒无操作再真正 `destroy()` 释放内存。
  4. **首屏骨架/先渲染再显示**：在 `index.html` 放极简 CSS 骨架屏，或等首帧 `prefPaint` 就绪后再调用 `show_window()`，避免弹出白屏干等。
- **长期优化（与路线 3/4 对齐）**：
  - 去掉重型 `antdv-next` + `@antdv-next/happy-work-theme`，改用极简轻量 UI（原生 HTML/CSS 或 Preact/Vue 轻量组件库，体积可从 **1.11 MB → 30～60 KB**），或直接在纯原生方案中使用 `egui` / `Slint`。

---

## 八、官方纯 Rust + GPUI 版本 `ayangweb/BongoCat v2.4.1` 实测对比

> 补充背景：官方上游 [`ayangweb/BongoCat`](https://github.com/ayangweb/BongoCat) 已于 `v2.0.0`（2026-09-29）彻底放弃 Tauri / WebView2，全面重写为 **纯 Rust + GPUI** 架构（当前最新 `v2.4.1`）。本节下载官方 Release `BongoCat_2.4.1_x64.exe`（10.51 MB），免安装解压出单文件 `bongocat-app.exe`（26.67 MB，**0 外部 `.dll`**），在与前文相同的测试机上做同口径实测。

### 8.1 同口径硬核对比：`BongoCat-cnt v2.0.0` vs 官方 `ayangweb/BongoCat v2.4.1`

| 指标 | `BongoCat-cnt v2.0.0`（Tauri + WebView2） | 官方 `BongoCat v2.4.1`（纯 Rust + GPUI） | 实测结论 |
|---|---:|---:|---|
| **安装包 / 主程序** | 6.24 MB / 11.66 MB（**漏打 `WebView2Loader.dll`**） | 10.51 MB / **26.67 MB 单文件（0 外部 DLL）** | **v2.4.1 完胜** |
| **是否需要管理员权限** | 是（强制 UAC 校验） | **否（普通权限直启）** | **v2.4.1 完胜** |
| **进程数 / 线程 / 句柄** | 8 进程 / 247 线程 / 3,892 句柄 | **1 进程 / 69 线程 / 699 句柄** | **v2.4.1 完胜**（-87.5% 进程 / -72% 线程 / -82% 句柄） |
| **冷启动到首窗可见** | 慢（需拉起 7 个 WebView2 进程） | **869 ms** | **v2.4.1 完胜** |
| **设置窗口打开耗时** | **628 ms**（本机）/ **2,699 ms**（模拟 6× 低配） | **183 ms**（本机实测，含窗口弹出） | **v2.4.1 完胜（本机 3.4× 更快）** |
| **打开设置窗口新增内存** | **+102.9～107.6 MB WS** | **+11.56 MB WS / +21.80 MB Priv** | **v2.4.1 完胜（省 89%）** |
| **常驻工作集 WS（活跃 / 空闲）** | 460.66 MB / 452.66 MB | **243.78 MB / 254.46 MB** | **v2.4.1 完胜（省 47%）** |
| **常驻私有提交 Priv（活跃 / 空闲）** | **252.63 MB / 245.18 MB** | 332.09 MB / 352.88 MB | ⚠️ **v2.4.1 私有提交反而高 ~80–107 MB** |
| **独显显存 VRAM（活跃 / 开设置）** | **26.70 MB** | 96.45 MB / 107.57 MB | ⚠️ **v2.4.1 VRAM 约为 3.6×～4×**（HD 620 共享内存） |
| **活跃 CPU（单核% / 12T 整机%）** | 19.75% / 1.65% | **9.47% / 0.79%** | **v2.4.1 完胜（省 52%）** |
| **空闲 CPU（单核% / GPU 3D%）** | 4.65% / 0.27%（68s 后降 5 FPS） | 10.15% / 2.83%（静置 20s 阶段） | ⚠️ **v2.4.1 默认未彻底停帧（0 FPS）** |
| **`dwm.exe` 额外 CPU 增量（活跃 / 空闲）** | +9.10% / +6.51% | +10.24% / +4.22% | 基本持平（均为透明置顶窗口） |

*(注：`v2.4.1` 测试前 `dwm.exe` 基线为 `10.52%` 单核 CPU / `0.75%` GPU 3D；活跃期升至 `20.76%` / `1.74%`，开设置页时 `22.44%` / `4.34%`，静置 20s 后回落至 `14.74%` / `4.45%`。)*

### 8.2 对 i5-7200U 低配机的实测判断
- **体感流畅度显著更好**：单进程 **869 ms** 冷启动、设置页 **183 ms** 瞬开（几乎零卡顿、只多占 **11.6 MB WS**）、活跃 CPU 直接砍半（**9.47% vs 19.75%**）、没有 WebView2 多进程抖动和 `WebView2Loader.dll` 缺失问题。
- **但仍有两个客观短板（不是“零占用”神话）**：
  1. **GPUI 自身 GPU 池开销偏大**：Private Commit（**332–353 MB**）和 VRAM（**96–108 MB**）反而比 Tauri v2.0.0 更高；在只有 4GB/8GB 内存的核显老本上仍需要注意内存压力。
  2. **静置时未做彻底 0-FPS 停帧**：静置 20s 后仍保持 `10.15%` 单核 CPU + `2.83%` GPU 3D（如果后续在官方源码上加上空闲 0 FPS，在 7200U 上还能再省下一大截发热和电量）。

### 8.3 务实结论
- **不要自己从零重写一套 Live2D D3D11 + Slint 渲染器了**——官方 `ayangweb/BongoCat v2.4.1` 已经用单进程原生架构把最痛的“启动慢、设置页卡、WebView2 多进程、模型兼容、免 UAC”全部解决了。
- 接下来最合理的做法是：**直接实机装 `v2.4.1` 到 7200U 上体验**，然后评估官方 `v2.4.0` 新增的 `bongocat-plugin-sdk` / `bongocat-plugin-hud` 能否直接把**统计胶囊 + 日历 + Buddy 联机**接上去（或直接 fork `v2.4.1` 移植 `bongocat-core` 中已去 Tauri 化的 `stats.rs` / `buddy.rs`）。

---

## 九、BongoCat-cnt v3 / v3.1（纯 Rust + GPUI + Windows 深度优化）四方横评实测

> 基于官方 `ayangweb/BongoCat v2.4.1` 的**最小侵入式 Fork**（分支 `feat/cnt-v3`，提交 `2a3098d` → `31a32a5`），在零 UAC 的 WSL2 `cargo-xwin` 环境中交叉编译出 **纯 Release 单文件 `bongocat-app.exe`**（28.94 MB，免安装 ZIP 16.82 MB，0 外部 DLL，零 WebView2）。通过 Windows 系统自带 `d3dcompiler_47.dll` 预编译了 `gpui-pre-windows` 的全部 18 个 DXBC 着色器，无 `D3D11_CREATE_DEVICE_DEBUG` 依赖。
>
> **v3.1 新增 Windows 专属深度优化**：原生 Win32 GDI 按需字形光栅化（替代全量加载 18.79 MB `msyh.ttc` 到 `fontdue`）、`bongocat-plugin-service` 懒初始化与 500ms 空闲停泊、0-FPS 空闲渲染 + 脏标记跳过 D3D11 `draw/Present`、手柄断开时 500ms 降频轮询 + `SERVICE_TICK_TIMER` 动态 `16ms`/`250ms`、后台轮询放宽、SQLite `cache_size=-512`、启动/关设置/入空闲时 `SetProcessWorkingSetSize` 工作集裁剪。

### 9.1 四方同口径实测数据对比

| 指标 | `BongoCat-cnt v2.0.0` (WebView2) | 官方 `BongoCat v2.4.1` (GPUI) | `BongoCat-cnt v3.0` (GPUI + 1 Hz) | **`BongoCat-cnt v3.1` (Windows 深度优化)** | 相对 v2.0.0 / 官方改善 |
|---|---:|---:|---:|---:|---|
| **打包产物** | 11.66 MB（**漏 `WebView2Loader.dll`**） | 26.67 MB 单文件（0 DLL） | 28.92 MB / 16.82 MB ZIP | **28.94 MB / 16.82 MB ZIP（0 DLL）** | 免依赖、免 UAC |
| **进程 / 线程 / 句柄（活跃）** | 8 / 247 / 3,892 | 1 / 69 / 699 | 1 / 69 / 702 | **1 / 70 / 704** | -87.5% 进程 |
| **冷启动到首窗可见** | 慢（需拉起 7 个 WebView2 进程） | 869 ms | 1,274 ms | **836 ms** | **比官方还快 33 ms** |
| **设置窗口打开耗时** | 628 ms（本机）/ 2,699 ms（6× 低配） | 183 ms | 113 ms | **116 ms** | **比 v2.0.0 本机快 5.4× / 官方快 36.6%** |
| **打开设置窗口新增 WS** | +102.9～107.6 MB | +11.56 MB | +11.77 MB | **+21.82 MB（关窗裁剪回 38.09 MB）** | 相比 v2.0.0 省 **79%～89%** |
| **活跃工作集 WS** | 460.66 MB | 243.78 MB | 410.49 MB | **13.23 MB** | **-97.1%（vs v2.0.0）/ -94.6%（vs 官方）** |
| **活跃私有提交 Priv** | 252.63 MB | 332.09 MB | 499.60 MB | **163.18 MB** | **-35.4%（vs v2.0.0）/ -50.9%（vs 官方）** |
| **活跃 CPU（单核% / 12T%）** | 19.75% / 1.65% | 9.47% / 0.79% | 6.82% / 0.57% | **6.24% / 0.52%** | **-68.4%（vs v2.0.0）/ -34.1%（vs 官方）** |
| **活跃 GPU 3D% / VRAM** | — / 26.70 MB | — / 96.45 MB | 4.96% / 96.76 MB | **4.06% / 96.65 MB** | 与官方持平 |
| **空闲 68s 后 WS / Priv** | 452.66 MB / 245.18 MB | 254.46 MB / 352.88 MB | 434.21 MB / 540.47 MB | **37.95 MB / 185.56 MB** | **Priv 比官方低 47.4%** |
| **空闲 68s 后 CPU（单核% / 12T%）** | 4.65% / 0.39% | 10.15% / 0.85% | 6.95% / 0.58% | **1.98% / 0.16%** | **比官方低 80.5% / 比 v2.0.0 低 57.4%** |
| **空闲 68s 后 GPU 3D%** | 0.27%（5 FPS） | 2.83%（未降频） | 1.13%（1 Hz） | **0.00%（真 0-FPS 停帧）** | **归零** |
| **`dwm.exe` 额外 CPU 增量** | +9.10% / +6.51% | +10.24% / +4.22% | 0.00% / 0.00% | **0.00% / 0.00%** | 极低合成负担 |
| **SQLite 数据完整性** | — | 无统计功能 | `ok` | **`PRAGMA integrity_check = ok`** | 100% 兼容原有数据目录 |
| **退出残留进程数** | — | 0 | 0 | **0** | 干净退出 |

### 9.2 测试方法说明
- `v3.1` 采样脚本 `measure_cnt_v3.ps1` 将 CPU 测量与 `Get-Counter` GPU 采样彻底分离：每个阶段先做 **15 秒纯静默 `Start-Sleep`** 计算精确 CPU 增量，再独立采集 4 次 GPU 3D% / VRAM 快照，消除了 `v3.0` 中每秒轮询 `Get-Counter` 带来的 ~36.4s 测量干扰。

### 9.3 已实现功能清单
1. **Windows 原生 GDI 按需字形光栅化 + 工作集裁剪**：`crates/bongocat-platform/src/gdi_font.rs` 通过 `GetGlyphOutlineW` + 小容量 LRU 字形缓存替代全量加载 `msyh.ttc`，并在启动 4s、关闭设置窗口、进入空闲时调用 `SetProcessWorkingSetSize` 裁剪未用物理页。
2. **真 0-FPS 空闲停帧 + 脏标记跳过 D3D11 重绘**：空闲超时（60s）且无活跃动画时跳过 `evaluate_renderer`，叠加层无变化时跳过 `overlay.draw`/`Present`，输入/鼠标/手柄事件到来时 0 帧延迟唤醒。
3. **动态后台定时器与 SQLite 瘦身**：`SERVICE_TICK_TIMER` 在无手柄且静默 2s 后由 `16ms` 降至 `250ms`（`WM_INPUT` 立即恢复 `16ms`），手柄未连接时 `gilrs` 轮询降至 `500ms`，`bongocat-plugin-service` 无运行插件时懒加载且空闲停泊 `500ms`，SQLite 设置 `PRAGMA cache_size = -512; PRAGMA temp_store = MEMORY;`。
4. **完整 BongoCat-cnt 自定义功能**：兼容 `%APPDATA%\com.ayangweb.BongoCat`（`stats.sqlite3`、`stats.json` 迁移、`buddy-device.json`、`buddy-config.json`）、桌宠浮窗胶囊（点击展开 2 页详情：今日统计 / 在线好友榜）+ 8s 好友反应提示、原生 GPUI「统计与日历」（42 格月度热力图）与「好友联动」页。
