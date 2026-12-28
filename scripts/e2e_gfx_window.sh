#!/usr/bin/env bash
# Live X11 e2e for the desktop window host (gfx2d): launch stepcore-window with
# breakout.wasm, focus the window, send keys through XTEST, capture a window
# screenshot with `import`, press Escape and require a clean exit.
# Usage: scripts/e2e_gfx_window.sh [stepcore-window-bin] [app-wasm] [screenshot-out]
set -u

BIN="${1:-./target/release/stepcore-window}"
APP="${2:-dist/breakout.wasm}"
SHOT="${3:-docs/shots/breakout-window.png}"
if [ ! -x "$BIN" ]; then
  echo "window binary not found: $BIN (cargo build --release -p stepcore-window)" >&2
  exit 2
fi
if [ ! -f "$APP" ]; then
  echo "app not found: $APP (bash tools/build-apps.sh)" >&2
  exit 2
fi
if ! command -v xdotool >/dev/null || ! command -v import >/dev/null; then
  echo "xdotool and ImageMagick import are required" >&2
  exit 2
fi

TMP="$(mktemp -d)"
WPID=""
cleanup() {
  rm -rf "$TMP"
  if [ -n "$WPID" ] && kill -0 "$WPID" 2>/dev/null; then kill "$WPID" 2>/dev/null; fi
}
trap cleanup EXIT

"$BIN" "$APP" --sandbox "$TMP/sb" > "$TMP/out.log" 2>&1 &
WPID=$!

WID=""
for _ in $(seq 1 60); do
  WID="$(xdotool search --onlyvisible --name "StepCore" 2>/dev/null | head -1)"
  [ -n "$WID" ] && break
  sleep 0.2
done
if [ -z "$WID" ]; then
  echo "FAIL: window not found"
  cat "$TMP/out.log"
  exit 1
fi

# Cinnamon/muffin can steal X focus: activate, verify, retry.
focused=0
for _ in $(seq 1 10); do
  xdotool windowactivate --sync "$WID" 2>/dev/null || true
  sleep 0.2
  if [ "$(xdotool getwindowfocus 2>/dev/null)" = "$WID" ]; then
    focused=1
    break
  fi
  xdotool windowfocus --sync "$WID" 2>/dev/null || true
  sleep 0.2
  if [ "$(xdotool getwindowfocus 2>/dev/null)" = "$WID" ]; then
    focused=1
    break
  fi
  sleep 0.3
done
if [ "$focused" -ne 1 ]; then
  echo "FAIL: could not focus the StepCore window (Cinnamon focus stealing?)"
  cat "$TMP/out.log"
  exit 1
fi
sleep 0.5

# XTEST keys (xdotool key --window is XSendEvent and winit ignores it)
xdotool key --delay 60 Right
sleep 0.15
xdotool key --delay 60 Right
sleep 0.15
xdotool key --delay 60 Left
sleep 0.4

# screenshot the live window (import from ImageMagick)
if ! import -window "$WID" "$TMP/window.png" 2>"$TMP/import.err"; then
  echo "WARN: import -window failed: $(cat "$TMP/import.err")"
fi
sleep 0.2

xdotool key --delay 80 Escape
for _ in $(seq 1 50); do
  kill -0 "$WPID" 2>/dev/null || break
  sleep 0.1
done
if kill -0 "$WPID" 2>/dev/null; then
  echo "FAIL: window host did not exit after Escape"
  cat "$TMP/out.log"
  exit 1
fi
wait "$WPID"
RC=$?
echo "--- window host output ---"
cat "$TMP/out.log"
echo "window=$WID rc=$RC"

if [ "$RC" -ne 0 ]; then
  echo "FAIL: window host exited with $RC"
  exit 1
fi
if ! grep -q "exit=Some(0)" "$TMP/out.log"; then
  echo "FAIL: expected clean app exit (exit=Some(0))"
  exit 1
fi
if ! grep -qE "frames_presented=[1-9]" "$TMP/out.log"; then
  echo "FAIL: no frames presented"
  exit 1
fi
if [ -s "$TMP/window.png" ]; then
  mkdir -p "$(dirname "$SHOT")"
  cp "$TMP/window.png" "$SHOT"
  echo "screenshot: $SHOT ($(identify -format '%wx%h' "$SHOT" 2>/dev/null || echo '?'))"
else
  echo "WARN: no window screenshot captured (import -window produced nothing)"
fi
echo "PASS window e2e (keys delivered through XTEST, Escape exited cleanly)"
