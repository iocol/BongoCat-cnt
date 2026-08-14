# BongoCat relay server (Ubuntu 部署)

最小 WebSocket 中转服务，适合 512MB 低配 Ubuntu 直接运行。

## 1) 上传目录
把整个项目（含 `server/`）上传到 Ubuntu，例如 `/home/ubuntu/bongocat`。

## 2) 一键部署（推荐）
```bash
cd /home/ubuntu/bongocat/server/deploy
sudo bash install.sh
```

脚本会自动：
- 安装 Node.js 20
- 复制到 `/opt/bongocat-relay`
- 创建 `.env`
- 注册并启动 systemd 服务

## 3) 验证服务
```bash
systemctl status bongocat-relay
curl http://127.0.0.1:3721/health
```

## 4) 常用命令
```bash
sudo systemctl restart bongocat-relay
sudo systemctl stop bongocat-relay
sudo journalctl -u bongocat-relay -f
```

## 5) 配置（可选）
编辑 `/opt/bongocat-relay/server/.env`：
```env
PORT=3721
MAX_ROOMS=500
MAX_CLIENTS_PER_ROOM=50
```
改完重启服务：
```bash
sudo systemctl restart bongocat-relay
```

## 6) 连接地址（示例）
ws://你的服务器公网IP:3721/ws?roomId=test-room&roomSecret=secret123&nickname=PlayerA
