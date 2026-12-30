#!/usr/bin/env bash
# Build Windows 98 (x86, 32-bit) StepCore host executables for a step-core app.
#
#   bash hosts/win98/build.sh dist/breakout.wasm [out.exe]
#
# Pipeline: wasm -> C (our `stepcore aot`) -> compiled with a 32-bit msvcrt
# toolchain together with the GDI host. Two builds:
#   <app>98.exe   console subsystem  (--selftest, --run-ms; prints logs)
#   <app>98w.exe  GUI subsystem      (no console window; for the VM demo)
#
# Toolchain: an i686 mingw-w64 **msvcrt** gcc (zig's windows-gnu links against
# the UCRT, which Windows 98 does not have). Get one from WinLibs
# (winlibs-i686-...-mingw-w64msvcrt-....zip) and put it at
# ../_tools/winlibs-i686/bin/gcc.exe or point WIN98_CC at gcc.exe.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && { pwd -W 2>/dev/null || pwd; })"
WASM="${1:?usage: build.sh <app.wasm> [out.exe]}"
APP="$(basename "$WASM" .wasm)"
B="$ROOT/hosts/win98/build"
mkdir -p "$B"
OUT="${2:-$B/${APP}98.exe}"

CC="${WIN98_CC:-}"
if [ -z "$CC" ]; then
  for c in "$ROOT/../_tools/winlibs-i686/bin/gcc.exe"; do
    [ -x "$c" ] && CC="$c" && break
  done
fi
if [ -z "$CC" ]; then
  echo "no i686 msvcrt gcc found (set WIN98_CC or unpack WinLibs i686 msvcrt into ../_tools/winlibs-i686)" >&2
  exit 1
fi

MAN="${WASM%.wasm}.manifest.json"
[ -f "$MAN" ] || MAN="$ROOT/dist/${APP}.manifest.json"
MEM="$(sed -n 's/.*"mem_bytes"[^0-9]*\([0-9]*\).*/\1/p' "$MAN" | head -1)"; MEM="${MEM:-8388608}"
STEP="$(sed -n 's/.*"step_us"[^0-9]*\([0-9]*\).*/\1/p' "$MAN" | head -1)"; STEP="${STEP:-16000}"
NAME="$(sed -n 's/.*"name"[^"]*"\([^"]*\)".*/\1/p' "$MAN" | head -1)"; NAME="${NAME:-$APP}"

C_OUT="$B/${APP}.aot.c"
( cd "$ROOT" && ./target/release/stepcore aot "$WASM" -o "$C_OUT" )

COMMON=(-O2 -march=i686
        "-DSC_APP_NAME=\"$NAME\""
        -DSC_MEM_BYTES="${MEM}ull" -DSC_STEP_US="${STEP}u"
        -I "$ROOT/hosts/win98")

"$CC" "${COMMON[@]}" -o "$OUT" "$ROOT/hosts/win98/sc98_host.c" "$C_OUT" -luser32 -lgdi32
python "$ROOT/hosts/win98/fix_pe98.py" "$OUT"

GUI_OUT="${OUT%98.exe}98w.exe"
if [ "$GUI_OUT" != "$OUT" ]; then
  "$CC" "${COMMON[@]}" -DSC_GUI -mwindows -o "$GUI_OUT" "$ROOT/hosts/win98/sc98_host.c" "$C_OUT" -luser32 -lgdi32
  python "$ROOT/hosts/win98/fix_pe98.py" "$GUI_OUT"
fi
ls -la "$OUT" "$GUI_OUT" 2>/dev/null || ls -la "$OUT"
echo "built $OUT (app=$NAME mem=$MEM step_us=$STEP)"
