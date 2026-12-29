# ADR 0003 — Zero-alloc steady-state hot path and SDL 1.2 shim over gfx2d (0.3.0)

Status: accepted for the 0.3.0 slice. Closes map §11's "0 host allocations per step after
warm-up" for the step hot path, and map §8 stage-5 entry point: real SDL 1.2 programs on the
gfx2d profile. Supersedes ADR 0002 §5 ("POSIX apps do not get gfx2d in this slice").

## 1. Allocations are owned by the host, not by the step path

- **Decision**: every per-step buffer lives in the runtime and is reused:
  - interpreter: `ExecState` keeps labels/local slots on flat stacks owned by `State` (no
    `Vec` fields per frame); `call_into`/`resume_into` write results into a caller slice
    instead of returning a fresh `Vec<Val>`;
  - wire: `FrameRef<'a>` / `CmdRef<'a>` / `EffectsView` / `FrameView` decode by borrow;
    `Frame::encode_into(&mut Vec<u8>)` appends to a reusable scratch; `TraceLog` is one byte
    arena plus `TraceRec { tag, off, len }` records (growth only during warm-up);
  - effects: `PayloadPool` recycles `Vec<u8>` payload buffers (best-fit so a large texture
    payload is not starved by small key frames); `handle_step_effect` works on `FrameRef`;
  - policy: `Policy::resolve` keeps reusable path buffers, checks components for symlinks, no
    `fs::canonicalize`, no `PathBuf`/`String` per effect;
  - renderer: `GfxSink::draw_packet(&[u8])` draws from the borrowed payload; `Renderer`
    keeps `last_presented` so `PRESENT` does not clone the frame.
- **Why**: the map's budget is a measurement, not a slogan; the counting-allocator test
  (`crates/stepcore-rt/tests/alloc_budget.rs`) fails the build if the hot path regresses.
- **Known exception**: `FS_WRITE` goes through `std::fs`; on Windows the path → UTF-16
  conversion allocates inside std (≤3 transient allocs per write, 2 observed). This is an OS
  call, not the step path, and is bounded and asserted as such. Moving to a raw OS handle
  would remove it but would put platform code into the runtime — deferred.
- **Consequence**: 0.000 allocs/step steady for log-only step cores and gfx2d; whole-scenario
  POSIX allocs fell by ×200+ (no owned `Vec<Frame>` per effect, no renderer command vectors).

## 2. POSIX apps reach gfx2d through the syscall gate (kinds 10..14)

- **Decision**: extend `sc.sys` with `SC_GFX_FRAME`, `SC_GFX_CREATE_TEXTURE`,
  `SC_GFX_DESTROY_TEXTURE`, `SC_GFX_SIZE` and `SC_POLL_IN` (`docs/ABI.md §7.1`). They emit the
  **same** `EFF_GFX_*` effects as step cores. The runtime applies POSIX gfx effects to the
  `GfxSink` right after the syscall returns (sync) or suspends the call and answers it through
  `posix_replies` (async: texture upload, viewport query). Manifest must list `gfx2d` in
  `profiles`; a host without a sink refuses with `E-PROFILE`.
- **Why**: one graphics contract for both personae — same effect kinds, same outbox, same
  renderer, same PNG snapshot, same replay. No second drawing API and no SDL inside the runtime.
- **Alternative rejected**: presenting an emulated terminal/framebuffer from `SDL_Flip`
  (a second, lossy format) or embedding a real SDL port (huge, non-deterministic timing).
- **Consequence**: `SC_POLL_IN` is a non-blocking readiness probe so event-driven loops
  (SDL's `SDL_PollEvent`) do not park the process; plain POSIX apps can block in `SC_READ(0)`.

## 3. SDL 1.2 shim is a shim, not SDL

- **Decision**: `sdk/sdl-shim/SDL/SDL.h` + `sdl.c` implement the subset Spout uses: 16-bpp
  RGB565 surface in guest memory, `SetVideoMode/Flip/UpdateRect/FillRect/BlitSurface/MapRGB/
  Lock/Unlock`, `PollEvent/GetKeyState` (bytes → keys; ESC `[ A..D` → arrows; EOF → `SDL_QUIT`),
  `GetTicks/Delay` on the virtual clock. `SDL_Flip` dedupes unchanged frames, converts
  RGB565→RGBA8 into a guest RGBA buffer, uploads texture handle 1 and presents
  `CLEAR + SPRITE(viewport) + PRESENT` in one `EFF_GFX_FRAME`.
- **Why**: the shim is ~450 lines of C with zero platform code; the game sources stay
  byte-identical to upstream (only a `-include compat.h` for prototypes the 2002 code left
  implicit).
- **Consequence / not supported**: audio, joystick, CD, threads, GL, mouse, 8-bpp palettes,
  `SDL_ConvertSurface`, timers beyond the game loop's `Delay`, and SDL-internal scaling — the
  presenter stretches 320×240 to the viewport. A real full SDL is out of scope.

## 4. POSIX + gfx replay takes every reply from the trace

- **Decision**: in replay the host never re-executes an effect: replies (`FS_*`, `STREAM_IN`,
  `GFX_CREATE_TEXTURE`, `GFX_SIZE`, ...) are consumed from the trace in order and matched by
  `req_id`. Texture payloads/frames still go into the attached sink so the PNG reproduces.
  Sleep deadlines advance on the virtual clock as in the live run, the replay driver pumps
  until the guest stops making progress, and `SC_POLL_IN` returns `1` exactly when the next
  recorded effect is `EFF_STREAM_IN` (so a blocking read happens where it happened live).
- **Why**: without it, replay re-derived viewport size/texture replies from the sink (or
  failed with `--gfx` off) and never reproduced a sleeping app's console reads.
- **Consequence**: Spout's trace replays byte-identically (70/70 inputs, 137/137 effects) and
  produces a byte-identical PNG; kilo/2048 keep working (no `sleep`).

## 5. Deferred: cheap `fork` idea from `v-universal`

The owner's reference `v-universal` models a fork as an O(1) reference to an immutable
"head" state plus a sparse draft with `commit`/`abort`. That fits StepCore's opaque state blob
well (a child process = base state pointer + sparse byte diff), but it is a runtime/ABI change
(state is currently copied into the guest buffer on every step) and is **not implemented in
0.3.0**; it is recorded here as the next design candidate, not as a claim.
