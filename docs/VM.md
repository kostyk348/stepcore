# Windows 98 SE VM (retro host) — docs/VM.md

The StepCore demo on retro Windows: a step-core module transpiled to C
(`stepcore aot`) + a small GDI host (`hosts/win98/sc98_host.c`) compiled by
`zig cc -target x86-windows-gnu` → one 32-bit PE (`breakout98.exe`).
Typical Win98-era resources are used for the VM so the run is honest about the
hardware class it claims.

## Era-typical VM profile

| resource | value | why |
|---|---|---|
| machine | `-M pc` (i440FX) | the chipset Win98 SE expects |
| CPU | `-cpu pentium2` | 1998–99 gaming box (PII 350–450) |
| RAM | `-m 64` | Win98 SE comfortable amount (32–128 MB era) |
| video | `-vga cirrus` (GD5446, 4 MB) | period card, built-in Win98 driver, 640x480x32 |
| audio | `-soundhw sb16` | period sound card (unused by the host yet) |
| disk | IDE 0, `win98.qcow2` 2 GB (qcow2) | 1999 disk class |
| exchange | IDE 2, `-drive file=fat:rw:share` | vvfat: host directory as drive D: |
| network | `-nic none` | offline, deterministic |

## Setup (once; needs your Windows 98 SE installation CD)

```bash
scripts/win98_vm.sh check                 # qemu + config + image state
scripts/win98_vm.sh img                   # create empty 2 GB qcow2
QEMU_EXTRA="-cdrom /path/win98se.iso -boot d" scripts/win98_vm.sh run
# ... install Windows 98 SE into C: ...
# in Windows: copy D:\breakout98.exe (from the share dir) to C:\stepcore\
#             and (optional) add it to StartUp or AUTOEXEC.BAT
```

`hosts/win98/build.sh dist/breakout.wasm` puts `breakout98.exe` into
`hosts/win98/build/`; copy it into the share dir (`win98/share/`) to see it as
`D:` in the VM.

## Headless run and screenshots

```bash
scripts/win98_vm.sh run                   # windowed (manual use)
scripts/win98_vm.sh shot win98/shot.png   # screendump from a running VM (monitor TCP :55555)
WIN98_GIF=docs/gifs/win98_breakout.gif scripts/win98_vm.sh e2e 20
```

`e2e` starts QEMU with `-display none -monitor tcp:127.0.0.1:55555`, takes
`screendump` frames every couple of seconds, converts PPM → PNG and (optionally)
packs them into a GIF with `tools/make_gif.py`.

## Status

- [x] host `hosts/win98/` for step-core modules (breakout, mandel): pixel-identical
      to the Rust runtime on the host desktop (0/307200 differing pixels),
      verified via `--selftest` BMP vs `stepcore run --shot` PNG.
- [ ] run inside the actual Win98 SE VM (blocked on a Win98 SE image and a
      QEMU install on the dev box; see issue #1/#3).
- [ ] POSIX personality in the C host (Spout in the VM): syscall gate + fibers.

Image licensing: the Windows 98 SE setup CD/image is not included and must not
be committed to this repository.
