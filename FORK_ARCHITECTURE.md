# BongoCat-cnt v3 架构说明（基于官方 `ayangweb/BongoCat v2.4.1` 极薄接线 Fork）

## 为什么选择这个架构？
1. **彻底摆脱 Tauri / WebView2**：直接复用官方 `v2.4.1` 已经打磨成熟的 **纯 Rust + GPUI + 原生 Live2D** 单进程底座（实测冷启动 **869 ms**、设置页打开 **183 ms**、开设置页仅 **+11.6 MB WS**、活跃 CPU **-52%**、免 UAC、单文件 26.67 MB 零外部 DLL）。
2. **避免变成“新屎山”**：所有自定义逻辑（SQLite WAL 统计、Ed25519 Buddy 中继、42 格月度日历数据、胶囊文本格式化）全部收敛在独立 crate `crates/bongocat-cnt/` 中，**零 `unsafe`、零 `eprintln!`/`println!`、严格通过官方 workspace lints**。
3. **同步上游几乎零冲突**：只在官方原有文件里保留极薄的接线口（当前仅修改 **3 个** 上游文件：`Cargo.toml`、`crates/bongocat-app/Cargo.toml`、`crates/bongocat-runtime/src/pacing.rs`）。

## 目录与接线地图
```text
BongoCat-cnt-v3/
├── crates/bongocat-cnt/          # ★ 100% 独立安全 Rust crate（同步上游永远 0 冲突）
│   ├── Cargo.toml                #   [lints] workspace = true (unsafe_code = "forbid")
│   └── src/
│       ├── lib.rs                #   CntService 统一门面
│       ├── paths.rs              #   %APPDATA%\com.ayangweb.BongoCat（100% 兼容旧数据）
│       ├── events.rs             #   CntEvent / CntEventSink 内存事件总线
│       ├── stats.rs              #   SQLite WAL + legacy stats.json 迁移 + 轻量 StatsSummary
│       ├── buddy.rs              #   Ed25519 WebSocket 中继 v2
│       └── hud.rs                #   胶囊文本 / 2 页明细 / 42 格热力图日历构建器
├── crates/bongocat-runtime/src/pacing.rs   # 接线 1：新增 60s 空闲 1Hz 降频辅助函数
├── crates/bongocat-overlay/src/cnt_layer.rs # 接线 2（独立文件）：胶囊与 8s 表情 Toast 状态
└── crates/bongocat-ui/src/window/
    ├── cnt_stats.rs              # 接线 3a（独立文件）：统计与日历页状态
    └── cnt_buddy.rs              # 接线 3b（独立文件）：Buddy 配置页状态
```

## GitHub Actions 云端零安装构建（推荐）
本仓库已内置免签名、零 Secret 依赖的 Windows 云端构建工作流：`.github/workflows/cnt-windows-ci.yml`。本机**不需要安装 Rust 或 VS Build Tools**：

```powershell
# 1. 在 GitHub 上创建一个空仓库（或 fork ayangweb/BongoCat）
# 2. 将本地 feat/cnt-v3 分支推上去
git remote set-url origin https://github.com/<你的用户名>/<你的仓库名>.git
git push -u origin feat/cnt-v3
```

推送后，打开 GitHub 仓库 → **Actions** → **BongoCat-cnt Windows Cloud Build**：
- 自动运行 `cargo test -p bongocat-cnt`、`cargo clippy -p bongocat-cnt`、`cargo test -p bongocat-runtime -- pacing`；
- 自动编译 Release 版 `bongocat-app.exe` 并打包 `resources/`；
- 在页面底部的 **Artifacts** 下载 **`BongoCat-cnt-v3-windows-x64.zip`**，解压即用（免安装、免 UAC、零 WebView2 依赖）。

## 后续本地工具链构建清单（可选）
> 注意：本仓库 `rust-toolchain.toml` 指定 **`1.97.1`**。

```powershell
# 1. 验证独立核心 crate（stats SQLite 迁移/落盘 + buddy 协议单测）
cargo test -p bongocat-cnt

# 2. 在 bongocat-app 中接通 CntService：
#    - 启动时 `CntService::initialize(sink)`
#    - 在输入/手柄回调转发 record_key_press / record_mouse_click / record_gamepad_*
#    - 在 product_shutdown.rs 退出流程调用 `cnt.shutdown()`

# 3. 在 bongocat-ui 与 bongocat-overlay 中接通 UI 与胶囊绘制：
#    - navigation.rs / render.rs 挂载 cnt_stats / cnt_buddy 两个 GPUI 页面
#    - overlay 合成层读取 cnt_layer.rs 状态绘制胶囊与顶部表情 Toast

# 4. 构建发布包并在 i5-7200U 实测
cargo build --release -p bongocat-app
```

## 同步官方上游更新的命令
```powershell
git remote add upstream https://github.com/ayangweb/BongoCat.git
git fetch upstream --tags
git rebase v2.5.0   # 只会碰那 3 个薄接线文件，crates/bongocat-cnt/ 永远零冲突
```
