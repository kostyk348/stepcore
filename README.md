# StepCore

**English** · [Русский](README.ru.md)

![banner](docs/banner.png)

[![tests](https://img.shields.io/badge/tests-93%20rust%20%2B%2014%20demo%20%2B%2016%20conformance-brightgreen)](#tests-and-proof)
[![version](https://img.shields.io/badge/version-0.1.0-blue)](CHANGELOG.md)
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

This repository is the first working slice (map stages 0 and the console part of stage 2):
ABI 1.0 + a headless host, a zero-dependency continuable Wasm interpreter, a C libc-shim,
and three apps — the reference `hello-step` core plus **kilo** (text editor) and **2048**
(game) rebuilt from their original sources.

## What is in the box

| piece | where | what it does |
|---|---|---|
| ABI 1.0 spec | [docs/ABI.md](docs/ABI.md) | input frames, effects stream, manifest, trace logs, step-core and POSIX personae |
| `stepcore-abi` | `crates/stepcore-abi` | strict wire codec, payload helpers, manifest JSON validator, trace log, FNV-1a 64 digest |
| `stepcore-wasm` | `crates/stepcore-wasm` | zero-dependency WebAssembly MVP parser/validator + interpreter with **suspend / resume / yield** (call stack is data) |
| `stepcore-rt` | `crates/stepcore-rt` | process machines (step + POSIX), effect outbox (timeout, cancel, backpressure, ordering), capability policy, virtual clock, trace replay |
| `stepcore` CLI | `crates/stepcore-cli` | headless host: `run`, `replay`, `budget`, `demo`, ANSI screen snapshot |
| C SDK | `sdk/` | step-core SDK header (`sdk/step-sdk/stepcore_sdk.h`), libc-shim + crt0 (`sdk/libc-shim/`), headers (`sdk/include/`) |
| ported apps | `apps/`, `dist/` | `hello-step` (step core), `kilo` and `game2048` (POSIX, vendored upstream sources, unmodified) |

Screens rendered by `stepcore run` from the real console byte stream:

| kilo (rebuilt from antirez/kilo) | 2048 (rebuilt from mevdschee/2048.c) |
|---|---|
| ![kilo](docs/shots/kilo.png) | ![2048](docs/shots/2048.png) |

## Quickstart

Requirements: Rust ≥ 1.75, `clang` with the wasm32 target (`wasm-ld`), `llvm-nm` (for the
build script's import/export check). Zero Rust crate dependencies; `cargo build --offline`
works after the first fetch of nothing (std only).

```bash
cargo build --release            # CLI: target/release/stepcore
bash tools/build-apps.sh         # rebuild dist/*.wasm from the C sources (clang -> wasm32)
./target/release/stepcore demo   # end-to-end self-check: expect 14/14 checks passed
cargo test --workspace           # 93 Rust tests
bash tests/conformance.sh ./target/release/stepcore   # 16 conformance checks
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
apps:  hello-step (step core)                 kilo, game2048 (POSIX, rebuilt from C)
             |                                     |
sdk:   stepcore_sdk.h                       libc-shim (shim.c) + crt0.c
             |                                     |  one import: sc.sys(kind, ptr, len)
ABI:   input_frame / effects_stream / manifest.json                          (stepcore-abi)
             |                                     |
runtime: step machine   |   POSIX machine (suspend on blocking syscalls)    (stepcore-rt)
             |                                     |
wasm:  zero-dependency continuable WebAssembly MVP interpreter               (stepcore-wasm)
             |                                     |
host:  headless CLI: run / replay / budget / demo + ANSI screen snapshot    (stepcore-cli)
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
  `E-TRAP`/`E-ABI` faults, never host crashes.

## Tests and proof

Real output of this working tree is stored in [docs/DEMO.txt](docs/DEMO.txt) and
[docs/CONFORMANCE.txt](docs/CONFORMANCE.txt):

- `cargo test --workspace` → **93 passed** (abi 36, wasm 30, rt unit 7, rt semantics 12, cli 8);
  parser fuzz: 60,000 random/mutated wasm buffers, wire+JSON fuzz: 100,000 buffers — no panics.
- `stepcore demo` → **14/14 checks**: hello-step determinism and replay, kilo edited+ saved file
  and screen, 2048 moves and screen, replay for all three.
- `tests/conformance.sh` → **16 passed, 0 failed**.

Measured numbers (full table and caveats in [docs/BUDGETS.md](docs/BUDGETS.md)):

| metric | measured |
|---|---|
| module size | hello-step 4,132 B · kilo 45,885 B · 2048 32,065 B |
| step time (`hello-step`, release) | p50 12.9 µs · p99 28.2 µs |
| guest memory peak | hello-step 1.25 MB · kilo 192 KB · 2048 192 KB |
| host allocations per step | **40.2** (`hello-step`) — target 0 **not met yet** |
| host RSS in budget runs | 3.3–5.6 MB |

## Honest limitations

This is a working slice, not the whole map. What is **not** here:

- **No GUI desktop host, Android host, PS Vita host, gfx2d/gfx3d command buffer, audio,
  network, spawn, or package repository.** Reserved effect kinds answer `IN_IO_ERR(unsupported)`
  / `ENOSYS`; nothing was silently invented (open owner decisions in map §14 stay open, see
  [docs/adr/0001-mvp-decisions.md](docs/adr/0001-mvp-decisions.md)).
- **`fork()` returns `ENOSYS`** in the libc-shim (map §9: the owner's fork idea is not invented here).
- **Zero allocations per step is not achieved** (40.2 allocs/step measured; arena reuse is next).
- **Interpreted, not AOT** — steps cost ~13 µs on this machine; the interpreter is the mandatory
  fallback profile of map §4.1, AOT/JIT sits behind the same `Instance`/`Host` API later.
- **Wasm validation is structural** (sections, indices, limits, opcodes); full operand-stack type
  checking is not implemented — type/arity misuse traps at runtime. Engine safety caps: 4096
  pages (256 MiB) memory, 4096 call frames. No SIMD/threads/exceptions/GC/tail calls.
- **libc-shim is a console subset**: no `fork`, `exec`, `mmap`, `ptrace`, `/proc`; `fcntl` is
  `ENOSYS`; signal handlers are stored but never delivered; `tcgetattr` returns zeros and
  `tcsetattr` is a no-op; `select` only reports fd 0 readable; `strtod` covers decimal+exponent
  (no hex/inf/nan); `sscanf` is a practical subset; static linking only.
- **POSIX replay** records effect replies, not explicit script `tick` clock jumps; traces of
  console apps that never call `sleep` replay identically (kilo and 2048 do; verified).
- **No CI run in GitHub Actions yet** — the workflow is in
  [tools/ci.workflow.yml](tools/ci.workflow.yml) and runs locally as the three commands
  above; pushing a workflow file needs the `workflow` token scope (see the release notes).

## Building your own app

- **Step core**: include `sdk/step-sdk/stepcore_sdk.h`, export `memory`, `sc_in_buf`,
  `sc_state_buf`, `step`; compile with
  `clang --target=wasm32 -nostdlib -O2 -Wl,--no-entry -Wl,--export=step -Wl,--export=sc_in_buf -Wl,--export=sc_state_buf -Wl,--export-memory -Wl,--max-memory=<bytes> -Wl,-z,stack-size=65536`.
  Note `-Wl,--export-memory` (plain `--export=memory` fails with this wasm-ld).
- **POSIX app**: compile upstream C against `sdk/include` (`-nostdinc -isystem $(clang -print-resource-dir)/include -isystem sdk/include`)
  and link `sdk/libc-shim/crt0.c` + `shim.c`, exporting `_start`, `sc_args_buf`, `memory`.
  See `tools/build-apps.sh`.
- Add `dist/<name>.manifest.json` per [docs/ABI.md §5](docs/ABI.md) (strict JSON, unknown fields rejected).

## Repository layout

```
crates/stepcore-abi     wire formats / manifest / trace            (docs/ABI.md)
crates/stepcore-wasm    wasm MVP parser + continuable interpreter
crates/stepcore-rt      runtime: process machines, policy, replay
crates/stepcore-cli     `stepcore` binary
sdk/                    C headers, step-core SDK, libc-shim + crt0
apps/hello-step, apps/kilo, apps/game2048   sources (vendor = upstream, sha256-verified)
dist/                   built .wasm + manifest.json
tests/conformance.sh    CLI-level conformance
docs/                   ABI, ARCH, BUDGETS, PROVENANCE, ADR, shots, DEMO.txt
tools/build-apps.sh     clang -> wasm32 build
```

## License

MIT (see [LICENSE](LICENSE)). Vendored app sources keep their upstream licenses:
kilo — BSD-2-Clause (`apps/kilo/vendor/LICENSE`), 2048 — MIT (`apps/game2048/vendor/LICENSE`).
