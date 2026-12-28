#!/usr/bin/env bash
# Rebuild the committed .wasm test fixtures from fixtures/*.c.
# Requires clang with a wasm32 target and wasm-ld; tests themselves do NOT need clang.
set -euo pipefail
cd "$(dirname "$0")"

CLANG="${CLANG:-clang}"
OUT="tests/fixtures"
mkdir -p "$OUT"

COMMON=(--target=wasm32 -nostdlib -O2 -Wl,--no-entry -Wl,--allow-undefined)
# Note: wasm-ld strips nothing; we specify exports explicitly per function in C
# via __attribute__((export_name("..."))) and also pass --export-all so static
# helpers referenced by the table are kept.
CFLAGS=(--target=wasm32 -nostdlib -O2)

compile() {
  local name="$1"; shift
  "$CLANG" "${CFLAGS[@]}" "$@" "fixtures/$name.c" -o "$OUT/$name.wasm" \
    -Wl,--no-entry -Wl,--allow-undefined
  echo "built $OUT/$name.wasm ($(wc -c < "$OUT/$name.wasm") bytes)"
}

compile arith
compile globals
compile indirect
compile bulk
compile import_ret
compile import_suspend
compile traps
compile memory -Wl,--initial-memory=131072 -Wl,--max-memory=262144
