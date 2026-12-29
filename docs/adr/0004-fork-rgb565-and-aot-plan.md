# ADR 0004 — Cheap fork for step cores, RGB565 textures, and the native AOT/JIT plan (0.4.0)

Status: §1–§3 accepted for 0.4.0. §4 (native AOT) **implemented in 0.5.0** — see §4.7 for
what the implementation changed against the plan.

## 1. Fork = immutable shared head + lazy copy-on-write draft

- **Decision**: `Runtime::fork()` (step-core personality only) snapshots the parent's live state
  as an immutable `Arc<[u8]>` head and hands the child an empty working buffer with
  `deferred = true`; the child materializes its own copy on its first step. The parsed module
  is shared (`Instance::instantiate_shared(Arc<Module>)`). The parent's head is reused on a
  second fork while the parent has not stepped (`Arc::ptr_eq`). `Runtime::commit_from(child)`
  adopts the child's state: buffer swap (O(1)) or head sharing if the child never stepped.
  Abort = `drop(child)`.
- **Why**: the map §9 / `v-universal` idea of a cheap fork — an O(1) reference to an immutable
  head plus a sparse draft with commit/abort. In StepCore the ABI state is an opaque byte blob,
  so a fork is a reference-count bump, not a copy; a child that only speculates on a few
  inputs does not pay for the state until its first step.
- **Honest cost model**: the *first* fork after the parent stepped pays one snapshot copy
  (`Arc::from(&state)`); creating `Arc<[u8]>` cannot be done without copying bytes. Repeated
  forks of the same state, commits and aborts are O(1) in the state size. A fork also
  instantiates a fresh interpreter instance (memory pages, data segments) — not O(1), measured
  in microseconds for the shipped modules.
- **Isolation**: child has its own trace, logs, input queue, sandbox policy object; it inherits
  the virtual clock reading, RNG state, request counter and `booted` flag (it does not re-boot).
  POSIX processes have no state blob and return a readable error.
- **Not in ABI yet**: fork is a host/runtime API; a step core cannot *request* a fork by an
  effect (would need a process table in the host). Left open on purpose.

## 2. RGB565 textures (fmt = 2)

- **Decision**: `EFF_GFX_CREATE_TEXTURE` gains a pixel format: 1 = RGBA8 (unchanged), 2 =
  RGB565 little-endian (`w*h*2` bytes). `GfxSink::create_texture_rgb565` defaults to decode +
  `create_texture`, so existing sinks keep working. `SC_GFX_CREATE_TEXTURE` syscall args carry
  `fmt` as a sixth `u32` (24-byte struct).
- **Why**: SDL 1.2 surfaces are natively 16-bpp; converting 76,800 pixels per flip in guest
  code (interpreted) was the single largest avoidable cost in `spout`. Uploading the surface
  as-is moves the decode into the host's native code. The dirty check and copy in the shim
  compare 32-bit words instead of bytes.

## 3. Interpreter hot-loop

- Attempted and **reverted**: caching the current function body slice in loop locals made
  `spout` *slower* (LLVM lost the simple loop shape); the original loop stays. The interpreter
  `Val`-tagged stack remains the bottleneck.

## 4. Native AOT/JIT — plan (implemented in 0.5.0)

Goal: execute wasm modules natively without changing the ABI. Chosen path: **wasm → C
transpile + system C compiler**, cached per module (hash + toolchain version).

1. **Transpiler** (in `stepcore-wasm`, reading the already-decoded `Module`):
   - operand stack is statically typed by wasm validation, so each instruction emits C against
     fixed slots `st[K]` (locals `st[0..n]`, operand slots above); `K` computed per function;
   - control flow: `block/loop/if/else/end` → C labels; `br/br_if/br_table` → `goto`/`switch`
     with arity values moved to the target base slot; unreachable regions are skipped;
   - every function has a uniform C signature `uint64_t f_N(rt_t*, const uint64_t* a)` —
     arguments in `a[]`, single result returned — so `call_indirect` is a table of function
     pointers with a type check;
   - memory: a `static uint8_t mem[MAX_PAGES*65536]` in the native module (max pages are
     declared by the manifest/memory limit), pointer never moves; `memory.grow` bumps the
     visible length; bounds checks trap;
   - numeric ops: inline C helpers per wasm opcode (i32/i64 ops on 32/64-bit casts, f32/f64 via
     bit-cast helpers, min/max/nearest/copysign/trunc-sat semantics as wasm specifies).
2. **Host bridge** (`rt_t`): memory pointer/pages, globals, call table, trap message,
   `jmp_buf` (step cores) or fiber handle (POSIX), import callback into Rust
   (`sc.sys` → existing `HostState::handle_sys`), export wrappers `exp_<name>(rt, args, out)`,
   `rt_create(initial_pages)`, `rt_mem()`, `rt_mem_grow()`.
3. **Suspend/resume**: step cores never suspend → trap = `longjmp` back to the wrapper. POSIX
   modules suspend inside imports (`SC_SLEEP`, `SC_GFX_*`, `SC_READ`) → run each instance on
   its own **fiber** (Win32 `CreateFiber`/`SwitchToFiber`; Linux `makecontext`/`swapcontext`);
   an import that returns Suspend switches to the host fiber; resume sets the return value and
   switches back. Traps switch out the same way and discard the fiber.
4. **Runtime**: `Engine` enum (`Interp(Instance)` | `Native(NativeInstance)`) behind the
   `memory()/call()/resume()` surface the runtime already uses; interpreter remains the
   fallback when no compiler is available or the module uses unsupported features.
5. **Validation**: for every shipped app, native and interpreted runs must produce identical
   effects/state/PNG (`conformance` + `demo` comparisons); the compiler binary is cached next
   to the module (`.aot`), never required at runtime.
6. **Expected win**: the interpreter runs a wasm op in ~30–75 ns; native C at -O2 is two orders
   of magnitude faster, which removes the ~100 ms/frame Spout bottleneck (the game's own
   `SDL_ScaleSurface` pixel loop) and the ~80–200 ms mandel recompute.

### 4.7 Implementation notes (0.5.0)

- Transpiler lives in `crates/stepcore-wasm/src/aot.rs`; generated C is self-contained and
  compiles with any C99 compiler (`gcc`/`cc`/`clang`; the generated code uses `setjmp`, C
  fiber/`ucontext` only for modules with imports).
- Step cores: `sc_exp_<export>(rt, io)` wraps `setjmp`; traps call `sc_trap` -> `longjmp`.
  Modules with imports: `_start` runs on a fiber (`sc_fiber_start` / `sc_fiber_resume`), an
  import that suspends switches back to the host and resumes with `rt->resume_val`.
- Import bridge: `sc_set_import(rt, user, cb)`; the Rust side (`crates/stepcore-rt/src/native.rs`)
  decodes args per the import's signature from `Module::imports()`, calls the `Host` trait with
  the instance memory slice, and returns the result or suspend status.
- Engine: `crates/stepcore-rt/src/engine.rs` — `Engine::{Interp, Native}`; `RuntimeOpts.aot`.
  `fork()` refuses the native engine (interpreter only).
- Limits: native memory image <= 1024 pages (64 MiB); export wrapper <= 16 params; little-endian
  hosts only; images are built on demand (`stepcore aot ... --build out.(so|dll)`), no cache.

Verified: `crates/stepcore-rt/tests/aot.rs` (hello-step + kilo parity: logs, effect digest,
exit code, saved file), conformance AOT checks on spout (digest + byte-identical PNG),
Spout 65 frames 4283 -> 385 ms (11x), mandel 328 -> 80 ms.
