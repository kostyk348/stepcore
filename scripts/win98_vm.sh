#!/usr/bin/env bash
# Windows 98 SE VM harness for the StepCore Win98 host, with era-typical
# resources (Pentium II, 64 MB RAM, Cirrus VGA, 2 GB IDE disk, no network).
#
#   scripts/win98_vm.sh check                 # qemu / image / config check
#   scripts/win98_vm.sh img                   # create an empty 2 GB qcow2 image
#   scripts/win98_vm.sh run [share-dir]       # boot the VM with a window (manual)
#   scripts/win98_vm.sh shot <out.png>        # one screendump from a running VM
#   scripts/win98_vm.sh e2e <seconds> <frames-dir>   # headless boot, screendumps -> PNG, GIF
#
# Environment: WIN98_IMAGE (default ./win98/win98.qcow2), QEMU (qemu binary),
#              WIN98_SHARE (default ./win98/share, exposed as drive D: via vvfat),
#              WIN98_MONITOR_PORT (default 55555).
#
# Setup once (needs a legal Windows 98 SE install CD — not shipped here):
#   scripts/win98_vm.sh img             # blank disk
#   QEMU_EXTRA="-cdrom /path/to/win98se.iso -boot d" scripts/win98_vm.sh run
#   ... install Windows 98 SE into C: ...
#   inside Windows: copy stepcore98.exe from D: to C:\stepcore\, make it start
#   from AutoStart, then save the disk (the VM state is the "provisioned image").
set -u
ROOT="$(cd "$(dirname "$0")/.." && { pwd -W 2>/dev/null || pwd; })"
IMAGE="${WIN98_IMAGE:-$ROOT/win98/win98.qcow2}"
SHARE="${WIN98_SHARE:-$ROOT/win98/share}"
PORT="${WIN98_MONITOR_PORT:-55555}"

find_qemu() {
  if [ -n "${QEMU:-}" ] && [ -x "$QEMU" ]; then echo "$QEMU"; return; fi
  for c in qemu-system-i386 qemu-system-i386.exe; do
    if command -v "$c" >/dev/null 2>&1; then command -v "$c"; return; fi
  done
  for p in "/c/Program Files/qemu/qemu-system-i386.exe" \
           "/c/Program Files/QEMU/qemu-system-i386.exe" \
           "$LOCALAPPDATA/Programs/qemu/qemu-system-i386.exe"; do
    if [ -x "$p" ]; then echo "$p"; return; fi
  done
  [ -x "$HOME/qemu/qemu-system-i386.exe" ] && { echo "$HOME/qemu/qemu-system-i386.exe"; return; }
  return 1
}

# Era-typical Windows 98 SE gaming box (circa 1999): Pentium II, 64 MB RAM,
# Cirrus GD5446 VGA (Win98 has built-in drivers), Sound Blaster 16, no net.
era_args() {
  echo "-M pc,vmport=off -cpu pentium2 -m 256 -vga cirrus -nic none -rtc base=localtime"
}

cmd_check() {
  local q
  q="$(find_qemu)" || { echo "qemu-system-i386: NOT FOUND"; return 1; }
  echo "qemu:  $q"
  "$q" --version 2>&1 | head -1
  echo "args:  $(era_args)"
  if [ -f "$IMAGE" ]; then
    echo "image: $IMAGE ($(du -h "$IMAGE" | cut -f1))"
  else
    echo "image: $IMAGE — MISSING (run: scripts/win98_vm.sh img; then install Win98 SE from your CD)"
  fi
  echo "share: $SHARE $( [ -d "$SHARE" ] && echo "(exists)" || echo "(missing)")"
}

cmd_img() {
  local q
  q="$(find_qemu)" || { echo "qemu not found" >&2; return 1; }
  mkdir -p "$(dirname "$IMAGE")"
  "${q%qemu-system-i386*}qemu-img.exe" create -f qcow2 "$IMAGE" 2G
}

cmd_run() {
  local share="${1:-$SHARE}" q
  q="$(find_qemu)" || { echo "qemu not found" >&2; return 1; }
  [ -f "$IMAGE" ] || { echo "image $IMAGE missing — see scripts/win98_vm.sh img + docs/VM.md" >&2; return 2; }
  mkdir -p "$share"
  # shellcheck disable=SC2086
  # file exchange is a 1.44 MB floppy (vvfat / a second IDE disk do not come up in Win98):
  #   python tools/mkfloppy12.py win98/floppy.img hosts/win98/build/breakout98w.exe:GAME98.EXE
  # shellcheck disable=SC2086
  "$q" $(era_args) ${QEMU_EXTRA:-} \
    -drive "file=$IMAGE,format=qcow2,if=ide,index=0" \
    -fda "$ROOT/win98/floppy.img" \
    -boot c
}

# Send one HMP command to the monitor TCP port and print the answer.
mon() {
  local cmd="$1"
  MSYS2_ARG_CONV_EXCL='*' python - "$PORT" "$cmd" <<'MONEOF'
import socket, sys, time
port = int(sys.argv[1]); cmd = sys.argv[2].encode() + b"\n"
try:
    s = socket.create_connection(("127.0.0.1", port), timeout=5)
except OSError as e:
    sys.stderr.write("monitor connect failed: %s\n" % e)
    sys.exit(1)
s.settimeout(1.0)
time.sleep(0.4)
try:
    s.recv(65536)
except Exception:
    pass
s.sendall(cmd)
time.sleep(0.8)
try:
    while True:
        if not s.recv(65536):
            break
except Exception:
    pass
s.close()
MONEOF
}

ppm_to_png() {
  MSYS2_ARG_CONV_EXCL='*' python - "$1" "$2" <<'PYEOF'
import struct, sys, zlib
src, dst = sys.argv[1], sys.argv[2]
d = open(src, "rb").read()
# P6\nW H\n255\n<rgb>
parts = d.split(b"\n", 3)
assert parts[0] == b"P6", parts[0]
w, h = map(int, parts[1].split())
assert parts[2] == b"255", parts[2]
rgb = parts[3]
raw = bytearray()
for y in range(h):
    raw.append(0)
    row = rgb[y * w * 3:(y + 1) * w * 3]
    out = bytearray()
    for x in range(w):
        out += row[x * 3:x * 3 + 3] + b"\xff"
    raw += out
def chunk(t, b):
    return struct.pack(">I", len(b)) + t + b + struct.pack(">I", zlib.crc32(t + b) & 0xffffffff)
png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0)) \
      + chunk(b"IDAT", zlib.compress(bytes(raw), 6)) + chunk(b"IEND", b"")
open(dst, "wb").write(png)
print("%s -> %s (%dx%d)" % (src, dst, w, h))
PYEOF
}

cmd_shot() {
  local out="$1" ppm
  ppm="${out%.png}.ppm"
  mkdir -p "$(dirname "$out")"
  local tmpppm="C:/Users/Lab/win98_shot.ppm"
  rm -f "$tmpppm"
  mon "screendump $tmpppm" >/dev/null
  local i=0
  while [ "$i" -lt 24 ] && [ ! -s "$tmpppm" ]; do sleep 0.25; i=$((i + 1)); done
  ppm_to_png "$tmpppm" "$out"
  rm -f "$tmpppm"
}

cmd_e2e() {
  local secs="${1:-25}" frames="${2:-$ROOT/win98/frames}" q
  q="$(find_qemu)" || { echo "qemu not found" >&2; return 1; }
  [ -f "$IMAGE" ] || { echo "image $IMAGE missing — see docs/VM.md" >&2; return 2; }
  mkdir -p "$frames" "$SHARE"
  rm -f "$frames"/*.png "$frames"/*.ppm
  local t0="${3:-0}"
  # shellcheck disable=SC2086
  "$q" $(era_args) ${QEMU_EXTRA:-} \
    -drive "file=$IMAGE,format=qcow2,if=ide,index=0" \
    -drive "file=fat:rw:$SHARE,format=raw,if=ide,index=2" \
    -display none -monitor "tcp:127.0.0.1:$PORT,server,nowait" >/dev/null 2>&1 &
  local qpid=$!
  sleep "$t0"
  local i=0
  while [ "$i" -lt "$secs" ]; do
    mon "screendump $ROOT/win98/frame_$i.ppm" >/dev/null 2>&1
    sleep 0.5
    if [ -f "$ROOT/win98/frame_$i.ppm" ]; then
      ppm_to_png "$ROOT/win98/frame_$i.ppm" "$(printf "%s/frame_%03d.png" "$frames" "$i")" >/dev/null 2>&1
      rm -f "$ROOT/win98/frame_$i.ppm"
    fi
    i=$((i + 1))
    sleep "${WIN98_STEP:-2}"
  done
  mon "quit" >/dev/null 2>&1
  sleep 1
  kill "$qpid" 2>/dev/null || true
  echo "frames: $(ls "$frames"/*.png 2>/dev/null | wc -l) in $frames"
  if [ -n "${WIN98_GIF:-}" ]; then
    python "$ROOT/tools/make_gif.py" "$frames" "$WIN98_GIF" --scale 1 --fps 2
  fi
}

case "${1:-}" in
  check) cmd_check ;;
  img) cmd_img ;;
  run) shift; cmd_run "${1:-}" ;;
  shot) shift; cmd_shot "${1:?usage: shot <out.png>}" ;;
  e2e) shift; cmd_e2e "${1:-25}" "${2:-$ROOT/win98/frames}" ;;
  *) sed -n '2,20p' "$0" ;;
esac
