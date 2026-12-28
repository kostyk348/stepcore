# Changelog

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
