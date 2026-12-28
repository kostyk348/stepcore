#!/usr/bin/env bash
# Build the StepCore SDK apps into dist/*.wasm + dist/*.manifest.json.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CC="${CC:-clang}"
NM="${NM:-llvm-nm}"
RES_INC="$("$CC" -print-resource-dir)/include"
OUT="$ROOT/dist"

mkdir -p "$OUT"

COMMON=(
  --target=wasm32
  -mcpu=mvp
  -nostdlib
  -nostdinc
  -isystem "$RES_INC"
  -O2
  -ffreestanding
  -fno-builtin
  -Wl,--no-entry
  -Wl,--export-memory
  -Wl,-z,stack-size=65536
)

echo "[build] hello-step (step-core, no libc, no imports)"
"$CC" "${COMMON[@]}" \
  -I "$ROOT/sdk/step-sdk" \
  -Wl,--export=step \
  -Wl,--export=sc_in_buf \
  -Wl,--export=sc_state_buf \
  -Wl,--max-memory=4194304 \
  -o "$OUT/hello-step.wasm" \
  "$ROOT/apps/hello-step/hello_step.c"

echo "[build] kilo (posix, libc shim)"
"$CC" "${COMMON[@]}" \
  -isystem "$ROOT/sdk/include" \
  -I "$ROOT/sdk/include" \
  -Wl,--export=_start \
  -Wl,--export=sc_args_buf \
  -Wl,--max-memory=16777216 \
  -o "$OUT/kilo.wasm" \
  "$ROOT/sdk/libc-shim/crt0.c" \
  "$ROOT/sdk/libc-shim/shim.c" \
  "$ROOT/apps/kilo/vendor/kilo.c"

echo "[build] game2048 (posix, libc shim)"
"$CC" "${COMMON[@]}" \
  -isystem "$ROOT/sdk/include" \
  -I "$ROOT/sdk/include" \
  -Wl,--export=_start \
  -Wl,--export=sc_args_buf \
  -Wl,--max-memory=16777216 \
  -o "$OUT/game2048.wasm" \
  "$ROOT/sdk/libc-shim/crt0.c" \
  "$ROOT/sdk/libc-shim/shim.c" \
  "$ROOT/apps/game2048/vendor/2048.c"

# Manifests (docs/ABI.md section 5). Unknown fields are rejected by the host,
# so only the normative field set is emitted.
cat > "$OUT/hello-step.manifest.json" <<'EOF'
{
  "name": "hello-step",
  "version": "0.1.0",
  "abi": "1.0",
  "personality": "step",
  "entry": "dist/hello-step.wasm",
  "profiles": ["core"],
  "optional_profiles": [],
  "allow_paths": ["."],
  "allow_net": [],
  "budget": { "mem_bytes": 4194304, "step_us": 1000 }
}
EOF

cat > "$OUT/kilo.manifest.json" <<'EOF'
{
  "name": "kilo",
  "version": "0.1.0",
  "abi": "1.0",
  "personality": "posix",
  "entry": "dist/kilo.wasm",
  "profiles": ["core"],
  "optional_profiles": [],
  "allow_paths": ["."],
  "allow_net": [],
  "budget": { "mem_bytes": 16777216, "step_us": 16000 }
}
EOF

cat > "$OUT/game2048.manifest.json" <<'EOF'
{
  "name": "game2048",
  "version": "0.1.0",
  "abi": "1.0",
  "personality": "posix",
  "entry": "dist/game2048.wasm",
  "profiles": ["core"],
  "optional_profiles": [],
  "allow_paths": ["."],
  "allow_net": [],
  "budget": { "mem_bytes": 16777216, "step_us": 16000 }
}
EOF

# Hard check: hello-step imports nothing; posix apps import only sc.sys.
if command -v "$NM" >/dev/null 2>&1; then
  hello_undef="$("$NM" "$OUT/hello-step.wasm" | awk '$1 == "U" {print $2}')"
  if [ -n "$hello_undef" ]; then
    echo "error: hello-step has unresolved imports: $hello_undef" >&2
    exit 1
  fi
  for app in kilo game2048; do
    undef="$("$NM" "$OUT/$app.wasm" | awk '$1 == "U" {print $2}')"
    if [ "$undef" != "sc_sys" ]; then
      echo "error: $app imports '$undef' (expected only sc_sys)" >&2
      exit 1
    fi
  done
fi

for f in "$OUT/hello-step.wasm" "$OUT/kilo.wasm" "$OUT/game2048.wasm" \
         "$OUT/hello-step.manifest.json" "$OUT/kilo.manifest.json" "$OUT/game2048.manifest.json"; do
  echo "[ok] $f ($(wc -c < "$f") bytes)"
done
