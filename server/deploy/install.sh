#!/usr/bin/env bash
set -euo pipefail

APP_NAME="bongocat-relay"
INSTALL_DIR="/opt/${APP_NAME}"
SERVICE_FILE="/etc/systemd/system/${APP_NAME}.service"
PORT="${PORT:-3721}"
DATA_FILE="${DATA_FILE:-/var/lib/bongocat-relay/relationships.json}"
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
SERVER_DIR="$(dirname "$SCRIPT_DIR")"

if [ "$(id -u)" -ne 0 ]; then
  echo "Please run as root: sudo bash install.sh"
  exit 1
fi

echo "=== Installing Node.js (if needed) ==="
if ! command -v node >/dev/null 2>&1; then
  curl -fsSL https://deb.nodesource.com/setup_20.x | bash -
  apt-get install -y nodejs
else
  echo "Node.js already installed: $(node -v)"
fi

echo "=== Copying server files to ${INSTALL_DIR} ==="
mkdir -p "${INSTALL_DIR}/server"
cp -a "${SERVER_DIR}/." "${INSTALL_DIR}/server/"

echo "=== Creating .env (if missing) ==="
if [ ! -f "${INSTALL_DIR}/server/.env" ]; then
  cat > "${INSTALL_DIR}/server/.env" <<EOF
PORT=${PORT}
HOST=127.0.0.1
DATA_FILE=${DATA_FILE}
REQUIRE_TLS=1
MAX_ROOMS=500
MAX_CLIENTS_PER_ROOM=50
MAX_PAYLOAD_BYTES=65536
MESSAGES_PER_SECOND=10
MESSAGE_BURST=30
EOF
  echo "Created ${INSTALL_DIR}/server/.env"
else
  echo ".env already exists, skipping"
fi

echo "=== Creating systemd service ==="
cat > "${SERVICE_FILE}" <<EOF
[Unit]
Description=BongoCat relay server
After=network.target

[Service]
Type=simple
WorkingDirectory=${INSTALL_DIR}/server
ExecStart=$(command -v node) src/index.js
Restart=always
RestartSec=2
EnvironmentFile=${INSTALL_DIR}/server/.env
StateDirectory=bongocat-relay
LimitNOFILE=65535

[Install]
WantedBy=multi-user.target
EOF

echo "=== Starting service ==="
systemctl daemon-reload
systemctl enable "${APP_NAME}"
systemctl restart "${APP_NAME}"
echo ""
echo "=== Service status ==="
systemctl status "${APP_NAME}" --no-pager
echo ""
echo "=== Health check ==="
sleep 1
curl -s http://127.0.0.1:${PORT}/health || echo "health check failed"
echo ""
echo "=== Done! ==="
