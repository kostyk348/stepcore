# StepCore host for Windows 98 SE (x86, 32-bit, GDI)

A minimal StepCore host for retro Windows. The trick: **the wasm module is
transpiled to C on a modern box** (`stepcore aot`), then compiled together with
this C host by `zig cc -target x86-windows-gnu` into one 32-bit PE — so the
Windows 98 machine needs no interpreter, no DLLs besides system ones, and no
WebAssembly runtime at all. The deterministic ABI (`docs/ABI.md`) is unchanged.

```
dist/breakout.wasm ──stepcore aot──▶ breakout.aot.c ──┐
                                                      ├─ zig cc x86-windows-gnu ─▶ breakout98.exe
hosts/win98/sc98_host.c ──────────────────────────────┘
```

## Build

```bash
bash hosts/win98/build.sh dist/breakout.wasm   # → build/breakout98.exe + breakout98w.exe
bash hosts/win98/build.sh dist/mandel.wasm     # → build/mandel98.exe  + mandel98w.exe
```

Toolchain: an **i686 mingw-w64 msvcrt GCC** (WinLibs
`winlibs-i686-...-mingw-w64msvcrt-....zip`, unpacked to `../_tools/winlibs-i686` or
`WIN98_CC=<gcc.exe>`). `zig cc -target x86-windows-gnu` is *not* usable for Win98: it
links the UCRT (`API-MS-WIN-CRT-*.DLL`), which Windows 98 does not have. The msvcrt build
imports only `KERNEL32/USER32/GDI32/msvcrt.dll`.

- `*98.exe` — console subsystem (`--selftest`, `--run-ms`; prints logs);
- `*98w.exe` — GUI subsystem (`-mwindows`, no console window; `WinMain`; for the VM demo);
- `fix_pe98.py` stamps OS/subsystem version 4.0 (LLVM/gcc default 6.0 → Win98 refuses);
- the manifest's `budget.mem_bytes` / `budget.step_us` go into the build
  (`-DSC_MEM_BYTES=... -DSC_STEP_US=...`) and into `IN_BOOT`.

Running it in the Windows 98 SE VM (see `docs/VM.md`): the exe goes to a 1.44 MB floppy image
(`python tools/mkfloppy12.py win98/floppy.img hosts/win98/build/breakout98w.exe:GAME98.EXE`),
attached with QEMU `-fda` or hot-swapped with monitor `change floppy0 <img>`; start it with
Start → Run → `a:\game98.exe`. Verified in a real Win98 SE VM: window
`StepCore 98 - breakout`, HUD, bricks, ball and paddle — `docs/shots/win98-breakout.png`.

## What the host implements (ABI 1.0 subset)

- Input frames: `IN_BOOT` (profiles `core|gfx2d`, ram, step budget), `IN_TICK`,
  `IN_KEY`, `IN_TEXT`, `IN_IO_OK`, `IN_IO_ERR`.
- Effects: `EFF_LOG`, `EFF_EXIT`, `EFF_GFX_FRAME` (clear / rect / sprite / text /
  present), `EFF_GFX_CREATE_TEXTURE` (RGBA8 and RGB565), `EFF_GFX_DESTROY_TEXTURE`,
  `EFF_GFX_SIZE`; async effects are answered with `IN_IO_OK` frames delivered
  back to the module, the same request/reply protocol as the Rust runtime.
- Renderer: ported 1:1 from `crates/stepcore-gfx` (same integer source-over
  blend `(s*a + d*(255-a) + 127)/255`, same tint `(c*t + 127)/255`, same
  nearest-neighbour sprite sampling, same 8x16 font asset `font_data.h`).
- Window: GDI `CreateWindow` + `CreateDIBSection`/`BitBlt`, 640x480, 16 ms
  `WM_TIMER`, keyboard via `WM_CHAR` (printable) and `WM_KEYDOWN` (special keys),
  ticks from `GetTickCount()`.

## Modes

```bash
breakout98.exe --run-ms 9000             # window, exits by itself after 9 s (for demos/CI)
breakout98.exe --selftest script.txt out.bmp
```

`--selftest` runs a script (`tick 16`, `key space`, `key right`, `txt hello`),
prints `frames=… state_len=… exit=… fault=… trap=…` and writes the framebuffer
as a 24-bit BMP. `hosts/win98/cmp_png_bmp.py` compares that BMP against the
Rust runtime's `--shot` PNG:

```
$ bash hosts/win98/build.sh dist/breakout.wasm
$ ./hosts/win98/build/breakout98.exe --selftest br.script br.bmp
$ ./target/release/stepcore run dist/breakout.wasm --gfx --shot br.png \
      --script br.script --sandbox sb --json
$ python hosts/win98/cmp_png_bmp.py br.png br.bmp
size=640x480 diff_pixels=0 of 307200          # breakout: identical
size=640x480 diff_pixels=0 of 307200          # mandel:  identical (677 colours)
```

Tested on Windows 11 x64 (32-bit PE runs natively there) — breakout and mandel
produce a **pixel-identical 640x480 framebuffer** to the Rust interpreter
runtime for the same script. Inside a Windows 98 SE VM this is the same binary.

## Not implemented yet

- POSIX personality (syscall gate, Win32 fibers, file sandbox, stdin) — so
  Spout/kilo/2048 are not run by this host yet (breakout/mandel/hello-step are
  step-core apps and work).
- trace / replay, PNG snapshot, mouse, viewport resize.
- Runs on real Win98 SE in QEMU (Pentium II, Cirrus GD5446): msvcrt CRT starts fine.
