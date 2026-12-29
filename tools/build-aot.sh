#!/usr/bin/env bash
# Build the AOT image cache: dist/*.wasm -> dist/aot/<app>[.so|.dll|.dylib]
# plus a metadata sidecar <image>.aot (wasm FNV-1a 64 hash, length, transpiler
# version). An image whose sidecar still matches the wasm and the transpiler
# version is skipped (see `stepcore aot --cache`).
#
# Usage: tools/build-aot.sh [CACHE_DIR]      (default: dist/aot)
# Needs a stepcore binary:  cargo build --release -p stepcore-cli
# A C compiler (STEPCORE_CC, or gcc/cc/clang) is only needed when an image is
# actually rebuilt.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
if command -v cygpath >/dev/null 2>&1; then
  ROOT="$(cygpath -m "$ROOT")"
fi

BIN="${STEPCORE_BIN:-}"
if [ -z "$BIN" ]; then
  for c in "$ROOT/target/release/stepcore" "$ROOT/target/release/stepcore.exe" \
           "$ROOT/target/debug/stepcore" "$ROOT/target/debug/stepcore.exe"; do
    if [ -x "$c" ]; then
      BIN="$c"
      break
    fi
  done
fi
if [ -z "$BIN" ] || [ ! -x "$BIN" ]; then
  echo "error: stepcore binary not found — run 'cargo build --release -p stepcore-cli' first" >&2
  exit 1
fi

CACHE="${1:-$ROOT/dist/aot}"
mkdir -p "$CACHE"

n=0
for wasm in "$ROOT"/dist/*.wasm; do
  [ -e "$wasm" ] || continue
  "$BIN" aot "$wasm" --cache "$CACHE"
  n=$((n + 1))
done
echo "[aot] cache $CACHE: $n module(s)"
