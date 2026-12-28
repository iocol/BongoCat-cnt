# BongoCat relay server（协议 v2）

WebSocket 好友中转服务。v2 客户端不再把房间口令、昵称或自报编号放进连接地址，而是先接收一次性随机挑战，再使用 Ed25519 设备私钥完成签名认证。服务器根据公钥指纹生成设备编号，并在转发消息时填写真实发送者。

## 部署（Ubuntu）

```bash
cd /home/ubuntu/bongocat/server/deploy
sudo bash install.sh
```

脚本会安装 Node.js、复制到 `/opt/bongocat-relay`、创建服务并启动。部署前确认 systemd 运行用户对 `DATA_FILE` 所在目录有写权限，否则关系文件无法持久保存。

## 必需的加密入口

非本机客户端只接受 `https://` 或 `wss://` 服务器地址。公网部署应在反向代理处终止 TLS，让代理把 HTTPS 请求转发到本机 WebSocket 服务，并设置：

```env
REQUIRE_TLS=1
```

反向代理必须传入 `X-Forwarded-Proto: https`。只开放反向代理的 443 端口，不要把明文 WebSocket 端口直接暴露给公网。本机 `localhost`、`127.0.0.1`、`::1` 调试时允许明文。

## 配置

`/opt/bongocat-relay/server/.env`：

```env
PORT=3721
HOST=127.0.0.1
DATA_FILE=/var/lib/bongocat-relay/relationships.json
REQUIRE_TLS=1
MAX_ROOMS=500
MAX_CLIENTS_PER_ROOM=50
MAX_PAYLOAD_BYTES=65536
MESSAGES_PER_SECOND=10
MESSAGE_BURST=30
```

`DATA_FILE` 原子保存稳定设备公钥、好友、邀请和拉黑关系。在线状态与房间口令只保存在内存中。文件损坏时服务拒绝启动，避免静默丢失身份与关系。

## 协议与兼容

- v2 地址只有 `/ws?v=2`。首条服务端消息为 `challenge`，客户端随后提交 `authenticate`，签名覆盖挑战、设备公钥指纹、房间编号、房间口令摘要和昵称。
- 房间邀请关系用于首次建立好友关系。认证后的同房间设备会保存为双向好友；好友邀请、接受、移除、拉黑和解封另有协议消息。
- 所有转发消息的 `from_client_id` 都由服务器填充。客户端在消息体中提交的发送者字段会被忽略。
- 旧客户端仍可通过 `/ws?roomId=...&roomSecret=...` 连接。为了兼容，这条路径仍把口令放在地址中；服务器会丢弃客户端自报编号并生成临时编号，也不能把它视为已验证设备。升级后的客户端直接切到 v2。
- 单条消息上限默认为 64 KiB；连接和消息使用令牌桶限流，认证失败按来源地址累计限制。统计数据只接受非负、有限的整数。

## 健康检查与测试

```bash
curl http://127.0.0.1:3721/health
npm test
```

客户端服务器地址填写公网 HTTPS 根地址，例如 `https://relay.example.com`。客户端会自行连接 `/ws?v=2`。
