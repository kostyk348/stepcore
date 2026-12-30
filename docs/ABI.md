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
| 5 | `IN_POINTER` (gfx2d) | `event:u8, buttons:u8, pad:u16, x:i32, y:i32, dx:i32, dy:i32` — 20 bytes. `event`: 1=move, 2=down, 3=up, 4=wheel; `buttons` = mask held after the event (bit 0 left, bit 1 right, bit 2 middle); `x,y` framebuffer pixels; wheel deltas in `dx,dy` (dy>0 = up). Helpers `stepcore_abi::{encode_pointer, parse_pointer}`, `pointer::{MOVE,DOWN,UP,WHEEL,BUTTON_*}`. Sent by `stepcore-window` (mouse) and the script commands `pointer move|down|up X Y`, `click X Y`, `wheel DY` |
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
| 15 | `EFF_GFX_FRAME` | gfx2d command buffer (§10.1) | sync (`req_id=0`) |
| 16 | `EFF_AUDIO_WRITE` | reserved | reserved |
| 17 | `EFF_FS_TRUNCATE` | `path_len:u16, path, size:u64` | `IN_IO_OK` (empty) |
| 18 | `EFF_GFX_CREATE_TEXTURE` | `handle:u32, w:u16, h:u16, fmt:u8 (=1 RGBA8), pixels:w*h*4` | `IN_IO_OK` (empty) or `IN_IO_ERR` |
| 19 | `EFF_GFX_DESTROY_TEXTURE` | `handle:u32` | sync (`req_id=0`), no reply |
| 20 | `EFF_GFX_SIZE` | empty | `IN_IO_OK` = `w:u32, h:u32` (viewport size) |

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
| 10 | `SC_GFX_FRAME` | `ptr:u32, len:u32` → one gfx2d frame payload (§10.1) | `EFF_GFX_FRAME` (kind 15, sync, `req_id=0`) |
| 11 | `SC_GFX_CREATE_TEXTURE` | `handle:u32, w:u32, h:u32, ptr:u32, len:u32, fmt:u32` → 1 = RGBA8 (`len = w*h*4`), 2 = RGB565 little-endian (`len = w*h*2`) | `EFF_GFX_CREATE_TEXTURE` (kind 18, async; suspends; `IN_IO_OK` empty or `IN_IO_ERR`) |
| 12 | `SC_GFX_DESTROY_TEXTURE` | `handle:u32` | `EFF_GFX_DESTROY_TEXTURE` (kind 19, sync) |
| 13 | `SC_GFX_SIZE` | `w_ptr:u32, h_ptr:u32` → writes `w:u32, h:u32` | `EFF_GFX_SIZE` (kind 20, async; suspends; `IN_IO_OK` = `w:u32, h:u32`) |
| 14 | `SC_POLL_IN` | none → returns `1` if console input is ready (a byte is available or EOF was reached), `0` otherwise; never blocks | none (runtime-served; the `SC_READ(fd=0)` that follows emits `EFF_STREAM_IN`) |

The shim keeps the fd table (path, offset, mode) in module memory. `fd 0/1/2` are the
console. `SC_SLEEP` is a blocking call: the runtime parks the process with a wake-up
time on the virtual clock; a host tick (`IN_TICK`) advances that clock and wakes it.

### 7.1 POSIX apps and gfx2d (kinds 10..14, SDL 1.2 shim)

A POSIX module whose manifest lists `gfx2d` in `profiles` may emit the **same** gfx2d effects
as a step core (§3 kinds 15, 18, 19, 20; §10): the runtime applies them to the attached
`GfxSink` instead of answering them as step-core outbox entries. Without a sink the process
is refused at startup with `E-PROFILE` (headless: pass `--gfx`).

- Synchronous kinds (`SC_GFX_FRAME`, `SC_GFX_DESTROY_TEXTURE`) return immediately; the runtime
  drains the queued effect to the sink right after the syscall returns (before the process can
  observe anything else).
- Asynchronous kinds (`SC_GFX_CREATE_TEXTURE`, `SC_GFX_SIZE`) **suspend** the call with a
  fresh `req_id`; the runtime answers the effect (upload into the sink / viewport size) and
  resumes the call with the reply value applied to guest memory.
- `SC_POLL_IN` is optional: a POSIX app without it simply blocks in `SC_READ(fd=0)` until
  input exists. It exists so an event-driven loop (SDL's `SDL_PollEvent`) can ask without
  blocking; readiness is `stdin has bytes || stdin is at EOF`, the same predicate the live
  runtime uses for `EFF_STREAM_IN`.
- The SDL 1.2 shim (`sdk/sdl-shim/SDL/SDL.h`, `sdk/sdl-shim/sdl.c`) is a pure client of these
  kinds: `SDL_SetVideoMode(w,h,16,flags)` → `SC_GFX_SIZE` + 16-bpp RGB565 surface in guest
  memory; `SDL_Flip` → dedupe vs previous frame, RGB565→RGBA8 conversion, `SC_GFX_CREATE_TEXTURE`
  (handle 1), then one `EFF_GFX_FRAME` = `CLEAR(0,0,0) + SPRITE(tex 1 → whole viewport) + PRESENT`;
  `SDL_Delay` → `SC_SLEEP`; `SDL_GetTicks` → `SC_NOW_US`; `SDL_PollEvent` → `SC_POLL_IN` +
  `SC_READ(0)`. Audio, joystick, CD, threads, GL, 8-bpp palettes and mouse events are not
  supported by the shim and fail at compile/link time (no silent stubs).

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

For a POSIX process the recorded inputs are the effect replies; the replay never executes an
effect again: every reply (file I/O, `STREAM_IN`, `GFX_CREATE_TEXTURE`, `GFX_SIZE`) is taken
from the trace and checked against the freshly generated effect's `req_id`. Sleep deadlines
are advanced on the virtual clock by the replay driver, and `SC_POLL_IN` answers `1` exactly
when the next recorded effect is `EFF_STREAM_IN`, so a blocking read happens where it
happened live. A trace of a POSIX + gfx2d app (spout) therefore replays byte-identically and
re-renders the same frames; if a sink is attached, the recorded texture uploads and frames
are replayed into it and reproduce a byte-identical PNG snapshot.

## 9. Virtual clock

`IN_TICK.now_ms` / `SC_NOW_US` / timeouts / `SC_SLEEP` all use the runtime's virtual clock.
The host starts it at 0 and advances it only through explicit ticks. Therefore wall-clock
time never leaks into a core, and a trace replays identically on any machine.

## 10. gfx2d — graphics command buffer

Profile bit 1 (`gfx2d`). A module that requires `gfx2d` starts only on a host that
provides a graphics sink (software renderer in the headless host with `--gfx`, or the
desktop window host); otherwise startup is refused with a readable error. If `gfx2d`
is in `optional_profiles`, the app must work (degraded) without graphics effects.

### 10.1 `EFF_GFX_FRAME` payload

```
frame = [cmd_count:u32] cmd...
cmd   = [op:u16][flags:u16][len:u32][payload:len bytes]
```

Max frame payload `GFX_FRAME_CAP = 262144` bytes, `cmd_count <= 4096`. Unknown ops,
truncated commands and payloads with the wrong length are an `E-ABI` fault.
Colors are `u32` little-endian = `R | G<<8 | B<<16 | A<<24` (alpha 255 = opaque).

| op | name | payload |
|----|------|---------|
| 1 | `GFX_CLEAR` | `r:u8, g:u8, b:u8, a:u8` (4 bytes) — fill the whole framebuffer |
| 2 | `GFX_RECT` | `x:i32, y:i32, w:i32, h:i32, color:u32` (20 bytes) — filled, alpha-blended |
| 3 | `GFX_SPRITE` | `tex:u32, src_x:i32, src_y:i32, src_w:i32, src_h:i32, dst_x:i32, dst_y:i32, dst_w:i32, dst_h:i32, tint:u32, flags:u32` (44 bytes). Nearest-neighbour scaling; `src_w==0||src_h==0` means the whole texture; `flags & 1` = multiply RGB by `tint`; source alpha blended over destination |
| 4 | `GFX_TEXT` | `x:i32, y:i32, color:u32, scale:i32, len:u32, utf8[len bytes]` — built-in 8x16 bitmap font (ASCII 32..126; other chars drawn as `?`), `scale` clamped to 1..16, alpha-blended |
| 5 | `GFX_PRESENT` | empty — the frame is complete and is shown; must be the last op that matters |
| 6 | `GFX_MESH` (v1.1, ADR 0005) | `tex:u32, clip:(x,y,w,h):i32*4, vcount:u32, verts: vcount*20` — `x,y` 24.8 fixed px, `u,v` 24.8 fixed texels, `color:u32`; `tex=0` = solid vertex colour; command `flags&1` = `PREMUL` (colour = tex*vertex/255, `dst = src + dst*(255-a)/255`); `vcount` multiple of 3, ≤ 13104; bilinear clamp, top-left rule, integer-only |

Commands execute in order on the current framebuffer. A frame without `GFX_PRESENT`
changes the back buffer but is never shown. `EFF_GFX_FRAME` is synchronous. POSIX apps reach
the same effects through the syscall gate (§7.1 kinds 10..14); the payload format is identical.

### 10.2 Textures

- `EFF_GFX_CREATE_TEXTURE` (async, `req_id != 0`): pixel format `fmt` = `1` (RGBA8, `w*h*4`
  bytes) or `2` (RGB565 little-endian, `w*h*2` bytes; the sink decodes to RGBA8 on upload —
  the SDL 1.2 shim uploads its 16-bpp surface without a guest-side conversion loop). `handle != 0`,
  `1 <= w,h <= 1024`, `fmt == 1` (RGBA8), `payload_len == 12 + w*h*4`.
  Re-using an existing handle replaces the texture. Budget/limit violation →
  `IN_IO_ERR(denied)`; no graphics sink → `IN_IO_ERR(unsupported)`.
- `EFF_GFX_DESTROY_TEXTURE` (sync): frees the handle; unknown handle is a no-op.
- `EFF_GFX_SIZE` (async): host answers the current viewport size.

Default viewport in the headless host: 640x480 (override with `--gfx-size WxH`).

### 10.3 Determinism

The software renderer (`crates/stepcore-gfx`) is integer-only: nearest sampling, integer
tint multiply `(c * t) / 255`, source-over alpha blend with integer rounding, fixed 8x16
font asset. `GFX_MESH` stays integer too (24.8 fixed points, 16.16 barycentric weights,
8-bit bilinear weights), so the Win98 C host draws the same pixels as the Rust renderer. `EFF_GFX_FRAME` payloads are part of the trace, so a replay reproduces the
same frame packets; a saved PNG snapshot from replay is byte-identical to the live run.

## 11. Not in MVP (reserved, must fail with a readable error)

`fork()` (ENOSYS per the map §9), `ptrace`, `/proc`, executable `mmap`, dynamic linking,
JIT in the guest, net effects, spawn, offscreen shaders, audio, Android/Vita hosts.
Effect kinds 5, 6, 7, 8, 9, 16 and input kinds 5, 6, 9 are reserved and must be rejected by
hosts (`IN_IO_ERR(unsupported)`) until an ADR enables them. gfx2d (kinds 15, 18, 19, 20)
is specified in §10; 3D (`gfx3d`, profile bit 2) is not implemented.
