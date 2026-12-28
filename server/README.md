# BongoCat relay server（协议 v2）

WebSocket 好友中转服务。v2 客户端先接收一次性随机挑战，再使用 Ed25519 设备私钥完成签名认证。服务器根据公钥指纹生成设备编号，并在转发消息时填写真实发送者。

## 部署（Ubuntu）

```bash
cd /home/ubuntu/bongocat/server/deploy
sudo bash install.sh
```

安装脚本会完成以下操作：

- 缺少 Node.js 时安装 Node.js 22
- 创建专用系统用户 `bongocat`
- 复制服务端文件并安装生产依赖
- 保留已有 `.env` 值，只补充缺失的新配置
- 创建 `/var/lib/bongocat-relay` 数据目录并设置权限
- 注册、启动并检查 systemd 服务

旧版本升级后，请检查已有的 `HOST` 和 `REQUIRE_TLS` 值。安装脚本不会覆盖人为设置过的值。

## TLS 与反向代理

服务默认监听 `127.0.0.1:3721`。公网部署应在反向代理终止 TLS，只开放代理的 443 端口，不要把明文 WebSocket 端口直接暴露给公网。

单层 Nginx 代理示例：

```nginx
location / {
    proxy_pass http://127.0.0.1:3721;
    proxy_http_version 1.1;
    proxy_set_header Upgrade $http_upgrade;
    proxy_set_header Connection "upgrade";
    proxy_set_header Host $host;
    proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
    proxy_set_header X-Forwarded-Proto $scheme;
}
```

`TRUST_PROXY_HOPS` 表示服务端前面由自己控制的反向代理层数。单层 Nginx 使用 `1`，两层可信代理使用 `2`。直接暴露服务时设为 `0`。该值大于零后，连接限流、认证封禁和 `REQUIRE_TLS` 才会读取代理传入的转发头。

不要无条件信任任意客户端提交的 `X-Forwarded-For` 或 `X-Forwarded-Proto`。如果代理层数配置错误，应修正配置或限制服务监听地址与防火墙。

## 配置

`/opt/bongocat-relay/server/.env`：

```env
PORT=3721
HOST=127.0.0.1
DATA_FILE=/var/lib/bongocat-relay/relationships.json
REQUIRE_TLS=1
TRUST_PROXY_HOPS=1
PERSIST_DELAY_MS=500
MAX_BUFFERED_BYTES=1048576
MAX_ROOMS=500
MAX_CLIENTS_PER_ROOM=50
MAX_PAYLOAD_BYTES=65536
MESSAGES_PER_SECOND=10
MESSAGE_BURST=30
MAX_CONNECTIONS=10000
MAX_PENDING_CONNECTIONS=500
```

`MAX_BUFFERED_BYTES` 是单个 WebSocket 连接允许积压的发送数据上限。慢客户端超过上限后会被终止，避免其发送队列无限占用服务器内存。

`MAX_CONNECTIONS` 限制服务器同时保留的 WebSocket 连接总数。`MAX_PENDING_CONNECTIONS` 限制已连接但尚未完成身份认证的数量。达到任一上限时，新连接会在 WebSocket 握手阶段收到 HTTP 503。

## 关系数据

`DATA_FILE` 保存稳定设备公钥、好友、邀请和拉黑关系。在线状态和房间口令只保存在内存中。

关系操作在磁盘写入成功后才返回确认。设备首次登记、昵称变化等可以合并的数据默认等待 `PERSIST_DELAY_MS` 后批量写入。重复登录且昵称没有变化时只更新内存中的最近在线时间，不再反复重写整个文件。服务收到 `SIGTERM` 或 `SIGINT` 时会写完待保存的数据后再退出。

文件使用临时文件、同步写入和原子替换。文件损坏时服务拒绝启动，避免静默丢失身份与关系。

## 协议与兼容

- v2 地址只有 `/ws?v=2`。首条服务端消息为 `challenge`，客户端随后提交 `authenticate`，签名覆盖挑战、设备公钥指纹、房间编号、房间口令摘要和昵称。
- 房间邀请关系用于首次建立好友关系。认证后的同房间设备会保存为双向好友。好友邀请、接受、移除、拉黑和解封另有协议消息。
- 所有转发消息的 `from_client_id` 都由服务器填充。客户端在消息体中提交的发送者字段会被忽略。
- 旧客户端仍可通过 `/ws?roomId=...&roomSecret=...` 连接。为了兼容，这条路径仍把口令放在地址中。服务器会丢弃客户端自报编号并生成临时编号。
- 单条消息上限默认为 64 KiB。连接和消息使用令牌桶限流，认证失败按真实来源地址累计限制。统计数据只接受非负、有限的整数。

## 健康检查与测试

```bash
curl http://127.0.0.1:3721/health
npm test
```

客户端服务器地址填写公网 HTTPS 根地址，例如 `https://relay.example.com`。客户端会自行连接 `/ws?v=2`。
