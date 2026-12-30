#!/usr/bin/env bash
# Build dist/wordcraft.wasm — the real WordCraft engine (storytold/wordcraft
# v0.22.0: wordcraft-docx -> wordcraft-layout -> wordcraft-render) packed as a
# StepCore step-core module (issue #7).
#
# Needs: rustup target wasm32-unknown-unknown, network (crates.io + their
# craft-libs git dependency). The WordCraft checkout lives OUTSIDE the stepcore
# repo (_refs/wordcraft) and is cloned on first run (shallow, pinned tag).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd -W 2>/dev/null || pwd)"
REF="${WORDCRAFT_REF:-$ROOT/../_refs/wordcraft}"
TAG="${WORDCRAFT_TAG:-v0.22.0}"
OUT="$ROOT/dist"
TG="${WORDCRAFT_TARGET:-$REF/target-ss}"
# native tools (cargo.exe) need C:/... paths, not /c/...
case "$TG" in /*) TG="$(cygpath -m "$TG" 2>/dev/null || echo "$TG")" ;; esac

if [ ! -d "$REF/.git" ]; then
  echo "[wc] cloning storytold/wordcraft $TAG -> $REF"
  git clone --depth 1 --branch "$TAG" https://github.com/storytold/wordcraft "$REF"
fi
rm -rf "$REF/crates/wordcraft-stepcore"
cp -r "$ROOT/modules/wordcraft-step" "$REF/crates/wordcraft-stepcore"
rm -f "$REF/crates/wordcraft-stepcore/patch-wordcraft.py"
python "$ROOT/modules/wordcraft-step/patch-wordcraft.py" "$REF"
echo "[wc] crate copied to $REF/crates/wordcraft-stepcore"

cd "$REF"
CARGO_TARGET_DIR="$TG" \
RUSTFLAGS="${RUSTFLAGS:-} -C target-cpu=mvp -C link-arg=--max-memory=536870912" \
  cargo build -p wordcraft-stepcore --target wasm32-unknown-unknown --release

WASM="$TG/wasm32-unknown-unknown/release/wordcraft_stepcore.wasm"
[ -f "$WASM" ] || { echo "[wc] missing $WASM"; exit 1; }
mkdir -p "$OUT"
cp "$WASM" "$OUT/wordcraft.wasm"
cat > "$OUT/wordcraft.manifest.json" <<'EOF'
{
  "name": "wordcraft",
  "version": "0.1.0",
  "abi": "1.0",
  "personality": "step",
  "entry": "dist/wordcraft.wasm",
  "profiles": ["core", "gfx2d"],
  "optional_profiles": [],
  "allow_paths": ["."],
  "allow_net": [],
  "budget": { "mem_bytes": 536870912, "step_us": 7200000 }
}
EOF
ls -la "$OUT/wordcraft.wasm"
echo "[wc] OK: dist/wordcraft.wasm ($(wc -c < "$OUT/wordcraft.wasm") bytes)"
