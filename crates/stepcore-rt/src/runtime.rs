//! Runtime: process machine (step core + POSIX personality), effect outbox
//! with timeout/cancel/backpressure semantics, virtual clock, trace replay.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use stepcore_abi::{
    self as abi, effect, input, profile, Frame, FrameRef, Manifest, Personality, TraceLog,
    ABI_MAJOR, ABI_MINOR, POSIX_ARGS_CAP, STEP_EFF_CAP, STEP_IN_CAP, STEP_STATE_CAP,
};
use stepcore_wasm::{CallOutcome, CallStatus, HostAction, Instance, Module, Trap, Val};

use crate::engine::Engine;
use crate::gfx::GfxSink;
use crate::host::{errno, sc, write_mem, HostConfig, HostState, PendingSys, ResumeAction};
use crate::policy::Policy;

#[derive(Debug)]
pub enum RtError {
    Io(String),
    Wasm(String),
    Abi(String),
    Manifest(String),
}

impl std::fmt::Display for RtError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RtError::Io(m) => write!(f, "io: {}", m),
            RtError::Wasm(m) => write!(f, "wasm: {}", m),
            RtError::Abi(m) => write!(f, "abi: {}", m),
            RtError::Manifest(m) => write!(f, "manifest: {}", m),
        }
    }
}

impl std::error::Error for RtError {}

impl From<Trap> for RtError {
    fn from(t: Trap) -> Self {
        RtError::Wasm(t.message)
    }
}

pub const HOST_PROFILES: u64 = profile::CORE;

#[derive(Debug, Clone)]
pub struct RuntimeOpts {
    pub host: HostConfig,
    pub args: Vec<String>,
    pub max_ops: Option<u64>,
    /// Capability policy root overrides manifest allow_paths.
    pub sandbox_root: PathBuf,
    /// Optional native AOT image (shared library built by `stepcore aot --build`).
    /// `None` = the continuable interpreter.
    pub aot: Option<String>,
}

impl RuntimeOpts {
    pub fn new(sandbox_root: impl Into<PathBuf>) -> RuntimeOpts {
        RuntimeOpts {
            host: HostConfig::default(),
            args: Vec::new(),
            max_ops: None,
            sandbox_root: sandbox_root.into(),
            aot: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PumpOutcome {
    Idle,
    Exited(i32),
    Faulted(String),
}

pub struct OutboxEntry {
    pub frame: Frame,
    pub deadline_ms: u64,
}

pub struct StepCore {
    pub in_buf: u32,
    pub state_buf: u32,
    /// Live working state; after `fork` the child leaves this empty and reads
    /// through `head` until its first step materializes it (copy-on-write).
    pub state: Vec<u8>,
    /// Immutable shared snapshot (present after a fork or a commit from a
    /// never-stepped child); `Arc` clone at fork — no state bytes are copied.
    pub head: Option<Arc<[u8]>>,
    /// True when `state` diverged from `head` (a step ran since the snapshot).
    pub dirty: bool,
    /// True when the live state is `head` itself (lazy view; materialized on
    /// the child's first step).
    pub deferred: bool,
}

/// Process ids for fork lineage checks (host bookkeeping only, never traced).
static NEXT_PROCESS_ID: AtomicU64 = AtomicU64::new(1);

pub struct Posix {
    pub args_buf: u32,
    pub started: bool,
    pub wait: Option<PendingSys>,
    pub yielded: bool,
}

/// Reusable scratch buffers for the step-core hot path. Sized once at runtime
/// construction (warm-up); while a buffer fits its payload it is reused as-is,
/// so a step performs no heap allocation. Overflowing a buffer grows it and the
/// growth is amortized over the run.
pub struct Scratch {
    /// Encoded input frame bytes delivered to `sc_in_buf`.
    pub in_frame: Vec<u8>,
    /// Effects stream bytes read back from guest memory.
    pub eff: Vec<u8>,
    /// Spare state buffer (swapped with `StepCore::state` each step).
    pub state: Vec<u8>,
    /// Results of `Instance::call_into` (`step` returns one i32).
    pub ret: Vec<Val>,
}

/// Warm-up capacities of the step hot path (see `Scratch` and `HostState`).
pub const WARM_IN_FRAME: usize = 1024;
/// Covers one max-size app texture upload (mandel 160x120 RGBA8 = 76.8 KB).
pub const WARM_EFF_STREAM: usize = 96 * 1024;
pub const WARM_STATE: usize = 1024;
pub const WARM_INPUT_QUEUE: usize = 64;
pub const WARM_OUTBOX: usize = 32;

/// Cap on virtual-clock jumps per pump() call: a program that sleeps in a loop
/// (a game frame timer) must not spin the host forever inside a single pump;
/// the caller regains control after this many auto-advances.
pub const MAX_POSIX_AUTO_JUMPS: usize = 32;

/// Upload a validated texture payload to the sink in its own pixel format.
fn upload_texture(
    sink: &mut dyn GfxSink,
    handle: u32,
    w: u16,
    h: u16,
    fmt: u8,
    px: &[u8],
) -> Result<(), String> {
    match fmt {
        abi::gfx::FMT_RGBA8 => sink.create_texture(handle, w, h, px),
        abi::gfx::FMT_RGB565 => sink.create_texture_rgb565(handle, w, h, px),
        other => Err(format!("unsupported texture format {}", other)),
    }
}

pub struct Runtime {
    pub manifest: Manifest,
    pub host: HostState,
    pub inst: Engine,
    /// Parsed module, shared with forks (`Arc` clone, never re-parsed).
    pub module: Arc<Module>,
    /// Sandbox root the policy was built for (used to build a fork's policy).
    pub sandbox_root: PathBuf,
    /// This process's id and, for a fork, the id of its parent.
    pub id: u64,
    pub parent: Option<u64>,
    pub step: Option<StepCore>,
    pub posix: Option<Posix>,
    pub input_queue: VecDeque<Frame>,
    pub outbox: VecDeque<OutboxEntry>,
    pub exit_code: Option<i32>,
    pub fault: Option<String>,
    pub booted: bool,
    pub steps: u64,
    pub step_times_ns: Vec<u64>,
    pub max_ops: Option<u64>,
    // Replay (step cores): recorded inputs to deliver in order.
    pub replay_inputs: Option<VecDeque<Frame>>,
    /// gfx2d sink (None = profile not offered by this host).
    pub gfx: Option<Box<dyn GfxSink>>,
    /// Reusable hot-path buffers (see `Scratch`).
    pub scratch: Scratch,
}

impl Runtime {
    pub fn new(manifest: &Manifest, wasm: &[u8], opts: RuntimeOpts) -> Result<Runtime, RtError> {
        manifest
            .validate()
            .map_err(|e| RtError::Manifest(e.to_string()))?;
        if manifest.abi_major != ABI_MAJOR {
            return Err(RtError::Manifest(format!(
                "app requires ABI {}.x, host implements {}.{}",
                manifest.abi_major, ABI_MAJOR, ABI_MINOR
            )));
        }
        for p in &manifest.profiles {
            let bit = profile_bit(p);
            let static_offered = HOST_PROFILES | profile::GFX2D;
            if bit.is_none() || (static_offered & bit.unwrap()) == 0 {
                return Err(RtError::Manifest(format!(
                    "required profile '{}' is not offered by this host",
                    p
                )));
            }
        }
        let module = Arc::new(Module::parse(wasm).map_err(|t| RtError::Wasm(t.message))?);
        let (min_pages, max_pages) = module.memory_limits();
        if min_pages == 0 {
            return Err(RtError::Manifest("module has no memory".into()));
        }
        let max_pages = max_pages.ok_or_else(|| {
            RtError::Manifest("module must declare a memory maximum (budget enforcement)".into())
        })?;
        if (max_pages as u64) * 65536 > manifest.budget_mem_bytes {
            return Err(RtError::Manifest(format!(
                "module max memory {} bytes exceeds manifest budget {} bytes",
                max_pages as u64 * 65536,
                manifest.budget_mem_bytes
            )));
        }
        let policy = Policy::new(&opts.sandbox_root, manifest.allow_paths.clone());
        let mut host = HostState::new(policy, opts.host);
        let has_step = module.export("step").is_some();
        let has_start = module.export("_start").is_some();
        let mut inst: Engine = match &opts.aot {
            Some(lib) => Engine::Native(
                crate::native::NativeInstance::load(module.clone(), lib)
                    .map_err(|e| RtError::Wasm(format!("AOT: {}", e)))?,
            ),
            None => Engine::Interp(
                Instance::instantiate_shared(module.clone(), &mut host)
                    .map_err(|t| RtError::Wasm(t.message))?,
            ),
        };

        let (step, posix) = match manifest.personality {
            Personality::Step => {
                let in_buf = call_i32_export(&mut inst, "sc_in_buf", &mut host)? as u32;
                let state_buf = call_i32_export(&mut inst, "sc_state_buf", &mut host)? as u32;
                if !has_step {
                    return Err(RtError::Manifest("step module must export step".into()));
                }
                (
                    Some(StepCore {
                        in_buf,
                        state_buf,
                        state: Vec::new(),
                        head: None,
                        dirty: false,
                        deferred: false,
                    }),
                    None,
                )
            }
            Personality::Posix => {
                let args_buf = call_i32_export(&mut inst, "sc_args_buf", &mut host)? as u32;
                write_args_block(&mut inst, &mut host, args_buf, &opts.args)?;
                if !has_start {
                    return Err(RtError::Manifest("posix module must export _start".into()));
                }
                (
                    None,
                    Some(Posix {
                        args_buf,
                        started: false,
                        wait: None,
                        yielded: false,
                    }),
                )
            }
        };

        Ok(Runtime {
            manifest: manifest.clone(),
            host,
            inst,
            module,
            sandbox_root: opts.sandbox_root.clone(),
            id: NEXT_PROCESS_ID.fetch_add(1, Ordering::Relaxed),
            parent: None,
            step,
            posix,
            input_queue: VecDeque::with_capacity(WARM_INPUT_QUEUE),
            outbox: VecDeque::with_capacity(WARM_OUTBOX),
            exit_code: None,
            fault: None,
            booted: false,
            steps: 0,
            step_times_ns: Vec::with_capacity(1024),
            max_ops: opts.max_ops,
            replay_inputs: None,
            gfx: None,
            scratch: Scratch {
                in_frame: Vec::with_capacity(WARM_IN_FRAME),
                eff: Vec::with_capacity(WARM_EFF_STREAM),
                state: Vec::with_capacity(WARM_STATE),
                ret: Vec::with_capacity(4),
            },
        })
    }

    // ---- host-side inputs --------------------------------------------------

    pub fn push_input(&mut self, frame: Frame) {
        self.input_queue.push_back(frame);
    }

    /// Queue an input frame whose payload is copied into a recycled buffer (no
    /// allocation while the payload pool has a spare buffer).
    pub fn push_frame(&mut self, kind: u16, req_id: u64, payload: &[u8]) {
        let p = self.host.pool.take(payload);
        self.input_queue.push_back(Frame::new(kind, req_id, p));
    }

    /// Advance the virtual clock by `dt_ms`. For step cores this also queues
    /// an IN_TICK frame carrying the new time.
    pub fn advance_tick(&mut self, dt_ms: u32) {
        self.host.clock_ms = self.host.clock_ms.saturating_add(dt_ms as u64);
        if self.manifest.personality == Personality::Step {
            let mut p = [0u8; 12];
            p[0..4].copy_from_slice(&dt_ms.to_le_bytes());
            p[4..12].copy_from_slice(&self.host.clock_ms.to_le_bytes());
            self.push_frame(input::TICK, 0, &p);
        }
    }

    pub fn push_key(&mut self, code: u32, mods: u32) {
        let mut p = [0u8; 8];
        p[0..4].copy_from_slice(&code.to_le_bytes());
        p[4..8].copy_from_slice(&mods.to_le_bytes());
        self.push_frame(input::KEY, 0, &p);
    }

    pub fn push_text(&mut self, text: &str) {
        self.push_frame(input::TEXT, 0, text.as_bytes());
    }

    pub fn push_pointer(&mut self, event: u8, buttons: u8, x: i32, y: i32, dx: i32, dy: i32) {
        let p = stepcore_abi::encode_pointer(event, buttons, x, y, dx, dy);
        self.push_frame(input::POINTER, 0, &p);
    }

    pub fn push_budget_pressure(&mut self, level: u8) {
        let mut p = [0u8; 9];
        p[0] = level;
        self.push_frame(input::BUDGET_PRESSURE, 0, &p);
    }

    pub fn push_lifecycle(&mut self, event: u32) {
        self.push_frame(input::LIFECYCLE, 0, &event.to_le_bytes());
    }

    /// Boot handshake: step cores receive IN_BOOT; POSIX modules start on
    /// first pump (crt0 handles startup).
    /// Attach the gfx2d sink. Must be called before `boot`/`pump` for apps
    /// that require the `gfx2d` profile.
    pub fn attach_gfx(&mut self, sink: Box<dyn GfxSink>) {
        self.gfx = Some(sink);
    }

    fn offered_profiles(&self) -> u64 {
        HOST_PROFILES
            | if self.gfx.is_some() {
                profile::GFX2D
            } else {
                0
            }
    }

    pub fn boot(&mut self) {
        if self.booted || self.manifest.personality != Personality::Step {
            return;
        }
        self.booted = true;
        let mut p = [0u8; 24];
        p[0..2].copy_from_slice(&ABI_MAJOR.to_le_bytes());
        p[2..4].copy_from_slice(&ABI_MINOR.to_le_bytes());
        p[4..12].copy_from_slice(&self.offered_profiles().to_le_bytes());
        p[12..20].copy_from_slice(&self.manifest.budget_mem_bytes.to_le_bytes());
        p[20..24].copy_from_slice(&self.manifest.budget_step_us.to_le_bytes());
        self.push_frame(input::BOOT, 0, &p);
    }

    pub fn feed_stdin(&mut self, bytes: &[u8]) {
        self.host.stdin.extend(bytes.iter().copied());
    }

    pub fn stdin_eof(&mut self) {
        self.host.stdin_eof = true;
    }

    pub fn is_done(&self) -> bool {
        self.exit_code.is_some() || self.fault.is_some()
    }

    // ---- cheap fork: shared state head + copy-on-write draft ---------------

    /// Live state length of a step-core process (`None` for POSIX).
    pub fn state_len(&self) -> Option<usize> {
        self.step.as_ref().map(|s| {
            if s.deferred {
                s.head.as_ref().map(|h| h.len()).unwrap_or(0)
            } else {
                s.state.len()
            }
        })
    }

    /// Cheap fork of a step-core process (head + draft, commit / drop).
    ///
    /// The child is a fresh instance of the same (shared, `Arc`) module. The
    /// parent's live state becomes an immutable head; the fork clones the
    /// `Arc` — **no state bytes are copied at fork time**. The child gets an
    /// empty working buffer plus `deferred = true`: it materializes its own
    /// copy of the state on its first step (copy-on-write). Forking again
    /// without stepping in between reuses the same head (`Arc::ptr_eq`), so
    /// repeated forks of one state are O(1) in its size.
    ///
    /// The child starts with its own trace, logs, input queue and empty
    /// sandbox view of the same policy; it inherits the virtual clock reading,
    /// the RNG state and the request counter, so its future is deterministic
    /// given the same inputs. POSIX processes have no state blob and cannot be
    /// forked here.
    pub fn fork(&mut self) -> Result<Runtime, RtError> {
        if self.inst.is_native() {
            return Err(RtError::Manifest(
                "fork: not supported with the native AOT engine (use the interpreter)".into(),
            ));
        }
        let (head, booted, max_ops) = {
            let sc = self.step.as_mut().ok_or_else(|| {
                RtError::Manifest("fork: only step-core processes can be forked".into())
            })?;
            if sc.dirty || sc.head.is_none() {
                sc.head = Some(Arc::from(sc.state.as_slice()));
                sc.dirty = false;
            }
            (sc.head.clone().unwrap(), self.booted, self.max_ops)
        };
        let mut cfg = self.host.cfg.clone();
        cfg.replay = false;
        let policy = Policy::new(&self.sandbox_root, self.manifest.allow_paths.clone());
        let mut host = HostState::new(policy, cfg);
        host.clock_ms = self.host.clock_ms;
        host.rng_state = self.host.rng_state;
        host.next_req = self.host.next_req;
        let mut inst = Engine::Interp(
            Instance::instantiate_shared(self.module.clone(), &mut host)
                .map_err(|t| RtError::Wasm(t.message))?,
        );
        let in_buf = call_i32_export(&mut inst, "sc_in_buf", &mut host)? as u32;
        let state_buf = call_i32_export(&mut inst, "sc_state_buf", &mut host)? as u32;
        Ok(Runtime {
            manifest: self.manifest.clone(),
            host,
            inst,
            module: self.module.clone(),
            sandbox_root: self.sandbox_root.clone(),
            id: NEXT_PROCESS_ID.fetch_add(1, Ordering::Relaxed),
            parent: Some(self.id),
            step: Some(StepCore {
                in_buf,
                state_buf,
                state: Vec::new(),
                head: Some(head),
                dirty: false,
                deferred: true,
            }),
            posix: None,
            input_queue: VecDeque::with_capacity(WARM_INPUT_QUEUE),
            outbox: VecDeque::with_capacity(WARM_OUTBOX),
            exit_code: None,
            fault: None,
            booted,
            steps: 0,
            step_times_ns: Vec::with_capacity(1024),
            max_ops,
            replay_inputs: None,
            gfx: None,
            scratch: Scratch {
                in_frame: Vec::with_capacity(WARM_IN_FRAME),
                eff: Vec::with_capacity(WARM_EFF_STREAM),
                state: Vec::with_capacity(WARM_STATE),
                ret: Vec::with_capacity(4),
            },
        })
    }

    /// Commit a forked child's state into this process (the parent): the
    /// child's working buffer is swapped in (O(1) in the state size) or, if the
    /// child never stepped, the parent simply shares the child's head `Arc`
    /// (also O(1)). The parent's next step runs on the adopted state. The
    /// child is consumed — **aborting** a fork is just `drop(child)`.
    pub fn commit_from(&mut self, mut child: Runtime) -> Result<(), RtError> {
        if child.parent != Some(self.id) {
            return Err(RtError::Manifest(
                "commit_from: the child was not forked from this process".into(),
            ));
        }
        if child.fault.is_some() {
            return Err(RtError::Manifest(
                "commit_from: refusing to adopt the state of a faulted child".into(),
            ));
        }
        let c = child
            .step
            .take()
            .ok_or_else(|| RtError::Manifest("commit_from: child has no step-core state".into()))?;
        let p = self.step.as_mut().ok_or_else(|| {
            RtError::Manifest("commit_from: parent has no step-core state".into())
        })?;
        if c.deferred {
            // Child never stepped: its live state is still the shared head.
            p.head = c.head;
            p.deferred = true;
            p.dirty = false;
        } else {
            p.head = None;
            p.deferred = false;
            p.dirty = true;
            let mut old = std::mem::replace(&mut p.state, c.state);
            old.clear();
            self.scratch.state = old;
        }
        Ok(())
    }

    // ---- pump --------------------------------------------------------------

    pub fn pump(&mut self) -> PumpOutcome {
        if self.fault.is_some() || self.exit_code.is_some() {
            return self.outcome();
        }
        self.ensure_required_profiles();
        if self.fault.is_some() || self.exit_code.is_some() {
            return self.outcome();
        }
        if self.manifest.personality == Personality::Step {
            self.pump_step();
        } else {
            self.pump_posix();
        }
        self.outcome()
    }

    fn ensure_required_profiles(&mut self) {
        if self.host.cfg.replay {
            return;
        }
        let need_gfx = self.manifest.profiles.iter().any(|p| p == "gfx2d");
        {
            if need_gfx && self.gfx.is_none() {
                self.set_fault(
                    "E-PROFILE: required profile 'gfx2d' is not offered by this host (headless: pass --gfx; desktop: use the stepcore-window host)",
                );
            }
        }
    }

    fn outcome(&self) -> PumpOutcome {
        if let Some(f) = &self.fault {
            return PumpOutcome::Faulted(f.clone());
        }
        if let Some(c) = self.exit_code {
            return PumpOutcome::Exited(c);
        }
        PumpOutcome::Idle
    }

    /// True when the process is blocked waiting for console input.
    pub fn waiting_for_stdin(&self) -> bool {
        if self.manifest.personality == Personality::Posix {
            if let Some(w) = self.posix.as_ref().and_then(|p| p.wait.as_ref()) {
                return w.action_is_read();
            }
            return false;
        }
        self.outbox
            .iter()
            .any(|e| e.frame.kind == effect::STREAM_IN)
    }

    fn set_fault(&mut self, msg: impl Into<String>) {
        if self.fault.is_none() {
            self.fault = Some(msg.into());
        }
    }

    // ---- step-core machine --------------------------------------------------

    fn pump_step(&mut self) {
        loop {
            if self.fault.is_some() || self.exit_code.is_some() {
                break;
            }
            let mut progress = false;

            // 1. timeout sweep
            let now = self.host.clock_ms;
            let mut timed_out = Vec::new();
            self.outbox.retain(|e| {
                if e.deadline_ms <= now {
                    timed_out.push(e.frame.req_id);
                    false
                } else {
                    true
                }
            });
            for req in timed_out {
                let r = self.host.pooled_reply_err(req, abi::io_err::TIMEOUT);
                self.input_queue.push_back(r);
                progress = true;
            }

            // 2. try answer deferred effects (stdin available etc.)
            if self.host.cfg.auto_reply && self.try_answer_outbox() {
                progress = true;
            }

            // 3. deliver queued inputs
            if let Some(frame) = self.input_queue.pop_front() {
                self.deliver_step(frame);
                progress = true;
                continue;
            }
            if !progress {
                break;
            }
        }
    }

    /// Deliver one input frame to the step core. Allocation-free in steady
    /// state: the frame is encoded into `scratch.in_frame`, the state is read
    /// into a swapped scratch buffer, the effects stream is validated and
    /// handled in place (borrowed views), and the trace copies bytes into its
    /// arena.
    fn deliver_step(&mut self, frame: Frame) {
        // 1. Encode the input frame; recycle the consumed payload buffer.
        self.scratch.in_frame.clear();
        frame.encode_into(&mut self.scratch.in_frame);
        self.host.recycle(frame);
        let in_len = self.scratch.in_frame.len();
        if in_len > STEP_IN_CAP {
            self.set_fault(format!(
                "E-ABI: input frame {} bytes exceeds IN_CAP {}",
                in_len, STEP_IN_CAP
            ));
            return;
        }
        self.host.trace.push_input_bytes(&self.scratch.in_frame);
        // Copy-on-write: a freshly forked child still views the shared head;
        // its first step materializes the working buffer.
        if let Some(s) = &mut self.step {
            if s.deferred {
                s.state.clear();
                if let Some(h) = &s.head {
                    s.state.extend_from_slice(h);
                }
                s.deferred = false;
            }
        }
        let (in_buf, state_buf, state_len) = match &self.step {
            Some(s) => (s.in_buf, s.state_buf, s.state.len()),
            None => return,
        };
        if state_len > STEP_STATE_CAP {
            self.set_fault("E-ABI: state exceeds STATE_CAP");
            return;
        }
        {
            let mem = self.inst.memory_mut();
            if let Err(t) = write_mem(mem, in_buf as usize, &self.scratch.in_frame) {
                self.set_fault(format!("E-ABI: in_buf write: {}", t));
                return;
            }
            if let Some(s) = &self.step {
                if let Err(t) = write_mem(mem, state_buf as usize, &s.state) {
                    self.set_fault(format!("E-ABI: state_buf write: {}", t));
                    return;
                }
            }
        }
        let t0 = std::time::Instant::now();
        let res = self.inst.call_into(
            "step",
            &[Val::I32(in_len as i32), Val::I32(state_len as i32)],
            &mut self.host,
            self.max_ops,
            &mut self.scratch.ret,
        );
        let dt = t0.elapsed().as_nanos() as u64;
        self.step_times_ns.push(dt);
        self.steps += 1;

        let ptr = match res {
            Ok(CallStatus::Returned) => match self.scratch.ret.first().and_then(|v| v.as_i32()) {
                Some(p) => p as u32,
                None => {
                    self.set_fault("E-ABI: step must return an i32 result pointer");
                    return;
                }
            },
            Ok(CallStatus::Yielded) => {
                // step cores are not expected to exceed the op budget; treat as fault
                self.set_fault("E-BUDGET: step exceeded op budget without returning");
                return;
            }
            Ok(CallStatus::Suspended) => {
                self.set_fault("E-ABI: step core attempted to suspend (step cores must be pure)");
                return;
            }
            Err(t) => {
                self.set_fault(format!("E-TRAP: {}", t));
                return;
            }
        };

        // 2. Result record (16 bytes) read in place.
        let rec: [u8; 16] = {
            let mem = self.inst.memory();
            let start = ptr as usize;
            let end = start + 16;
            if end > mem.len() {
                self.set_fault(format!(
                    "E-ABI: result record: guest memory OOB read: [{}, {}), memory {} bytes",
                    start,
                    end,
                    mem.len()
                ));
                return;
            }
            let mut r = [0u8; 16];
            r.copy_from_slice(&mem[start..end]);
            r
        };
        let new_state_len = u32::from_le_bytes([rec[0], rec[1], rec[2], rec[3]]) as usize;
        let eff_ptr = u32::from_le_bytes([rec[4], rec[5], rec[6], rec[7]]);
        let eff_len = u32::from_le_bytes([rec[8], rec[9], rec[10], rec[11]]);
        if new_state_len > STEP_STATE_CAP {
            self.set_fault(format!(
                "E-ABI: new state {} bytes exceeds STATE_CAP {}",
                new_state_len, STEP_STATE_CAP
            ));
            return;
        }
        if eff_len as usize > STEP_EFF_CAP {
            self.set_fault(format!(
                "E-ABI: effects_stream {} bytes exceeds EFF_CAP {}",
                eff_len, STEP_EFF_CAP
            ));
            return;
        }

        // 3. New state -> spare scratch buffer, effects bytes -> scratch buffer.
        let mut new_state = std::mem::take(&mut self.scratch.state);
        new_state.clear();
        {
            let mem = self.inst.memory();
            let start = state_buf as usize;
            let end = start + new_state_len;
            if end > mem.len() {
                self.set_fault(format!(
                    "E-ABI: state read: guest memory OOB read: [{}, {}), memory {} bytes",
                    start,
                    end,
                    mem.len()
                ));
                self.scratch.state = new_state;
                return;
            }
            new_state.extend_from_slice(&mem[start..end]);
        }
        let mut eff = std::mem::take(&mut self.scratch.eff);
        eff.clear();
        {
            let mem = self.inst.memory();
            let start = eff_ptr as usize;
            let end = start + eff_len as usize;
            if end > mem.len() {
                self.set_fault(format!(
                    "E-ABI: effects read: guest memory OOB read: [{}, {}), memory {} bytes",
                    start,
                    end,
                    mem.len()
                ));
                self.scratch.state = new_state;
                self.scratch.eff = eff;
                return;
            }
            eff.extend_from_slice(&mem[start..end]);
        }

        // 4. Validate the whole effects stream before acting on it.
        let count = match validate_effects_stream(&eff) {
            Ok(n) => n,
            Err(e) => {
                self.set_fault(format!("E-ABI: effects_stream decode: {}", e));
                self.scratch.state = new_state;
                self.scratch.eff = eff;
                return;
            }
        };

        // 5. Adopt the new state (swap, no copy) and record the stream.
        if let Some(s) = &mut self.step {
            let old = std::mem::replace(&mut s.state, new_state);
            s.dirty = true;
            self.scratch.state = old;
        } else {
            self.scratch.state = new_state;
        }
        self.host.effects_count += count as u64;
        self.host.trace.push_effects_bytes(&eff);
        if self.host.cfg.replay {
            if let Ok(frames) = abi::decode_effects(&eff) {
                self.host.replay_generated.extend(frames);
            }
        }

        // 6. Handle effects in place, one borrowed frame at a time.
        if let Ok(mut view) = abi::EffectsView::new(&eff) {
            loop {
                match view.next() {
                    Ok(Some(fr)) => {
                        self.handle_step_effect(fr);
                        if self.fault.is_some() || self.exit_code.is_some() {
                            break;
                        }
                    }
                    Ok(None) => break,
                    Err(e) => {
                        self.set_fault(format!("E-ABI: effects_stream decode: {}", e));
                        break;
                    }
                }
            }
        }
        self.scratch.eff = eff;
    }

    /// Handle one validated effect frame (borrowed from the effects stream).
    fn handle_step_effect(&mut self, f: FrameRef<'_>) {
        match f.kind {
            effect::LOG => match abi::parse_log_ref(f.payload) {
                Ok((lvl, msg)) => self.host.logs.push(lvl, msg),
                Err(e) => self.set_fault(format!("E-ABI: bad LOG payload: {}", e)),
            },
            effect::EXIT => match abi::parse_exit(f.payload) {
                Ok(code) => self.exit_code = Some(code),
                Err(e) => self.set_fault(format!("E-ABI: bad EXIT payload: {}", e)),
            },
            effect::STREAM_OUT => match abi::parse_stream_out_ref(f.payload) {
                Ok((fd, data)) => {
                    if fd == 2 {
                        self.host.stderr.extend_from_slice(data);
                    } else {
                        self.host.stdout.extend_from_slice(data);
                    }
                }
                Err(e) => self.set_fault(format!("E-ABI: bad STREAM_OUT payload: {}", e)),
            },
            effect::CANCEL => match abi::parse_cancel(f.payload) {
                Ok(target) => self.cancel_effect(target),
                Err(e) => self.set_fault(format!("E-ABI: bad CANCEL payload: {}", e)),
            },
            effect::GFX_FRAME => {
                // Strict validation regardless of whether a sink is attached.
                if let Err(e) = validate_gfx_payload(f.payload) {
                    self.set_fault(format!("E-ABI: bad GFX_FRAME payload: {}", e));
                    return;
                }
                if let Some(sink) = self.gfx.as_mut() {
                    if let Err(e) = sink.draw_packet(f.payload, self.host.clock_ms) {
                        self.set_fault(format!("E-GFX: {}", e));
                    }
                }
                // Without a sink (optional gfx2d) the frame is ignored: degraded mode.
            }
            effect::GFX_DESTROY_TEXTURE => match abi::gfx::parse_gfx_destroy_texture(f.payload) {
                Ok(handle) => {
                    if let Some(sink) = self.gfx.as_mut() {
                        sink.destroy_texture(handle);
                    }
                }
                Err(e) => self.set_fault(format!("E-ABI: bad GFX_DESTROY_TEXTURE payload: {}", e)),
            },
            effect::GFX_CREATE_TEXTURE => {
                if let Err(e) = abi::gfx::parse_gfx_create_texture(f.payload) {
                    self.set_fault(format!("E-ABI: bad GFX_CREATE_TEXTURE payload: {}", e));
                    return;
                }
                self.enqueue_async_ref(f);
            }
            effect::GFX_SIZE
            | effect::FS_READ
            | effect::FS_WRITE
            | effect::FS_STAT
            | effect::FS_TRUNCATE
            | effect::FS_LIST
            | effect::NET_CONNECT
            | effect::NET_SEND
            | effect::NET_RECV
            | effect::SPAWN
            | effect::STREAM_IN
            | effect::TTY_SIZE
            | effect::AUDIO_WRITE => self.enqueue_async_ref(f),
            _ => {
                // Unknown kind: answer UNSUPPORTED if asynchronous, else ignore.
                if f.req_id != 0 {
                    let r = self
                        .host
                        .pooled_reply_err(f.req_id, abi::io_err::UNSUPPORTED);
                    self.input_queue.push_back(r);
                }
            }
        }
    }

    /// Queue an asynchronous effect (outbox + backpressure); the payload is
    /// copied into a recycled buffer. In replay mode only gfx resource effects
    /// are applied to an attached sink (for snapshots).
    fn enqueue_async_ref(&mut self, f: FrameRef<'_>) {
        if is_async_kind(f.kind) && f.req_id == 0 {
            self.set_fault(format!(
                "E-ABI: async effect kind {} with req_id = 0",
                f.kind
            ));
            return;
        }
        if self.host.cfg.replay {
            if f.kind == effect::GFX_CREATE_TEXTURE {
                if let Some(sink) = self.gfx.as_mut() {
                    if let Ok((h, w, hh, fmt, px)) = abi::gfx::parse_gfx_create_texture(f.payload) {
                        if (fmt == abi::gfx::FMT_RGBA8 || fmt == abi::gfx::FMT_RGB565)
                            && h != 0
                            && w > 0
                            && hh > 0
                            && w as u32 <= abi::gfx::MAX_TEX_DIM
                            && hh as u32 <= abi::gfx::MAX_TEX_DIM
                        {
                            let _ = upload_texture(sink.as_mut(), h, w, hh, fmt, px);
                        }
                    }
                }
            }
            return;
        }
        if self.outbox.len() >= self.host.cfg.max_inflight {
            let r = self
                .host
                .pooled_reply_err(f.req_id, abi::io_err::BACKPRESSURE);
            self.input_queue.push_back(r);
            return;
        }
        let deadline = self
            .host
            .clock_ms
            .saturating_add(self.host.cfg.effect_timeout_ms);
        let payload = self.host.pool.take(f.payload);
        self.outbox.push_back(OutboxEntry {
            frame: Frame {
                kind: f.kind,
                flags: f.flags,
                req_id: f.req_id,
                payload,
            },
            deadline_ms: deadline,
        });
        if self.host.cfg.auto_reply {
            self.try_answer_outbox();
        }
    }

    fn cancel_effect(&mut self, target: u64) {
        let mut i = 0;
        while i < self.outbox.len() {
            if self.outbox[i].frame.req_id == target {
                if let Some(e) = self.outbox.remove(i) {
                    self.host.recycle(e.frame);
                }
            } else {
                i += 1;
            }
        }
        // Always answer: an effect cancelled while queued is answered once
        // here; a cancel for an unknown/already answered effect still gets a
        // CANCELLED reply (never silent, ABI §3).
        let r = self.host.pooled_reply_err(target, abi::io_err::CANCELLED);
        self.input_queue.push_back(r);
    }

    /// Answer deferred asynchronous effects that the host can now complete.
    /// Returns true if any reply was queued.
    fn try_answer_outbox(&mut self) -> bool {
        let mut answered = false;
        let mut i = 0;
        while i < self.outbox.len() {
            let entry = match self.outbox.remove(i) {
                Some(e) => e,
                None => break,
            };
            match self.answer_outbox_entry(&entry.frame) {
                Some(r) => {
                    self.host.recycle(entry.frame);
                    self.input_queue.push_back(r);
                    answered = true;
                }
                None => {
                    self.outbox.insert(i, entry);
                    i += 1;
                }
            }
        }
        answered
    }

    /// Compute the reply for one outbox entry (None = still pending).
    /// Replies are built in recycled payload buffers; parsing is borrowed.
    fn answer_outbox_entry(&mut self, frame: &Frame) -> Option<Frame> {
        let req_id = frame.req_id;
        if self.host.cfg.replay {
            // Replay never re-executes an effect: the reply recorded in the
            // trace is the only truth. Texture uploads still go to the sink so
            // recorded frames can be re-rendered into a PNG.
            if frame.kind == effect::GFX_CREATE_TEXTURE {
                if let Some(sink) = self.gfx.as_mut() {
                    if let Ok((h, w, hh, fmt, px)) =
                        abi::gfx::parse_gfx_create_texture(&frame.payload)
                    {
                        if (fmt == abi::gfx::FMT_RGBA8 || fmt == abi::gfx::FMT_RGB565)
                            && h != 0
                            && w > 0
                            && hh > 0
                            && w as u32 <= abi::gfx::MAX_TEX_DIM
                            && hh as u32 <= abi::gfx::MAX_TEX_DIM
                        {
                            let _ = upload_texture(sink.as_mut(), h, w, hh, fmt, px);
                        }
                    }
                }
            }
            return match self.host.take_replay_reply(req_id) {
                Ok(f) => Some(f),
                Err(t) => {
                    self.set_fault(format!("E-HOST: {}", t));
                    None
                }
            };
        }
        let reply = match frame.kind {
            effect::FS_READ => match abi::parse_fs_read_ref(&frame.payload) {
                Ok((path, off, len)) => Some(self.host.fs_read_reply(path, off, len, req_id)),
                Err(_) => Some(self.host.pooled_reply_err(req_id, abi::io_err::UNSUPPORTED)),
            },
            effect::FS_WRITE => match abi::parse_fs_write_ref(&frame.payload) {
                Ok((path, off, data)) => {
                    Some(self.host.fs_write_reply_pooled(path, off, data, req_id))
                }
                Err(_) => Some(self.host.pooled_reply_err(req_id, abi::io_err::UNSUPPORTED)),
            },
            effect::FS_STAT => match abi::parse_fs_stat_ref(&frame.payload) {
                Ok(path) => Some(self.host.fs_stat_reply_pooled(path, req_id)),
                Err(_) => Some(self.host.pooled_reply_err(req_id, abi::io_err::UNSUPPORTED)),
            },
            effect::FS_TRUNCATE => match abi::parse_fs_truncate_ref(&frame.payload) {
                Ok((path, size)) => {
                    let res = self.host.policy.truncate(path, size);
                    match res {
                        Ok(()) => Some(self.host.pooled_reply_ok(req_id, &[])),
                        Err(code) => Some(self.host.pooled_reply_err(req_id, code)),
                    }
                }
                Err(_) => Some(self.host.pooled_reply_err(req_id, abi::io_err::UNSUPPORTED)),
            },
            effect::TTY_SIZE => {
                let mut b = [0u8; 4];
                b[0..2].copy_from_slice(&self.host.cfg.tty_cols.to_le_bytes());
                b[2..4].copy_from_slice(&self.host.cfg.tty_rows.to_le_bytes());
                Some(self.host.pooled_reply_ok(req_id, &b))
            }
            effect::GFX_SIZE => {
                let sz = self.gfx.as_ref().map(|s| s.size());
                match sz {
                    Some((w, h)) => {
                        let mut b = [0u8; 8];
                        b[0..4].copy_from_slice(&w.to_le_bytes());
                        b[4..8].copy_from_slice(&h.to_le_bytes());
                        Some(self.host.pooled_reply_ok(req_id, &b))
                    }
                    None => Some(self.host.pooled_reply_err(req_id, abi::io_err::UNSUPPORTED)),
                }
            }
            effect::GFX_CREATE_TEXTURE => {
                match abi::gfx::parse_gfx_create_texture(&frame.payload) {
                    Ok((handle, w, h, fmt, px)) => {
                        if handle == 0
                            || w == 0
                            || h == 0
                            || (fmt != abi::gfx::FMT_RGBA8 && fmt != abi::gfx::FMT_RGB565)
                            || w as u32 > abi::gfx::MAX_TEX_DIM
                            || h as u32 > abi::gfx::MAX_TEX_DIM
                        {
                            Some(self.host.pooled_reply_err(req_id, abi::io_err::DENIED))
                        } else if let Some(sink) = self.gfx.as_mut() {
                            match upload_texture(sink.as_mut(), handle, w, h, fmt, px) {
                                Ok(()) => Some(self.host.pooled_reply_ok(req_id, &[])),
                                Err(e) => {
                                    self.host
                                        .audit
                                        .push(0, &format!("gfx_create_texture failed: {}", e));
                                    Some(self.host.pooled_reply_err(req_id, abi::io_err::DENIED))
                                }
                            }
                        } else {
                            Some(self.host.pooled_reply_err(req_id, abi::io_err::UNSUPPORTED))
                        }
                    }
                    Err(_) => Some(self.host.pooled_reply_err(req_id, abi::io_err::UNSUPPORTED)),
                }
            }
            effect::STREAM_IN => match abi::parse_stream_in(&frame.payload) {
                Ok((_, max)) => {
                    if self.host.stdin_eof || !self.host.stdin.is_empty() {
                        let take = (self.host.stdin.len() as u32).min(max) as usize;
                        let mut v = self.host.pool.take(&[]);
                        v.extend(self.host.stdin.drain(..take));
                        Some(HostState::reply_ok_vec(req_id, v))
                    } else {
                        None
                    }
                }
                Err(_) => Some(self.host.pooled_reply_err(req_id, abi::io_err::UNSUPPORTED)),
            },
            effect::FS_LIST
            | effect::NET_CONNECT
            | effect::NET_SEND
            | effect::NET_RECV
            | effect::SPAWN
            | effect::AUDIO_WRITE => {
                Some(self.host.pooled_reply_err(req_id, abi::io_err::UNSUPPORTED))
            }
            _ => Some(self.host.pooled_reply_err(req_id, abi::io_err::UNSUPPORTED)),
        };
        reply
    }

    // ---- POSIX machine ------------------------------------------------------

    fn pump_posix(&mut self) {
        let mut auto_jumps = 0usize;
        loop {
            if self.fault.is_some() || self.exit_code.is_some() {
                break;
            }
            let mut progress = false;
            // Apply gfx effects queued by syscalls since the last resume.
            self.drain_posix_effects();
            if self.fault.is_some() || self.exit_code.is_some() {
                break;
            }
            {
                let wait = self.posix.as_ref().and_then(|p| p.wait.clone());
                match wait {
                    Some(w) => {
                        if w.action_is_sleep() {
                            if self.host.clock_ms >= w.wake_ms {
                                if let Some(p) = &mut self.posix {
                                    p.wait = None;
                                }
                                if let Err(e) = self.resume_posix(0) {
                                    self.set_fault(e);
                                    break;
                                }
                                progress = true;
                            } else if self.host.cfg.auto_clock && auto_jumps < MAX_POSIX_AUTO_JUMPS
                            {
                                // Everything is asleep: jump the virtual clock to the wake time.
                                auto_jumps += 1;
                                self.host.clock_ms = w.wake_ms;
                                if let Some(p) = &mut self.posix {
                                    p.wait = None;
                                }
                                if let Err(e) = self.resume_posix(0) {
                                    self.set_fault(e);
                                    break;
                                }
                                progress = true;
                            }
                        } else if w.action_is_read() {
                            if self.host.stdin_eof || !self.host.stdin.is_empty() {
                                let max = match w.action {
                                    ResumeAction::ReadInto { max, .. } => max,
                                    _ => 0,
                                };
                                let take = (self.host.stdin.len() as u32).min(max) as usize;
                                let bytes: Vec<u8> = self.host.stdin.drain(..take).collect();
                                let reply = HostState::reply_ok(w.req_id, bytes);
                                self.host.record_input(&reply);
                                let val = match self.apply_posix_reply(&reply, &w.action) {
                                    Ok(v) => v,
                                    Err(e) => {
                                        self.set_fault(e);
                                        break;
                                    }
                                };
                                if let Some(p) = &mut self.posix {
                                    p.wait = None;
                                }
                                if let Err(e) = self.resume_posix(val) {
                                    self.set_fault(e);
                                    break;
                                }
                                progress = true;
                            }
                        } else if w.action_is_gfx() {
                            // A gfx request suspended the call; the drain above
                            // produced its reply. Deliver it and resume.
                            let reply = self.host.posix_replies.pop_front();
                            match reply {
                                Some(reply) if reply.req_id == w.req_id => {
                                    self.host.record_input(&reply);
                                    let val = match self.apply_posix_reply(&reply, &w.action) {
                                        Ok(v) => v,
                                        Err(e) => {
                                            self.set_fault(e);
                                            break;
                                        }
                                    };
                                    if let Some(p) = &mut self.posix {
                                        p.wait = None;
                                    }
                                    if let Err(e) = self.resume_posix(val) {
                                        self.set_fault(e);
                                        break;
                                    }
                                    progress = true;
                                }
                                Some(reply) => {
                                    self.set_fault(format!(
                                        "internal: gfx reply req mismatch: expected {}, got {}",
                                        w.req_id, reply.req_id
                                    ));
                                    break;
                                }
                                None => {
                                    self.set_fault(
                                        "internal: gfx reply missing for suspended call",
                                    );
                                    break;
                                }
                            }
                        } else {
                            self.set_fault("internal: unexpected posix wait kind");
                            break;
                        }
                    }
                    None => {
                        let started = self.posix.as_ref().map(|p| p.started).unwrap_or(false);
                        let yielded = self.posix.as_ref().map(|p| p.yielded).unwrap_or(false);
                        if !started {
                            if let Some(p) = &mut self.posix {
                                p.started = true;
                            }
                            self.call_posix_start();
                            progress = true;
                        } else if yielded {
                            if let Some(p) = &mut self.posix {
                                p.yielded = false;
                            }
                            if let Err(e) = self.resume_posix_ops() {
                                self.set_fault(e);
                                break;
                            }
                            progress = true;
                        }
                    }
                }
            }
            if !progress {
                break;
            }
        }
        // Apply effects queued by the last resume (a frame drawn just before
        // blocking on input or exiting).
        self.drain_posix_effects();
    }

    /// Apply gfx effects emitted by POSIX syscalls to the attached sink.
    /// Synchronous effects (frame, destroy texture) are executed now; async
    /// ones (texture upload, viewport query) leave a reply frame in
    /// `host.posix_replies` that resumes the suspended call.
    fn drain_posix_effects(&mut self) {
        if self.host.pending_effects.is_empty() {
            return;
        }
        let mut pend = std::mem::take(&mut self.host.pending_effects);
        for f in &pend {
            match f.kind {
                effect::GFX_CREATE_TEXTURE | effect::GFX_SIZE => {
                    if let Some(r) = self.answer_outbox_entry(f) {
                        self.host.posix_replies.push_back(r);
                    }
                }
                _ => {
                    let fr = FrameRef {
                        kind: f.kind,
                        flags: f.flags,
                        req_id: f.req_id,
                        payload: &f.payload,
                    };
                    self.handle_step_effect(fr);
                }
            }
        }
        pend.clear();
        self.host.pending_effects = pend;
    }

    fn call_posix_start(&mut self) {
        let res = self.inst.call("_start", &[], &mut self.host, self.max_ops);
        self.handle_posix_outcome(res);
    }

    fn resume_posix(&mut self, value: i32) -> Result<(), String> {
        let res = self
            .inst
            .resume(&[Val::I32(value)], &mut self.host, self.max_ops);
        self.handle_posix_outcome(res);
        Ok(())
    }

    fn resume_posix_ops(&mut self) -> Result<(), String> {
        let res = self.inst.resume(&[], &mut self.host, self.max_ops);
        self.handle_posix_outcome(res);
        Ok(())
    }

    fn apply_posix_reply(&mut self, reply: &Frame, action: &ResumeAction) -> Result<i32, String> {
        let mem = self.inst.memory_mut();
        self.host
            .apply_reply(reply, action, mem)
            .map_err(|t| format!("E-HOST: {}", t))
    }

    fn handle_posix_outcome(&mut self, res: Result<CallOutcome, Trap>) {
        if let Some(code) = self.host.exit_code {
            self.exit_code = Some(code);
            return;
        }
        match res {
            Ok(CallOutcome::Returned(_)) => {
                self.exit_code = Some(self.host.exit_code.unwrap_or(0));
            }
            Ok(CallOutcome::Suspended) => {
                let p = self.host.pending.take();
                match p {
                    Some(w) => {
                        if let Some(ps) = &mut self.posix {
                            ps.wait = Some(w);
                        }
                    }
                    None => self.set_fault("E-HOST: import suspended without pending syscall"),
                }
            }
            Ok(CallOutcome::Yielded) => {
                if let Some(p) = &mut self.posix {
                    p.yielded = true;
                }
            }
            Err(t) => {
                if let Some(code) = self.host.exit_code {
                    self.exit_code = Some(code);
                } else {
                    self.set_fault(format!("E-TRAP: {}", t));
                }
            }
        }
    }

    // ---- replay ------------------------------------------------------------

    /// Re-run the module against a recorded trace and compare the emitted
    /// effects frame-by-frame.
    pub fn replay(
        manifest: &Manifest,
        wasm: &[u8],
        trace: &TraceLog,
        opts: RuntimeOpts,
    ) -> Result<ReplayReport, RtError> {
        Self::replay_with_gfx(manifest, wasm, trace, opts, None)
    }

    /// Like `replay`, optionally drawing recorded gfx effects into a sink
    /// (used to reproduce PNG snapshots deterministically).
    pub fn replay_with_gfx(
        manifest: &Manifest,
        wasm: &[u8],
        trace: &TraceLog,
        opts: RuntimeOpts,
        gfx: Option<Box<dyn GfxSink>>,
    ) -> Result<ReplayReport, RtError> {
        let mut recorded_inputs: VecDeque<Frame> = VecDeque::new();
        let mut recorded_effects: Vec<Frame> = Vec::new();
        let mut inputs_total = 0usize;
        for i in 0..trace.len() {
            let (tag, bytes) = trace.record(i);
            match tag {
                1 => {
                    let f = abi::decode_frame(bytes)
                        .map_err(|e| RtError::Abi(format!("trace input: {}", e)))?;
                    recorded_inputs.push_back(f);
                    inputs_total += 1;
                }
                _ => {
                    let fs = abi::decode_effects(bytes)
                        .map_err(|e| RtError::Abi(format!("trace effects: {}", e)))?;
                    recorded_effects.extend(fs);
                }
            }
        }

        let mut o = opts.clone();
        o.host.replay = true;
        o.host.auto_reply = false;
        let mut rt = Runtime::new(manifest, wasm, o)?;
        rt.gfx = gfx;
        let mut consumed = 0usize;
        match manifest.personality {
            Personality::Step => {
                rt.replay_inputs = Some(recorded_inputs);
                loop {
                    if rt.is_done() {
                        break;
                    }
                    let frame = match rt.replay_inputs.as_mut().and_then(|q| q.pop_front()) {
                        Some(f) => f,
                        None => break,
                    };
                    consumed += 1;
                    rt.deliver_step(frame);
                }
                // drain timeouts? replay should not invent replies; stop here.
            }
            Personality::Posix => {
                rt.host.replay_inputs = recorded_inputs;
                rt.host.cfg.auto_reply = true;
                rt.host.replay_effect_kinds = recorded_effects.iter().map(|f| f.kind).collect();
                // Mirror the live script driver: keep pumping while the guest
                // makes progress (each pump advances at most
                // MAX_POSIX_AUTO_JUMPS sleeps), stop at exit/trap or when the
                // guest blocks with nothing left to deliver.
                let mut guard = 0usize;
                loop {
                    let gen_before = rt.host.replay_generated.len();
                    let in_before = rt.host.replay_inputs.len();
                    rt.pump();
                    if rt.is_done() {
                        break;
                    }
                    if rt.host.replay_generated.len() == gen_before
                        && rt.host.replay_inputs.len() == in_before
                    {
                        break;
                    }
                    guard += 1;
                    if guard >= 100_000 {
                        break;
                    }
                }
                consumed = inputs_total - rt.host.replay_inputs.len();
            }
        }
        let generated = rt.host.replay_generated.clone();
        let gen_bytes: Vec<Vec<u8>> = generated.iter().map(|f| f.encode()).collect();
        let rec_bytes: Vec<Vec<u8>> = recorded_effects.iter().map(|f| f.encode()).collect();
        let mut first_mismatch = None;
        let n = gen_bytes.len().max(rec_bytes.len());
        for i in 0..n {
            match (gen_bytes.get(i), rec_bytes.get(i)) {
                (Some(a), Some(b)) if a == b => {}
                (Some(a), Some(b)) => {
                    let ga = abi::decode_frame(a).ok();
                    let rb = abi::decode_frame(b).ok();
                    first_mismatch = Some(format!(
                        "effect #{}: generated kind={} req={} payload={}B, recorded kind={} req={} payload={}B",
                        i,
                        ga.as_ref().map(|f| f.kind).unwrap_or(0),
                        ga.as_ref().map(|f| f.req_id).unwrap_or(0),
                        ga.as_ref().map(|f| f.payload.len()).unwrap_or(0),
                        rb.as_ref().map(|f| f.kind).unwrap_or(0),
                        rb.as_ref().map(|f| f.req_id).unwrap_or(0),
                        rb.as_ref().map(|f| f.payload.len()).unwrap_or(0),
                    ));
                    break;
                }
                (Some(a), None) => {
                    let ga = abi::decode_frame(a).ok();
                    first_mismatch = Some(format!(
                        "extra generated effect #{} kind={} (recorded has {})",
                        i,
                        ga.map(|f| f.kind).unwrap_or(0),
                        rec_bytes.len()
                    ));
                    break;
                }
                (None, Some(b)) => {
                    let rb = abi::decode_frame(b).ok();
                    first_mismatch = Some(format!(
                        "missing generated effect #{} (recorded kind={})",
                        i,
                        rb.map(|f| f.kind).unwrap_or(0)
                    ));
                    break;
                }
                (None, None) => break,
            }
        }
        let flat_gen: Vec<u8> = gen_bytes.concat();
        let flat_rec: Vec<u8> = rec_bytes.concat();
        let matched = first_mismatch.is_none() && (consumed == inputs_total);
        if matched {
            if let Some(f) = &rt.fault {
                first_mismatch = Some(format!("replay fault: {}", f));
            }
        }
        Ok(ReplayReport {
            matched: first_mismatch.is_none() && consumed == inputs_total && rt.fault.is_none(),
            inputs_consumed: consumed,
            inputs_total,
            effects_generated: generated.len(),
            effects_recorded: recorded_effects.len(),
            first_mismatch: first_mismatch.or_else(|| {
                if consumed != inputs_total {
                    Some(format!("inputs consumed {} of {}", consumed, inputs_total))
                } else {
                    rt.fault.clone()
                }
            }),
            generated_digest: abi::digest64(&flat_gen),
            recorded_digest: abi::digest64(&flat_rec),
            steps: rt.steps,
        })
    }
}

#[derive(Debug, Clone)]
pub struct ReplayReport {
    pub matched: bool,
    pub inputs_consumed: usize,
    pub inputs_total: usize,
    pub effects_generated: usize,
    pub effects_recorded: usize,
    pub first_mismatch: Option<String>,
    pub generated_digest: u64,
    pub recorded_digest: u64,
    pub steps: u64,
}

impl PendingSys {
    fn action_is_sleep(&self) -> bool {
        matches!(self.action, ResumeAction::Sleep)
    }
    fn action_is_read(&self) -> bool {
        matches!(self.action, ResumeAction::ReadInto { .. })
    }
    /// A gfx syscall (create texture / viewport size) suspended the call.
    fn action_is_gfx(&self) -> bool {
        matches!(
            self.action,
            ResumeAction::ReturnValue | ResumeAction::GfxSize { .. }
        )
    }
}

/// Walk an effects_stream once and check its framing; returns the frame count.
fn validate_effects_stream(bytes: &[u8]) -> Result<u32, abi::AbiError> {
    let mut view = abi::EffectsView::new(bytes)?;
    while view.next()?.is_some() {}
    let count = view.count();
    view.finish()?;
    Ok(count)
}

/// Walk an `EFF_GFX_FRAME` payload once and check every command shape.
fn validate_gfx_payload(bytes: &[u8]) -> Result<(), abi::AbiError> {
    let mut view = abi::gfx::FrameView::new(bytes)?;
    while view.next()?.is_some() {}
    view.finish()
}

fn is_async_kind(kind: u16) -> bool {
    matches!(
        kind,
        effect::FS_READ
            | effect::FS_WRITE
            | effect::FS_STAT
            | effect::FS_TRUNCATE
            | effect::FS_LIST
            | effect::NET_CONNECT
            | effect::NET_SEND
            | effect::NET_RECV
            | effect::SPAWN
            | effect::STREAM_IN
            | effect::TTY_SIZE
            | effect::GFX_CREATE_TEXTURE
            | effect::GFX_SIZE
            | effect::AUDIO_WRITE
    )
}

pub fn profile_bit(name: &str) -> Option<u64> {
    Some(match name {
        "core" => profile::CORE,
        "gfx2d" => profile::GFX2D,
        "gfx3d" => profile::GFX3D,
        "audio" => profile::AUDIO,
        "net" => profile::NET,
        "platform" => profile::PLATFORM,
        "legacy-thin" => profile::LEGACY_THIN,
        "modern-host" => profile::MODERN_HOST,
        _ => return None,
    })
}

fn call_i32_export(inst: &mut Engine, name: &str, host: &mut HostState) -> Result<i32, RtError> {
    match inst
        .call(name, &[], host, None)
        .map_err(|t| RtError::Wasm(t.message))?
    {
        CallOutcome::Returned(vals) => vals
            .first()
            .and_then(|v| v.as_i32())
            .ok_or_else(|| RtError::Manifest(format!("export {} must return i32", name))),
        _ => Err(RtError::Manifest(format!(
            "export {} did not return normally",
            name
        ))),
    }
}

fn write_args_block(
    inst: &mut Engine,
    host: &mut HostState,
    buf: u32,
    args: &[String],
) -> Result<(), RtError> {
    let mut block = Vec::new();
    block.extend_from_slice(&(args.len() as u32).to_le_bytes());
    for a in args {
        let b = a.as_bytes();
        block.extend_from_slice(&(b.len() as u32).to_le_bytes());
        block.extend_from_slice(b);
    }
    block.extend_from_slice(&0u32.to_le_bytes()); // envc
    if block.len() > POSIX_ARGS_CAP {
        return Err(RtError::Manifest(format!(
            "arguments block {} bytes exceeds ARGS_CAP {}",
            block.len(),
            POSIX_ARGS_CAP
        )));
    }
    let _ = (
        host,
        sc::NOW_US,
        errno::EIO,
        HostAction::Suspend,
        input::BOOT,
    );
    write_mem(inst.memory_mut(), buf as usize, &block).map_err(|t| RtError::Wasm(t.message))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_bits() {
        assert_eq!(profile_bit("core"), Some(profile::CORE));
        assert_eq!(profile_bit("nope"), None);
    }
}
