#!/usr/bin/env bash
# Starts the app from the built .dmg and saves a screenshot to <dist>/smoke/.
# Fails when the app exits early.
set -euo pipefail
. "$(dirname "${BASH_SOURCE[0]}")/../common.sh"
mkdir -p "$OUT/smoke"
mnt="$(mktemp -d)"
hdiutil attach "$OUT/$BIN_NAME-$VERSION-universal.dmg" -mountpoint "$mnt" -nobrowse -readonly
pid=""
trap '[ -z "$pid" ] || kill "$pid" 2>/dev/null || true; hdiutil detach "$mnt" -force >/dev/null' EXIT
lipo -archs "$mnt/$APP_NAME.app/Contents/MacOS/$BIN_NAME"
bash "$PACKAGING/smoke-reader.sh" "$ROOT/crates/docread/tests/files/s_a_gut.pdf" "$mnt/$APP_NAME.app/Contents/MacOS/$BIN_NAME"
"$mnt/$APP_NAME.app/Contents/MacOS/$BIN_NAME" >"$OUT/smoke/macos.log" 2>&1 &
pid=$!
for _ in $(seq 20); do
  sleep 1
  kill -0 "$pid" 2>/dev/null || { echo "the app exited"; cat "$OUT/smoke/macos.log"; exit 1; }
done
screencapture -x "$OUT/smoke/macos.png" || echo "no screenshot (screen recording not allowed)"
echo OK
