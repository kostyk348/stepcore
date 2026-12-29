# Budgets and measurements (0.5.0)

Release build (`cargo build --release`), C modules built by `tools/build-apps.sh`
(wasm32, zig cc 0.17.1 = clang 22, `-Wl,--strip-debug`).
Reproduce: `./target/release/stepcore budget dist/<app>.wasm --script <file> [--gfx] [--runs N] [--json]`
and `./target/release/stepcore demo` (prints a budget summary at the end).

**0.5.0 delta — native AOT (`stepcore aot --build` + `run --aot`), same Windows 11 x86_64 box,
measured back-to-back:** spout 65-frame scenario (`key enter`, `eof`): interpreter **4283 ms**
-> native **385 ms** (11×; includes process start, PNG write, sandbox); mandel `m2` scenario
(`tick, right, +, q`): **328 ms -> 80 ms** (4×, dominated by the 160x120x64 recompute);
trace digests identical, PNG snapshots byte-identical. Native images: hello-step C 70 KB ->
.dll 70 KB, spout C 157 KB -> .dll 157 KB (gcc -O2 -shared). AOT tests: 2 in cargo test
(skipped without a C compiler), 4 conformance checks.

**0.4.0 delta (2026-12-29, same Windows 11 x86_64 box, machine speed fluctuating):** spout
65-frame script `stepcore budget --gfx`: the guest no longer converts the 320×240 frame in
`SDL_Flip` (RGB565 texture, fmt 2) and compares/copies the dirty buffer word-wise — wall time
for the same script fell from 17.9 s to 6.9 s in an adjacent measurement (≈2.6×; the same
machine measured 7.5 s for the 0.3.0 binary earlier the same day, so only the adjacent pair is
a fair ratio). Remaining frame cost is the game's own `SDL_ScaleSurface` pixel loop in the
interpreter (~100 ms/frame); native AOT/JIT is ADR 0004 §5, not shipped.

0.3.0 numbers were measured on **Windows 11 x86_64** (the workspace machine): `rss_kb` is not
reported by the CLI on Windows and `std::fs` allocates there for path → UTF-16 conversion (see
notes). The 0.2.0 baseline measured on Linux (AMD Ryzen 7 7840HS) is kept below for comparison.

## Targets from the owner's map (§11) vs. this slice (0.3.0)

| metric | map target | measured (0.3.0) | verdict |
|---|---|---|---|
| host allocations per step (hot path) | 0 after warm-up | **0.000/step steady** for step cores (log-only) and gfx2d (breakout, mandel texture re-upload) — asserted by `crates/stepcore-rt/tests/alloc_budget.rs`; CLI `budget` shows 0.83–1.0/step for `hello-step` tick scripts because `hello-step` writes `hello.log` (`FS_WRITE` → `std::fs` path conversion on Windows, bounded ≤3 allocs/write) | **met for the hot path**; documented OS-call exception |
| step time p50 / p99 | recorded per scene | hello-step 9.0 / 12.9 µs; breakout 27.8 µs / 1.76 ms (texture upload spike); mandel 26.9 µs / 83 ms (160×120 texture recompute on key) | recorded; mandel recompute still interpreter-bound |
| module size | utilities ≤ 2 MB | hello-step 3,985 B · breakout 6,908 B · mandel 5,911 B · 2048 31,370 B · kilo 43,262 B · spout 40,454 B | met |
| guest memory peak | Vita ≤ 128 MB (no Vita host yet) | 192 KB – 1.25 MB per app (3–20 pages); spout 917 KB | recorded; enforced via manifest budget + declared memory max |
| host RSS | recorded per host | 3.4–5.7 MB in 0.2.0 Linux budget runs; not reported on Windows | recorded (Linux) |
| window frame pacing | 60 Hz target | **143–150 frames presented over ~2.5 s (~57 fps)** — X11 e2e (`scripts/e2e_gfx_window.sh`, 0.2.0) | measured |
| cold start | ≤ 1 s on Vita | headless: a few ms; spout starts playing within the first pump | recorded; no Vita host |
| idle energy | zero-idle, no busy-waiting | headless blocks on the script; window host sleeps until the next 16 ms tick (`ControlFlow::WaitUntil`) | met by design |

## Per-app numbers (`stepcore budget`, 0.3.0, Windows 11 x86_64)

| app | personality | effects | wall | host allocs | steady allocs/step | guest mem peak | module | notes |
|---|---|---|---|---|---|---|---|---|
| hello-step (3 runs) | step | 36 | 4.2 ms | 63 (2.33/step) | 0.83 (15 over 18) | 1,310,720 B | 3,985 B | p50 9.1 µs, p99 14.6 µs; ticks emit `FS_WRITE` |
| breakout `--gfx` (3 runs) | step+gfx2d | 30 | 12.9 ms | 54 (1.39/step) | **0.000** (0 over 24) | 524,288 B | 6,908 B | p50 27.8 µs, p99 1.76 ms (texture uploads) |
| mandel `--gfx` (1 run) | step+gfx2d | 9 | 242 ms | 14 (1.56/step) | 0.33 (2 over 6) | 589,824 B | 5,911 B | p50 26.9 µs, p99 83.1 ms (texture recompute) |
| kilo (1 run) | posix | 36 | 10.8 ms | **248** (was 56,365) | — | 196,608 B | 43,262 B | no steps (POSIX) |
| 2048 (1 run) | posix | 144 | 25.1 ms | **732** (was 185,356) | — | 196,608 B | 31,370 B | no steps (POSIX) |
| spout `--gfx` (1 run: enter, thrust, eof) | posix+gfx2d | 137 | 7.47 s | **716** | — | 917,504 B | 40,454 B | 65 presented frames, ~115 ms/frame in the interpreter |

Notes:

- **What changed since 0.2.0.** The step hot path was reworked so it does not allocate in steady
  state: borrowed `FrameRef`/`CmdRef`/`FrameView` decoders, `TraceLog` as a byte arena + index
  records, `PayloadPool` recycle for effect payloads and input frames, `LogBuf` arena for logs,
  `Policy::resolve` without `canonicalize` (reusable scratch, component-wise symlink check),
  interpreter `call_into`/`resume_into` with flat label/local stacks and no per-call `Vec`s,
  renderer `draw_packet` on borrowed payloads with a `last_presented` frame kept for the next
  present (no clone per frame).
- **`host allocs steady`** is the CLI's own window: every allocation after the third step of a
  run. It includes the script driver, so it is an upper bound. The strict number is the test
  suite `alloc_budget.rs` (counting global allocator around a loop of steps): 0 allocations for
  log-only hello-step, for breakout frames through the real integer renderer (`RealGfx`), and
  for mandel-style texture re-upload; `tick + FS_WRITE` is bounded to ≤3 transient allocs per
  write (observed 2 on Windows: path → UTF-16 inside `std::fs::symlink_metadata`/`File::open`).
- **POSIX apps allocate in the libc-shim as usual** (fd table, stdio buffers, malloc'd surfaces).
  kilo/2048 whole-scenario allocations dropped from 56k/185k to 248/732 because every effect
  reply and every gfx frame no longer goes through an owned `Vec<Frame>`/renderer clone.
- **spout** converts 320×240 RGB565 → RGBA8 and presents a 640×480 nearest-upscaled sprite per
  `SDL_Flip` through the interpreter: ~115 ms per presented frame headless (≈8–9 fps). It is a
  determinism/correctness showcase; AOT/JIT and a scaling present are the speed work.
- Interpreter-class speed (no AOT/JIT in 0.3.0).

## 0.2.0 baseline (Linux x86_64, AMD Ryzen 7 7840HS) — before the zero-alloc work

| app | personality | effects | wall | host allocs | guest mem peak | module | notes |
|---|---|---|---|---|---|---|---|
| hello-step (5 runs) | step | 60 (12/run) | 6.19 ms | 1810 (40.2/step) | 1,310,720 B | 4,132 B | step p50 12.9 µs |
| breakout `--gfx` (3 runs) | step+gfx2d | 27 | 35.8 ms | 33,501 (930.6/step) | 524,288 B | 7,025 B | p50 55 µs, p99 3.36 ms |
| mandel `--gfx` (3 runs) | step+gfx2d | 27 | 1655 ms | 2,316,123 (85,782/step) | 589,824 B | 6,101 B | p99 202.8 ms per recompute ×3 runs |
| kilo (1 run) | posix | 36 | 17.3 ms | 56,365 | 196,608 B | 45,885 B | no steps (POSIX) |
| 2048 (1 run) | posix | 144 | 52.5 ms | 185,356 | 196,608 B | 32,065 B | no steps (POSIX) |

## Corpus sizes (what proves the slice)

| check | result |
|---|---|
| `cargo test --workspace` | **127 passed** (abi 39 incl. gfx codec, wasm 30, rt unit 6, rt semantics 12, rt gfx_sink 6, alloc_budget 4, fork 4, aot 2, gfx renderer 16, cli 8) |
| `stepcore demo` | **25/25 checks** (adds spout: SDL 1.2 game run, pixel assertions, trace replay match) |
| `tests/conformance.sh` | **39 passed, 0 failed** (adds spout: exit/frames/PNG, two-run determinism, replay MATCH, replay PNG equality; AOT: spout built to a native image, exit 0, same digest, PNG equal) |
| `scripts/e2e_gfx_window.sh` (X11 live window) | PASS (0.2.0): XTEST keys reach `stepcore-window`, Escape exits 0, `frames_presented=143–150`, 640x480 window screenshot captured |
| parser fuzz (`stepcore-wasm` tests) | 60,000 random/mutated wasm buffers, 0 panics |
| wire/JSON fuzz (`stepcore-abi` tests) | 100,000 random buffers, 0 panics |
| PNG decode tests (`stepcore-gfx` tests) | truncated/random input returns Err, no panics |

## 0.6.0 — AOT cache, auto-pickup, parity on all six apps (issue #4)

Linux x86_64 (AMD Ryzen 7 7840HS), release build, `stepcore budget --runs 3`, interpreter
(`--no-aot`) vs native (`dist/aot/<app>.so`, auto-picked). Wall = 3 runs total. Scenes:
hello 8 ticks; kilo edit+save+quit; 2048 moves+q; spout `enter,a,eof`; breakout 5 ticks 3
keys; mandel tick/right/+/q. Every scenario has an identical effect-stream digest and (for
gfx apps) byte-identical PNG in both engines (conformance checks that on every run).

| app | module | image | interp wall | native wall | speedup | interp step mean/p50 | native step mean/p50 | steady allocs/step (i / n) |
|---|---|---|---|---|---|---|---|---|
| hello-step (51 steps) | 4,132 B | 25,016 B | 2.90 ms | 2.35 ms | 1.2× | 6.65 / 6.08 µs | 1.83 / 0.16 µs | 0 / 0 |
| kilo (posix) | 45,885 B | 125,480 B | 33.26 ms | 4.84 ms | 6.9× | — | — | — |
| game2048 (posix) | 32,065 B | 95,784 B | 64.21 ms | 4.35 ms | 14.8× | — | — | — |
| spout (posix+gfx) | 41,488 B | 108,968 B | 11,588 ms | 588 ms | 19.7× | — | — | — |
| breakout (step+gfx) | 7,025 B | 33,376 B | 15.46 ms | 10.05 ms | 1.5× | 169.3 / 24.7 µs | 3.17 / 0.95 µs | 0 / 0 |
| mandel (step+gfx) | 6,101 B | 29,224 B | 974.7 ms | 33.0 ms | 29.5× | 35.3 ms / 24.8 µs | 0.49 ms / 0.73 µs | 6 / 6 (over 27 steps) |

Notes:
- hello-step is too small for wall time to mean anything (startup dominates); its per-step
  time drops 8× in mean and 25× at p50.
- breakout is dominated by the software gfx renderer (presented frames), so the native gain
  shows in the step time, not in the wall.
- mandel's 6 steady-state host allocations in 27 steps occur in both engines (log/trace arena
  growth while the frame is being re-uploaded); not zero and not an engine difference.
- Native engine allocation fix in this release: `NativeInstance::call_into` no longer clones
  the export's result-type `Vec` per call (descriptor is `Copy`), which is why native steady
  allocations are 0 for hello-step and breakout.
- AOT images are platform-specific and committed for Linux x86_64 only; on other platforms
  `tools/build-aot.sh` rebuilds them (the metadata sidecar's transpiler version + wasm hash
  decides whether an image is reused). An image that fails to load falls back to the
  interpreter with a warning.
