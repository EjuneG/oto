#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TARGET_BIN="${HOME}/.local/bin/oto"
SKIP_BUILD=0

for arg in "$@"; do
  case "$arg" in
    --skip-build) SKIP_BUILD=1 ;;
  esac
done

if [ "$SKIP_BUILD" -eq 0 ]; then
  echo "[oto] Building frontend..."
  (cd "$ROOT_DIR" && npm run build)
  echo "[oto] Building Rust release binary..."
  (cd "$ROOT_DIR/src-tauri" && cargo build --release)
fi

SRC_BIN="$ROOT_DIR/src-tauri/target/release/oto"
if [ ! -f "$SRC_BIN" ]; then
  echo "[oto] Error: release binary not found at $SRC_BIN" >&2
  exit 1
fi

mkdir -p "$(dirname "$TARGET_BIN")"
TMP_BIN="${TARGET_BIN}.new.$$"
install -m 755 "$SRC_BIN" "$TMP_BIN"
mv -f "$TMP_BIN" "$TARGET_BIN"
echo "[oto] Installed updated binary to $TARGET_BIN"

if command -v systemctl >/dev/null 2>&1 && systemctl --user list-unit-files oto-web.service >/dev/null 2>&1; then
  systemctl --user restart oto-web.service
  STATUS="$(systemctl --user is-active oto-web.service || true)"
  echo "[oto] Restarted oto-web.service (status: $STATUS)"
fi
