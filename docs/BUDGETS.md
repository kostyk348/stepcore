# Budgets and measurements (0.1.0)

Measured on 2026-12-28, Linux x86_64 (AMD Ryzen 7 7840HS), release build
(`cargo build --release`, lto, panic=abort), clang 23 wasm32 modules.
Reproduce: `./target/release/stepcore budget dist/<app>.wasm --script <file> [--sandbox DIR] [--runs N] [--json]`
and `./target/release/stepcore demo` (last block prints a budget summary).

## Targets from the owner's map (§11) vs. this slice

| metric | map target | measured | verdict |
|---|---|---|---|
| host allocations per step (hot path) | 0 after warm-up | **40.2 allocs/step** (`hello-step`, 5 runs, 45 steps) | **not met** — see below |
| step time p50 / p99 | recorded per scene | 12.9 µs / 28.2 µs (`hello-step`, 45 steps) | recorded; no target |
| module size | utilities ≤ 2 MB | hello-step 4.1 KB, kilo 44.8 KB, 2048 31.3 KB | met |
| guest memory peak | Vita ≤ 128 MB per app (no Vita host yet) | hello-step 1.25 MB (20 pages), kilo 192 KB (3 pages), 2048 192 KB (3 pages) | recorded; limits enforced via manifest `budget.mem_bytes` + declared wasm max |
| host RSS | recorded per host | 3.3–5.6 MB in budget runs | recorded |
| cold start | ≤ 1 s on Vita | ~2–5 ms headless (run wall time incl. interpreter start), no Vita host | recorded, not applicable to Vita yet |
| idle energy | zero-idle, no busy-waiting | headless host blocks on the script; no spin loops in runtime | met by design (no wall-clock loop) |

## Per-app numbers (`stepcore budget`)

| app | personality | effects | wall (1 run) | host allocs | guest mem peak | module |
|---|---|---|---|---|---|---|
| hello-step (scripted 5 runs) | step | 60 (12/run) | 6.19 ms total | 1810 (40.2/step) | 1,310,720 B | 4,132 B |
| kilo (open, type 2 lines, Ctrl-S, Ctrl-Q) | posix | 36 | 17.25 ms | 56,365 | 196,608 B | 45,885 B |
| 2048 (4 moves, quit q+y) | posix | 144 | 52.53 ms | 185,356 | 196,608 B | 32,065 B |

Notes:

- `host allocs` counts every Rust allocation made in the host process during the
  scenario (including the Wasm interpreter, effect decoding, trace recording, log
  strings and screen buffer). It is measured with a counting `#[global_allocator]`
  in the CLI.
- `host allocs per step` is defined for `step` cores only (POSIX processes do not
  have ABI steps; they run until a blocking syscall).
- **The zero-allocation-per-step target is not met.** The 40.2 allocs/step in
  `hello-step` come from the current straightforward implementation: encoding each
  input frame, decoding the effects stream into owned frames, copying the new state
  bytes, and appending trace records. Reaching 0 requires arena reuse in the hot
  loop (borrowed effect views into guest memory, reusable frame buffers, optional
  trace buffer growth) — tracked as the next budget work, not claimed as done.
- The Wasm interpreter itself is interpreter-class (no AOT/JIT in 0.1.0); hello-step
  steps cost ~13 µs each in release mode on this machine.

## Corpus sizes (what proves the slice)

| check | result |
|---|---|
| `cargo test --workspace` | 93 passed (abi 36, wasm 30, rt unit 7, rt semantics 12, cli 8) |
| `stepcore demo` (end-to-end: hello-step determinism + replay, kilo edit/save/replay, 2048 replay) | 14/14 checks |
| `tests/conformance.sh` (CLI-level conformance incl. tampered trace rejection, budget JSON) | 16 passed, 0 failed |
| parser fuzz (in `stepcore-wasm` tests) | 60,000 random/mutated buffers, 0 panics |
| wire/JSON fuzz (in `stepcore-abi` tests) | 100,000 random buffers, 0 panics |
