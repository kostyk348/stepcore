#!/usr/bin/env bash
# Build the StepCore SDK apps into dist/*.wasm + dist/*.manifest.json.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# On Windows (MSYS) native compilers cannot open /c/... paths; use C:/... form.
if command -v cygpath >/dev/null 2>&1; then
  ROOT="$(cygpath -m "$ROOT")"
fi
BUILD_AOT=0
for a in "$@"; do
  case "$a" in
    --aot) BUILD_AOT=1 ;;
    *) echo "usage: tools/build-apps.sh [--aot]   (--aot also builds the dist/aot cache)" >&2; exit 2 ;;
  esac
done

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
  -Wl,--strip-debug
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

echo "[build] breakout (step-core, gfx2d)"
"$CC" "${COMMON[@]}" \
  -I "$ROOT/sdk/step-sdk" \
  -I "$ROOT/sdk/gfx2d" \
  -Wl,--export=step \
  -Wl,--export=sc_in_buf \
  -Wl,--export=sc_state_buf \
  -Wl,--max-memory=8388608 \
  -o "$OUT/breakout.wasm" \
  "$ROOT/apps/breakout/breakout.c"

echo "[build] mandel (step-core, gfx2d)"
"$CC" "${COMMON[@]}" \
  -I "$ROOT/sdk/step-sdk" \
  -I "$ROOT/sdk/gfx2d" \
  -Wl,--export=step \
  -Wl,--export=sc_in_buf \
  -Wl,--export=sc_state_buf \
  -Wl,--max-memory=8388608 \
  -o "$OUT/mandel.wasm" \
  "$ROOT/apps/mandel/mandel.c"

echo "[build] spout (posix, SDL 1.2 shim over gfx2d; upstream Kuni/alekmaul, unmodified)"
"$CC" "${COMMON[@]}" \
  -isystem "$ROOT/sdk/include" \
  -I "$ROOT/sdk/include" \
  -I "$ROOT/sdk/sdl-shim" \
  -include "$ROOT/apps/spout/compat.h" \
  -Wl,--export=_start \
  -Wl,--export=sc_args_buf \
  -Wl,--max-memory=16777216 \
  -o "$OUT/spout.wasm" \
  "$ROOT/sdk/libc-shim/crt0.c" \
  "$ROOT/sdk/libc-shim/shim.c" \
  "$ROOT/sdk/libc-shim/math.c" \
  "$ROOT/sdk/sdl-shim/sdl.c" \
  "$ROOT/apps/spout/vendor/piece.c" \
  "$ROOT/apps/spout/vendor/spout.c"

echo "[build] sopwith (posix, SDL 1.2 shim over gfx2d, 8bpp palettes; upstream fragglet/sdl-sopwith 1.8.4, unmodified)"
SOPW_SRC=("$ROOT/apps/sopwith/vendor/src"/*.c)
SOPW_FILES=()
for f in "${SOPW_SRC[@]}"; do
  case "$(basename "$f")" in
    vid_vga.c) ;;                       # DOS-only VGA backend
    *) SOPW_FILES+=("$f") ;;
  esac
done
"$CC" "${COMMON[@]}" \
  -isystem "$ROOT/sdk/include" \
  -I "$ROOT/sdk/include" \
  -I "$ROOT/sdk/sdl-shim" \
  -I "$ROOT/apps/sopwith" \
  -I "$ROOT/apps/sopwith/vendor/src" \
  -I "$ROOT/apps/sopwith/vendor/src/sdl" \
  -Wl,--export=_start \
  -Wl,--export=sc_args_buf \
  -Wl,--max-memory=16777216 \
  -o "$OUT/sopwith.wasm" \
  "$ROOT/sdk/libc-shim/crt0.c" \
  "$ROOT/sdk/libc-shim/shim.c" \
  "$ROOT/sdk/libc-shim/math.c" \
  "$ROOT/sdk/sdl-shim/sdl.c" \
  "$ROOT/apps/sopwith/pcsound_stub.c" \
  "${SOPW_FILES[@]}" \
  "$ROOT/apps/sopwith/vendor/src/sdl/video.c" \
  "$ROOT/apps/sopwith/vendor/src/sdl/timer.c"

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

cat > "$OUT/breakout.manifest.json" <<'EOF'
{
  "name": "breakout",
  "version": "0.1.0",
  "abi": "1.0",
  "personality": "step",
  "entry": "dist/breakout.wasm",
  "profiles": ["core", "gfx2d"],
  "optional_profiles": [],
  "allow_paths": ["."],
  "allow_net": [],
  "budget": { "mem_bytes": 8388608, "step_us": 16000 }
}
EOF

cat > "$OUT/mandel.manifest.json" <<'EOF'
{
  "name": "mandel",
  "version": "0.1.0",
  "abi": "1.0",
  "personality": "step",
  "entry": "dist/mandel.wasm",
  "profiles": ["core", "gfx2d"],
  "optional_profiles": [],
  "allow_paths": ["."],
  "allow_net": [],
  "budget": { "mem_bytes": 8388608, "step_us": 16000 }
}
EOF

cat > "$OUT/spout.manifest.json" <<'EOF'
{
  "name": "spout",
  "version": "0.1.0",
  "abi": "1.0",
  "personality": "posix",
  "entry": "dist/spout.wasm",
  "profiles": ["core", "gfx2d"],
  "optional_profiles": [],
  "allow_paths": ["."],
  "allow_net": [],
  "budget": { "mem_bytes": 16777216, "step_us": 16000 }
}
EOF

cat > "$OUT/sopwith.manifest.json" <<'EOF'
{
  "name": "sopwith",
  "version": "0.1.0",
  "abi": "1.0",
  "personality": "posix",
  "entry": "dist/sopwith.wasm",
  "profiles": ["core", "gfx2d"],
  "optional_profiles": [],
  "allow_paths": ["."],
  "allow_net": [],
  "budget": { "mem_bytes": 16777216, "step_us": 16000 }
}
EOF

# Hard check: step cores import nothing; posix apps import only sc.sys.
if command -v "$NM" >/dev/null 2>&1; then
  for app in hello-step breakout mandel; do
    undef="$("$NM" "$OUT/$app.wasm" | awk '$1 == "U" {print $2}')"
    if [ -n "$undef" ]; then
      echo "error: $app has unresolved imports: $undef" >&2
      exit 1
    fi
  done
  for app in kilo game2048 spout; do
    undef="$("$NM" "$OUT/$app.wasm" | awk '$1 == "U" {print $2}')"
    if [ "$undef" != "sc_sys" ]; then
      echo "error: $app imports '$undef' (expected only sc_sys)" >&2
      exit 1
    fi
  done
fi

for f in "$OUT/hello-step.wasm" "$OUT/kilo.wasm" "$OUT/game2048.wasm" \
         "$OUT/breakout.wasm" "$OUT/mandel.wasm" "$OUT/spout.wasm" "$OUT/sopwith.wasm" \
         "$OUT/hello-step.manifest.json" "$OUT/kilo.manifest.json" \
         "$OUT/game2048.manifest.json" "$OUT/breakout.manifest.json" \
         "$OUT/mandel.manifest.json" "$OUT/spout.manifest.json" "$OUT/sopwith.manifest.json"; do
  echo "[ok] $f ($(wc -c < "$f") bytes)"
done

if [ "$BUILD_AOT" = 1 ]; then
  echo "[build] AOT cache (dist/aot)"
  STEPCORE_BIN="${STEPCORE_BIN:-}" bash "$ROOT/tools/build-aot.sh" "$OUT/aot"
fi
