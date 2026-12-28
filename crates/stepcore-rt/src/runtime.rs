//! Runtime: process machine (step core + POSIX personality), effect outbox
//! with timeout/cancel/backpressure semantics, virtual clock, trace replay.

use std::collections::VecDeque;
use std::path::PathBuf;

use stepcore_abi::{
    self as abi, effect, input, profile, Frame, Manifest, Personality, TraceLog, TraceRecord,
    ABI_MAJOR, ABI_MINOR, POSIX_ARGS_CAP, STEP_EFF_CAP, STEP_IN_CAP, STEP_STATE_CAP,
};
use stepcore_wasm::{CallOutcome, HostAction, Instance, Module, Trap, Val};

use crate::gfx::GfxSink;
use crate::host::{
    errno, read_mem, sc, write_mem, HostConfig, HostState, PendingSys, ResumeAction,
};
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
}

impl RuntimeOpts {
    pub fn new(sandbox_root: impl Into<PathBuf>) -> RuntimeOpts {
        RuntimeOpts {
            host: HostConfig::default(),
            args: Vec::new(),
            max_ops: None,
            sandbox_root: sandbox_root.into(),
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
    pub state: Vec<u8>,
}

pub struct Posix {
    pub args_buf: u32,
    pub started: bool,
    pub wait: Option<PendingSys>,
    pub yielded: bool,
}

pub struct Runtime {
    pub manifest: Manifest,
    pub host: HostState,
    pub inst: Instance,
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
        let module = Module::parse(wasm).map_err(|t| RtError::Wasm(t.message))?;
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
        let mut inst =
            Instance::instantiate(module, &mut host).map_err(|t| RtError::Wasm(t.message))?;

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
            step,
            posix,
            input_queue: VecDeque::new(),
            outbox: VecDeque::new(),
            exit_code: None,
            fault: None,
            booted: false,
            steps: 0,
            step_times_ns: Vec::new(),
            max_ops: opts.max_ops,
            replay_inputs: None,
            gfx: None,
        })
    }

    // ---- host-side inputs --------------------------------------------------

    pub fn push_input(&mut self, frame: Frame) {
        self.input_queue.push_back(frame);
    }

    /// Advance the virtual clock by `dt_ms`. For step cores this also queues
    /// an IN_TICK frame carrying the new time.
    pub fn advance_tick(&mut self, dt_ms: u32) {
        self.host.clock_ms = self.host.clock_ms.saturating_add(dt_ms as u64);
        if self.manifest.personality == Personality::Step {
            self.push_input(Frame::new(
                input::TICK,
                0,
                abi::payload_tick(dt_ms, self.host.clock_ms),
            ));
        }
    }

    pub fn push_key(&mut self, code: u32, mods: u32) {
        self.push_input(Frame::new(input::KEY, 0, abi::payload_key(code, mods)));
    }

    pub fn push_text(&mut self, text: &str) {
        self.push_input(Frame::new(input::TEXT, 0, text.as_bytes().to_vec()));
    }

    pub fn push_budget_pressure(&mut self, level: u8) {
        self.push_input(Frame::new(
            input::BUDGET_PRESSURE,
            0,
            abi::payload_budget_pressure(level, 0),
        ));
    }

    pub fn push_lifecycle(&mut self, event: u32) {
        self.push_input(Frame::new(
            input::LIFECYCLE,
            0,
            abi::payload_lifecycle(event),
        ));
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
        let payload = abi::payload_boot(
            ABI_MAJOR,
            ABI_MINOR,
            self.offered_profiles(),
            self.manifest.budget_mem_bytes,
            self.manifest.budget_step_us,
        );
        self.push_input(Frame::new(input::BOOT, 0, payload));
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
                self.input_queue
                    .push_back(HostState::reply_err(req, abi::io_err::TIMEOUT));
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

    fn deliver_step(&mut self, frame: Frame) {
        let in_bytes = frame.encode();
        if in_bytes.len() > STEP_IN_CAP {
            self.set_fault(format!(
                "E-ABI: input frame {} bytes exceeds IN_CAP {}",
                in_bytes.len(),
                STEP_IN_CAP
            ));
            return;
        }
        self.host.record_input(&frame);
        let (in_buf, state_buf) = match &self.step {
            Some(s) => (s.in_buf, s.state_buf),
            None => return,
        };
        let state_len = match &self.step {
            Some(s) => s.state.len(),
            None => 0,
        };
        if state_len > STEP_STATE_CAP {
            self.set_fault("E-ABI: state exceeds STATE_CAP");
            return;
        }
        {
            let mem = self.inst.memory_mut();
            if let Err(t) = write_mem(mem, in_buf as usize, &in_bytes) {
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
        let res = self.inst.call(
            "step",
            &[Val::I32(in_bytes.len() as i32), Val::I32(state_len as i32)],
            &mut self.host,
            self.max_ops,
        );
        let dt = t0.elapsed().as_nanos() as u64;
        self.step_times_ns.push(dt);
        self.steps += 1;

        let ptr = match res {
            Ok(CallOutcome::Returned(vals)) => match vals.first().and_then(|v| v.as_i32()) {
                Some(p) => p as u32,
                None => {
                    self.set_fault("E-ABI: step must return an i32 result pointer");
                    return;
                }
            },
            Ok(CallOutcome::Yielded) => {
                // step cores are not expected to exceed the op budget; treat as fault
                self.set_fault("E-BUDGET: step exceeded op budget without returning");
                return;
            }
            Ok(CallOutcome::Suspended) => {
                self.set_fault("E-ABI: step core attempted to suspend (step cores must be pure)");
                return;
            }
            Err(t) => {
                self.set_fault(format!("E-TRAP: {}", t));
                return;
            }
        };

        let rec = match read_mem(self.inst.memory(), ptr, 16) {
            Ok(r) => r,
            Err(t) => {
                self.set_fault(format!("E-ABI: result record: {}", t));
                return;
            }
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
        let new_state = match read_mem(self.inst.memory(), state_buf, new_state_len as u32) {
            Ok(b) => b,
            Err(t) => {
                self.set_fault(format!("E-ABI: state read: {}", t));
                return;
            }
        };
        let eff_bytes = match read_mem(self.inst.memory(), eff_ptr, eff_len) {
            Ok(b) => b,
            Err(t) => {
                self.set_fault(format!("E-ABI: effects read: {}", t));
                return;
            }
        };
        let effects = match abi::decode_effects(&eff_bytes) {
            Ok(e) => e,
            Err(e) => {
                self.set_fault(format!("E-ABI: effects_stream decode: {}", e));
                return;
            }
        };
        if let Some(s) = &mut self.step {
            s.state = new_state;
        }
        self.host.effects_count += effects.len() as u64;
        self.host.trace.push_effects(&effects);
        if self.host.cfg.replay {
            self.host.replay_generated.extend(effects.iter().cloned());
        }
        self.handle_step_effects(effects);
    }

    fn handle_step_effects(&mut self, effects: Vec<Frame>) {
        for f in effects {
            match f.kind {
                effect::LOG => match abi::parse_log(&f.payload) {
                    Ok((lvl, msg)) => self.host.logs.push((lvl, msg)),
                    Err(e) => {
                        self.set_fault(format!("E-ABI: bad LOG payload: {}", e));
                        return;
                    }
                },
                effect::EXIT => match abi::parse_exit(&f.payload) {
                    Ok(code) => {
                        self.exit_code = Some(code);
                        return;
                    }
                    Err(e) => {
                        self.set_fault(format!("E-ABI: bad EXIT payload: {}", e));
                        return;
                    }
                },
                effect::STREAM_OUT => match abi::parse_stream_out(&f.payload) {
                    Ok((fd, data)) => {
                        if fd == 2 {
                            self.host.stderr.extend_from_slice(&data);
                        } else {
                            self.host.stdout.extend_from_slice(&data);
                        }
                    }
                    Err(e) => {
                        self.set_fault(format!("E-ABI: bad STREAM_OUT payload: {}", e));
                        return;
                    }
                },
                effect::CANCEL => {
                    let target = match abi::parse_cancel(&f.payload) {
                        Ok(t) => t,
                        Err(e) => {
                            self.set_fault(format!("E-ABI: bad CANCEL payload: {}", e));
                            return;
                        }
                    };
                    self.cancel_effect(target);
                }
                effect::GFX_FRAME => {
                    let cmds = match abi::gfx::decode_gfx_frame(&f.payload) {
                        Ok(c) => c,
                        Err(e) => {
                            self.set_fault(format!("E-ABI: bad GFX_FRAME payload: {}", e));
                            return;
                        }
                    };
                    if let Some(sink) = self.gfx.as_mut() {
                        if let Err(e) = sink.draw_frame(&cmds, self.host.clock_ms) {
                            self.set_fault(format!("E-GFX: {}", e));
                            return;
                        }
                    }
                    // Without a sink (optional gfx2d) the frame is ignored: degraded mode.
                }
                effect::GFX_DESTROY_TEXTURE => {
                    let handle = match abi::gfx::parse_gfx_destroy_texture(&f.payload) {
                        Ok(h) => h,
                        Err(e) => {
                            self.set_fault(format!(
                                "E-ABI: bad GFX_DESTROY_TEXTURE payload: {}",
                                e
                            ));
                            return;
                        }
                    };
                    if let Some(sink) = self.gfx.as_mut() {
                        sink.destroy_texture(handle);
                    }
                }
                effect::GFX_CREATE_TEXTURE => {
                    if let Err(e) = abi::gfx::parse_gfx_create_texture(&f.payload) {
                        self.set_fault(format!("E-ABI: bad GFX_CREATE_TEXTURE payload: {}", e));
                        return;
                    }
                    self.enqueue_async(f);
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
                | effect::AUDIO_WRITE => {
                    self.enqueue_async(f);
                }
                other => {
                    // Unknown kind: answer UNSUPPORTED if asynchronous, else ignore.
                    if f.req_id != 0 {
                        self.input_queue
                            .push_back(HostState::reply_err(f.req_id, abi::io_err::UNSUPPORTED));
                    } else {
                        let _ = other;
                    }
                }
            }
        }
    }

    /// Queue an asynchronous effect (outbox + backpressure), or in replay mode
    /// only apply the gfx resource effects to an attached sink (for snapshots).
    fn enqueue_async(&mut self, f: Frame) {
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
                    if let Ok((h, w, hh, fmt, px)) = abi::gfx::parse_gfx_create_texture(&f.payload)
                    {
                        if fmt == abi::gfx::FMT_RGBA8
                            && h != 0
                            && w > 0
                            && hh > 0
                            && w as u32 <= abi::gfx::MAX_TEX_DIM
                            && hh as u32 <= abi::gfx::MAX_TEX_DIM
                        {
                            let _ = sink.create_texture(h, w, hh, px);
                        }
                    }
                }
            }
            return;
        }
        if self.outbox.len() >= self.host.cfg.max_inflight {
            self.input_queue
                .push_back(HostState::reply_err(f.req_id, abi::io_err::BACKPRESSURE));
            return;
        }
        let deadline = self
            .host
            .clock_ms
            .saturating_add(self.host.cfg.effect_timeout_ms);
        self.outbox.push_back(OutboxEntry {
            frame: f,
            deadline_ms: deadline,
        });
        if self.host.cfg.auto_reply {
            self.try_answer_outbox();
        }
    }

    fn cancel_effect(&mut self, target: u64) {
        self.outbox.retain(|e| e.frame.req_id != target);
        // Always answer: an effect cancelled while queued is answered once
        // here; a cancel for an unknown/already answered effect still gets a
        // CANCELLED reply (never silent, ABI §3).
        self.input_queue
            .push_back(HostState::reply_err(target, abi::io_err::CANCELLED));
    }

    /// Answer deferred asynchronous effects that the host can now complete.
    /// Returns true if any reply was queued.
    fn try_answer_outbox(&mut self) -> bool {
        let mut answered = false;
        let mut i = 0;
        while i < self.outbox.len() {
            let frame = self.outbox[i].frame.clone();
            let reply = match frame.kind {
                effect::FS_READ => match abi::parse_fs_read(&frame.payload) {
                    Ok((path, off, len)) => {
                        Some(self.host.fs_read_reply(&path, off, len, frame.req_id))
                    }
                    Err(e) => Some(self.fault_reply(frame.req_id, e.to_string())),
                },
                effect::FS_WRITE => match abi::parse_fs_write(&frame.payload) {
                    Ok((path, off, data)) => {
                        let r = self.host.fs_write_reply(&path, off, &data, frame.req_id);
                        let n = u32::from_le_bytes([
                            r.payload[0],
                            r.payload.get(1).copied().unwrap_or(0),
                            r.payload.get(2).copied().unwrap_or(0),
                            r.payload.get(3).copied().unwrap_or(0),
                        ]);
                        self.host.audit.push(format!(
                            "fs_write path={} offset={} bytes={} req={}",
                            path, off, n, frame.req_id
                        ));
                        Some(r)
                    }
                    Err(e) => Some(self.fault_reply(frame.req_id, e.to_string())),
                },
                effect::FS_STAT => match abi::parse_fs_stat(&frame.payload) {
                    Ok(path) => Some(self.host.fs_stat_reply(&path, frame.req_id)),
                    Err(e) => Some(self.fault_reply(frame.req_id, e.to_string())),
                },
                effect::FS_TRUNCATE => match abi::parse_fs_truncate(&frame.payload) {
                    Ok((path, size)) => match self.host.policy.truncate(&path, size) {
                        Ok(()) => Some(HostState::reply_ok(frame.req_id, Vec::new())),
                        Err(code) => Some(HostState::reply_err(frame.req_id, code)),
                    },
                    Err(e) => Some(self.fault_reply(frame.req_id, e.to_string())),
                },
                effect::TTY_SIZE => Some(HostState::reply_ok(
                    frame.req_id,
                    abi::payload_tty_size_reply(self.host.cfg.tty_cols, self.host.cfg.tty_rows),
                )),
                effect::GFX_SIZE => {
                    if let Some(sink) = self.gfx.as_ref() {
                        let (w, h) = sink.size();
                        Some(HostState::reply_ok(
                            frame.req_id,
                            abi::gfx::payload_gfx_size_reply(w, h),
                        ))
                    } else {
                        Some(HostState::reply_err(frame.req_id, abi::io_err::UNSUPPORTED))
                    }
                }
                effect::GFX_CREATE_TEXTURE => {
                    match abi::gfx::parse_gfx_create_texture(&frame.payload) {
                        Ok((handle, w, h, fmt, px)) => {
                            if handle == 0
                                || w == 0
                                || h == 0
                                || fmt != abi::gfx::FMT_RGBA8
                                || w as u32 > abi::gfx::MAX_TEX_DIM
                                || h as u32 > abi::gfx::MAX_TEX_DIM
                            {
                                Some(HostState::reply_err(frame.req_id, abi::io_err::DENIED))
                            } else if let Some(sink) = self.gfx.as_mut() {
                                match sink.create_texture(handle, w, h, px) {
                                    Ok(()) => Some(HostState::reply_ok(frame.req_id, Vec::new())),
                                    Err(e) => {
                                        self.host
                                            .audit
                                            .push(format!("gfx_create_texture failed: {}", e));
                                        Some(HostState::reply_err(
                                            frame.req_id,
                                            abi::io_err::DENIED,
                                        ))
                                    }
                                }
                            } else {
                                Some(HostState::reply_err(frame.req_id, abi::io_err::UNSUPPORTED))
                            }
                        }
                        Err(e) => Some(self.fault_reply(frame.req_id, e.to_string())),
                    }
                }
                effect::STREAM_IN => match abi::parse_stream_in(&frame.payload) {
                    Ok((_, max)) => {
                        if self.host.stdin_eof || !self.host.stdin.is_empty() {
                            let take = (self.host.stdin.len() as u32).min(max) as usize;
                            let bytes: Vec<u8> = self.host.stdin.drain(..take).collect();
                            Some(HostState::reply_ok(frame.req_id, bytes))
                        } else {
                            None
                        }
                    }
                    Err(e) => Some(self.fault_reply(frame.req_id, e.to_string())),
                },
                effect::FS_LIST
                | effect::NET_CONNECT
                | effect::NET_SEND
                | effect::NET_RECV
                | effect::SPAWN
                | effect::AUDIO_WRITE => {
                    Some(HostState::reply_err(frame.req_id, abi::io_err::UNSUPPORTED))
                }
                _ => Some(HostState::reply_err(frame.req_id, abi::io_err::UNSUPPORTED)),
            };
            if let Some(r) = reply {
                self.outbox.remove(i);
                self.input_queue.push_back(r);
                answered = true;
            } else {
                i += 1;
            }
        }
        answered
    }

    fn fault_reply(&self, req_id: u64, _msg: String) -> Frame {
        HostState::reply_err(req_id, abi::io_err::UNSUPPORTED)
    }

    // ---- POSIX machine ------------------------------------------------------

    fn pump_posix(&mut self) {
        loop {
            if self.fault.is_some() || self.exit_code.is_some() {
                break;
            }
            let mut progress = false;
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
                            } else if self.host.cfg.auto_clock {
                                // Everything is asleep: jump the virtual clock to the wake time.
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
        let inputs_total = trace
            .records
            .iter()
            .filter(|r| matches!(r, TraceRecord::Input(_)))
            .count();
        for rec in &trace.records {
            match rec {
                TraceRecord::Input(bytes) => {
                    let f = abi::decode_frame(bytes)
                        .map_err(|e| RtError::Abi(format!("trace input: {}", e)))?;
                    recorded_inputs.push_back(f);
                }
                TraceRecord::Effects(bytes) => {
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
                rt.pump();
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

fn call_i32_export(inst: &mut Instance, name: &str, host: &mut HostState) -> Result<i32, RtError> {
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
    inst: &mut Instance,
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
