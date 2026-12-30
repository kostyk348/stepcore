# StepCore

**English** · [Русский](README.ru.md)

![banner](docs/banner.png)

[![tests](https://img.shields.io/badge/tests-132%20rust%20%2B%2025%20demo%20%2B%2072%20conformance-brightgreen)](#tests-and-proof)
[![version](https://img.shields.io/badge/version-0.6.0-blue)](CHANGELOG.md)
[![license](https://img.shields.io/badge/license-MIT-green)](LICENSE)
[![platform](https://img.shields.io/badge/platform-headless%20linux%20%2F%20wasm32-lightgrey)](#what-is-in-the-box)

StepCore is a deterministic application platform that grows out of the owner's architecture
map «Бюджетируемая платформа step + эффекты» (v0.1, 2026-12-28, see
[docs/PROVENANCE.md](docs/PROVENANCE.md)):

- an application is a **core** `step(state, input) -> (state', effects)`;
- the core never touches the OS: files, console, time, randomness are **data** (effects and
  input frames), checked by the host against a capability policy;
- one portable module format (WebAssembly MVP) runs on any thin host;
- real Linux C programs are **rebuilt from source** against a libc-shim whose syscalls are
  effects, and run on the same runtime;
- time, memory and allocation budgets are **measured**, and failing them is written down.

This repository is a working slice through the map's stage 1: ABI 1.0 + a headless host, a
zero-dependency continuable Wasm interpreter, a C libc-shim, a **gfx2d command buffer** with
a software renderer and a desktop window host, and a **zero host allocations per step**
steady-state hot path (0.000 allocs/step for step cores and gfx2d after warm-up, asserted by
a counting-allocator test) — plus six apps: the reference `hello-step` core, **breakout** (2D
game) and **mandel** (Mandelbrot viewer utility) written against the gfx2d profile, **kilo**
(text editor) and **2048** (game) rebuilt from their original Linux sources, and **Spout**
(a real SDL 1.2 game, rebuilt from its 2002 C sources against an SDL 1.2 shim that turns
`SDL_Flip` into gfx2d effects) — plus **WordCraft** (storytold/wordcraft v0.22.0), a real word processor whose engine
runs as a single zero-import step-core module ([docs/WORDCRAFT.md](docs/WORDCRAFT.md)).

## What is in the box

| piece | where | what it does |
|---|---|---|
| ABI 1.0 spec | [docs/ABI.md](docs/ABI.md) | input frames, effects stream, manifest, trace logs, step-core and POSIX personae |
| `stepcore-abi` | `crates/stepcore-abi` | strict wire codec, payload helpers, manifest JSON validator, trace log, FNV-1a 64 digest |
| `stepcore-wasm` | `crates/stepcore-wasm` | zero-dependency WebAssembly MVP parser/validator + interpreter with **suspend / resume / yield** (call stack is data) |
| `stepcore-rt` | `crates/stepcore-rt` | process machines (step + POSIX), effect outbox (timeout, cancel, backpressure, ordering), `GfxSink` routing, capability policy, virtual clock, trace replay |
| `stepcore-gfx` | `crates/stepcore-gfx` | zero-dependency integer software renderer (clear / rect / sprite / text, 8x16 bitmap font) + deterministic PNG writer/reader |
| `stepcore` CLI | `crates/stepcore-cli` | headless host: `run`, `replay`, `budget`, `demo`, `aot` (wasm -> C image; `--cache DIR` cache with hash metadata), ANSI screen snapshot, `--gfx`/`--shot` PNG snapshots, `--shot-every DIR` frame dump, native engine: auto-pickup of `dist/aot/<app>.so|.dll` (hash-verified), `--aot LIB`, `--no-aot` |
| `stepcore-window` | `crates/stepcore-window` | desktop window host (winit 0.30 + softbuffer 0.4 — the only crate with external deps): 60 Hz ticks, keyboard → `IN_KEY`, frames presented |
| C SDK | `sdk/` | step-core SDK (`sdk/step-sdk/stepcore_sdk.h`), gfx2d SDK (`sdk/gfx2d/stepcore_gfx.h`), libc-shim + crt0 (`sdk/libc-shim/`), **SDL 1.2 shim** (`sdk/sdl-shim/`), headers (`sdk/include/`) |
| apps | `apps/`, `dist/` | `hello-step`, `breakout`, `mandel` (step cores), `kilo`, `game2048`, `spout` (POSIX, vendored upstream sources, unmodified) |
| GIFs | `docs/gifs/`, `tools/make_gif.py` | animated captures rendered by the headless renderer from the real frame stream: Spout, breakout, mandel (encoder is zero-dependency Python) |

Screens rendered by `stepcore run` from the real console byte stream:

| kilo (rebuilt from antirez/kilo) | 2048 (rebuilt from mevdschee/2048.c) |
|---|---|
| ![kilo](docs/shots/kilo.png) | ![2048](docs/shots/2048.png) |

gfx2d apps (step cores, rendered by the software renderer):

| breakout (game, headless `--shot`) | mandel (utility, headless `--shot`) | live window (`stepcore-window`, X11) |
|---|---|---|
| ![breakout](docs/shots/breakout.png) | ![mandel](docs/shots/mandel.png) | ![window](docs/shots/breakout-window.png) |

Spout — a real SDL 1.2 game (Kuni, 2002, MIT) rebuilt from its unmodified C sources against
the SDL 1.2 shim (POSIX + gfx2d), rendered by the same software renderer:

| spout, full frame | spout, zoomed play field |
|---|---|
| ![spout](docs/shots/spout.png) | ![spout zoom](docs/shots/spout-zoom.png) |

**WordCraft on StepCore** — the real [WordCraft](https://github.com/storytold/wordcraft)
v0.22.0 engine (`wordcraft-docx` → `wordcraft-layout` → `vello_cpu`) runs as a step-core module
(`dist/wordcraft.wasm`, 21 MB, **zero imports**): it reads `doc.docx` over `EFF_FS_READ`, lays it
out, rasterises the page and uploads it to gfx2d in ≤800 KB texture tiles; `n`/`p` flip pages.
Details: [docs/WORDCRAFT.md](docs/WORDCRAFT.md), issue #7.

| WordCraft page 1 (1024×768, `--shot`) | page 2 |
|---|---|
| ![wordcraft](docs/shots/wordcraft.png) | ![wordcraft p2](docs/shots/wordcraft-p2.png) |

Animated captures (`docs/gifs/`, built with `tools/make_gif.py` from `--shot-every DIR`):

| Spout | breakout | mandel |
|---|---|---|
| ![spout gif](docs/gifs/spout.gif) | ![breakout gif](docs/gifs/breakout.gif) | ![mandel gif](docs/gifs/mandel.gif) |

## Quickstart

Requirements: Rust ≥ 1.75, `clang` with the wasm32 target (`wasm-ld`), `llvm-nm` (for the
build script's import/export check). The core crates (abi, wasm, rt, cli, gfx) have zero
crates.io dependencies; only the desktop window host pulls `winit` + `softbuffer`.

```bash
cargo build --release            # target/release/stepcore + stepcore-window
bash tools/build-apps.sh         # rebuild dist/*.wasm from the C sources (clang -> wasm32)
./target/release/stepcore demo   # end-to-end self-check: expect 25/25 checks passed
cargo test --workspace           # 121 Rust tests
bash tests/conformance.sh ./target/release/stepcore   # 35 conformance checks
```

### Run a ported app headlessly

```bash
# 1. hello-step (step core): ticks, keys, text, an async FS_WRITE effect
printf 'tick 16\ntick 16\nkey a\ntype hello\ntick 16\n' > /tmp/hello.script
./target/release/stepcore run dist/hello-step.wasm --script /tmp/hello.script --sandbox /tmp/sb --trace /tmp/hello.sctrace

# 2. kilo: open doc.txt, type two lines, Ctrl-S (0x13), Ctrl-Q (0x11)
mkdir -p /tmp/kilodemo && printf 'hello\n' > /tmp/kilodemo/doc.txt
printf 'arg doc.txt\ntype "line1\\rline2\\r"\ntype "\\x13"\ntype "\\x11"\n' > /tmp/kilo.script
./target/release/stepcore run dist/kilo.wasm --script /tmp/kilo.script --sandbox /tmp/kilodemo --trace /tmp/kilo.sctrace
cat /tmp/kilodemo/doc.txt        # -> line1 / line2 / hello

# 3. 2048: four moves, q + y to quit
printf 'type "a"\ntype "d"\ntype "s"\ntype "w"\ntype "q"\ntype "y"\n' > /tmp/g.script
./target/release/stepcore run dist/game2048.wasm --script /tmp/g.script --sandbox /tmp/sb2048

# 4. deterministic replay of the recorded trace (no sandbox, no console needed)
./target/release/stepcore replay dist/kilo.wasm --trace /tmp/kilo.sctrace --arg doc.txt

# 5. budgets
./target/release/stepcore budget dist/hello-step.wasm --script /tmp/hello.script --runs 5

# 6. gfx2d app headless: software renderer + PNG snapshot (works without a display)
printf 'tick 16\nkey space\ntick 16\nkey right\ntick 16\n' > /tmp/breakout.script
./target/release/stepcore run dist/breakout.wasm --gfx --shot /tmp/breakout.png --script /tmp/breakout.script --sandbox /tmp/sb-gfx

# 7. gfx2d app in a real desktop window (X11/Wayland); Escape/quits as the app says
./target/release/stepcore-window dist/breakout.wasm
#    X11 end-to-end proof (XTEST keys + window screenshot + clean exit):
bash scripts/e2e_gfx_window.sh ./target/release/stepcore-window dist/breakout.wasm docs/shots/breakout-window.png

# 8. spout: a real SDL 1.2 game (POSIX + SDL shim -> gfx2d), headless snapshot + replay
printf 'key enter\nkey a\neof\n' > /tmp/spout.script
./target/release/stepcore run dist/spout.wasm --gfx --shot /tmp/spout.png --script /tmp/spout.script --sandbox /tmp/sb-spout --trace /tmp/spout.sctrace
./target/release/stepcore replay dist/spout.wasm --trace /tmp/spout.sctrace --gfx --shot /tmp/spout-replay.png

# 9. animated GIF from a frame dump (frames written as PNG by the headless renderer)
./target/release/stepcore run dist/breakout.wasm --gfx --shot-every /tmp/br-frames --script /tmp/breakout.script --sandbox /tmp/sb-gif
python tools/make_gif.py /tmp/br-frames /tmp/breakout.gif --scale 2 --fps 12

# 10. native AOT: dist/aot cache + auto-pickup (issue #4)
tools/build-aot.sh                         # builds dist/aot/<app>.so + <image>.aot (skips fresh)
tools/build-apps.sh --aot                  # rebuild apps, then the AOT cache
./target/release/stepcore aot dist/hello-step.wasm --cache dist/aot --check   # verify without building
# run/replay/budget pick up <wasm dir>/aot/<app>.<so|dll> automatically when the
# .aot sidecar matches the wasm FNV-1a 64 hash + length + transpiler version
./target/release/stepcore run dist/spout.wasm --gfx --shot /tmp/spout.png \
    --script /tmp/spout.script --sandbox /tmp/sb-spout   # "engine":"native" in --json
./target/release/stepcore run dist/spout.wasm --no-aot ... # force interpreter (or STEPCORE_AOT=0)
./target/release/stepcore budget dist/kilo.wasm --script /tmp/kilo.script --json  # adds "engine"
# explicit image / build from source
./target/release/stepcore aot dist/spout.wasm --build /tmp/spout-aot
./target/release/stepcore run dist/spout.wasm --aot /tmp/spout-aot.so ...
```

`run --json` prints a machine-readable summary (`exit`, `fault`, `steps`, `effects`, `logs`,
`screen`, `trace_digest`). `--trace FILE` records `<tag><len><frame>` records in the
`sctrace` format; replay compares every generated effect frame byte-for-byte against the
recording and exits non-zero on the first mismatch (see `tests/conformance.sh`, which also
tampers with a trace and expects rejection).

### Script language (headless host)

| line | meaning |
|---|---|
| `arg TEXT` | add `argv` entry for POSIX apps (after `argv[0] = manifest.name`) |
| `type TEXT` / `text TEXT` | console bytes for POSIX stdin; `IN_TEXT` frame for step cores |
| `key NAME` | one key: printable char or `enter esc tab backspace del up down left right home end pgup pgdn space` |
| `tick MS` | advance the virtual clock by `MS` (step cores also get `IN_TICK` with the new time) |
| `eof` | console EOF |
| `pressure low\|medium\|critical` | `IN_BUDGET_PRESSURE` |
| `lifecycle pause\|resume\|terminate\|focus_lost\|focus_gain` | `IN_LIFECYCLE` |

Escapes in `TEXT`/`NAME`: `\n \r \t \e \xNN \\ \"`; surrounding quotes are optional.

## How it works

```
apps:  hello-step (step core)                 kilo, game2048, spout (POSIX, rebuilt from C)
             |                                     |            |
sdk:   stepcore_sdk.h + gfx2d/stepcore_gfx.h        libc-shim + crt0   sdl-shim (SDL 1.2)
             |                                       | one import: sc.sys(kind, ptr, len) 10..14
ABI:   input_frame / effects_stream / manifest.json / gfx frame packet     (stepcore-abi)
             |                                       |
runtime: step machine + GfxSink  |  POSIX machine (suspend on blocking syscalls)   (stepcore-rt)
             |                                       |
wasm:  zero-dependency continuable WebAssembly MVP interpreter               (stepcore-wasm)
             |                                       |
hosts: headless CLI (run/replay/budget/demo/--gfx/--shot)   (stepcore-cli)
       desktop window host (winit+softbuffer)               (stepcore-window)
       integer software renderer + PNG codec                (stepcore-gfx)
```

Two personae on the same ABI (details in [docs/ABI.md](docs/ABI.md) and
[docs/ARCH.md](docs/ARCH.md)):

1. **step core** — exports `sc_in_buf`, `sc_state_buf`, `step(in_len, state_len) -> result_ptr`.
   Reads an `input_frame`, returns an `effects_stream` (counted list of effect frames).
   State is an opaque byte string owned by the host. Async effects carry monotonic `req_id`;
   replies arrive as `IN_IO_OK` / `IN_IO_ERR` input frames with the same `req_id`.
2. **POSIX personality** — original Linux C programs compiled by clang to wasm32 against the
   libc-shim. The shim keeps the fd table in wasm memory and routes every syscall through a
   single import. Blocking calls (`read(0)`, `sleep`) **suspend** the interpreter: its operand
   stack, call frames and program counter are data, so the runtime parks the process on the
   virtual clock and resumes the import later with the reply value. No threads, no Asyncify.
3. **gfx2d profile** (`docs/ABI.md §10`) — a frame is one synchronous effect carrying a
   counted command list (`CLEAR`, `RECT`, `SPRITE`, `TEXT`, `PRESENT`); textures are uploaded
   by handle (`EFF_GFX_CREATE_TEXTURE`, async with a reply), destroyed synchronously, viewport
   queried (`EFF_GFX_SIZE`). The runtime validates frames strictly (`E-ABI` fault on bad
   payloads), enforces texture limits (`IN_IO_ERR(denied)`), and hands valid commands to a
   `GfxSink`: the headless CLI attaches the integer-only software renderer and can save a
   deterministic PNG (`--shot`); the desktop host presents to a winit window. Requiring
   `gfx2d` without a sink is refused with `E-PROFILE` (headless: pass `--gfx`); an optional
   `gfx2d` degrades. A recorded trace replays the same frames and reproduces a **byte-identical
   PNG snapshot** (checked by demo and conformance).

4. **SDL 1.2 shim over gfx2d** (`sdk/sdl-shim/`, POSIX personality) — real SDL 1.2 games are
   rebuilt from source unchanged: `SDL_SetVideoMode` allocates a 16-bpp RGB565 surface in guest
   memory (`SC_GFX_SIZE`, kind 13, asks the host for the viewport), `SDL_Flip` converts it to
   RGBA8, uploads it as a texture (`SC_GFX_CREATE_TEXTURE`, kind 11, suspends the call), and
   presents `CLEAR + SPRITE(whole viewport) + PRESENT` as one `EFF_GFX_FRAME`
   (`SC_GFX_FRAME`, kind 10). `SDL_PollEvent` drains stdin (`SC_POLL_IN`, kind 14, readiness
   probe so it never blocks) and maps bytes to SDL key events; `SDL_Delay`/`SDL_GetTicks` use
   the virtual clock (`SC_SLEEP`, `SC_NOW_US`). These are the same gfx2d effects step cores
   emit, so POSIX games go through the same outbox, renderer, PNG snapshot and trace replay.
   Spout (below) is the proof object.

5. **Cheap fork** (`Runtime::fork` / `commit_from`, ADR 0004) — a step-core process can be
   forked in O(1) in the state size: the parent's live state becomes an immutable shared head
   (`Arc<[u8]>`), the child gets an empty buffer (`deferred`) and materializes its own copy on
   its first step (copy-on-write); the parsed module is shared (`Arc<Module>`). Commit moves
   the child's state into the parent (or shares the head if the child never stepped); dropping
   the child is an abort. Forked children are isolated: their steps, traces and logs do not
   touch the parent.

Effect semantics implemented and tested in `crates/stepcore-rt/tests/semantics.rs`:

- **determinism / replay** — same inputs → byte-identical trace; replay matches, tampered trace rejected;
- **capability policy** — paths are relative to the sandbox and must match `manifest.allow_paths`
  (absolute, `..`, NUL and symlink escapes denied → `IN_IO_ERR(denied)`, not a fault);
- **backpressure** — at most 32 unanswered async effects, overflow → `IN_IO_ERR(backpressure)`;
- **timeout** — virtual-clock deadline per async effect (default 5000 ms) → `IN_IO_ERR(timeout)`;
- **cancel** — `EFF_CANCEL(req)` always answers `IN_IO_ERR(cancelled)`, even for an unknown req;
- **order** — effects execute in emission order, replies carry matching `req_id`;
- **partial I/O** — `FS_READ` returns actual bytes, `FS_WRITE` reply is `written: u32`;
- **budget enforcement** — module must declare memory max and it must fit `budget.mem_bytes`;
  a required profile the host lacks refuses startup with a readable error; guest traps become
  `E-TRAP`/`E-ABI` faults, never host crashes;
- **POSIX gfx + replay** — `crates/stepcore-rt/tests/alloc_budget.rs` proves the steady-state
  hot path allocates nothing (step cores, gfx2d frames, texture re-upload); conformance proves
  a Spout trace replays byte-identically (`70/70` inputs, `137/137` effects) and reproduces a
  byte-identical PNG snapshot.

## Tests and proof

Real output of this working tree is stored in [docs/DEMO.txt](docs/DEMO.txt) and
[docs/CONFORMANCE.txt](docs/CONFORMANCE.txt):

- `cargo test --workspace` → **132 passed** (abi 39 incl. gfx codec, wasm 30, rt unit 7, rt
  semantics 12, rt gfx_sink 6, **alloc_budget 4** with a counting global allocator, **fork 4**,
  **aot 3** (native vs interpreter parity; prefer the committed `dist/aot` cache, so no C
  compiler is needed when it is fresh), gfx renderer 16, cli 8, **cli aot_cache 3**
  (auto-pickup/flags/replay, stale metadata + corrupt image fallback, cache skip/rebuild));
  parser fuzz: 60,000 random/mutated wasm buffers, wire+JSON fuzz: 100,000 buffers, PNG
  decode fuzz on truncated/random input — no panics.
- `stepcore demo` → **25/25 checks**: hello-step determinism and replay, kilo edited+ saved
  file and screen, 2048 moves and screen, breakout frames + pixel assertions (background,
  bricks, paddle), PNG roundtrip, **byte-identical PNG from replay**, mandel fractal colors
  and replay, **spout** (SDL 1.2 game) run + frame pixels + trace replay match.
- `tests/conformance.sh` → **72 passed, 3 failed** (75 checks): base interpreter checks, plus
  the AOT section — cache metadata (`aot --cache --check` up to date for all six apps),
  interpreter vs native parity **for all six apps** (same trace digest, same fault, PNG
  byte-identical, native-engine replay MATCH + identical PNG), stale-metadata image not
  picked up, corrupt image falls back with a warning, `--no-aot` / `STEPCORE_AOT=0`,
  `budget --aot`, and building spout from source with `aot --build`. The 3 failures are the
  Win98-host checks: `hosts/win98/{build.sh,sc98_host.c,cmp_png_bmp.py}` are referenced by
  `docs/VM.md` and conformance but are **absent from the repository** (issue #1). CI on the
  Linux runner skips them (no zig) and is green.
- `scripts/e2e_gfx_window.sh` on X11 → PASS: real window via `stepcore-window`, XTEST keys
  delivered, Escape exits with `exit=Some(0)`, `frames_presented=143–150` over ~2.5 s (~57 fps),
  640x480 window screenshot captured (`docs/shots/breakout-window.png`).
- GitHub Actions CI (`.github/workflows/ci.yml`) → fmt check, 132 tests, all six apps rebuilt
  from source with system clang (wasm32), release build, demo 25/25, conformance on the Linux
  runner (72 checks; the 3 Win98-host checks need zig and the missing `hosts/win98` sources;
  the X11 window e2e is local-only).

Measured numbers (full table and caveats in [docs/BUDGETS.md](docs/BUDGETS.md)):

| metric | measured |
|---|---|
| module size | hello-step 3,985 B · breakout 6,908 B · mandel 6,101 B · 2048 31,370 B · kilo 43,262 B · spout 40,454 B |
| step time (release) | hello-step p50 9.1 µs · breakout p50 27.8 µs (p99 1.76 ms texture upload) · mandel p99 ~180 ms (texture recompute per key) |
| guest memory peak | hello-step 1.25 MB · breakout 512 KB · mandel 576 KB · kilo/2048 192 KB · spout 1.0 MB (917 KB) |
| host allocations per step | **0.000 steady** for log-only and gfx2d (`alloc_budget` tests); CLI budget `hello-step` 2.33/step (2.0 of those are `std::fs` on Windows: path → UTF-16 in the `FS_WRITE` tick path, documented exception); breakout 1.39/step total, **0.000 steady** |
| whole-scenario host allocs | kilo **248** (was 56,365 in 0.2.0) · 2048 **732** (was 185,356) · spout **716** for 137 effects |
| window pacing (X11 e2e) | 143 frames in ~2.5 s ≈ 57 fps at 640x480 |
| host RSS in budget runs | 3.4–5.7 MB (Linux; not reported on Windows) |

Numbers above were re-measured for 0.3.0 on Windows 11 x86_64, release build; the 0.2.0
Linux numbers and the full method are in [docs/BUDGETS.md](docs/BUDGETS.md).

## Honest limitations

This is a working slice, not the whole map. What is **not** here:

- **No Android host, PS Vita host, gfx3d, audio, network, spawn, or package repository.**
  gfx2d (2D command buffer, software renderer, desktop window host) is implemented; gfx3d
  (profile bit 2) and the other reserved effect kinds answer `IN_IO_ERR(unsupported)` /
  `ENOSYS`. Nothing was silently invented (open owner decisions in map §14 stay open, see
  [docs/adr/0001-mvp-decisions.md](docs/adr/0001-mvp-decisions.md),
  [docs/adr/0002-gfx2d-and-desktop-host.md](docs/adr/0002-gfx2d-and-desktop-host.md)).
- **The SDL 1.2 shim is a video+keyboard subset** (`sdk/sdl-shim/SDL/SDL.h`): 16-bpp RGB565
  software surfaces, `SDL_Flip/UpdateRect/FillRect/BlitSurface/MapRGB/Lock/Unlock`,
  `SDL_PollEvent`/`SDL_GetKeyState`, `SDL_GetTicks`/`SDL_Delay`. No audio mixer, no joystick,
  no CD/thread/GL/timer subsystem, no 8-bpp palettes, no mouse events, no `SDL_ConvertSurface`,
  and no scaling inside SDL (the presenter stretches the 320×240 surface to the viewport).
  Spout uses only the supported subset, unmodified.
- **spout runs ~8–9 presented frames per second headless** (≈115 ms per frame in the
  interpreter: 320×240 RGB565 → RGBA8 conversion + 640×480 nearest upscale + Wasm interpreter).
  It is a correctness/determinism showcase, not yet a speed showcase; AOT/JIT and a native
  scaling present are the fixes.
- **The window host is a** single fixed-size window (Linux/X11 verified; Wayland path compiled
  via winit), no resize, no gamepad, no audio; the renderer is integer pixel-art (nearest
  scaling, no anti-aliasing). `mandel` recomputes its 160×120×64 texture in the interpreter
  (~180–200 ms per key).
- **`fork()` (the libc call) returns `ENOSYS`** in the libc-shim; the map §9 idea is implemented
  at the runtime level instead: cheap state fork for step cores (`Runtime::fork` / `commit_from`,
  ADR 0004 — shared head, lazy copy-on-write, commit/drop). POSIX processes cannot be forked.
- **Zero host allocations per step is reached only in steady state** (0.000/step after
  warm-up for log-only and gfx2d; asserted). Not zero: the first steps that grow the pools,
  and `std::fs` path conversion in `FS_WRITE` on Windows (a documented exception, bounded to
  ≤3 transient allocs per write). POSIX apps allocate in the libc-shim as usual
  (kilo 248 / 2048 732 whole-scenario allocs, down from 56k / 185k).
- **AOT is wasm→C transpile + system C compiler, not a JIT** (ADR 0004 §4): `stepcore aot
  <module.wasm> --build out[.so|.dll]` or `--cache DIR` produces a native shared library; the
  committed `dist/aot/` cache (Linux x86_64) is auto-picked when its `.aot` metadata matches
  the wasm hash + transpiler version; `--aot LIB` / `--no-aot` override
  (step cores through `sc_exp_*` wrappers with longjmp traps, POSIX modules through Win32
  fibers / ucontext with the same suspend semantics). Spout's 65-frame scenario drops from
  **4283 ms to 385 ms (11×)** with an identical trace digest and byte-identical PNG; mandel
  328 → 80 ms. The interpreter stays the mandatory fallback (map §4.1). Limits: images are
  built on demand (no dist cache), native memory image ≤ 1024 pages, export wrapper ≤ 16
  params, big-endian hosts unsupported; `fork()` is interpreter-only.
- **Wasm validation is structural** (sections, indices, limits, opcodes); full operand-stack type
  checking is not implemented — type/arity misuse traps at runtime. Engine safety caps: 4096
  pages (256 MiB) memory, 4096 call frames. No SIMD/threads/exceptions/GC/tail calls.
- **libc-shim is a console subset**: no `fork`, `exec`, `mmap`, `ptrace`, `/proc`; `fcntl` is
  `ENOSYS`; signal handlers are stored but never delivered; `tcgetattr` returns zeros and
  `tcsetattr` is a no-op; `select` only reports fd 0 readable; `strtod` covers decimal+exponent
  (no hex/inf/nan); `sscanf` is a practical subset; static linking only.
- **POSIX replay** records effect replies, not explicit script `tick` clock jumps. Console
  apps that never call `sleep` replay identically (kilo and 2048; verified). Apps that do
  sleep (spout) replay identically too as long as the virtual clock is auto-advanced: the
  replay driver advances sleep deadlines like the live run and answers `SC_POLL_IN` from the
  recorded stream (spout: 70/70 inputs, 137/137 effects; verified).
- **CI** is [.github/workflows/ci.yml](.github/workflows/ci.yml) on `ubuntu-latest` (fmt,
  `cargo test --workspace`, `tools/build-apps.sh` with system clang rebuilding all six apps
  including spout, release build, `demo`, `conformance.sh`); the same steps are in
  [tools/ci.workflow.yml](tools/ci.workflow.yml). The X11 window e2e stays local (needs xdotool
  + X).

## Building your own app

- **Step core**: include `sdk/step-sdk/stepcore_sdk.h`, export `memory`, `sc_in_buf`,
  `sc_state_buf`, `step`; compile with
  `clang --target=wasm32 -nostdlib -O2 -Wl,--no-entry -Wl,--export=step -Wl,--export=sc_in_buf -Wl,--export=sc_state_buf -Wl,--export-memory -Wl,--max-memory=<bytes> -Wl,-z,stack-size=65536`.
  Note `-Wl,--export-memory` (plain `--export=memory` fails with this wasm-ld).
- **POSIX app**: compile upstream C against `sdk/include` (`-nostdinc -isystem $(clang -print-resource-dir)/include -isystem sdk/include`)
  and link `sdk/libc-shim/crt0.c` + `shim.c` (+ `math.c`), exporting `_start`, `sc_args_buf`,
  `memory`. See `tools/build-apps.sh`.
- **SDL 1.2 app**: same as a POSIX app plus `-I sdk/sdl-shim sdk/sdl-shim/sdl.c`, manifest
  `profiles: ["core","gfx2d"]`; declare `--max-memory` big enough for 2× the 16-bpp surface
  plus a 4-byte RGBA conversion buffer (Spout: 16 MB). See `apps/spout`.
- Add `dist/<name>.manifest.json` per [docs/ABI.md §5](docs/ABI.md) (strict JSON, unknown fields rejected).

## Repository layout

```
crates/stepcore-abi     wire formats / manifest / trace            (docs/ABI.md)
crates/stepcore-wasm    wasm MVP parser + continuable interpreter
crates/stepcore-rt      runtime: process machines, GfxSink, policy, replay
crates/stepcore-gfx     software gfx2d renderer + PNG writer/reader (zero deps)
crates/stepcore-cli     `stepcore` binary (headless host)
crates/stepcore-window  `stepcore-window` binary (winit + softbuffer desktop host)
sdk/                    C headers, step-core SDK, gfx2d SDK, libc-shim + crt0, SDL 1.2 shim
apps/hello-step, apps/breakout, apps/mandel, apps/kilo, apps/game2048, apps/spout
dist/                   built .wasm + manifest.json
scripts/e2e_gfx_window.sh   live X11 window e2e (xdotool keys + import screenshot)
tests/conformance.sh    CLI-level conformance
docs/                   ABI, ARCH, BUDGETS, PROVENANCE, ADR, shots, gifs, DEMO.txt
tools/build-apps.sh     clang -> wasm32 build
tools/make_gif.py       PNG frame sequence -> animated GIF (zero dependencies)
```

## License

MIT (see [LICENSE](LICENSE)). Vendored app sources keep their upstream licenses:
kilo — BSD-2-Clause (`apps/kilo/vendor/LICENSE`), 2048 — MIT (`apps/game2048/vendor/LICENSE`),
Spout — MIT (`apps/spout/vendor/license.txt`).
