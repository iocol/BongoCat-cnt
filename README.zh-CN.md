<div align="center">

# BongoCat-cnt

**轻量、低占用的纯 Rust + GPUI Windows 桌宠陪伴应用**

简体中文 | [English](README.en.md)

<p>
  <a href="https://github.com/iocol/BongoCat-cnt/releases/latest"><img alt="Windows x64" src="https://img.shields.io/badge/platform-Windows%20x64-blue?style=flat-square" /></a>
  <a href="./LICENSE"><img alt="License" src="https://img.shields.io/github/license/iocol/BongoCat-cnt?style=flat-square" /></a>
  <a href="https://github.com/iocol/BongoCat-cnt/releases/latest"><img alt="Release" src="https://img.shields.io/github/v/release/iocol/BongoCat-cnt?label=release&style=flat-square" /></a>
  <a href="https://github.com/iocol/BongoCat-cnt/releases"><img alt="Downloads" src="https://img.shields.io/github/downloads/iocol/BongoCat-cnt/total?style=flat-square" /></a>
</p>

</div>

`BongoCat-cnt` 基于开源项目 [`ayangweb/BongoCat`](https://github.com/ayangweb/BongoCat)（**`v2.4.2`**，纯 Rust + GPUI）构建，灵感源自 [`Bongo-Cat-Mver`](https://github.com/MMmmmoko/Bongo-Cat-Mver)。在保留原生 Live2D 渲染、自定义模型与官方插件生态的同时，针对 **Windows x64** 做了深度低占用优化，并扩展了 **按键统计、42 格机械键帽日历、好友联机互动、表情托盘及应用内自动更新**。

---

## 核心特性

- **纯 Rust + GPUI 原生轻量底座**：单进程运行，**零 WebView2、免管理员 UAC、零外部 DLL 依赖**；采用 DirectWrite + D3D11 原生渲染与 **0-FPS 空闲停帧**，无输入静置时大幅降低 CPU/GPU 占用，唤醒零延迟。
- **桌宠统计胶囊与直觉化 HUD**：
  - 实时低延迟显示键鼠 / 手柄计数，支持 4 个屏幕角落切换与显隐开关。
  - **跟随桌宠大小 + 自定义缩放**：默认按宽高几何平均自动跟随桌宠窗口（方形自定义模型同样协调），支持磁吸刻度滑块微调跟随比例（`50%–180%`），或关闭跟随解锁为固定大小；胶囊、详情面板与底部表情托盘同步生效。
  - **直觉化交互**：左键点击胶囊展开/收起面板，顶部 `今日 | 好友 N` 分段标签切换（支持滚轮翻页），整行选中好友并打开底部表情栏，悬停高亮预选 + 手型光标。
- **统计与 42 格机械键帽日历**：
  - 使用本地 SQLite WAL 持久化，完整兼容 `%APPDATA%\com.ayangweb.BongoCat` 历史数据。
  - 内置 42 格（6×7）月度热力图日历（键帽底座与悬停 Q 弹弹簧放大），支持导入/导出 JSON、安全备份恢复与二次确认重置。
- **好友联机与表情互动**：
  - 基于 Ed25519 WebSocket v2 协议，带心跳看门狗防误判假离线，支持一键拉黑并即时拦截与本地持久化。
  - 内置 OpenMoji 3,333 个表情 9 大分类库（含中文提示）、管理/拖拽排序/批量删除；收到表情时通过 **叠卡抽换** 翻页动画提示，并支持 `×N` 节奏连发与桌宠下方圆角表情托盘。
- **应用内自动检查更新**：
  - 自动检查本仓库 `iocol/BongoCat-cnt` 最新 Release（插件中心仍保留官方目录），支持 3/4 段版本号与国内代理加速。
  - 流式下载安装包并校验 **SHA-256**，通过后调用 NSIS `/S /R` 静默覆盖升级并自动重启（同时保留 Release 网页链接）。
- **自定义模型与插件生态**：兼容官方 Live2D `.moc3` 模型导入与跨手按键贴图绑定，内置官方插件中心。

---

## 下载与安装

前往 **[Releases 页面](https://github.com/iocol/BongoCat-cnt/releases/latest)** 下载最新版本：

- **`BongoCat-cnt_<版本>_x64.exe`（推荐）**：免 UAC 当前用户安装包，自动创建快捷方式与卸载项，升级/卸载均保留 `%APPDATA%\com.ayangweb.BongoCat` 全部用户数据。
- **`BongoCat-cnt_<版本>_windows-x64.zip`**：绿色免安装便携压缩包，解压即用。
- **`latest.json`**：应用内自动更新清单（含 SHA-256 校验值）。

> 系统要求：Windows 10 / 11（64 位；ARM64 可通过仿真运行 x64 版本）。

---

## 自建好友中继服务端

仓库 `server/` 目录提供了与客户端 v2 协议匹配的 WebSocket 好友中继服务端（支持 Ed25519 挑战签名认证、关系/黑名单同步、表情连发透传与 systemd 部署脚本）。部署与配置详见 [`server/README.md`](server/README.md)。

---

## 开发与云端构建

- **默认分支**：`main`（`master` 保留为早期 2.x 归档分支）。
- **版本规范**：跟随上游官方主版本号采用 4 段数字命名（例如基于官方 `2.4.2` 的首个版本为 **`v2.4.2.1`**，后续小修为 `v2.4.2.2`），避免与官方标签冲突。
- **GitHub Actions（`.github/workflows/cnt-windows-ci.yml`）**：
  - `pull_request`（纯文档改动自动跳过）：自动运行单元测试与 `clippy -D warnings` 合规检查。
  - `workflow_dispatch` 手动触发：可选 `fast-test`（快速测试包）或 `release`（完整 Fat LTO）编译并上传 Artifacts。
  - `push` `v*` 标签：运行完整测试、编译 `release` 正式包，自动生成 `latest.json` 并发布 GitHub Release。
- 架构说明与同步上游指南请参阅 [`FORK_ARCHITECTURE.md`](FORK_ARCHITECTURE.md)。

---

## 更多模型

你可以在 [`Awesome-BongoCat`](https://github.com/ayangweb/Awesome-BongoCat) 浏览和下载更多社区 Live2D 模型。

---

## 致谢与开源协议

- 感谢 [`ayangweb/BongoCat`](https://github.com/ayangweb/BongoCat) 提供优秀的纯 Rust + GPUI 基础架构。
- 感谢 [`MMmmmoko/Bongo-Cat-Mver`](https://github.com/MMmmmoko/Bongo-Cat-Mver) 带来的项目灵感。
- 本项目基于 [Apache License 2.0](LICENSE) 开源。
