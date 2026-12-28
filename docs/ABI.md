# StepCore ABI 1.0

Status: normative for the MVP. Every host, runtime and SDK file must agree with this
document; changes require an ADR in `docs/adr/` and a bump of the minor version.

All integers are little-endian. All offsets/lengths are byte counts. Strings are UTF-8.

## 1. Wire frames

```
input_frame    = [kind:u16][flags:u16][req_id:u64][payload_len:u32][payload: payload_len bytes]
effects_stream = [count:u32][effect_0][effect_1]...[effect_{count-1}]
effect         = same layout as input_frame
```

- `req_id` is assigned by the emitter and is monotonically increasing per emitter.
  Synchronous effects (none in ABI 1.0 except `EFF_EXIT`, which uses 0) carry `req_id = 0`.
  Every asynchronous effect carries `req_id != 0`.
- A reply to an asynchronous effect is an input frame `IN_IO_OK` or `IN_IO_ERR` with the
  same `req_id`.
- The decoder rejects: truncated frames, `payload_len` larger than the remaining bytes,
  trailing bytes after the declared frame count, unknown `count` mismatch.

## 2. Input kinds

| id | name | payload |
|----|------|---------|
| 1 | `IN_BOOT` | `abi_major:u16, abi_minor:u16, profiles:u64 (bitmask), ram_bytes:u64, step_budget_us:u32` — 24 bytes |
| 2 | `IN_TICK` | `dt_ms:u32, now_ms:u64` — 12 bytes; virtual monotonic clock |
| 3 | `IN_KEY` | `code:u32, mods:u32` — 8 bytes (code: ASCII/Unicode codepoint for printable keys, else one of `KEY_*` below) |
| 4 | `IN_TEXT` | UTF-8 bytes |
| 5 | `IN_POINTER` | reserved (event kind u8, x i32, y i32, buttons u16) |
| 6 | `IN_GAMEPAD` | reserved |
| 7 | `IN_IO_OK` | reply payload (bytes); empty means "success, nothing returned" |
| 8 | `IN_IO_ERR` | `code:u32, msg:utf8...`; codes: 1=timeout, 2=cancelled, 3=denied, 4=not_found, 5=io, 6=unsupported, 7=backpressure |
| 9 | `IN_NET_EVENT` | reserved |
| 10 | `IN_BUDGET_PRESSURE` | `level:u8` (1=low, 2=medium, 3=critical), `free_bytes:u64` — 9 bytes |
| 11 | `IN_LIFECYCLE` | `event:u32`: 1=pause, 2=resume, 3=terminate, 4=focus_lost, 5=focus_gain |

Key codes: printable keys use the Unicode codepoint; special keys start at 0x110000:
`KEY_ESC=0x110000, KEY_ENTER=0x110001, KEY_BACKSPACE=0x110002, KEY_TAB=0x110003,
KEY_UP=0x110004, KEY_DOWN=0x110005, KEY_LEFT=0x110006, KEY_RIGHT=0x110007,
KEY_DEL=0x110008, KEY_HOME=0x110009, KEY_END=0x11000A, KEY_PGUP=0x11000B, KEY_PGDN=0x11000C`.

## 3. Effect kinds

| id | name | payload | reply |
|----|------|---------|-------|
| 1 | `EFF_LOG` | `level:u8, msg:utf8` | sync (`req_id=0`) |
| 2 | `EFF_FS_READ` | `path_len:u16, path, offset:u64, len:u32` | `IN_IO_OK` = bytes read (may be shorter: EOF/partial) |
| 3 | `EFF_FS_WRITE` | `path_len:u16, path, offset:u64, data...` | `IN_IO_OK` = `written:u32` (partial allowed) |
| 4 | `EFF_FS_STAT` | `path_len:u16, path` | `IN_IO_OK` = `size:u64, kind:u8` (1=file, 2=dir) |
| 5 | `EFF_FS_LIST` | `path_len:u16, path` | reserved in MVP |
| 6 | `EFF_NET_CONNECT` | reserved | reserved |
| 7 | `EFF_NET_SEND` | reserved | reserved |
| 8 | `EFF_NET_RECV` | reserved | reserved |
| 9 | `EFF_SPAWN` | reserved (posix_spawn-shaped, §9 of the map) | reserved |
| 10 | `EFF_CANCEL` | `target_req_id:u64` | sync; host answers the cancelled effect with `IN_IO_ERR(cancelled)` and never stays silent |
| 11 | `EFF_EXIT` | `code:i32` | process ends; host does not reply |
| 12 | `EFF_STREAM_OUT` | `fd:u8, bytes...` | sync (console/app stdout; `fd` 1 or 2) |
| 13 | `EFF_STREAM_IN` | `fd:u8, max_len:u32` | `IN_IO_OK` = bytes (`len=0` means EOF) |
| 14 | `EFF_TTY_SIZE` | empty | `IN_IO_OK` = `cols:u16, rows:u16` |
| 15 | `EFF_GFX_FRAME` | reserved (command buffer, map §7) | sync |
| 16 | `EFF_AUDIO_WRITE` | reserved | reserved |
| 17 | `EFF_FS_TRUNCATE` | `path_len:u16, path, size:u64` | `IN_IO_OK` (empty) |

Rules every host and runtime must implement (map §4.3):

- **Cancellation**: `EFF_CANCEL(req)` makes the host reply `IN_IO_ERR(cancelled)` for the
  in-flight effect `req` (or an immediate `IN_IO_ERR(cancelled)` if still queued). Never silent.
- **Timeout**: each async effect has a deadline (`EFF_FS_*` default in runtime: 5000 ms of
  virtual time). Expiry produces `IN_IO_ERR(timeout)`, never a hang.
- **Partial execution**: `EFF_FS_WRITE`/`EFF_FS_READ` replies carry the actual byte count.
- **Backpressure**: the runtime caps in-flight async effects per process (default 32); the
  overflow reply is `IN_IO_ERR(backpressure)` and the process must shrink its request rate.
- **Ordering**: effects of one class execute in emission order unless the payload says otherwise.
- **Unknown result**: after a host crash between effect and reply, dangerous effects must
  carry an idempotency key derived from `req_id` + process id; MVP records `req_id` in the
  audit log for every `EFF_FS_WRITE`.

## 4. Profiles (capability bits)

Bitmask in `IN_BOOT.profiles`:

| bit | profile |
|-----|---------|
| 0 | `core` (ticks, input, files, timers, log, streams) |
| 1 | `gfx2d` |
| 2 | `gfx3d` |
| 3 | `audio` |
| 4 | `net` |
| 5 | `platform` |
| 6 | `legacy-thin` |
| 7 | `modern-host` |

A host that does not offer a profile the manifest declares as optional must still start the
app; the app degrades. A missing required profile refuses startup with a readable error.

## 5. Manifest (`manifest.json`)

```json
{
  "name": "kilo",
  "version": "0.1.0",
  "abi": "1.0",
  "personality": "posix",
  "entry": "dist/kilo.wasm",
  "profiles": ["core"],
  "optional_profiles": [],
  "allow_paths": ["."],
  "allow_net": [],
  "budget": { "mem_bytes": 16777216, "step_us": 16000 }
}
```

- `personality`: `"step"` (direct ABI core) or `"posix"` (libc-shim rebuild).
- `allow_paths`: sandbox-relative path prefixes the app may read/write. Default sandbox
  root is the directory the host is given (`--sandbox DIR`).
- `allow_net`: host:port entries; empty in MVP (no net profile yet).
- `budget.mem_bytes`: maximum linear memory for the module; code pages beyond it trap.
- `budget.step_us`: time budget for one step/slice.
- Unknown fields are rejected (so typos cannot silently disable a capability).

The manifest is JSON with a strict subset parser in `stepcore-abi`: objects, arrays,
strings (with `\" \\ \/ \n \r \t \uXXXX`), integers, `true`, `false`, `null`. No floats.

## 6. Step-core Wasm ABI (`personality: "step"`)

A module is a wasm32 module, WebAssembly MVP + sign-extension + bulk-memory (no SIMD,
threads, GC, exceptions, tail calls, WASI). It imports nothing. It exports:

- `memory` — linear memory, `min` pages arbitrary, `max` pages must be declared and
  `max * 65536 <= budget.mem_bytes`.
- `sc_in_buf() -> i32` — pointer to a static input buffer, capacity `IN_CAP = 65536`.
- `sc_state_buf() -> i32` — pointer to a static state buffer, capacity `STATE_CAP = 65536`.
- `step(in_len: i32, state_len: i32) -> i32` — reads the input frame from `sc_in_buf`,
  reads the previous opaque `state_ctx` from `sc_state_buf`, writes the new state back into
  `sc_state_buf` (reading old bytes before overwriting — e.g. into a module-local scratch),
  writes an `effects_stream` into module memory and returns the pointer to a 16-byte result
  record written in its own memory:

  ```
  [new_state_len: u32][effects_ptr: u32][effects_len: u32][reserved: u32]
  ```

Host checks: `in_len <= IN_CAP`, `state_len <= STATE_CAP`, `new_state_len <= STATE_CAP`,
`effects_ptr + effects_len <= memory.len()`. Violation = process fault `E-ABI`, not a host
crash. A module trap (unreachable, OOB, div by zero, stack overflow) = process fault `E-TRAP`.
The host owns the state bytes between steps; a process snapshot is
`state_ctx || bytes` and is replayable on any host.

## 7. POSIX personality (`personality: "posix"`)

A rebuilt Linux C program. Entry: `_start` (no args; the runtime fills the argument buffer
first). Exports: `memory`, `_start`, `sc_args_buf() -> i32` (capacity `ARGS_CAP = 32768`).

Runtime writes into `sc_args_buf`: `argc:u32`, then for each argument `len:u32, bytes...`,
then `envc:u32=0`; then calls `_start`.

Imports (module `"sc"`):

- `sys(kind: i32, ptr: i32, len: i32) -> i32` — the single syscall gate. `ptr/len` point
  to an argument struct in the caller's memory (see `sdk/include/sc_syscalls.h`).
  Returns `>= 0` on success (bytes transferred / 0), or `-errno` (POSIX numbers).
- `sys` may **suspend** the interpreter (blocking read, time/stat/fs calls, sleep): the
  runtime emits the matching effect (wire format §3) with a fresh `req_id`, waits for the
  host reply, writes reply bytes into wasm memory, and resumes the call stack with the
  return value. There is no second import.

Syscall kinds (`kind` argument):

| id | name | args struct (all u32 unless noted) | effect emitted |
|----|------|-------------------------------------|----------------|
| 1 | `SC_WRITE` | `fd:i32, buf:u32, len:u32` (console) or `fd:i32, buf:u32, len:u32, offset:i64, path_ptr:u32, path_len:u32` (file, 28 bytes) | fd 1/2 → `EFF_STREAM_OUT`; fd>=3 → `EFF_FS_WRITE` |
| 2 | `SC_READ` | `fd:i32, buf:u32, len:u32, offset:i64, path_ptr:u32, path_len:u32` | fd 0 → `EFF_STREAM_IN`; fd>=3 → `EFF_FS_READ` |
| 3 | `SC_FS_STAT` | `path_ptr:u32, path_len:u32, out_ptr:u32` → writes `size:i64, kind:i32` at `out_ptr` | `EFF_FS_STAT` |
| 4 | `SC_TTY_SIZE` | `cols_ptr:u32, rows_ptr:u32` → writes `u16` each | `EFF_TTY_SIZE` |
| 5 | `SC_NOW_US` | `out_ptr:u32` → writes `now_us:i64` (virtual clock) | none (runtime-served, deterministic) |
| 6 | `SC_RAND` | none → returns deterministic 32-bit PRNG value | none (runtime-served) |
| 7 | `SC_EXIT` | `code:i32` | `EFF_EXIT` (no return) |
| 8 | `SC_SLEEP` | `us:u32` | none (runtime suspends process until virtual clock advances `us`; deterministic) |
| 9 | `SC_TRUNCATE` | `path_ptr:u32, path_len:u32, size:i64` → sets file length to `size` (used by `fopen(..., "w")`) | `EFF_FS_TRUNCATE` (kind 17) |

The shim keeps the fd table (path, offset, mode) in module memory. `fd 0/1/2` are the
console. `SC_SLEEP` is a blocking call: the runtime parks the process with a wake-up
time on the virtual clock; a host tick (`IN_TICK`) advances that clock and wakes it.

Limits: memory `max` pages enforced; stack pointer starts at `__heap_base` with module
stack size from the linker (`-z stack-size`); hitting the guard page traps = `E-STACK`.

## 8. Trace logs and replay

A trace file `*.sctrace`:

```
magic "SCTR" | version:u8 = 1
records: [tag:u8][len:u32][bytes]
  tag 1 = input_frame (delivered to the process)
  tag 2 = effects_stream (emitted by the process)
```

A replay feeds the recorded inputs to the same module and must reproduce a byte-identical
effects stream per step; the comparison digest is FNV-1a 64 over the concatenated
`effects_stream` bytes (`stepcore_abi::digest64`).

## 9. Virtual clock

`IN_TICK.now_ms` / `SC_NOW_US` / timeouts / `SC_SLEEP` all use the runtime's virtual clock.
The host starts it at 0 and advances it only through explicit ticks. Therefore wall-clock
time never leaks into a core, and a trace replays identically on any machine.

## 10. Not in MVP (reserved, must fail with a readable error)

`fork()` (ENOSYS per the map §9), `ptrace`, `/proc`, executable `mmap`, dynamic linking,
JIT in the guest, net effects, spawn, offscreen shaders, audio, gfx command buffer,
Android/Vita/desktop GUI hosts. Effect kinds 5, 6, 7, 8, 9, 15, 16 and input kinds 5, 6, 9 (17 is implemented for fopen "w")
are reserved and must be rejected by hosts (`IN_IO_ERR(unsupported)`) until an ADR enables them.
