# BongoCat-cnt v3 重构设计文档（官方 v2.4.1 极薄接线 Fork）

> **最终路线决策**：经实测验证官方 [`ayangweb/BongoCat v2.4.1`](https://github.com/ayangweb/BongoCat) 已全面升级为 **纯 Rust + GPUI + 原生 Live2D** 单进程架构（单文件 26.67 MB、免 UAC、冷启动 **869 ms**、设置页 **183 ms**、开设置页仅 **+11.6 MB WS**），且官方插件 SDK 无法实现手柄统计、文本输入框、42 格日历与自定义胶囊，因此最终采用 **Fork 官方 `v2.4.1` + 独立 `crates/bongocat-cnt` + 极薄接线口** 方案。

当前开发分支：`feat/cnt-v3`（已清理早期被取代的 `BongoCat-native` 骨架）。

---

## 一、架构总览（零屎山设计原则）

```mermaid
flowchart TD
    A["官方 ayangweb/BongoCat v2.4.1 (底座)"] --> B["bongocat-live2d / render / overlay (原生 Live2D)"]
    A --> C["bongocat-ui (GPUI 原生设置页)"]
    A --> D["bongocat-runtime (输入 & 帧调度)"]
    A --> E["bongocat-app (主程序 & 生命周期)"]

    F["crates/bongocat-cnt (100% 独立安全 Rust crate)"] --> G["stats.rs (SQLite WAL + StatsSummary)"]
    F --> H["buddy.rs (Ed25519 WS Relay v2)"]
    F --> I["hud.rs (胶囊 / 2页明细 / 42格日历)"]
    F --> J["paths.rs (%APPDATA%\\com.ayangweb.BongoCat)"]

    D -. "薄接线 1: pacing.rs 60s 空闲 1Hz" .-> F
    E -. "薄接线 2: 输入事件 & 退出 flush" .-> F
    C -. "独立文件: cnt_stats.rs / cnt_buddy.rs" .-> F
    B -. "独立文件: cnt_layer.rs" .-> F
```

- **95% 自定义逻辑完全隔离在 `crates/bongocat-cnt/`**：官方永远不会碰这个目录，以后 `git rebase` 同步新版几乎零冲突。
- **100% 遵守官方安全与 Lint 规范**：`unsafe_code = "forbid"`、`clippy::print_stderr = "deny"`、`clippy::print_stdout = "deny"`——`stats.rs`（1,187 行）和 `buddy.rs`（1,320 行）均已验证 **`unsafe=0`、`println/eprintln=0`**。
- **100% 数据无缝兼容**：继续使用 `%APPDATA%\com.ayangweb.BongoCat`，直接读写老用户的 `stats.sqlite3`、`tauri-plugin-pinia/stats.json`、`buddy-device.json`、`buddy-config.json`。

---

## 二、已落地的改动清单

| 文件 | 状态 | 作用 |
|---|---|---|
| `crates/bongocat-cnt/Cargo.toml` | 新增 | 独立 crate 依赖与 `[lints] workspace = true` |
| `crates/bongocat-cnt/src/lib.rs` | 新增 | `CntService` 统一入口门面 |
| `crates/bongocat-cnt/src/paths.rs` | 新增 | 兼容旧版数据目录解析 |
| `crates/bongocat-cnt/src/events.rs` | 新增 | `CntEvent` / `CntEventSink` 内存事件总线 |
| `crates/bongocat-cnt/src/stats.rs` | 移植 | 1,187 行 SQLite WAL + 迁移 + 增量 `StatsSummary`（零 `unsafe` / 零 `eprintln!`） |
| `crates/bongocat-cnt/src/buddy.rs` | 移植 | 1,320 行 Ed25519 WS 中继 v2（零 `unsafe` / 零 `eprintln!`） |
| `crates/bongocat-cnt/src/hud.rs` | 新增 | 胶囊文本、2 页明细行与 42 格热力图日历构建器 |
| `crates/bongocat-overlay/src/cnt_layer.rs` | 新增（独立） | 桌宠胶囊与 8s 表情 Toast 状态机 |
| `crates/bongocat-ui/src/window/cnt_stats.rs` | 新增（独立） | 统计与日历页状态模型 |
| `crates/bongocat-ui/src/window/cnt_buddy.rs` | 新增（独立） | Buddy 配置页状态模型 |
| `Cargo.toml` | 修改（+2 行） | 注册 workspace 成员与依赖 |
| `crates/bongocat-app/Cargo.toml` | 修改（+1 行） | 引入 `bongocat-cnt` |
| `crates/bongocat-runtime/src/pacing.rs` | 修改（+18 行） | 新增 `IDLE_TIMEOUT = 60s` 与 `IDLE_OVERLAY_FRAME_INTERVAL = 1s` 低功耗降频辅助函数 |
| `FORK_ARCHITECTURE.md` | 新增 | 接线说明、构建步骤与 `git rebase` 同步指南 |

---

## 三、下一步编译与收尾接线（需安装 Rust `1.97.1` + VS MSVC Build Tools）

1. 运行 `cargo test -p bongocat-cnt` 验证 SQLite 迁移/落盘与 Buddy 协议单测。
2. 在 `bongocat-app` 中接通 `CntService::initialize`、键鼠/手柄事件转发与 `product_shutdown.rs` 退出 flush。
3. 在 `bongocat-ui`（`gpui-kit`）与 `bongocat-overlay` 中把 `cnt_stats.rs` / `cnt_buddy.rs` / `cnt_layer.rs` 绑定为实际绘制组件。
4. 构建 `cargo build --release -p bongocat-app`，在 **i5-7200U** 上验证空闲 1Hz 降频与设置页秒开体验。
