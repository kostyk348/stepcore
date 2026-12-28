# StepCore

**English** · [Русский](README.ru.md)

![banner](docs/banner.png)

[![tests](https://img.shields.io/badge/tests-118%20rust%20%2B%2022%20demo%20%2B%2028%20conformance-brightgreen)](#tests-and-proof)
[![version](https://img.shields.io/badge/version-0.2.0-blue)](CHANGELOG.md)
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
a software renderer and a desktop window host — plus five apps: the reference `hello-step`
core, **breakout** (2D game) and **mandel** (Mandelbrot viewer utility) written against the
gfx2d profile, and **kilo** (text editor) and **2048** (game) rebuilt from their original
Linux sources.

## What is in the box

| piece | where | what it does |
|---|---|---|
| ABI 1.0 spec | [docs/ABI.md](docs/ABI.md) | input frames, effects stream, manifest, trace logs, step-core and POSIX personae |
| `stepcore-abi` | `crates/stepcore-abi` | strict wire codec, payload helpers, manifest JSON validator, trace log, FNV-1a 64 digest |
| `stepcore-wasm` | `crates/stepcore-wasm` | zero-dependency WebAssembly MVP parser/validator + interpreter with **suspend / resume / yield** (call stack is data) |
| `stepcore-rt` | `crates/stepcore-rt` | process machines (step + POSIX), effect outbox (timeout, cancel, backpressure, ordering), `GfxSink` routing, capability policy, virtual clock, trace replay |
| `stepcore-gfx` | `crates/stepcore-gfx` | zero-dependency integer software renderer (clear / rect / sprite / text, 8x16 bitmap font) + deterministic PNG writer/reader |
| `stepcore` CLI | `crates/stepcore-cli` | headless host: `run`, `replay`, `budget`, `demo`, ANSI screen snapshot, `--gfx`/`--shot` PNG snapshots |
| `stepcore-window` | `crates/stepcore-window` | desktop window host (winit 0.30 + softbuffer 0.4 — the only crate with external deps): 60 Hz ticks, keyboard → `IN_KEY`, frames presented |
| C SDK | `sdk/` | step-core SDK (`sdk/step-sdk/stepcore_sdk.h`), gfx2d SDK (`sdk/gfx2d/stepcore_gfx.h`), libc-shim + crt0 (`sdk/libc-shim/`), headers (`sdk/include/`) |
| apps | `apps/`, `dist/` | `hello-step`, `breakout`, `mandel` (step cores), `kilo`, `game2048` (POSIX, vendored upstream sources, unmodified) |

Screens rendered by `stepcore run` from the real console byte stream:

| kilo (rebuilt from antirez/kilo) | 2048 (rebuilt from mevdschee/2048.c) |
|---|---|
| ![kilo](docs/shots/kilo.png) | ![2048](docs/shots/2048.png) |

gfx2d apps (step cores, rendered by the software renderer):

| breakout (game, headless `--shot`) | mandel (utility, headless `--shot`) | live window (`stepcore-window`, X11) |
|---|---|---|
| ![breakout](docs/shots/breakout.png) | ![mandel](docs/shots/mandel.png) | ![window](docs/shots/breakout-window.png) |

## Quickstart

Requirements: Rust ≥ 1.75, `clang` with the wasm32 target (`wasm-ld`), `llvm-nm` (for the
build script's import/export check). The core crates (abi, wasm, rt, cli, gfx) have zero
crates.io dependencies; only the desktop window host pulls `winit` + `softbuffer`.

```bash
cargo build --release            # target/release/stepcore + stepcore-window
bash tools/build-apps.sh         # rebuild dist/*.wasm from the C sources (clang -> wasm32)
./target/release/stepcore demo   # end-to-end self-check: expect 22/22 checks passed
cargo test --workspace           # 118 Rust tests
bash tests/conformance.sh ./target/release/stepcore   # 28 conformance checks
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
sdk:   stepcore_sdk.h + gfx2d/stepcore_gfx.h        libc-shim (shim.c) + crt0.c
             |                                       | one import: sc.sys(kind, ptr, len)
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

- `cargo test --workspace` → **118 passed** (abi 39 incl. gfx codec, wasm 30, rt unit 7, rt
  semantics 12, rt gfx_sink 6, gfx renderer 16, cli 8); parser fuzz: 60,000 random/mutated
  wasm buffers, wire+JSON fuzz: 100,000 buffers, PNG decode fuzz on truncated/random input —
  no panics.
- `stepcore demo` → **22/22 checks**: hello-step determinism and replay, kilo edited+ saved
  file and screen, 2048 moves and screen, breakout frames + pixel assertions (background,
  bricks, paddle), PNG roundtrip, **byte-identical PNG from replay**, mandel fractal colors
  and replay.
- `tests/conformance.sh` → **28 passed, 0 failed** (adds `--gfx/--shot`, replay PNG equality,
  `E-PROFILE` refusal when `--gfx` is missing).
- `scripts/e2e_gfx_window.sh` on X11 → PASS: real window via `stepcore-window`, XTEST keys
  delivered, Escape exits with `exit=Some(0)`, `frames_presented=143–150` over ~2.5 s (~57 fps),
  640x480 window screenshot captured (`docs/shots/breakout-window.png`).

Measured numbers (full table and caveats in [docs/BUDGETS.md](docs/BUDGETS.md)):

| metric | measured |
|---|---|
| module size | hello-step 4,132 B · breakout 7,025 B · mandel 6,101 B · 2048 32,065 B · kilo 45,885 B |
| step time (release) | hello-step p50 12.9 µs · breakout p50 55 µs (p99 3.36 ms texture upload) · mandel p99 203 ms (texture recompute per key) |
| guest memory peak | hello-step 1.25 MB · breakout 512 KB · mandel 576 KB · kilo/2048 192 KB |
| host allocations per step | **40.2** hello-step · **930** breakout · **85,782** mandel — target 0 **not met yet** |
| window pacing (X11 e2e) | 143 frames in ~2.5 s ≈ 57 fps at 640x480 |
| host RSS in budget runs | 3.4–5.7 MB |

## Honest limitations

This is a working slice, not the whole map. What is **not** here:

- **No Android host, PS Vita host, gfx3d, audio, network, spawn, or package repository.**
  gfx2d (2D command buffer, software renderer, desktop window host) is implemented; gfx3d
  (profile bit 2) and the other reserved effect kinds answer `IN_IO_ERR(unsupported)` /
  `ENOSYS`. Nothing was silently invented (open owner decisions in map §14 stay open, see
  [docs/adr/0001-mvp-decisions.md](docs/adr/0001-mvp-decisions.md),
  [docs/adr/0002-gfx2d-and-desktop-host.md](docs/adr/0002-gfx2d-and-desktop-host.md)).
- **gfx2d is for step cores only** — no SDL-shim for POSIX apps yet. The window host is a
  single fixed-size window (Linux/X11 verified; Wayland path compiled via winit), no resize,
  no gamepad, no audio; the renderer is integer pixel-art (nearest scaling, no anti-aliasing).
  `mandel` recomputes its 160×120×64 texture in the interpreter (~200 ms per key).
- **`fork()` returns `ENOSYS`** in the libc-shim (map §9: the owner's fork idea is not invented here).
- **Zero allocations per step is not achieved** (40.2/step hello-step, 930/step breakout,
  85,782/step mandel; arena reuse and borrowed texture buffers are next).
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
crates/stepcore-rt      runtime: process machines, GfxSink, policy, replay
crates/stepcore-gfx     software gfx2d renderer + PNG writer/reader (zero deps)
crates/stepcore-cli     `stepcore` binary (headless host)
crates/stepcore-window  `stepcore-window` binary (winit + softbuffer desktop host)
sdk/                    C headers, step-core SDK, gfx2d SDK, libc-shim + crt0
apps/hello-step, apps/breakout, apps/mandel, apps/kilo, apps/game2048
dist/                   built .wasm + manifest.json
scripts/e2e_gfx_window.sh   live X11 window e2e (xdotool keys + import screenshot)
tests/conformance.sh    CLI-level conformance
docs/                   ABI, ARCH, BUDGETS, PROVENANCE, ADR, shots, DEMO.txt
tools/build-apps.sh     clang -> wasm32 build
```

## License

MIT (see [LICENSE](LICENSE)). Vendored app sources keep their upstream licenses:
kilo — BSD-2-Clause (`apps/kilo/vendor/LICENSE`), 2048 — MIT (`apps/game2048/vendor/LICENSE`).
