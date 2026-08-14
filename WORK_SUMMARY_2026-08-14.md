# BongoCat 重建项目工作总结（2026-08-14）

## 一、本次工作目标

在 `E:\workspace\Bongocat 1.1.0 rebuild\Bongocat rebuild 1.1.0` 以官方 v1.1.0 源码为基底，
重建 BongoCat 项目，移植改版 1.1.5 的全部功能并修复 bug，最终打包发布 v1.1.5。

## 二、项目结构（当前状态）

```
E:\workspace\Bongocat 1.1.0 rebuild\
├── BongoCat-master 1.1.0 原版\        # 官方 v1.1.0 源码（无 git，纯净基线来源）
├── BongoCat 1.1.0 改版 1.1.5\         # 旧改版项目（git 完整历史，含未提交的 AI 工具污染）
├── Bongocat rebuild 1.1.0\            # ★ 新重建项目（git 仓库，本日全部工作在此）
│   ├── data-backup\                   # 用户数据备份（stats.json 等，勿删！）
│   ├── server\                        # Buddy WebSocket 中继服务器（已修复+部署）
│   └── src, src-tauri, ...            # 完整可运行的 BongoCat
└── PROJECT_ANALYSIS.md                 # 前期调研分析报告
```

## 三、关键背景（重要记忆）

1. **版本关系**：改版 1.1.5 = 官方 v1.1.0 基底 + 用户自加功能（用户已确认，非 1.0.0）
2. **fork 基点**：改版 git 第一个功能 commit `4350f88` 的父提交 = 官方 v1.1.0（44f44bc）
3. **用户数据位置**：`C:\Users\Doubleyang\AppData\Roaming\com.ayangweb.BongoCat\tauri-plugin-pinia\`
   - stats.json（日历记录，核心数据，勿动！）
   - **重要**：cat.json / app.json / general.json / shortcut.json 曾损坏（全 00 字节），
     已用 .dev.json 版本修复（在用户目录，需用户确认生效）
4. **identifier 必须保持** `com.ayangweb.BongoCat`（数据无缝延续的关键）
5. **旧改版项目的磁盘工作区被多款 AI 工具污染**（十几个 fix*.cjs/py 脚本、未提交修改），
   移植时以 git 已提交版本为准

## 四、本次移植的功能（从改版 → 新项目）

| 功能 | 涉及文件 | 说明 |
|---|---|---|
| 统计面板 | stores/stats.ts, main/index.vue, useInputTracking.ts, cat设置 | 键盘/鼠标/手柄计数、活跃计时、跨日归档 |
| 计数胶囊 | main/index.vue 内（stat-pill） | 猫咪窗口实时计数显示 |
| 日历月度统计 | preference/components/calendar/index.vue | 依赖 stats 的 dailyRecords |
| Buddy 服务器联机 | buddy.rs(568行), stores/buddy.ts, buddy设置页, server/ | WebSocket 中继（非 easytier P2P） |
| storeGuard 数据保护 | utils/storeGuard.ts | 启动时校验 stats.json，损坏自动回滚 .bak |
| 杂项 | App.vue, autostart.ts, live2d.ts, general设置 | 管理员检查、自启、暂停渲染 |

## 五、本次修复的 Bug（重要）

1. **shortcut.ts 缺 init 方法** → App.vue 启动报 `shortcutStore.init is not a function`（commit b390a33）
2. **live2d.ts 缺 pause/resume** → 隐藏猫咪报 `live2d.pause is not a function`（commit 6d0bf78）
3. **buddy.ts unlisten 类型错误** → `u.unlisten` 应为 `u`（tsc 修复）
4. **退出时 buddy stop 未捕获异常** → 加 try/catch（commit 256f91e）
5. **统计面板多出"今日统计"区块** → 恢复 git HEAD 版结构（键盘/手柄模式分支，commit 617a9ac）
6. **useDevice/useGamepad 不重复计数**：磁盘版架构 = useInputTracking 单一计数源

## 六、服务器修复与部署（重要）

线上服务器实际路径：**`/opt/bongocat-relay/server/`**（systemd 工作目录）
副本路径：`/home/ubuntu/bongocat/server/`（只是上传的源副本，非运行目录）

服务器最终版 `server/src/index.js`（287 行，已部署）修复：
1. **语法错误**：原 `message: invalid reaction:` 缺引号 → 服务器启动即崩（已修）
2. **crypto 未导入**：`crypto.randomUUID()` 会 ReferenceError（已加 `import crypto`）
3. **reaction 表情功能**：恢复并修复（支持任意 emoji 转发，白名单已移除）
4. **心跳超时主动断连**：超时后 `ws.close(4001)` 而非只删对象
5. **maxPayload: 64KB**：单条消息超限自动断开（code 1009），防恶意大消息
6. **host 头防御**：`req.headers.host` 为 undefined 时兜底 localhost

### 表情转发协议（客户端对接用）
- 发送：`{ "type": "reaction", "to_client_id": "对方ID", "clientId": "自己ID", "emoji": "🐱" }`
- 接收：`{ "type": "reaction", "from_client_id": "发送者ID", "from_nickname": "昵称", "to_client_id": "接收者ID", "emoji": "🐱", "ts": 时间戳 }`
- 错误码：BAD_REACTION（空表情）/ TO_NOT_FOUND（目标不存在）/ SELF_REACTION（发给自己）
- 客户端可通过 `clientId`（URL 参数）或服务端 `crypto.randomUUID()` 生成

### 服务器部署命令（Ubuntu）
```bash
sudo cp /opt/bongocat-relay/server/src/index.js /opt/bongocat-relay/server/src/index.js.bak
sudo mv /home/ubuntu/tmp/index.js /opt/bongocat-relay/server/src/index.js  # 或 /tmp/index.js
sudo systemctl restart bongocat-relay
sudo systemctl status bongocat-relay
curl http://127.0.0.1:3721/health
```

## 七、git 提交历史（新项目 Bongocat rebuild 1.1.0）

```
69511b4 feat(server): add maxPayload 64KB limit and host header guard
6a10d39 feat(server): allow arbitrary emoji reactions (remove whitelist)
40c577d feat(server): add working emoji reaction relay for upcoming client feature
b959ed0 fix(server): fix syntax error, add crypto import, remove unused reaction code, improve timeout cleanup
617a9ac fix: restore stats detail to original layout (remove today stats section)
6d0bf78 fix: port missing live2d pause/resume, general autostart, perf tweaks
b390a33 fix: add missing init method to shortcut store
256f91e fix: guard buddy stop on exit, lock deps in Cargo.lock
1e411b7 feat: port stats panel, calendar, buddy server-mode from modified v1.1.5
21237ad chore: init from official v1.1.0 source (baseline)
```

## 八、待办 / 后续

1. [ ] 用户编译安装包（pnpm tauri build）
2. [ ] 上传安装包到 GitHub 仓库（iocol/BongoCat-cnt）
3. [ ] 设置 v1.1.5 标签
4. [ ] 客户端表情功能（服务器已就绪，客户端待开发：UI + 发送 + 接收显示）
5. [ ] 用户确认损坏配置文件修复生效（cat/app/general/shortcut.json）

## 九、重要提醒

- **data-backup/ 目录勿删**（含用户 stats.json 备份）
- **用户 stats.json 数据是核心资产**（20 天日历记录），任何操作不得破坏
- 客户端表情功能开发时，服务器协议见第六节
