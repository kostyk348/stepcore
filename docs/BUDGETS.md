# Budgets and measurements (0.2.0)

Measured on 2026-12-28, Linux x86_64 (AMD Ryzen 7 7840HS), release build
(`cargo build --release`, lto, panic=abort), clang 23 wasm32 modules.
Reproduce: `./target/release/stepcore budget dist/<app>.wasm --script <file> [--gfx] [--runs N] [--json]`
and `./target/release/stepcore demo` (last block prints a budget summary).

## Targets from the owner's map (§11) vs. this slice

| metric | map target | measured | verdict |
|---|---|---|---|
| host allocations per step (hot path) | 0 after warm-up | **40.2/step** (hello-step), **930.6/step** (breakout, 3 runs), **85,782/step** (mandel, texture uploads) | **not met** — see below |
| step time p50 / p99 | recorded per scene | hello-step 12.9 / 28.2 µs; breakout 55.4 / 3358 µs (texture upload spikes); mandel 55.9 µs / 202.8 ms (recompute on key) | recorded; mandel recompute is visibly slow (interpreter) |
| module size | utilities ≤ 2 MB | hello-step 4.1 KB · breakout 7.0 KB · mandel 6.1 KB · 2048 32.1 KB · kilo 44.8 KB | met |
| guest memory peak | Vita ≤ 128 MB (no Vita host yet) | 192 KB – 1.25 MB per app (3–20 pages) | recorded; enforced via manifest budget + declared memory max |
| host RSS | recorded per host | 3.4–5.7 MB in budget runs | recorded |
| window frame pacing | 60 Hz target | **143–150 frames presented over ~2.5 s (~57 fps)** — X11 e2e (`scripts/e2e_gfx_window.sh`) | measured |
| cold start | ≤ 1 s on Vita | headless: ~2–5 ms; window host: window + first frame within the 0.2 s poll window of the e2e | recorded; no Vita host |
| idle energy | zero-idle, no busy-waiting | headless blocks on the script; window host sleeps until the next 16 ms tick (`ControlFlow::WaitUntil`) | met by design |

## Per-app numbers (`stepcore budget`)

| app | personality | effects | wall | host allocs | guest mem peak | module | notes |
|---|---|---|---|---|---|---|---|
| hello-step (5 runs) | step | 60 (12/run) | 6.19 ms | 1810 (40.2/step) | 1,310,720 B | 4,132 B | step p50 12.9 µs |
| breakout `--gfx` (3 runs) | step+gfx2d | 27 | 35.8 ms | 33,501 (930.6/step) | 524,288 B | 7,025 B | p50 55 µs, p99 3.36 ms (texture uploads) |
| mandel `--gfx` (3 runs) | step+gfx2d | 27 | 1655 ms | 2,316,123 (85,782/step) | 589,824 B | 6,101 B | p99 202.8 ms per texture recompute ×3 runs |
| kilo (1 run) | posix | 36 | 17.3 ms | 56,365 | 196,608 B | 45,885 B | no steps (POSIX) |
| 2048 (1 run) | posix | 144 | 52.5 ms | 185,356 | 196,608 B | 32,065 B | no steps (POSIX) |

Notes:

- `host allocs` counts every Rust allocation made in the host process during the scenario
  (counting `#[global_allocator]` in the CLI): interpreter, frame decode, texture payload
  copies (76.8 KB per mandel upload), renderer command vectors, trace records.
- **Zero allocations per step is still not met.** Step-core 40.2/step is the same
  straightforward pipeline as 0.1.0; gfx numbers are dominated by per-upload texture
  payload copies and the renderer's command vectors. Arena reuse and borrowed buffers are
  the next budget work — not claimed as done.
- mandel: the 160×120×64-iteration recompute runs inside the interpreter (≈200 ms per key
  press in release); pan/zoom answers are therefore not interactive yet. Breakout's p50 is
  55 µs/step with one 3.4 ms spike per texture upload.
- Interpreter-class speed (no AOT/JIT in 0.2.0), unchanged.

## Corpus sizes (what proves the slice)

| check | result |
|---|---|
| `cargo test --workspace` | **118 passed** (abi 39 incl. gfx codec, wasm 30, rt unit 7, rt semantics 12, rt gfx_sink 6, gfx renderer 16, cli 8) |
| `stepcore demo` | **22/22 checks** (adds breakout/mandel frames, pixel assertions, PNG roundtrip, byte-identical PNG from replay) |
| `tests/conformance.sh` | **28 passed, 0 failed** (adds `--gfx/--shot` CLI, replay PNG equality, E-PROFILE refusal without `--gfx`) |
| `scripts/e2e_gfx_window.sh` (X11 live window) | PASS: XTEST keys reach `stepcore-window`, Escape exits 0, `frames_presented=143–150`, 640x480 window screenshot captured |
| parser fuzz (`stepcore-wasm` tests) | 60,000 random/mutated wasm buffers, 0 panics |
| wire/JSON fuzz (`stepcore-abi` tests) | 100,000 random buffers, 0 panics |
| PNG decode tests (`stepcore-gfx` tests) | truncated/random input returns Err, no panics |
