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

# --- 4. budget report --------------------------------------------------------
"$BIN" budget dist/hello-step.wasm --script "$TMP/hello.script" --sandbox "$TMP/budget-hello" --json > "$TMP/budget.json"
grep -q '"host_allocs_per_step"' "$TMP/budget.json"
check "budget report JSON generated" $? "$(cat "$TMP/budget.json")"

echo "---"
echo "$PASS passed, $FAIL failed"
[ "$FAIL" -eq 0 ]
