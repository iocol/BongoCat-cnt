#!/usr/bin/env bash
set -euo pipefail

APP_NAME="bongocat-relay"
INSTALL_DIR="/opt/${APP_NAME}"
SERVICE_FILE="/etc/systemd/system/${APP_NAME}.service"
SERVICE_USER="${SERVICE_USER:-bongocat}"
SERVICE_GROUP="${SERVICE_GROUP:-${SERVICE_USER}}"
PORT="${PORT:-3721}"
DATA_FILE_REQUESTED="${DATA_FILE:-}"
DATA_FILE="${DATA_FILE_REQUESTED:-/var/lib/bongocat-relay/relationships.json}"
DATA_DIR="$(dirname "${DATA_FILE}")"
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
SERVER_DIR="$(dirname "${SCRIPT_DIR}")"
ENV_FILE="${INSTALL_DIR}/server/.env"
ENV_BACKUP=""

cleanup() {
  if [ -n "${ENV_BACKUP}" ]; then
    cp -p "${ENV_BACKUP}" "${ENV_FILE}" 2>/dev/null || true
    rm -f "${ENV_BACKUP}"
  fi
}
trap cleanup EXIT

if [ "$(id -u)" -ne 0 ]; then
  echo "Please run as root: sudo bash install.sh"
  exit 1
fi

echo "=== Checking Node.js ==="
NODE_MAJOR="$(node -p 'Number(process.versions.node.split(".")[0])' 2>/dev/null || printf '0')"
if [ "${NODE_MAJOR}" -lt 22 ]; then
  curl -fsSL https://deb.nodesource.com/setup_22.x | bash -
  apt-get install -y nodejs
else
  echo "Node.js already installed: $(node -v)"
fi

echo "=== Copying server files to ${INSTALL_DIR} ==="
mkdir -p "${INSTALL_DIR}/server"
if [ -f "${ENV_FILE}" ]; then
  ENV_BACKUP="$(mktemp)"
  cp -p "${ENV_FILE}" "${ENV_BACKUP}"
fi
cp -a "${SERVER_DIR}/." "${INSTALL_DIR}/server/"
if [ -n "${ENV_BACKUP}" ]; then
  mv -f "${ENV_BACKUP}" "${ENV_FILE}"
  ENV_BACKUP=""
fi
rm -rf "${INSTALL_DIR}/server/node_modules"
chown -R root:root "${INSTALL_DIR}/server"
chmod -R u=rwX,go=rX "${INSTALL_DIR}/server"
if [ -f "${ENV_FILE}" ]; then
  chmod 0600 "${ENV_FILE}"
fi

echo "=== Installing production dependencies ==="
if command -v corepack >/dev/null 2>&1; then
  (
    cd "${INSTALL_DIR}/server"
    COREPACK_ENABLE_DOWNLOAD_PROMPT=0 corepack pnpm install \
      --prod \
      --frozen-lockfile \
      --ignore-scripts
  )
else
  (
    cd "${INSTALL_DIR}/server"
    npm install --omit=dev --ignore-scripts --no-audit --no-fund
  )
fi
chown -R root:root "${INSTALL_DIR}/server/node_modules"
chmod -R u=rwX,go=rX "${INSTALL_DIR}/server/node_modules"

echo "=== Updating environment file ==="
touch "${ENV_FILE}"
chmod 0600 "${ENV_FILE}"
chown root:root "${ENV_FILE}"
if [ -z "${DATA_FILE_REQUESTED}" ]; then
  EXISTING_DATA_FILE="$(sed -n 's/^DATA_FILE=//p' "${ENV_FILE}" | tail -n 1)"
  if [ -n "${EXISTING_DATA_FILE}" ]; then
    DATA_FILE="${EXISTING_DATA_FILE}"
    DATA_DIR="$(dirname "${DATA_FILE}")"
  fi
fi
ensure_env() {
  local key="$1"
  local value="$2"
  if ! grep -q "^${key}=" "${ENV_FILE}"; then
    printf '%s=%s\n' "${key}" "${value}" >> "${ENV_FILE}"
  fi
}
ensure_env PORT "${PORT}"
ensure_env HOST "127.0.0.1"
ensure_env DATA_FILE "${DATA_FILE}"
ensure_env REQUIRE_TLS "1"
ensure_env TRUST_PROXY_HOPS "1"
ensure_env PERSIST_DELAY_MS "500"
ensure_env MAX_BUFFERED_BYTES "1048576"
ensure_env MAX_ROOMS "500"
ensure_env MAX_CLIENTS_PER_ROOM "50"
ensure_env MAX_PAYLOAD_BYTES "65536"
ensure_env MESSAGES_PER_SECOND "10"
ensure_env MESSAGE_BURST "30"
ensure_env MAX_CONNECTIONS "10000"
ensure_env MAX_PENDING_CONNECTIONS "500"

EFFECTIVE_PORT="$(sed -n 's/^PORT=//p' "${ENV_FILE}" | tail -n 1)"
if [[ ! "${EFFECTIVE_PORT}" =~ ^[0-9]+$ ]]; then
  EFFECTIVE_PORT="${PORT}"
fi

echo "=== Creating service account ==="
if ! getent group "${SERVICE_GROUP}" >/dev/null; then
  groupadd --system "${SERVICE_GROUP}"
fi
if ! id -u "${SERVICE_USER}" >/dev/null 2>&1; then
  useradd \
    --system \
    --gid "${SERVICE_GROUP}" \
    --home-dir "/var/lib/${APP_NAME}" \
    --shell /usr/sbin/nologin \
    "${SERVICE_USER}"
fi
install -d -m 0750 -o "${SERVICE_USER}" -g "${SERVICE_GROUP}" "${DATA_DIR}"

echo "=== Creating systemd service ==="
cat > "${SERVICE_FILE}" <<EOF
[Unit]
Description=BongoCat relay server
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
User=${SERVICE_USER}
Group=${SERVICE_GROUP}
WorkingDirectory=${INSTALL_DIR}/server
ExecStart=$(command -v node) src/index.js
Restart=always
RestartSec=2
EnvironmentFile=${ENV_FILE}
StateDirectory=bongocat-relay
StateDirectoryMode=0750
ReadWritePaths=${DATA_DIR}
NoNewPrivileges=true
PrivateDevices=true
PrivateTmp=true
ProtectControlGroups=true
ProtectHome=true
ProtectKernelModules=true
ProtectKernelTunables=true
ProtectSystem=strict
RestrictSUIDSGID=true
LockPersonality=true
MemoryMax=384M
TasksMax=128
LimitNOFILE=65535
UMask=0077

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
if ! curl --fail --silent --show-error "http://127.0.0.1:${EFFECTIVE_PORT}/health"; then
  echo
  echo "health check failed"
  exit 1
fi
echo ""
echo "=== Done! ==="
