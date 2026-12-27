#!/bin/sh
# Install the hidraw-keepalive binary and systemd unit.
# Usage: sudo ./install.sh [path-to-binary]
set -eu

if [ "$(id -u)" -ne 0 ]; then
    echo "error: install.sh must be run as root (use sudo)" >&2
    exit 1
fi

if ! command -v systemctl >/dev/null 2>&1; then
    echo "error: systemctl not found; this installer supports systemd only" >&2
    exit 1
fi

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)

if [ "$#" -ge 1 ]; then
    BIN=$1
elif [ -x "$SCRIPT_DIR/target/release/hidraw-keepalive" ]; then
    BIN="$SCRIPT_DIR/target/release/hidraw-keepalive"
elif [ -x "$SCRIPT_DIR/hidraw-keepalive" ]; then
    BIN="$SCRIPT_DIR/hidraw-keepalive"
else
    echo "error: hidraw-keepalive binary not found." >&2
    echo "Build it with 'cargo build --release' or pass the binary path as the first argument." >&2
    exit 1
fi

if [ ! -x "$BIN" ]; then
    echo "error: binary is not executable: $BIN" >&2
    exit 1
fi

if [ -f "$SCRIPT_DIR/packaging/hidraw-keepalive.service" ]; then
    UNIT="$SCRIPT_DIR/packaging/hidraw-keepalive.service"
elif [ -f "$SCRIPT_DIR/hidraw-keepalive.service" ]; then
    UNIT="$SCRIPT_DIR/hidraw-keepalive.service"
else
    echo "error: hidraw-keepalive.service not found next to install.sh" >&2
    exit 1
fi

install -Dm755 "$BIN" /usr/local/bin/hidraw-keepalive
install -Dm644 "$UNIT" /etc/systemd/system/hidraw-keepalive.service

systemctl daemon-reload
systemctl enable --now hidraw-keepalive.service

echo "hidraw-keepalive installed."
echo
/usr/local/bin/hidraw-keepalive check || true
echo
if systemctl is-active --quiet hidraw-keepalive.service; then
    echo "Service is active."
else
    echo "Warning: service is not active. Check: journalctl -u hidraw-keepalive -n 50 --no-pager" >&2
    exit 1
fi
echo "Verify state with: hidraw-keepalive status"
