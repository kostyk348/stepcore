# ADR 0001 — MVP implementation decisions (reversible)

Status: accepted for the 0.1.0 slice. These are implementation choices needed to get a
working artifact from the owner's architecture map; they do not close any of the owner's
open decisions from map §14 (fork, custom shaders, dynamic linking, TLS, name/license/
distribution, in-app threads).

## 1. Own continuable Wasm interpreter (crates/stepcore-wasm)

- **Decision**: a zero-dependency WebAssembly MVP parser + interpreter whose operand stack,
  call frames and program counter are data, supporting `Yielded` (op budget) and `Suspended`
  (blocking import) states.
- **Why**: map §4.1 accepts a mandatory interpreter fallback profile and AOT on strong hosts;
  the map also requires serialisable process state and blocking syscalls in the libc-shim
  (§8, §9) without threads. A data-stack interpreter gives suspend/resume/snapshot for free,
  keeps zero dependencies and keeps the "process = state" rule.
- **Consequence**: no SIMD/threads/exceptions in modules. Speed is interpreter-class;
  measurement is in `docs/BUDGETS.md`. AOT/JIT can later sit behind the same `Host`/`Instance`
  API. Feature subset: MVP + sign-extension + bulk memory + saturating float→int.

## 2. One host import for the POSIX personality: `sc.sys(kind, ptr, len)`

- **Decision**: the libc-shim imports a single function and multiplexes syscalls by `kind`
  with packed little-endian argument structs in guest memory (`sdk/include/sc_syscalls.h`).
- **Why**: keeps the interpreter's Host interface tiny, makes replay/audit trivial (one
  import), and lets the shim add syscalls without ABI version bumps (the kind table is
  versioned separately in `docs/ABI.md §7`).
- **Consequence**: blocking calls are syscalls that return `Suspend`; every shim call site
  must be re-entrant because the interpreter state lives across suspension.

## 3. Manifest is strict JSON (`manifest.json`)

- **Decision**: JSON subset (no floats, no unknown fields), parsed by `stepcore-abi`.
- **Why**: human-editable, diffable, language-neutral; strict rejection means a typo in
  `allow_paths` cannot silently widen capabilities.

## 4. Host-assigned request ids for POSIX effects; module-assigned for step cores

- Step cores are pure and own monotonic counters (kept in their state); the runtime validates
  `req_id != 0` on async effects and faults otherwise (`E-ABI`).
- POSIX personality: the runtime/shims-adjacent host allocates ids (`next_req`), because the
  rebuilt C code has no concept of effects. Deterministic per replay because the allocation
  order is deterministic.

## 5. Virtual clock only

- `IN_TICK.now_ms`, `SC_NOW_US`, timeouts, `SC_SLEEP` all use `HostState.clock_ms`.
- Headless host advances it by script `tick` commands, or automatically when every process is
  asleep (`--no-auto-clock` disables). POSIX traces do not record explicit script clock jumps
  — a documented boundary of replay for console apps that never call `sleep`.

## 6. Reserved ABI surface (not silently extended)

- Effect kinds 5, 6, 7, 8, 9, 15, 16 and input kinds 5, 6, 9 stay reserved exactly as in the
  map. Hosts answer them `IN_IO_ERR(unsupported)` (async) or ignore (sync).
- `fork()` → `ENOSYS` with a readable message in the shim; no fork emulation was invented.
