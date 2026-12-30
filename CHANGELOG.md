# Changelog

## Unreleased

- **WordCraft on StepCore (issue #7)** — the real WordCraft v0.22.0 engine
  (`wordcraft-docx` → `wordcraft-layout` → `wordcraft-render`/`vello_cpu`) runs as a
  step-core module: `dist/wordcraft.wasm` (21,311,188 B, **0 imports**, memory 8.3→512 MB,
  4 exports: `sc_in_buf`, `sc_state_buf`, `step`, `memory`). New: `modules/wordcraft-step/`
  (crate `wordcraft-stepcore`: BOOT → `GFX_SIZE` → chunked `FS_READ` of `doc.docx` → layout →
  `render_page` → ≤800 KB texture tiles, one `CREATE_TEXTURE` per step → `GFX_FRAME`
  CLEAR+SPRITE tiles+PRESENT; `n`/`p`/`q` keys), `patch-wordcraft.py` + `shims/getrandom-0.3|0.4`
  (drops the two wasm32 browser spots — layout clock and getrandom — so the graph has no
  wasm-bindgen/js-sys and links with zero imports), `tools/build-wordcraft-step.sh`,
  `tools/mkdocx.py` + `docs/samples/wordcraft-demo.docx`, `docs/WORDCRAFT.md`,
  `docs/shots/wordcraft{,-p2}.png`. Runs (interpreter): their `00-control.docx` at 640×480 in
  1.74 s (353×456, 1 tile); 2-page demo at 1024×768 in 1.63 s (527×744, scale 0.88, 2 tiles);
  `key n` / `key p` paging 1→2→1 in 35 steps / 3 frames. No AOT image and no Win98 host yet
  (the C host's memory window is 64 MB; the module starts at 130 pages / 8.3 MB).
  *Follow-up in the same change:* module draws a gfx2d viewer chrome (top bar with `WordCraft`
  + `< Prev` / `Next >` / `Quit` buttons and hover, status bar, `Loading/Rendering` frames) and
  speaks `IN_POINTER` — ABI now defines kind 5 (`event, buttons, x, y, dx, dy`: 20 B,
  `encode_pointer`/`parse_pointer`, `pointer::{MOVE,DOWN,UP,WHEEL,BUTTON_*}`), runtime
  `push_pointer`, `stepcore-window` mouse (move/down/up/wheel), script commands
  `pointer move|down|up X Y`, `click X Y`, `wheel DY`; conformance +1 (49/49: click on Next
  turns to page 2). Module rebuilt with `--max-memory=64MiB` (= `AOT_MAX_PAGES` 1024): 130→1024
  pages, page 484×684 at 1024×768 (2 tiles), 2.29 s / 17 steps / 3 frames; 00-control at
  640×480: 306×396, 1.05 s. `stepcore aot dist/wordcraft.wasm` now accepts it and emits
  250 MB of C (7.4 M lines) in ~5 s; `hosts/win98` gained `EFF_FS_READ` + dynamic reply buffers.
- **gfx2d v1.1: `GFX_MESH` (ADR 0005)** — textured triangle lists (24.8 fixed
  coordinates, per-vertex RGBA, `MESH_FLAG_PREMUL`, clip rect, top-left rule,
  bilinear clamp, integer-only): the primitive egui-style UIs tessellate to.
  Implemented in `stepcore-abi` (codec + validation, `encode_mesh`/`parse_mesh`/
  `mesh_vertex`) and `stepcore-gfx` (`mesh.rs` rasteriser, +1 test group:
  40 abi / 17 gfx tests), and ported to `hosts/win98/sc98_host.c`. Next: egui
  adapter + `IN_POINTER` promotion + C parity check (issue #7).
- **Windows 98 host in the VM**: `hosts/win98/` builds a 32-bit PE (msvcrt GDI host + the
  `stepcore aot` C output, `tools/mkfloppy12.py` floppy, `fix_pe98.py` version stamp);
  `breakout` runs inside a Windows 98 SE QEMU VM (Pentium II, Cirrus, offline):
  `docs/shots/win98-breakout.png`, `docs/gifs/win98-breakout.gif`; `docs/VM.md` documents the
  setup. `hosts/win98/build.sh` now needs an i686 **msvcrt** GCC (WinLibs) — zig's
  windows-gnu links UCRT, which Win98 lacks.

## 0.6.0 — 2026-12-29

AOT cache in `dist/aot/`, automatic native pickup, parity on all six apps, `budget --aot` (issue #4).

- **AOT cache & metadata** — `stepcore aot <wasm> --cache DIR [--check]` builds
  `DIR/<stem>.<ext>` (`.so`/`.dll`/`.dylib`) plus a metadata sidecar `<image>.aot`: wasm
  FNV-1a 64 hash, byte length and the transpiler version
  (`stepcore_wasm::aot::AOT_VERSION = "1"`). A fresh image (sidecar matches the wasm and the
  transpiler version) is skipped (`up to date ... skipped`); `--check` verifies without
  building. `--build NAME` without an extension gets the platform extension; `--build` also
  writes the sidecar.
- **Cache build script** — `tools/build-aot.sh [DIR]` (default `dist/aot`); `tools/build-apps.sh
  --aot` builds the apps and then the cache. `dist/aot/` with Linux x86_64 images for all six
  apps (hello-step 25 KB, breakout 33 KB, mandel 29 KB, game2048 96 KB, spout 109 KB, kilo
  125 KB) is committed so a fresh clone runs native without a compiler; other platforms rebuild
  with `tools/build-aot.sh`.
- **Auto-pickup** — `run`, `replay` and `budget` look for `<wasm dir>/aot/<stem>.<ext>`; the
  image is used only when its `.aot` metadata matches the wasm hash + transpiler version.
  `--aot FILE` stays for an explicit image; `--no-aot` or `STEPCORE_AOT=0` forces the
  interpreter. An auto-picked image that fails to load (foreign libc, corrupt file) prints a
  warning and falls back to the interpreter instead of failing the run.
- **Native engine allocation fix** — `NativeInstance::call_into` copied the export's result
  type list (`Vec` clone) on every call; the descriptor is now `Copy` with an inline result
  array, so the native engine is steady-state zero-alloc too (`budget`: 0.000 allocs/step for
  hello-step and breakout).
- **`budget --aot` / `--no-aot`**; `run`/`replay`/`budget` JSON report
  `"engine":"native"|"interp"` and `"aot_lib"`. Measured (Linux x86_64, 3 runs, see
  `docs/BUDGETS.md`): kilo 33.3→4.8 ms (6.9×), 2048 64.2→4.4 ms (14.8×), spout 11.6 s→0.59 s
  (19.7×), breakout 15.5→10.1 ms (1.5×), mandel 975 ms→33 ms (29.5×), hello-step 51 steps
  2.9→2.4 ms wall, step mean 6.7→1.8 µs (p50 6.1→0.16 µs). Effect-stream digests and PNG
  snapshots are identical in every case; replay on the native engine matches the interpreter.
- **Tests** — **132 Rust tests** (was 127): `crates/stepcore-cli/tests/aot_cache.rs` (3:
  auto-pickup + flags + replay; stale metadata / corrupt image fallback; cache skip + rebuild
  on hash mismatch) and `crates/stepcore-rt/tests/aot.rs` (+1 cached-image parity test); the rt
  AOT tests prefer the committed cache and need no C compiler when it is valid.
  `tests/conformance.sh`: **72 passed, 3 failed** — the new AOT section adds cache metadata
  checks, interpreter/native parity + native replay for all six apps (digest, PNG),
  stale-metadata and corrupt-image fallbacks, `--no-aot`/`STEPCORE_AOT=0`, `budget --aot`. The
  3 failures are the Win98-host checks: `hosts/win98/{build.sh,sc98_host.c,cmp_png_bmp.py}`
  are referenced by `docs/VM.md` and `tests/conformance.sh` but absent from the repository
  (reported in issue #1).

## 0.5.0 — 2026-12-29

Native AOT backend: wasm -> C transpiler and a shared-library engine (`--aot`). Spout 11× faster.

- **`stepcore-wasm::aot`** transpiles the decoded module to C: static slot resolution per
  instruction (wasm's static operand height -> `st[K]`), structured control lowered to
  labels/goto, a uniform `uint64_t f_N(rt_t*, const uint64_t*)` signature with argument
  arrays for direct and indirect calls (`g_fns[]` + signature-id check), a linear-memory image
  of `max_pages * 64 KiB` (`memory.grow` bumps the visible pages), data/elem/global init in
  `sc_create`, traps via `setjmp`/`longjmp` (step cores), all MVP numeric ops + sign-extension
  + saturating truncations + bulk memory (`memory.copy/fill/init`), exports wrapped as
  `int sc_exp_<name>(rt_t*, uint64_t* io)`.
- **POSIX suspend/resume on native code**: modules with imports run `_start` on a fiber
  (Win32 `CreateFiber`/`SwitchToFiber`; POSIX `makecontext`/`swapcontext`; all inside the
  generated C). A `sc.sys` import that answers `HostAction::Suspend` switches to the host
  fiber; `resume` sets the value and switches back — the interpreter's suspend semantics,
  natively.
- **Runtime**: `Engine::{Interp, Native}` behind the runtime's call/memory surface,
  `RuntimeOpts.aot`, `NativeInstance` (LoadLibraryA/dlopen, no crates) bridging imports to the
  `Host` trait and mapping traps/exit. `fork()` refuses the native engine (interpreter only).
- **CLI**: `stepcore aot <module.wasm> -o out.c | --build out.(so|dll)` (uses `STEPCORE_CC` or
  gcc/cc/clang); `stepcore run ... --aot LIB`.
- **Verification**: `crates/stepcore-rt/tests/aot.rs` (hello-step step core + kilo POSIX with
  fibers: identical logs, effect-stream digest, exit code, saved file) and 4 new conformance
  checks on spout (`aot: ...` build, exit 0, digest equals interpreter, PNG byte-identical).
  Spout 65-frame scenario: **4283 ms interpreter -> 385 ms AOT (11×)**; mandel scenario
  328 -> 80 ms. Trace digests identical in every AOT run.
- Tests **127** (was 125), conformance **39** (was 35).
- Not in 0.5.0: images are built on demand (no dist cache), big-endian hosts unsupported,
  export wrapper caps at 16 params, native memory image capped at 1024 pages (64 MiB).

## 0.4.0 — 2026-12-29

Cheap fork for step cores + RGB565 gfx2d textures (native AOT/JIT: designed, not shipped — see ADR 0004 §5).

- **Cheap fork (map §9 idea, `v-universal` model: immutable head + draft, commit/abort).**
  `Runtime::fork()` of a step-core process shares the parent's live state as an immutable
  `Arc<[u8]>` head and gives the child an empty buffer with `deferred = true`; the child
  materializes its own copy on its first step (copy-on-write). No state bytes are copied at
  fork time (`Arc::ptr_eq` on the head, child buffer capacity 0, verified by tests), and a
  second fork of unchanged state reuses the same head — O(1) in the state size. The parsed
  module is shared too (`Instance::instantiate_shared(Arc<Module>)`, no re-parse).
  `Runtime::commit_from(child)` adopts the child's state (buffer move or shared head, O(1));
  aborting is `drop(child)`. Child inherits clock, RNG state and request counter; it has its
  own trace/logs/inputs. POSIX processes have no state blob and refuse to fork.
  New `crates/stepcore-rt/tests/fork.rs` (4 tests: head sharing/no-copy/lazy COW, isolation +
  abort, commit + continue + never-stepped commit, POSIX/foreign refusal).
- **RGB565 textures in gfx2d** (`docs/ABI.md §10.2`): `FMT_RGB565 = 2`; `EFF_GFX_CREATE_TEXTURE`
  payload carries `fmt` and 2 bytes/pixel for RGB565; `GfxSink::create_texture_rgb565` has a
  default implementation that decodes to RGBA8 and calls `create_texture`, so existing sinks
  work unchanged. `SC_GFX_CREATE_TEXTURE` syscall args gained `fmt:u32` (24-byte struct).
- **SDL 1.2 shim**: `SDL_Flip` no longer converts 320×240 RGB565 → RGBA8 in guest code; it
  uploads the 16-bpp surface as-is (`fmt = 2`), decodes in the host, and compares/copies the
  dirty-check buffer word-wise. `dist/spout.wasm` shrinks 40,454 → 40,321 bytes and the
  per-frame guest work loses the 76,800-iteration conversion loop (measured ~2.6× faster
  `stepcore budget` wall time for the 65-frame spout script in the same machine state).
- Tests: **125** Rust tests (was 121; +4 fork), demo 25/25, conformance 35/35.
- **Not in 0.4.0: native AOT/JIT.** The interpreted guest loop in Spout's `SDL_ScaleSurface`
  is still the frame-time bottleneck (~100 ms/frame); ADR 0004 §5 records the concrete design
  (wasm → C transpile, static memory image, uniform `f(rt, args)` ABI, trap via longjmp for
  step cores / fibers for POSIX suspend-resume, cached native artifact) as the next slice.

## 0.3.0 — 2026-12-29

Zero host allocations per step in steady state + real SDL 1.2 games on the gfx2d profile.

- **Zero-alloc hot path (goal from map §11).** `stepcore-wasm`: call frames keep no `Vec`
  fields (labels/local slots live on flat state stacks), `call_into`/`resume_into` write results
  into a caller slice; `stepcore-abi`: borrowed `FrameRef`/`CmdRef`/`FrameView` decode, borrowed
  `parse_*_ref` helpers, `Frame::encode_into`, and `TraceLog` rewritten as one byte arena plus a
  `TraceRec` index; `stepcore-gfx`: `draw_packet` on borrowed payloads and a `last_presented`
  frame buffer with no clone per present; `stepcore-rt`: `PayloadPool` (best-fit recycle),
  `LogBuf` arena, borrowed effect handling in `handle_step_effect`, zero-alloc `Policy::resolve`
  (no `canonicalize`, component-wise symlink check, reusable scratch); CLI `budget`/`demo` add
  a steady-state window (after 3 warm-up steps).
- **Result** (release, Windows 11 x86_64): steady-state **0.000 host allocs/step** for log-only
  step cores and gfx2d frames (breakout, mandel texture re-upload) — asserted by a new counting
  allocator test suite `crates/stepcore-rt/tests/alloc_budget.rs` (4 tests). Whole-scenario
  allocs: kilo 56,365 → **248**, 2048 185,356 → **732**. Remaining non-zero: `std::fs` path
  conversion in `FS_WRITE` on Windows (≤3 transient allocs per write, documented exception) and
  the pool/trace growth during warm-up.
- **SDL 1.2 shim over gfx2d (POSIX).** New syscall-gate kinds 10..14 (`SC_GFX_FRAME`,
  `SC_GFX_CREATE_TEXTURE`, `SC_GFX_DESTROY_TEXTURE`, `SC_GFX_SIZE`, `SC_POLL_IN`) documented in
  `docs/ABI.md §7.1`; `sdk/sdl-shim/SDL/SDL.h` + `sdk/sdl-shim/sdl.c` implement SDL video
  (16-bpp RGB565 surface, flip/update/fill/blit), keyboard events, ticks/delay on top of them.
  POSIX apps emit the same `EFF_GFX_*` effects as step cores, through the same sink, replay
  and PNG snapshot path. New `sdk/include/{math.h,sys/stat.h}` and `sdk/libc-shim/math.c`.
- **New app `spout`** — real SDL 1.2 cave-flyer (Kuni, 2002, MIT), upstream C sources vendored
  unmodified (`apps/spout/vendor`), rebuilt to `dist/spout.wasm` (40 KB) by `tools/build-apps.sh`.
- **POSIX gfx replay fixed and extended**: replay now takes every reply from the trace
  (gfx replies included), mirrors `SC_POLL_IN` from the recorded effect stream, advances sleep
  deadlines on the virtual clock and pumps until the guest stops making progress. Spout trace
  replays byte-identically: 70/70 inputs, 137/137 effects, same digest; replay reproduces a
  byte-identical PNG snapshot.
- **CLI**: `--shot-every DIR` dumps every presented frame as a PNG sequence (`frame-00001.png`…)
  for `run --gfx`; `demo` grows to **25 checks** (spout run + pixel assertions + replay match);
  `tests/conformance.sh` grows to **35 checks** (spout exit/frames/PNG, determinism, replay
  match, replay PNG equality).
- **Tooling**: `tools/make_gif.py` (zero-dependency PNG reader + GIF89a LZW writer, adaptive
  palette or 6×7×6 cube, dedupe, integer downscale) builds `docs/gifs/{spout,breakout,mandel}.gif`
  from the headless frame dump; `tools/build-apps.sh` builds with zig cc (clang wasm32) and
  passes `-Wl,--strip-debug` (modules shrank ~2–6%).
- **Docs**: `docs/ABI.md §7.1/§8`, `docs/ARCH.md`, `docs/BUDGETS.md` (0.3.0 measurements),
  `docs/PROVENANCE.md`, `README.md`/`README.ru.md` (spout, GIFs, new numbers, honest
  limitations), `docs/adr/0003-*.md`, `apps/spout/README.md`, `docs/shots/spout*.png`.
- **Tests**: 121 Rust tests (was 118; +4 `alloc_budget`, +1 wasm `call_into`, -2 net),
  demo 25/25, conformance 35/35.

Known gaps: the SDL shim is a video+keyboard subset (no audio/joystick/timers/mouse);
spout renders ~8–9 frames/s headless in the interpreter; gfx3d/audio/net/spawn remain absent;
the "cheap fork" idea from `v-universal` is recorded as ADR 0003 but not implemented yet.

## 0.2.0 — 2026-12-28

Stage 1 of the architecture map: desktop window host + gfx2d.

- ABI 1.0 gfx2d profile (docs/ABI.md §10): `EFF_GFX_FRAME` command buffer
  (clear / rect / sprite / text / present), `EFF_GFX_CREATE_TEXTURE`,
  `EFF_GFX_DESTROY_TEXTURE`, `EFF_GFX_SIZE`; strict frame codec in `stepcore-abi::gfx`.
- `stepcore-gfx`: zero-dependency integer-only software renderer (nearest sprites, tint,
  alpha blend, 8x16 bitmap font) + deterministic stored-deflate PNG writer/reader.
- `stepcore-rt`: `GfxSink` trait, gfx2d profile gating (required profile refused with
  `E-PROFILE` when no sink is attached; optional profile degrades), gfx effects in the
  outbox/backpressure path, replay-with-sink (`replay_with_gfx`).
- `stepcore` CLI: `--gfx`, `--gfx-size WxH`, `--shot FILE` for `run`, `replay`, `budget`;
  headless software rendering and PNG snapshots; JSON gains `gfx` and `frames_presented`.
- `stepcore-window` (new crate, the only one with external deps: winit 0.30 + softbuffer
  0.4): desktop window host, 60 Hz virtual ticks, keyboard → `IN_KEY`, frames presented
  via softbuffer; `scripts/e2e_gfx_window.sh` X11 end-to-end (XTEST keys, window screenshot).
- New C SDK header `sdk/gfx2d/stepcore_gfx.h`; two new gfx2d step-core apps:
  `breakout` (playable game, textures/sprites/text/keys) and `mandel` (Mandelbrot viewer
  utility, 160x120 texture recomputed on pan/zoom) built to `dist/*.wasm`.
- Demo grows from 14 to 22 checks (adds gfx frames, pixel assertions, PNG roundtrip,
  byte-identical PNG from replay); conformance grows from 16 to 28 checks.
- 118 Rust tests (was 93).

Known gaps (see README "Honest limitations"): gfx3d/audio/net/spawn still absent; gfx2d
is step-core only (no POSIX SDL shim yet); 0 host allocations per step still not reached;
mandel texture recompute takes ~200 ms per key in the interpreter.

## 0.1.0 — 2026-12-28

First working slice (architecture map stages 0 and console part of stage 2).

- ABI 1.0: input frames, effects stream, manifest JSON, trace logs, step-core and POSIX
  personae (`docs/ABI.md`).
- `stepcore-abi`: strict codec, payload helpers, manifest validator, trace log, FNV-1a 64.
- `stepcore-wasm`: zero-dependency WebAssembly MVP parser/validator + interpreter with
  suspend/resume/yield; 60k-buffer parser fuzz.
- `stepcore-rt`: step and POSIX process machines, effect outbox with timeout / cancel /
  backpressure / ordering semantics, capability policy (sandbox, allow_paths, symlink
  escape denial), virtual clock, trace replay.
- `stepcore` CLI: `run`, `replay`, `budget`, `demo`, headless script language, ANSI screen
  snapshot, counting allocator for budget measurement.
- C SDK: step-core header, libc-shim + crt0 (single `sc.sys` import), syscalls incl.
  `SC_TRUNCATE`.
- Ported apps: `hello-step` (reference step core), `kilo` (antirez/kilo, unmodified),
  `game2048` (mevdschee/2048.c, unmodified); built to `dist/*.wasm`.
- Tests: 93 Rust tests, `stepcore demo` 14/14 checks, `tests/conformance.sh` 16 checks.

Known gaps (see README "Honest limitations"): no GUI/Android/Vita hosts, no net/spawn/gfx,
fork=ENOSYS, 40.2 host allocations per step vs target 0, interpreted (no AOT), console-subset
libc.
