# StepCore architecture (MVP slice)

Source: owner's architecture map «Бюджетируемая платформа step + эффекты» (v0.1,
2026-12-28). This document records what the MVP implements, what it defers, and how
the pieces fit. The normative wire contract is [`docs/ABI.md`](ABI.md).

## Layers as built

```
apps:  hello-step, breakout, mandel (step cores incl. gfx2d)   kilo, game2048, spout (POSIX)
            |                                                          |        |
sdk:   stepcore_sdk.h, gfx2d/stepcore_gfx.h                    libc-shim (C) + crt0
            |                                                          |        |
sdk:                                                          sdl-shim (SDL 1.2 -> sc_sys 10..14)
            |                                                          |
ABI:   input_frame / effects_stream / manifest.json / gfx frame     (crates/stepcore-abi)
            |                                                          |
runtime:  step machine + gfx2d sink  |  POSIX machine (suspend on syscalls)   (crates/stepcore-rt)
            |                                                          |
wasm:  zero-dependency continuable WebAssembly MVP interpreter (crates/stepcore-wasm)
            |
hosts: headless CLI `stepcore` (run/replay/budget/demo/--gfx/--shot/--shot-every) (stepcore-cli)
       desktop window host `stepcore-window` (winit+softbuffer)       (crates/stepcore-window)
       software renderer + PNG codec                                  (crates/stepcore-gfx)
```

Rules from the map that the MVP enforces in code:

- **Core is deterministic.** Inputs are wire frames; time is a virtual clock advanced only by
  explicit ticks; `rand` is a deterministic xorshift seeded per host. A trace (inputs + effects)
  replays byte-identically on any machine, proven by `stepcore demo` and `stepcore replay`.
- **Effects are data, not calls.** Step cores return an `effects_stream`; the host parses,
  capability-checks and executes it. The interpreter and the effect format share no pointers.
- **Zero-copy at boundaries.** The Wasm host callback receives the instance's linear memory
  slice and reads/writes argument structs in place; the interpreter keeps operand/call stacks
  as reusable vectors.
- **Budget instead of taste.** `stepcore budget` measures module size, step time p50/p99/max,
  host allocations per step, guest memory peak (pages), host RSS and wall time.
- **Degrade instead of crash.** Guest traps (OOB, div0, unreachable, stack depth), bad effect
  payloads (`E-ABI`) and budget violations become a process fault with a readable message; the
  host stays alive. Capability denials become `IN_IO_ERR(denied)`, not faults.
- **Parse, don't validate.** Wire frames, manifests, trace logs are parsed strictly in
  `stepcore-abi` (fuzzed, no panics on arbitrary bytes); module binaries are validated by the
  Wasm parser.

## Two personalities on one ABI

1. **`step` core** (map §4): C module exports `sc_in_buf`, `sc_state_buf`, `step(in_len,
   state_len) -> result_ptr`; it returns effects synchronously. State is an opaque byte string
   owned by the host between steps. ABI ops: `FS_READ/WRITE/STAT`, `LOG`, `CANCEL`, `EXIT`,
   `STREAM_OUT/IN`, `TTY_SIZE`. Async effects carry a monotonic `req_id`; replies come back as
   `IN_IO_OK/IN_IO_ERR` input frames with the same `req_id`.
2. **`posix` personality** (map §8): real Linux C sources rebuilt with clang to wasm32 against
   our libc-shim. The shim keeps the fd table in module memory and routes every syscall through
   one import `sc.sys(kind, ptr, len)`. Blocking calls (`read(0)`, `sleep`) **suspend** the
   interpreter: its call stack and operand stack are plain data, so the runtime parks the
   process and resumes the import with the reply value when the host provides input. Effects,
   traces and the virtual clock are the same wire format as for step cores.
3. **SDL 1.2 shim over gfx2d** (`sdk/sdl-shim/`): an SDL 1.2 client library implemented on top
   of the same syscall gate — kinds 10..14 (`GFX_FRAME`, `GFX_CREATE_TEXTURE`,
   `GFX_DESTROY_TEXTURE`, `GFX_SIZE`, `POLL_IN`). It owns a 16-bpp RGB565 surface in guest
   memory, converts it to RGBA8 on `SDL_Flip`, uploads texture handle 1 and presents
   `CLEAR + SPRITE(viewport) + PRESENT`; keyboard bytes from `SC_READ(0)` become SDL events.
   POSIX apps therefore produce the very same `EFF_GFX_*` effects as step cores, with the same
   determinism, replay and PNG snapshots. Spout (Kuni, 2002, MIT) is rebuilt from unmodified
   sources against it.

## Effect / input semantics (map §4.3)

- `EFF_CANCEL(req)` — the runtime drops a queued effect and always delivers
  `IN_IO_ERR(cancelled)` with that `req_id` (even if the effect was already answered, never
  silent).
- Timeouts — every async effect gets `deadline = clock + timeout` (default 5000 virtual ms);
  the pump sweep answers `IN_IO_ERR(timeout)`.
- Backpressure — at most `max_inflight` (32) unanswered async effects; the overflow effect is
  answered `IN_IO_ERR(backpressure)`.
- Partial I/O — `FS_READ` replies carry actual bytes; `FS_WRITE` reply is `written: u32`.
- Ordering — effects of one class are executed in emission order; the outbox is FIFO.
- Unknown result — `FS_WRITE` audit lines record `req_id` so a retry can be idempotent by
  `(process, req_id)` after a host crash.

## What the MVP includes / excludes

| Map stage | Status |
|---|---|
| 0. ABI + headless + conformance + hello-step | **done** |
| 1. Desktop GUI host, gfx2d | **done for 2D**: command buffer (`docs/ABI.md §10`), software renderer `stepcore-gfx`, window host `stepcore-window` (winit+softbuffer, the only crate with external deps), gfx2d apps `breakout` (game) and `mandel` (utility); no audio, no gamepad, no resize |
| 2. libc-shim + first rebuilds | **done for the console + SDL-video slice**: kilo, 2048, hello-step, and **spout** (real SDL 1.2 game, unmodified C) via the SDL 1.2 shim (`sdk/sdl-shim/`, syscalls 10..14 → gfx2d effects); no BusyBox/Lua yet, no spawn/network |
| 3-6. Android, Vita, gfx3d, package repo | not started |

Explicitly not supported (reserved kinds answer `unsupported` / `ENOSYS`): `fork` (map §9),
`ptrace`, `/proc`, executable `mmap`, dynamic linking, JIT in the guest, network effects,
spawn, shaders, audio, gfx3d. Open owner decisions from map §14 remain open —
nothing was silently chosen: `docs/adr/0001-mvp-decisions.md` lists only the technical choices
needed to build the slice and marks each as reversible.
