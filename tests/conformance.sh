#!/usr/bin/env bash
# StepCore conformance / end-to-end checks on built console apps.
# Usage: tests/conformance.sh [path-to-stepcore-binary]
# Requires dist/ built by tools/build-apps.sh.
set -u

BIN="${1:-./target/release/stepcore}"
if [ ! -x "$BIN" ]; then
  echo "stepcore binary not found: $BIN" >&2
  exit 2
fi
if [ ! -d dist ]; then
  echo "dist/ not found — run tools/build-apps.sh first" >&2
  exit 2
fi

TMP="$(mktemp -d)"
# On Windows (MSYS) a native binary cannot open /tmp/... paths; the mixed form
# C:/... is understood by both the shell and native executables.
if command -v cygpath >/dev/null 2>&1; then
  TMP="$(cygpath -m "$TMP")"
fi
trap 'rm -rf "$TMP"' EXIT
PASS=0
FAIL=0

check() { # check NAME CONDITION-RESULT(0/1) DETAIL
  if [ "$2" -eq 0 ]; then
    echo "PASS $1"
    PASS=$((PASS + 1))
  else
    echo "FAIL $1 ($3)"
    FAIL=$((FAIL + 1))
  fi
}

# --- 1. hello-step: ABI step core -------------------------------------------
mkdir -p "$TMP/hello"
cat > "$TMP/hello.script" <<'EOF'
tick 16
tick 16
key a
type hello
tick 16
EOF
OUT="$("$BIN" run dist/hello-step.wasm --script "$TMP/hello.script" --sandbox "$TMP/hello" --trace "$TMP/hello1.sctrace" --json)"
echo "$OUT" | grep -q '"fault":null'
check "hello-step no fault" $? "$OUT"
[ -s "$TMP/hello1.sctrace" ]
check "hello-step trace written" $? "empty trace"
grep -q "tick 3" "$TMP/hello/hello.log"
check "hello-step FS_WRITE landed in hello.log" $? "$(cat "$TMP/hello/hello.log" 2>/dev/null)"
grep -q "tick 1" "$TMP/hello/hello.log"
check "hello-step hello.log has tick 1" $? "$(cat "$TMP/hello/hello.log" 2>/dev/null)"

# determinism: second run, same inputs, same trace bytes
mkdir -p "$TMP/hello2"
"$BIN" run dist/hello-step.wasm --script "$TMP/hello.script" --sandbox "$TMP/hello2" --trace "$TMP/hello2.sctrace" --json >/dev/null
cmp -s "$TMP/hello1.sctrace" "$TMP/hello2.sctrace"
check "hello-step traces byte-identical across runs" $? "traces differ"

# replay
"$BIN" replay dist/hello-step.wasm --trace "$TMP/hello1.sctrace" --sandbox "$TMP/replay-hello" > "$TMP/replay-hello.out"
grep -q "MATCH" "$TMP/replay-hello.out"
check "hello-step replay MATCH" $? "$(cat "$TMP/replay-hello.out")"

# tampered trace must not replay (flip one byte of the recorded "hello" text)
cp "$TMP/hello1.sctrace" "$TMP/tampered.sctrace"
OFF="$(grep -aob 'hello' "$TMP/tampered.sctrace" | head -1 | cut -d: -f1)"
printf 'X' | dd of="$TMP/tampered.sctrace" bs=1 seek="$OFF" conv=notrunc 2>/dev/null
"$BIN" replay dist/hello-step.wasm --trace "$TMP/tampered.sctrace" --sandbox "$TMP/replay-tamper" > "$TMP/replay-tamper.out" 2>&1
if [ $? -ne 0 ]; then R=0; else R=1; fi
check "tampered trace rejected" $R "$(cat "$TMP/replay-tamper.out")"

# --- 2. kilo: rebuilt editor -------------------------------------------------
mkdir -p "$TMP/kilo"
printf 'hello\n' > "$TMP/kilo/doc.txt"
cat > "$TMP/kilo.script" <<'EOF'
arg doc.txt
type "line1\rline2\r"
type "\x13"
type "\x11"
EOF
OUT="$("$BIN" run dist/kilo.wasm --script "$TMP/kilo.script" --sandbox "$TMP/kilo" --trace "$TMP/kilo.sctrace" --json)"
echo "$OUT" | grep -q '"exit":0'
check "kilo exit 0" $? "$OUT"
echo "$OUT" | grep -q '"fault":null'
check "kilo no fault" $? "$OUT"
EXPECTED="$(printf 'line1\nline2\nhello\n')"
ACTUAL="$(cat "$TMP/kilo/doc.txt")"
if [ "$ACTUAL" = "$EXPECTED" ]; then R=0; else R=1; fi
check "kilo saved edited file" $R "doc.txt=$(cat "$TMP/kilo/doc.txt" | tr '\n' '|')"
echo "$OUT" | grep -q 'line1'
check "kilo screen snapshot has edited text" $? "$OUT"
"$BIN" replay dist/kilo.wasm --trace "$TMP/kilo.sctrace" --sandbox "$TMP/replay-kilo" --arg doc.txt > "$TMP/replay-kilo.out"
grep -q "MATCH" "$TMP/replay-kilo.out"
check "kilo replay MATCH" $? "$(cat "$TMP/replay-kilo.out")"

# --- 3. 2048: rebuilt game ---------------------------------------------------
mkdir -p "$TMP/g2048"
cat > "$TMP/g2048.script" <<'EOF'
type "a"
type "d"
type "s"
type "w"
type "q"
type "y"
EOF
OUT="$("$BIN" run dist/game2048.wasm --script "$TMP/g2048.script" --sandbox "$TMP/g2048" --trace "$TMP/g2048.sctrace" --json)"
echo "$OUT" | grep -q '"exit":0'
check "2048 exit 0" $? "$OUT"
echo "$OUT" | grep -q '"fault":null'
check "2048 no fault" $? "$OUT"
"$BIN" replay dist/game2048.wasm --trace "$TMP/g2048.sctrace" --sandbox "$TMP/replay-2048" > "$TMP/replay-2048.out"
grep -q "MATCH" "$TMP/replay-2048.out"
check "2048 replay MATCH" $? "$(cat "$TMP/replay-2048.out")"

# --- 5. gfx2d: breakout game + mandelbrot utility (headless software renderer) ---
mkdir -p "$TMP/gfx-br" "$TMP/gfx-md"
cat > "$TMP/breakout.script" <<'EOF'
tick 16
tick 16
key space
tick 16
key right
tick 16
key left
tick 16
EOF
OUT="$("$BIN" run dist/breakout.wasm --gfx --shot "$TMP/br.png" --script "$TMP/breakout.script" --sandbox "$TMP/gfx-br" --trace "$TMP/br.sctrace" --json 2>&1)"
echo "$OUT" | grep -q '"gfx":true'
check "breakout: gfx sink active" $? "$OUT"
echo "$OUT" | grep -q '"fault":null'
check "breakout: no fault" $? "$OUT"
echo "$OUT" | grep -qE '"frames_presented":[1-9]'
check "breakout: frames presented" $? "$OUT"
[ -s "$TMP/br.png" ]
check "breakout: PNG snapshot written" $? "missing $TMP/br.png"
"$BIN" run dist/breakout.wasm --gfx --shot "$TMP/br-replaypng.png" --script "$TMP/breakout.script" --sandbox "$TMP/gfx-br2" --json >/dev/null 2>&1
cmp -s "$TMP/br.png" "$TMP/br-replaypng.png"
check "breakout: second run produces byte-identical PNG (determinism)" $? "PNG bytes differ"
"$BIN" replay dist/breakout.wasm --trace "$TMP/br.sctrace" --sandbox "$TMP/replay-br" --gfx --shot "$TMP/br-replay.png" > "$TMP/replay-br.out"
grep -q "MATCH" "$TMP/replay-br.out"
check "breakout: trace replay MATCH" $? "$(cat "$TMP/replay-br.out")"
cmp -s "$TMP/br.png" "$TMP/br-replay.png"
check "breakout: replay reproduces byte-identical PNG snapshot" $? "replay PNG differs from live PNG"

# requiring gfx2d without a gfx sink must refuse with E-PROFILE, not crash
OUT="$("$BIN" run dist/breakout.wasm --script "$TMP/breakout.script" --sandbox "$TMP/gfx-br3" --json 2>/dev/null)"
RC=$?
if [ "$RC" -ne 0 ] && echo "$OUT" | grep -q "E-PROFILE"; then R=0; else R=1; fi
check "breakout: --gfx missing -> E-PROFILE refusal" $R "rc=$RC out=$OUT"

cat > "$TMP/mandel.script" <<'EOF'
tick 16
key right
key +
key q
EOF
OUT="$("$BIN" run dist/mandel.wasm --gfx --shot "$TMP/md.png" --script "$TMP/mandel.script" --sandbox "$TMP/gfx-md" --trace "$TMP/md.sctrace" --json)"
echo "$OUT" | grep -q '"exit":0'
check "mandel: exits 0 on q" $? "$OUT"
echo "$OUT" | grep -qE '"frames_presented":[2-9]'
check "mandel: re-rendered frames presented" $? "$OUT"
[ -s "$TMP/md.png" ]
check "mandel: PNG snapshot written" $? "missing $TMP/md.png"
"$BIN" replay dist/mandel.wasm --trace "$TMP/md.sctrace" --sandbox "$TMP/replay-md" --gfx > "$TMP/replay-md.out"
grep -q "MATCH" "$TMP/replay-md.out"
check "mandel: trace replay MATCH" $? "$(cat "$TMP/replay-md.out")"

# --- 3b. spout: real SDL 1.2 game rebuilt from source (POSIX + gfx shim) ----
cat > "$TMP/spout.script" <<'EOF'
key enter
key a
eof
EOF
OUT="$("$BIN" run dist/spout.wasm --gfx --shot "$TMP/spout.png" --script "$TMP/spout.script" --sandbox "$TMP/gfx-spout" --trace "$TMP/spout.sctrace" --json)"
echo "$OUT" | grep -q '"exit":0'
check "spout: SDL game exits 0" $? "$OUT"
echo "$OUT" | grep -q '"fault":null'
check "spout: no fault" $? "$OUT"
echo "$OUT" | grep -qE '"frames_presented":[1-9]'
check "spout: SDL_Flip presented frames" $? "$OUT"
[ -s "$TMP/spout.png" ]
check "spout: PNG snapshot written" $? "missing $TMP/spout.png"
"$BIN" run dist/spout.wasm --gfx --shot "$TMP/spout2.png" --script "$TMP/spout.script" --sandbox "$TMP/gfx-spout2" --json >/dev/null 2>&1
cmp -s "$TMP/spout.png" "$TMP/spout2.png"
check "spout: two runs produce byte-identical PNG (determinism)" $? "PNG bytes differ"
"$BIN" replay dist/spout.wasm --trace "$TMP/spout.sctrace" --sandbox "$TMP/replay-spout" --gfx --shot "$TMP/spout-replay.png" > "$TMP/replay-spout.out"
grep -q "MATCH" "$TMP/replay-spout.out"
check "spout: trace replay MATCH" $? "$(cat "$TMP/replay-spout.out")"
cmp -s "$TMP/spout.png" "$TMP/spout-replay.png"
check "spout: replay reproduces byte-identical PNG snapshot" $? "replay PNG differs from live PNG"

# --- 3c. native AOT: wasm -> C -> shared library, spout runs on it -----------
if command -v gcc >/dev/null 2>&1 || command -v cc >/dev/null 2>&1 || command -v clang >/dev/null 2>&1; then
  case "$(uname -s)" in
    MINGW*|MSYS*|CYGWIN*) AOTLIB="$TMP/spout-aot.dll" ;;
    *) AOTLIB="$TMP/spout-aot.so" ;;
  esac
  "$BIN" aot dist/spout.wasm --build "$AOTLIB" > "$TMP/aot-build.out" 2>&1
  check "aot: spout transpiled to C and compiled" $? "$(cat "$TMP/aot-build.out")"
  OUT_AOT="$("$BIN" run dist/spout.wasm --aot "$AOTLIB" --gfx --shot "$TMP/spout-aot.png" --script "$TMP/spout.script" --sandbox "$TMP/gfx-spout-aot" --json)"
  echo "$OUT_AOT" | grep -q '"exit":0'
  check "aot: spout exits 0 on the native engine" $? "$OUT_AOT"
  D_INTERP="$(echo "$OUT" | grep -o '"trace_digest":"[0-9a-f]*"' | cut -d'"' -f4)"
  D_AOT="$(echo "$OUT_AOT" | grep -o '"trace_digest":"[0-9a-f]*"' | cut -d'"' -f4)"
  [ -n "$D_AOT" ] && [ "$D_AOT" = "$D_INTERP" ]
  check "aot: effect stream digest equals the interpreter ($D_INTERP)" $? "interp=$D_INTERP aot=$D_AOT"
  cmp -s "$TMP/spout.png" "$TMP/spout-aot.png"
  check "aot: PNG snapshot byte-identical to the interpreter" $? "PNG differs"
else
  echo "SKIP aot checks (no C compiler found)"
fi

# --- 3d. Win98 host (x86 32-bit GDI) vs Rust runtime: pixel parity -------------
ZIGBIN="${ZIG:-}"
if [ -z "$ZIGBIN" ] && command -v zig >/dev/null 2>&1; then ZIGBIN="$(command -v zig)"; fi
if [ -z "$ZIGBIN" ] && [ -x "../_tools/zig-x86_64-windows-0.17.1/zig.exe" ]; then ZIGBIN="../_tools/zig-x86_64-windows-0.17.1/zig.exe"; fi
PYBIN="$(command -v python || true)"
if [ -n "$ZIGBIN" ] && [ -n "$PYBIN" ]; then
  cat > "$TMP/w98.script" <<'EOF2'
tick 16
tick 16
key space
tick 16
key right
tick 16
key left
tick 16
tick 16
EOF2
  ZIG="$ZIGBIN" bash hosts/win98/build.sh dist/breakout.wasm "$TMP/breakout98.exe" > "$TMP/w98-build.out" 2>&1
  check "win98 host: breakout.wasm -> aot C -> x86 GDI exe" $? "$(tail -3 "$TMP/w98-build.out")"
  "$TMP/breakout98.exe" --selftest "$TMP/w98.script" "$TMP/w98.bmp" > "$TMP/w98-run.out" 2>&1
  grep -q "fault=0" "$TMP/w98-run.out" && grep -q "exit=0" "$TMP/w98-run.out"
  check "win98 host: selftest runs, exit 0, no fault" $? "$(cat "$TMP/w98-run.out")"
  "$BIN" run dist/breakout.wasm --gfx --shot "$TMP/w98-cli.png" --script "$TMP/w98.script" --sandbox "$TMP/sb-w98" --json >/dev/null
  "$PYBIN" hosts/win98/cmp_png_bmp.py "$TMP/w98-cli.png" "$TMP/w98.bmp" > "$TMP/w98-cmp.out" 2>&1
  grep -q "diff_pixels=0 " "$TMP/w98-cmp.out"
  check "win98 host: framebuffer pixel-identical to the Rust runtime" $? "$(cat "$TMP/w98-cmp.out")"
else
  echo "SKIP win98 host checks (need zig and python)"
fi

# --- 4. budget report --------------------------------------------------------
"$BIN" budget dist/hello-step.wasm --script "$TMP/hello.script" --sandbox "$TMP/budget-hello" --json > "$TMP/budget.json"
grep -q '"host_allocs_per_step"' "$TMP/budget.json"
check "budget report JSON generated" $? "$(cat "$TMP/budget.json")"

echo "---"
echo "$PASS passed, $FAIL failed"
[ "$FAIL" -eq 0 ]
