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

# Base checks run the interpreter; the AOT section below tests the dist/aot
# cache and auto-pickup explicitly (STEPCORE_AOT=0 disables auto-pickup).
export STEPCORE_AOT=0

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

# --- 3c. native AOT: dist/aot cache, auto-pickup, parity on all 6 apps -------
# Base sections above ran the interpreter (STEPCORE_AOT=0 at the top). Here we
# test the cached images (dist/aot, built by tools/build-aot.sh) and the native
# engine: metadata check, auto-pickup, --no-aot, interpreter parity + replay.
case "$(uname -s)" in
  MINGW*|MSYS*|CYGWIN*) AOTEXT=".dll" ;;
  Darwin*) AOTEXT=".dylib" ;;
  *) AOTEXT=".so" ;;
esac
AOTDIR="dist/aot"
if [ -f "$AOTDIR/hello-step$AOTEXT" ] && [ -f "$AOTDIR/hello-step$AOTEXT.aot" ]; then
  for app in hello-step kilo game2048 breakout mandel spout; do
    # A previous CI step may have rebuilt the wasm with another toolchain; refresh
    # a stale image first (needs a C compiler), then require the metadata to match.
    if ! "$BIN" aot "dist/$app.wasm" --cache "$AOTDIR" --check >/dev/null 2>&1; then
      "$BIN" aot "dist/$app.wasm" --cache "$AOTDIR" >/dev/null 2>&1 || true
    fi
    MSG="$("$BIN" aot "dist/$app.wasm" --cache "$AOTDIR" --check 2>&1)"
    echo "$MSG" | grep -q "up to date"
    check "aot cache: $app image metadata matches wasm hash + transpiler version" $? "$MSG"
  done

  aot_parity() { # app script use_gfx(0/1) [doc.txt seed]
    local app="$1" scr="$2" usegfx="$3" seed="${4:-}"
    local si="$TMP/par-$app-i" sa="$TMP/par-$app-a" sr="$TMP/par-$app-r"
    mkdir -p "$si" "$sa" "$sr"
    if [ -n "$seed" ]; then
      printf '%s' "$seed" > "$si/doc.txt"
      printf '%s' "$seed" > "$sa/doc.txt"
    fi
    local oi oa rflags=""
    [ "$app" = kilo ] && rflags="--arg doc.txt"
    if [ "$usegfx" = 1 ]; then
      oi="$("$BIN" run "dist/$app.wasm" --no-aot --gfx --shot "$TMP/par-$app-i.png" --script "$scr" --sandbox "$si" --trace "$TMP/par-$app-i.sctrace" --json 2>&1)"
      oa="$(STEPCORE_AOT=1 "$BIN" run "dist/$app.wasm" --gfx --shot "$TMP/par-$app-a.png" --script "$scr" --sandbox "$sa" --trace "$TMP/par-$app-a.sctrace" --json 2>&1)"
    else
      oi="$("$BIN" run "dist/$app.wasm" --no-aot --script "$scr" --sandbox "$si" --trace "$TMP/par-$app-i.sctrace" --json 2>&1)"
      oa="$(STEPCORE_AOT=1 "$BIN" run "dist/$app.wasm" --script "$scr" --sandbox "$sa" --trace "$TMP/par-$app-a.sctrace" --json 2>&1)"
    fi
    echo "$oa" | grep -q '"engine":"native"'
    check "aot parity: $app auto-picked the cached image (native engine)" $? "$oa"
    local di da
    di="$(echo "$oi" | grep -o '"trace_digest":"[0-9a-f]*"' | head -1 | cut -d'"' -f4)"
    da="$(echo "$oa" | grep -o '"trace_digest":"[0-9a-f]*"' | head -1 | cut -d'"' -f4)"
    [ -n "$di" ] && [ "$da" = "$di" ] && echo "$oi" | grep -q '"fault":null' && echo "$oa" | grep -q '"fault":null'
    check "aot parity: $app effect digest + fault equal to the interpreter ($di)" $? "interp=$di aot=$da"
    if [ "$usegfx" = 1 ]; then
      cmp -s "$TMP/par-$app-i.png" "$TMP/par-$app-a.png"
      check "aot parity: $app PNG snapshot byte-identical (interp vs native)" $? "PNG differs"
      STEPCORE_AOT=1 "$BIN" replay "dist/$app.wasm" --trace "$TMP/par-$app-i.sctrace" --sandbox "$sr" --gfx --shot "$TMP/par-$app-r.png" $rflags > "$TMP/par-$app-rep.out" 2>&1
      grep -q "MATCH" "$TMP/par-$app-rep.out" && cmp -s "$TMP/par-$app-i.png" "$TMP/par-$app-r.png"
      check "aot parity: $app replay on the native engine MATCH + identical PNG" $? "$(cat "$TMP/par-$app-rep.out")"
    else
      STEPCORE_AOT=1 "$BIN" replay "dist/$app.wasm" --trace "$TMP/par-$app-i.sctrace" --sandbox "$sr" $rflags > "$TMP/par-$app-rep.out" 2>&1
      grep -q "MATCH" "$TMP/par-$app-rep.out"
      check "aot parity: $app replay on the native engine MATCH" $? "$(cat "$TMP/par-$app-rep.out")"
    fi
  }
  aot_parity hello-step "$TMP/hello.script" 0
  aot_parity kilo "$TMP/kilo.script" 0 "$(printf 'hello\n')"
  aot_parity game2048 "$TMP/g2048.script" 0
  aot_parity breakout "$TMP/breakout.script" 1
  aot_parity mandel "$TMP/mandel.script" 1
  aot_parity spout "$TMP/spout.script" 1

  # wrong wasm for the image (hash mismatch): must NOT be picked up
  mkdir -p "$TMP/par-stale/aot" "$TMP/par-stale/sb"
  cp "$AOTDIR/hello-step$AOTEXT" "$TMP/par-stale/aot/"
  cp "$AOTDIR/hello-step$AOTEXT.aot" "$TMP/par-stale/aot/"
  cp dist/mandel.wasm "$TMP/par-stale/hello-step.wasm"
  cp dist/breakout.manifest.json "$TMP/par-stale/hello-step.manifest.json"
  OA="$(STEPCORE_AOT=1 "$BIN" run "$TMP/par-stale/hello-step.wasm" --gfx --shot "$TMP/par-stale/s.png" --script "$TMP/hello.script" --sandbox "$TMP/par-stale/sb" --json 2>&1)"
  echo "$OA" | grep -q '"engine":"interp"' && echo "$OA" | grep -q '"fault":null'
  check "aot cache: image metadata of another wasm -> interpreter" $? "$OA"

  # corrupt image with valid metadata: warn + fall back to the interpreter
  mkdir -p "$TMP/par-corrupt/aot" "$TMP/par-corrupt/sb"
  cp dist/hello-step.wasm "$TMP/par-corrupt/hello-step.wasm"
  cp dist/hello-step.manifest.json "$TMP/par-corrupt/hello-step.manifest.json"
  cp "$AOTDIR/hello-step$AOTEXT.aot" "$TMP/par-corrupt/aot/"
  printf 'not a shared library' > "$TMP/par-corrupt/aot/hello-step$AOTEXT"
  OA="$(STEPCORE_AOT=1 "$BIN" run "$TMP/par-corrupt/hello-step.wasm" --script "$TMP/hello.script" --sandbox "$TMP/par-corrupt/sb" --json 2>"$TMP/par-corrupt/err")"
  echo "$OA" | grep -q '"engine":"interp"' && grep -q "falling back to the interpreter" "$TMP/par-corrupt/err"
  check "aot cache: corrupt image falls back to the interpreter with a warning" $? "$OA $(cat "$TMP/par-corrupt/err")"

  # --no-aot and STEPCORE_AOT=0 force the interpreter
  OA="$(STEPCORE_AOT=1 "$BIN" run dist/hello-step.wasm --no-aot --script "$TMP/hello.script" --sandbox "$TMP/par-off1" --json 2>&1)"
  echo "$OA" | grep -q '"engine":"interp"'
  check "aot: --no-aot forces the interpreter" $? "$OA"
  OA="$(STEPCORE_AOT=0 "$BIN" run dist/hello-step.wasm --script "$TMP/hello.script" --sandbox "$TMP/par-off2" --json 2>&1)"
  echo "$OA" | grep -q '"engine":"interp"'
  check "aot: STEPCORE_AOT=0 disables auto-pickup" $? "$OA"

  # budget: --aot native vs --no-aot interpreter
  OB="$(STEPCORE_AOT=1 "$BIN" budget dist/hello-step.wasm --script "$TMP/hello.script" --sandbox "$TMP/par-bud-a" --json 2>&1)"
  echo "$OB" | grep -q '"engine":"native"'
  check "aot: budget --aot runs the native engine" $? "$OB"
  OB="$(STEPCORE_AOT=0 "$BIN" budget dist/hello-step.wasm --script "$TMP/hello.script" --sandbox "$TMP/par-bud-i" --json 2>&1)"
  echo "$OB" | grep -q '"engine":"interp"'
  check "aot: budget --no-aot runs the interpreter" $? "$OB"
else
  echo "SKIP aot cache checks (dist/aot not built — run tools/build-aot.sh)"
fi

# --- 3c-2. native AOT build from source: wasm -> C -> shared library ---------
if command -v gcc >/dev/null 2>&1 || command -v cc >/dev/null 2>&1 || command -v clang >/dev/null 2>&1; then
  case "$(uname -s)" in
    MINGW*|MSYS*|CYGWIN*) AOTLIB="$TMP/spout-aot.dll" ;;
    *) AOTLIB="$TMP/spout-aot.so" ;;
  esac
  "$BIN" aot dist/spout.wasm --build "$AOTLIB" > "$TMP/aot-build.out" 2>&1
  check "aot: spout transpiled to C and compiled" $? "$(cat "$TMP/aot-build.out")"
  OUT_AOT="$(STEPCORE_AOT=0 "$BIN" run dist/spout.wasm --aot "$AOTLIB" --gfx --shot "$TMP/spout-aot.png" --script "$TMP/spout.script" --sandbox "$TMP/gfx-spout-aot" --json)"
  echo "$OUT_AOT" | grep -q '"exit":0'
  check "aot: spout exits 0 on the native engine" $? "$OUT_AOT"
  D_INTERP="$(echo "$OUT" | grep -o '"trace_digest":"[0-9a-f]*"' | cut -d'"' -f4)"
  D_AOT="$(echo "$OUT_AOT" | grep -o '"trace_digest":"[0-9a-f]*"' | cut -d'"' -f4)"
  [ -n "$D_AOT" ] && [ "$D_AOT" = "$D_INTERP" ]
  check "aot: effect stream digest equals the interpreter ($D_INTERP)" $? "interp=$D_INTERP aot=$D_AOT"
  cmp -s "$TMP/spout.png" "$TMP/spout-aot.png"
  check "aot: PNG snapshot byte-identical to the interpreter" $? "PNG differs"
else
  echo "SKIP aot build-from-source checks (no C compiler found)"
fi

# --- 3d. Win98 host (x86 32-bit GDI) vs Rust runtime: pixel parity -------------
CCW98="${WIN98_CC:-}"
if [ -z "$CCW98" ] && [ -x "../_tools/winlibs-i686/bin/gcc.exe" ]; then CCW98="../_tools/winlibs-i686/bin/gcc.exe"; fi
PYBIN="$(command -v python || true)"
if [ -n "$CCW98" ] && [ -n "$PYBIN" ]; then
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
  WIN98_CC="$CCW98" bash hosts/win98/build.sh dist/breakout.wasm "$TMP/breakout98.exe" > "$TMP/w98-build.out" 2>&1
  check "win98 host: breakout.wasm -> aot C -> x86 GDI exe" $? "$(tail -3 "$TMP/w98-build.out")"
  "$TMP/breakout98.exe" --selftest "$TMP/w98.script" "$TMP/w98.bmp" > "$TMP/w98-run.out" 2>&1
  grep -q "fault=0" "$TMP/w98-run.out" && grep -q "exit=0" "$TMP/w98-run.out"
  check "win98 host: selftest runs, exit 0, no fault" $? "$(cat "$TMP/w98-run.out")"
  "$BIN" run dist/breakout.wasm --gfx --shot "$TMP/w98-cli.png" --script "$TMP/w98.script" --sandbox "$TMP/sb-w98" --json >/dev/null
  "$PYBIN" hosts/win98/cmp_png_bmp.py "$TMP/w98-cli.png" "$TMP/w98.bmp" > "$TMP/w98-cmp.out" 2>&1
  grep -q "diff_pixels=0 " "$TMP/w98-cmp.out"
  check "win98 host: framebuffer pixel-identical to the Rust runtime" $? "$(cat "$TMP/w98-cmp.out")"
else
  echo "SKIP win98 host checks (need an i686 msvcrt gcc via WIN98_CC or ../_tools/winlibs-i686, and python)"
fi

# --- 3e. WordCraft engine module (issue #7): docx -> layout -> render -> gfx2d ----
WC_WASM="$(cygpath -m "$PWD/dist/wordcraft.wasm" 2>/dev/null || echo "$PWD/dist/wordcraft.wasm")"
if [ -f dist/wordcraft.wasm ] && [ -n "$PYBIN" ]; then
  mkdir -p "$TMP/wc"
  cp docs/samples/wordcraft-demo.docx "$TMP/wc/doc.docx"
  "$PYBIN" tools/wasm_info.py dist/wordcraft.wasm > "$TMP/wc-scan.out" 2>&1
  grep -q "^imports total 0$" "$TMP/wc-scan.out"
  check "wordcraft: module imports nothing" $? "$(head -4 "$TMP/wc-scan.out")"
  grep -q "export sc_in_buf" "$TMP/wc-scan.out" && grep -q "export step " "$TMP/wc-scan.out"
  check "wordcraft: exports sc_in_buf / sc_state_buf / step" $? "$(cat "$TMP/wc-scan.out")"
  printf 'tick 16
tick 16
tick 16
tick 16
tick 16
tick 16
tick 16
tick 16
' > "$TMP/wc.script"
  OUT="$("$BIN" run "$WC_WASM" --gfx --gfx-size 1024x768 --shot "$TMP/wc/page.png" --script "$TMP/wc.script" --sandbox "$TMP/wc" --json 2>&1)"
  echo "$OUT" | grep -q '"frames_presented":3' && echo "$OUT" | grep -q 'page 1/2 rendered (484x684'
  check "wordcraft: docx -> layout -> render -> 2 tiles -> UI frame (484x684)" $? "$OUT"
  echo "$OUT" | grep -q '"fault":null'
  check "wordcraft: no fault" $? "$OUT"
  "$BIN" run "$WC_WASM" --gfx --gfx-size 1024x768 --shot "$TMP/wc/page2.png" --script "$TMP/wc.script" --sandbox "$TMP/wc" --json >/dev/null 2>&1
  cmp -s "$TMP/wc/page.png" "$TMP/wc/page2.png"
  check "wordcraft: second run byte-identical PNG (determinism)" $? "PNG differs"
  { printf 'tick 16
tick 16
tick 16
tick 16
tick 16
tick 16
tick 16
tick 16
key n
'; printf 'tick 16
%.0s' 1 2 3 4 5 6 7 8 9 10; } > "$TMP/wc-nav.script"
  OUT="$("$BIN" run "$WC_WASM" --gfx --gfx-size 1024x768 --shot "$TMP/wc/p2.png" --script "$TMP/wc-nav.script" --sandbox "$TMP/wc" --json 2>&1)"
  echo "$OUT" | grep -q 'page 2/2 on screen' && echo "$OUT" | grep -q '"frames_presented":5'
  check "wordcraft: key n turns to page 2" $? "$OUT"
  { printf 'tick 16
%.0s' 1 2 3 4 5 6 7 8; printf 'click 900 18
'; printf 'tick 16
%.0s' 1 2 3 4 5 6 7 8 9 10; } > "$TMP/wc-click.script"
  OUT="$("$BIN" run "$WC_WASM" --gfx --gfx-size 1024x768 --shot "$TMP/wc/click.png" --script "$TMP/wc-click.script" --sandbox "$TMP/wc" --json 2>&1)"
  echo "$OUT" | grep -q 'page 2/2 on screen' && echo "$OUT" | grep -q '"fault":null'
  check "wordcraft: pointer click on the Next button turns to page 2" $? "$OUT"
else
  echo "SKIP wordcraft module checks (need dist/wordcraft.wasm and python)"
fi

# --- 4. budget report --------------------------------------------------------
"$BIN" budget dist/hello-step.wasm --script "$TMP/hello.script" --sandbox "$TMP/budget-hello" --json > "$TMP/budget.json"
grep -q '"host_allocs_per_step"' "$TMP/budget.json"
check "budget report JSON generated" $? "$(cat "$TMP/budget.json")"

echo "---"
echo "$PASS passed, $FAIL failed"
[ "$FAIL" -eq 0 ]
