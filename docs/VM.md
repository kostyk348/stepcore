# Windows 98 SE VM — the retro host in action

Proof: a StepCore step-core module (`dist/breakout.wasm`) transpiled to C by our own
`stepcore aot`, linked with a ~900-line GDI host, runs **inside a Windows 98 SE VM** on
Pentium II-class emulated hardware. Screenshot: `docs/shots/win98-breakout.png`
(1024x768 desktop, active window "StepCore 98 - breakout", HUD `BREAKOUT score=0 lives=3`,
40 bricks, ball, paddle); 10-frame gameplay GIF: `docs/gifs/win98-breakout.gif`.

## What it took (all in the repo)

| piece | file |
|---|---|
| host (GDI window, gfx2d renderer in C, ABI frames/effects) | `hosts/win98/sc98_host.c` |
| build: wasm -> C -> PE32 (console + `-mwindows` GUI variant) | `hosts/win98/build.sh` |
| PE version stamp fix (OS/subsystem 4.0) | `hosts/win98/fix_pe98.py` |
| 1.44 MB floppy image with files (8.3 names) | `tools/mkfloppy12.py` |
| FAT16 disk image (second IDE disk; Win98 did not bring it up) | `tools/mkfat16.py` |
| VM harness (era args, screendump->PNG, frames) | `scripts/win98_vm.sh` |

Toolchain lesson: the exe must be linked against **msvcrt.dll**, not the UCRT.
`zig cc -target x86-windows-gnu` produces a UCRT binary → at launch Win98 says
`API-MS-WIN-CRT-CONVERT-L1-1-0.DLL was not found`. An i686 mingw-w64 **msvcrt** GCC does it:
WinLibs `winlibs-i686-posix-dwarf-gcc-16.2.0-llvm-23.1.3-mingw-w64msvcrt-14.0.0-r3.zip`
unpacked to `../_tools/winlibs-i686` (or `WIN98_CC=<gcc.exe>`). Imports of the result:
`KERNEL32.dll, USER32.dll, GDI32.dll, msvcrt.dll` only. Also stamp
`MajorOperatingSystemVersion / MajorSubsystemVersion = 4.0` (LLVM stamps 6.0 → Win98 refuses
the file with "expects a newer version of Windows"); `fix_pe98.py` does this in place.

## VM profile

`qemu-system-i386` 11.2.0 (windows installer `qemu-w64-setup-*.exe`; if admin is not available,
the binaries can be extracted from the installer with 7-Zip's `7z.exe`), image: preinstalled
Windows 98 SE `data.qcow2` (1 GiB virtual, ~600 MB on disk, from the "Windows 98 for UTM" archive).
Args used for the demo:

```
-M pc,vmport=off -cpu pentium2 -m 256 -vga cirrus -nic none -rtc base=localtime \
-drive file=win98/win98.qcow2,format=qcow2,if=ide,index=0 -fda win98/floppy.img \
-display none -monitor tcp:127.0.0.1:55555,server,nowait
```

- Pentium II, Cirrus GD5446 VGA, offline — period hardware. Memory: **256 MB** — that is what
  the image's own UTM config declares; with 64 MB the first boot stalled.
- File exchange: a **1.44 MB floppy** (FAT12, `tools/mkfloppy12.py`) attached with `-fda` or
  hot-swapped via monitor `change floppy0 <img>`. QEMU's `vvfat` (a directory as D:) and a
  second raw IDE disk both failed to come up inside Win98 ("Not ready reading drive D").
- Launch: Start → Run → `a:\game98.exe` (GUI build `breakout98w.exe`, no console window).
  The console build `breakout98.exe` also runs (a console window appears, prints
  `[log:1] breakout: boot`); `--selftest` there is pixel-identical to `stepcore run --shot`
  on the Rust runtime (0/307200 differing pixels, also mandel).
- Automation via QEMU monitor (TCP 55555): `screendump` (PPM → PNG), `sendkey`,
  `mouse_move` / `mouse_button`, `change floppy0`. Clean shutdown: Alt+F4 → "Shut down" → OK
  (ACPI powers the VM off; `system_powerdown` alone is ignored by this Win98). An unclean exit
  makes the next boot run ScanDisk and safe mode (640x480, 16 colours) once.

## Status

- [x] host `hosts/win98/` for step-core modules (breakout, mandel)
- [x] pixel parity with the Rust runtime on the host desktop (0/307200)
- [x] **breakout runs inside the Windows 98 SE VM** (screenshot + GIF above)
- [ ] POSIX personality in the C host (syscall gate + Win32 fibers → Spout in the VM)
- [ ] craft apps (WordCraft / CADCraft) as StepCore modules

Image licensing: the Windows 98 SE disk image is not in the repository (gitignored `win98/`).
