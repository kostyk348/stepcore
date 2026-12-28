# Changelog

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
