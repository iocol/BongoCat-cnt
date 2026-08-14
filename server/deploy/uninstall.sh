#!/usr/bin/env bash
set -euo pipefail

APP_NAME="bongocat-relay"
INSTALL_DIR="/opt/${APP_NAME}"
SERVICE_FILE="/etc/systemd/system/${APP_NAME}.service"

if [ "$(id -u)" -ne 0 ]; then
  echo "Please run as root: sudo bash uninstall.sh"
  exit 1
fi

systemctl disable --now "${APP_NAME}" || true
rm -f "${SERVICE_FILE}"
systemctl daemon-reload || true
rm -rf "${INSTALL_DIR}"
echo "removed ${APP_NAME}"
