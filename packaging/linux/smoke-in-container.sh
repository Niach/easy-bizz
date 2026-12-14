#!/usr/bin/env bash
# Runs inside a smoke.sh container: <screenshot.png> <command…>.
set -euo pipefail
shot="$1"; shift
export DISPLAY=:99 XDG_RUNTIME_DIR=/tmp/run LIBGL_ALWAYS_SOFTWARE=1
mkdir -p -m 700 "$XDG_RUNTIME_DIR"
Xvfb :99 -screen 0 1400x900x24 -nolisten tcp >/tmp/xvfb.log 2>&1 &
for _ in $(seq 50); do xwininfo -root >/dev/null 2>&1 && break; sleep 0.2; done

"$@" >/tmp/app.log 2>&1 &
app=$!
fail() { echo "FAILED: $1"; tail -40 /tmp/app.log; exit 1; }
win=""
for _ in $(seq 60); do
  kill -0 "$app" 2>/dev/null || fail "the app exited"
  win="$(xwininfo -root -tree | awk '/easy-bizz/ && $1 ~ /^0x/ { print $1; exit }')"
  [ -n "$win" ] && break
  sleep 0.5
done
[ -n "$win" ] || fail "no window after 30 s"
xprop -id "$win" WM_CLASS | tee /dev/stderr | grep -q "$APP_ID" || fail "the window's class is not $APP_ID"
# The software renderer may take a while for the first frame.
for _ in $(seq 30); do
  sleep 2
  kill -0 "$app" 2>/dev/null || fail "the app exited after opening its window"
  import -window "$win" "$shot"
  colours="$(identify -format '%k' "$shot")"
  [ "$colours" -gt 50 ] && break
done
chown "$OWNER" "$shot"
echo "window $win: $(identify -format '%wx%h' "$shot"), $colours colours"
[ "$colours" -gt 50 ] || fail "the window is empty"
echo "OK"
