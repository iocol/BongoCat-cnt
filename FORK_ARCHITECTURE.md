# BongoCat-cnt 架构说明（基于官方 `ayangweb/BongoCat v2.4.2` 极薄接线 Fork）

## 设计原则
1. **纯 Rust + GPUI Windows 轻量原生**：复用官方 `ayangweb/BongoCat` **`v2.4.2`** 单进程原生架构，零 WebView2、免管理员 UAC、零外部 DLL 依赖，并针对 Windows 实装 DirectWrite 灰度字体、0-FPS 空闲停帧、脏标记跳过重绘、动态定时器与工作集裁剪。
2. **自定义逻辑高度隔离**：统计持久化（SQLite WAL）、Ed25519 Buddy 中继 v2、表情库、42 格月度日历与显示配置均收敛在独立 crate `crates/bongocat-cnt/` 中，遵循官方 `unsafe_code = "forbid"` 与 `clippy` 零警告规范。
3. **易于同步上游更新**：尽量避免侵入官方核心文件，同步新版官方版本（如 `git fetch upstream --tags && git merge v2.4.2`）时冲突面最小。

## 目录与模块地图
```text
BongoCat-cnt/
├── crates/bongocat-cnt/          # 独立安全 Rust crate（统计、好友联机、表情库、日历）
│   └── src/
│       ├── lib.rs                #   CntService 统一门面
│       ├── paths.rs              #   %APPDATA%\com.ayangweb.BongoCat（兼容历史数据）
│       ├── events.rs             #   CntEvent / CntEventSink 内存事件总线
│       ├── stats.rs              #   SQLite WAL + legacy 迁移 + 胶囊显示/缩放配置
│       ├── buddy.rs              #   Ed25519 WebSocket 中继 v2 + 防误离线 + 本地拉黑持久化
│       ├── emojis.rs             #   自定义常用表情库持久化（emojis.json）
│       ├── emoji_catalog.rs      #   OpenMoji 3,333 表情与中文提示库
│       └── hud.rs                #   胶囊/详情/42 格热力图日历构建器
├── crates/bongocat-update/       # 应用内自动更新（指向 iocol/BongoCat-cnt、4 段版本、代理加速、SHA-256）
├── crates/bongocat-app/src/
│   ├── cnt_bridge.rs             # 桥接 CntService、输入统计、好友反应与底部托盘
│   └── cnt_hud.rs                # 桌宠浮窗胶囊、叠卡抽换、双标签形变切换、可滚好友列表与缩放
├── crates/bongocat-platform/src/
│   ├── gdi_font.rs               # Windows HUD 按需字形光栅化
│   └── reaction_tray.rs          # 桌宠下方原生 Win32 表情托盘（常驻一排 + 展开多行网格）
├── crates/bongocat-ui/src/window/
│   ├── cnt_stats.rs              # 统计与 42 格机械键帽日历页（含跟随/自定义胶囊大小）
│   └── cnt_buddy.rs              # 好友联机、拉黑管理与表情库管理页
├── crates/bongocat-packaging/installer/cnt-windows-x64.nsi  # 免 UAC 当前用户 NSIS 安装器（支持 /S /R）
├── server/                       # 配套 WebSocket v2 好友中继服务端
└── .github/workflows/cnt-windows-ci.yml  # 唯一精简后的 Windows 云端 CI / Release 流水线
```

## 版本与 GitHub Actions 流水线（`iocol/BongoCat-cnt`）
- **默认分支**：`main`（`master` 保留为早期 2.x 归档分支）。
- **版本规范**：跟随上游官方主版本号采用 4 段纯数字命名（如 `v2.4.2.1`）。单一版本源为 `crates/bongocat-packaging/installer/cnt-windows-x64.nsi` 中的 `APP_VERSION`（`build.rs` 编译时注入 `PRODUCT_VERSION` 与 Windows 文件版本，保持 Cargo 工作区 3 段 SemVer `2.4.2` 以兼容官方插件中心）。
- **CI 触发策略（`.github/workflows/cnt-windows-ci.yml`）**：
  - `pull_request`（纯文档自动跳过）：运行 `check` Job（`windows-latest`），执行相关单元测试与 `clippy -D warnings`。
  - `workflow_dispatch` 手动触发：`check` 与 `build` 并行，可选 `fast-test` 或 `release`（Thin LTO + 4 代码单元，Defender 排除 + `lld-link`）编译打包并上传 Artifacts。
  - `push` `v*` 标签：`check` 与 `build` 并行完成后，由 `publish` Job（`ubuntu-latest`）自动发布 `.exe` / `.zip` 及含 SHA-256 的 `latest.json` 到 GitHub Release。

## 同步上游官方更新
```bash
git remote add upstream https://github.com/ayangweb/BongoCat.git  # 若尚未配置
git fetch upstream --tags
git merge --no-ff v2.4.2   # 替换为最新上游标签
# 同步更新 cnt-windows-x64.nsi 中的 APP_VERSION（如 2.4.3.1）
```
