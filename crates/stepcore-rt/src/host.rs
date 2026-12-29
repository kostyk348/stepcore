//! Host side of the runtime: virtual clock, console streams, sandbox file
//! effects, syscall gate for the POSIX personality, trace recording.
//!
//! `HostState` implements `stepcore_wasm::Host` and serves the single
//! `sc.sys(kind, ptr, len)` import (docs/ABI.md §7). Blocking calls return
//! `HostAction::Suspend`; the runtime later resumes the instance with the
//! computed return value (`apply_reply`).

use std::collections::VecDeque;

use stepcore_abi::{self as abi, effect, input, io_err, Frame, TraceLog};
use stepcore_wasm::{Host, HostAction, Trap, Val};

use crate::policy::Policy;

/// Syscall kinds of the POSIX personality (docs/ABI.md §7).
pub mod sc {
    pub const WRITE: i32 = 1;
    pub const READ: i32 = 2;
    pub const FS_STAT: i32 = 3;
    pub const TTY_SIZE: i32 = 4;
    pub const NOW_US: i32 = 5;
    pub const RAND: i32 = 6;
    pub const EXIT: i32 = 7;
    pub const SLEEP: i32 = 8;
    pub const TRUNCATE: i32 = 9;
    /// gfx2d from POSIX apps (docs/ABI.md §7, kinds 10..13).
    pub const GFX_FRAME: i32 = 10;
    pub const GFX_CREATE_TEXTURE: i32 = 11;
    pub const GFX_DESTROY_TEXTURE: i32 = 12;
    pub const GFX_SIZE: i32 = 13;
    /// Non-blocking stdin readiness poll (kind 14): 1 = readable/eof, 0 = no.
    pub const POLL_IN: i32 = 14;
}

/// POSIX errno values returned as negative numbers from `sc.sys`.
pub mod errno {
    pub const ENOENT: i32 = 2;
    pub const EIO: i32 = 5;
    pub const EAGAIN: i32 = 11;
    pub const ENOMEM: i32 = 12;
    pub const EACCES: i32 = 13;
    pub const EINVAL: i32 = 22;
    pub const ENOSYS: i32 = 38;
    pub const ETIMEDOUT: i32 = 110;
    pub const ECANCELED: i32 = 125;
}

pub fn io_err_to_errno(code: u32) -> i32 {
    match code {
        io_err::TIMEOUT => errno::ETIMEDOUT,
        io_err::CANCELLED => errno::ECANCELED,
        io_err::DENIED => errno::EACCES,
        io_err::NOT_FOUND => errno::ENOENT,
        io_err::IO => errno::EIO,
        io_err::UNSUPPORTED => errno::ENOSYS,
        io_err::BACKPRESSURE => errno::EAGAIN,
        _ => errno::EIO,
    }
}

/// Recycled payload buffers for frames in flight (outbox, input queue, replies).
/// `take` copies bytes into a recycled buffer; `give` returns a consumed frame's
/// payload for reuse. With a warmed pool the step hot path allocates nothing
/// for reply/effect payloads.
#[derive(Default)]
pub struct PayloadPool {
    free: Vec<Vec<u8>>,
}

impl PayloadPool {
    /// Pre-seed `n` buffers of `each` bytes (warm-up at runtime construction).
    pub fn with_capacity(n: usize, each: usize) -> PayloadPool {
        let mut free = Vec::with_capacity(n);
        for _ in 0..n {
            free.push(Vec::with_capacity(each));
        }
        PayloadPool { free }
    }

    /// Copy `bytes` into a recycled buffer that fits them (smallest free buffer
    /// with enough capacity); if none fits, the largest free buffer is grown, or
    /// a fresh one is created.
    pub fn take(&mut self, bytes: &[u8]) -> Vec<u8> {
        let need = bytes.len();
        let mut best: Option<usize> = None;
        for (i, v) in self.free.iter().enumerate() {
            if v.capacity() >= need {
                match best {
                    Some(b) if self.free[b].capacity() <= v.capacity() => {}
                    _ => best = Some(i),
                }
            }
        }
        let mut v = match best {
            Some(i) => self.free.swap_remove(i),
            None => self.free.pop().unwrap_or_default(),
        };
        v.clear();
        if v.capacity() < need {
            v.reserve(need - v.capacity());
        }
        v.extend_from_slice(bytes);
        v
    }

    pub fn give(&mut self, mut v: Vec<u8>) {
        if v.capacity() == 0 {
            return;
        }
        v.clear();
        self.free.push(v);
    }

    pub fn len(&self) -> usize {
        self.free.len()
    }

    pub fn is_empty(&self) -> bool {
        self.free.is_empty()
    }
}

/// Append-only log of `(level, line)` entries kept in one byte arena: pushing a
/// line copies bytes into the arena (no per-line `String` allocation).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LogBuf {
    arena: Vec<u8>,
    index: Vec<(u8, u32, u32)>,
}

impl LogBuf {
    pub fn with_capacity(bytes: usize, lines: usize) -> LogBuf {
        LogBuf {
            arena: Vec::with_capacity(bytes),
            index: Vec::with_capacity(lines),
        }
    }

    pub fn len(&self) -> usize {
        self.index.len()
    }

    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    pub fn push(&mut self, level: u8, line: &str) {
        let off = self.arena.len();
        self.arena.extend_from_slice(line.as_bytes());
        self.index.push((level, off as u32, line.len() as u32));
    }

    /// `(level, line)` of entry `i`.
    pub fn get(&self, i: usize) -> (u8, &str) {
        let (level, off, len) = self.index[i];
        let s = &self.arena[off as usize..off as usize + len as usize];
        // Lines come from UTF-8 `&str`s (or validated UTF-8 from the ABI).
        (level, std::str::from_utf8(s).unwrap_or(""))
    }

    pub fn iter(&self) -> impl Iterator<Item = (u8, &str)> + '_ {
        (0..self.len()).map(move |i| self.get(i))
    }
}

#[derive(Debug, Clone)]
pub struct HostConfig {
    /// Virtual clock advances automatically when everything is asleep.
    pub auto_clock: bool,
    /// Deadline for async effects in virtual milliseconds.
    pub effect_timeout_ms: u64,
    /// Max unanswered async effects per process (backpressure).
    pub max_inflight: usize,
    /// Answer asynchronous effects immediately (normal) or hold them in the
    /// outbox for tests/host control (false).
    pub auto_reply: bool,
    pub tty_cols: u16,
    pub tty_rows: u16,
    pub rng_seed: u32,
    /// Replay mode: no sandbox/stdin/console side effects, replies come from
    /// the recorded trace.
    pub replay: bool,
}

impl Default for HostConfig {
    fn default() -> Self {
        HostConfig {
            auto_clock: true,
            effect_timeout_ms: 5000,
            max_inflight: 32,
            auto_reply: true,
            tty_cols: 80,
            tty_rows: 24,
            rng_seed: 0x5EED_C0DE,
            replay: false,
        }
    }
}

/// How to apply the reply payload of an effect to a suspended import.
#[derive(Debug, Clone)]
pub enum ResumeAction {
    /// Return the reply as a plain i32 (0 or negative errno).
    ReturnValue,
    /// Copy reply bytes into `dst` (at most `max`), return copied length.
    ReadInto { dst: u32, max: u32 },
    /// Parse reply as `written: u32`, return it.
    WriteCount,
    /// Write `size:i64, kind:i32` at `out`; return 0.
    StatOut { out: u32 },
    /// Write `cols:u16, rows:u16`; return 0.
    TtyOut { cols_ptr: u32, rows_ptr: u32 },
    /// Write `w:u32, h:u32` (gfx viewport) at the two pointers; return 0.
    GfxSize { w_ptr: u32, h_ptr: u32 },
    /// Resume with 0 after a sleep.
    Sleep,
}

/// Info handed from the host callback to the runtime when an import suspends.
#[derive(Debug, Clone)]
pub struct PendingSys {
    pub req_id: u64,
    pub action: ResumeAction,
    pub wake_ms: u64,
}

pub struct HostState {
    pub policy: Policy,
    pub cfg: HostConfig,
    pub clock_ms: u64,
    pub stdin: VecDeque<u8>,
    pub stdin_eof: bool,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub logs: LogBuf,
    pub trace: TraceLog,
    /// Audit lines (EFF_FS_WRITE records: idempotency key `req_id`, ABI §3).
    pub audit: LogBuf,
    /// Reusable payload buffers for frames in flight.
    pub pool: PayloadPool,
    audit_scratch: String,
    pub next_req: u64,
    pub rng_state: u32,
    pub exit_code: Option<i32>,
    /// Set when an import returned `HostAction::Suspend`.
    pub pending: Option<PendingSys>,
    /// Replay: recorded input frames (replies) to be consumed in order.
    pub replay_inputs: VecDeque<Frame>,
    /// Replay: generated effects, compared with the recorded ones later.
    pub replay_generated: Vec<Frame>,
    pub effects_count: u64,
    /// gfx effects emitted from POSIX syscalls, waiting for the runtime to
    /// apply them to the attached sink (`Runtime::drain_posix_effects`).
    pub pending_effects: Vec<Frame>,
    /// Replies produced while applying POSIX gfx effects (create texture /
    /// size), consumed by the POSIX machine to resume the suspended call.
    pub posix_replies: VecDeque<Frame>,
    /// Replay: kinds of the recorded effect stream, in recorded order.
    /// `replay_recorded_len` is the index of the next effect the recorded
    /// run emitted; it is used to answer `POLL_IN` like the live run did.
    pub replay_effect_kinds: Vec<u16>,
    pub replay_stdin_wanted: bool,
}

impl HostState {
    pub fn new(policy: Policy, cfg: HostConfig) -> HostState {
        let rng = cfg.rng_seed | 1;
        HostState {
            policy,
            cfg,
            clock_ms: 0,
            stdin: VecDeque::new(),
            stdin_eof: false,
            stdout: Vec::new(),
            stderr: Vec::new(),
            logs: LogBuf::with_capacity(64 * 1024, 512),
            trace: TraceLog::with_capacity(384 * 1024, 512),
            audit: LogBuf::with_capacity(8 * 1024, 128),
            pool: PayloadPool::with_capacity(16, 256),
            audit_scratch: String::with_capacity(128),
            next_req: 0,
            rng_state: rng,
            exit_code: None,
            pending: None,
            replay_inputs: VecDeque::new(),
            replay_generated: Vec::new(),
            effects_count: 0,
            pending_effects: Vec::new(),
            posix_replies: VecDeque::new(),
            replay_effect_kinds: Vec::new(),
            replay_stdin_wanted: false,
        }
    }

    pub fn alloc_req(&mut self) -> u64 {
        self.next_req += 1;
        self.next_req
    }

    pub fn next_rand(&mut self) -> i32 {
        // xorshift32, deterministic.
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng_state = x;
        x as i32
    }

    /// Record an emitted effect frame (single-frame stream) into the trace.
    pub fn record_effect(&mut self, frame: &Frame) {
        self.trace.push_effects(std::slice::from_ref(frame));
        self.effects_count += 1;
        if self.cfg.replay {
            self.replay_generated.push(frame.clone());
            // Replay: the recorded run called read(0) right when its next
            // effect was STREAM_IN; mirror that for POLL_IN so the guest
            // takes the same branch (the reply itself comes from the trace).
            let next = self.replay_generated.len();
            self.replay_stdin_wanted =
                self.replay_effect_kinds.get(next) == Some(&effect::STREAM_IN);
        }
    }

    /// Record a delivered input frame into the trace.
    pub fn record_input(&mut self, frame: &Frame) {
        self.trace.push_input(frame);
    }

    fn log(&mut self, level: u8, msg: &str) {
        self.logs.push(level, msg);
    }

    fn push_stdout(&mut self, fd: u8, data: &[u8]) {
        if fd == 2 {
            self.stderr.extend_from_slice(data);
        } else {
            self.stdout.extend_from_slice(data);
        }
    }

    /// Build a reply frame for an effect answering `req_id`.
    pub fn reply_ok(req_id: u64, payload: Vec<u8>) -> Frame {
        Frame::new(input::IO_OK, req_id, payload)
    }

    pub fn reply_err(req_id: u64, code: u32) -> Frame {
        Frame::new(input::IO_ERR, req_id, abi::payload_io_err(code, ""))
    }

    // ---- pooled replies (step-core hot path: payload buffers are recycled) ----

    /// `IN_IO_OK` whose payload is copied into a recycled buffer.
    pub fn pooled_reply_ok(&mut self, req_id: u64, payload: &[u8]) -> Frame {
        let p = self.pool.take(payload);
        Frame::new(input::IO_OK, req_id, p)
    }

    /// `IN_IO_OK` taking ownership of a buffer (already taken from the pool).
    pub fn reply_ok_vec(req_id: u64, payload: Vec<u8>) -> Frame {
        Frame::new(input::IO_OK, req_id, payload)
    }

    /// `IN_IO_ERR(code)` with an empty message, payload from the pool.
    pub fn pooled_reply_err(&mut self, req_id: u64, code: u32) -> Frame {
        let mut b = [0u8; 4];
        b.copy_from_slice(&code.to_le_bytes());
        let p = self.pool.take(&b);
        Frame::new(input::IO_ERR, req_id, p)
    }

    /// Recycle a consumed frame's payload buffer for reuse.
    pub fn recycle(&mut self, frame: Frame) {
        self.pool.give(frame.payload);
    }

    /// Record an `EFF_FS_WRITE` audit line without allocating per line.
    pub fn audit_fs_write(&mut self, path: &str, offset: u64, bytes: u32, req_id: u64) {
        use std::fmt::Write as _;
        let mut s = std::mem::take(&mut self.audit_scratch);
        s.clear();
        let _ = write!(
            s,
            "fs_write path={} offset={} bytes={} req={}",
            path, offset, bytes, req_id
        );
        self.audit.push(0, &s);
        self.audit_scratch = s;
    }

    /// Pooled `fs_write_reply`: writes the file, audits `req_id`, replies with
    /// `written:u32`.
    pub fn fs_write_reply_pooled(
        &mut self,
        path: &str,
        offset: u64,
        data: &[u8],
        req_id: u64,
    ) -> Frame {
        match self.policy.write(path, offset, data) {
            Ok(n) => {
                self.audit_fs_write(path, offset, n, req_id);
                let b = n.to_le_bytes();
                self.pooled_reply_ok(req_id, &b)
            }
            Err(code) => self.pooled_reply_err(req_id, code),
        }
    }

    /// Pooled `fs_stat_reply`: replies with `size:u64, kind:u8`.
    pub fn fs_stat_reply_pooled(&mut self, path: &str, req_id: u64) -> Frame {
        match self.policy.stat(path) {
            Ok((size, kind)) => {
                let mut b = [0u8; 9];
                b[..8].copy_from_slice(&size.to_le_bytes());
                b[8] = kind;
                self.pooled_reply_ok(req_id, &b)
            }
            Err(code) => self.pooled_reply_err(req_id, code),
        }
    }

    // ---- file / stream effect execution (used for step cores & replay-free host helpers)

    pub fn fs_read_reply(&self, path: &str, offset: u64, len: u32, req_id: u64) -> Frame {
        match self.policy.read(path, offset, len) {
            Ok(bytes) => Self::reply_ok(req_id, bytes),
            Err(code) => Self::reply_err(req_id, code),
        }
    }

    pub fn fs_write_reply(&self, path: &str, offset: u64, data: &[u8], req_id: u64) -> Frame {
        match self.policy.write(path, offset, data) {
            Ok(n) => {
                self.audit_push(format!(
                    "fs_write path={} offset={} bytes={} req={}",
                    path, offset, n, req_id
                ));
                Self::reply_ok(req_id, n.to_le_bytes().to_vec())
            }
            Err(code) => Self::reply_err(req_id, code),
        }
    }

    fn audit_push(&self, _line: String) {
        // audit log is collected by the runtime through `audit` when mutable;
        // kept simple here (filled by runtime for writes it executes).
    }

    pub fn fs_stat_reply(&self, path: &str, req_id: u64) -> Frame {
        match self.policy.stat(path) {
            Ok((size, kind)) => Self::reply_ok(req_id, abi::payload_fs_stat_reply(size, kind)),
            Err(code) => Self::reply_err(req_id, code),
        }
    }

    // ---- POSIX syscall gate -------------------------------------------------

    fn handle_sys(
        &mut self,
        kind: i32,
        ptr: u32,
        len: u32,
        memory: &mut [u8],
    ) -> Result<HostAction, Trap> {
        let args = read_mem(memory, ptr, len)?;
        match kind {
            sc::WRITE => self.sys_write(&args, memory),
            sc::READ => self.sys_read(&args, memory),
            sc::FS_STAT => self.sys_fs_stat(&args, memory),
            sc::TTY_SIZE => self.sys_tty_size(&args, memory),
            sc::NOW_US => {
                let out = get_u32(&args, 0)? as usize;
                write_mem(
                    memory,
                    out,
                    &(self.clock_ms.wrapping_mul(1000) as i64).to_le_bytes(),
                )?;
                Ok(HostAction::Return(vec![Val::I32(0)]))
            }
            sc::RAND => Ok(HostAction::Return(vec![Val::I32(self.next_rand())])),
            sc::EXIT => {
                let code = get_u32(&args, 0)? as i32;
                let f = Frame::new(effect::EXIT, 0, abi::payload_exit(code));
                self.record_effect(&f);
                self.exit_code = Some(code);
                // Stop the guest immediately: exit() is noreturn in C; the
                // runtime treats the resulting trap as a clean exit because
                // `exit_code` is set.
                Err(Trap::new("process called exit()"))
            }
            sc::SLEEP => {
                let us = get_u32(&args, 0)?;
                let ms = ((us as u64) + 999) / 1000;
                let wake_ms = self.clock_ms + ms;
                self.pending = Some(PendingSys {
                    req_id: 0,
                    action: ResumeAction::Sleep,
                    wake_ms,
                });
                Ok(HostAction::Suspend)
            }
            sc::TRUNCATE => self.sys_truncate(&args, memory),
            sc::GFX_FRAME => self.sys_gfx_frame(&args, memory),
            sc::GFX_CREATE_TEXTURE => self.sys_gfx_create_texture(&args, memory),
            sc::GFX_DESTROY_TEXTURE => self.sys_gfx_destroy_texture(&args),
            sc::GFX_SIZE => self.sys_gfx_size(&args),
            sc::POLL_IN => {
                // Replay: mirror what the recorded run saw — stdin was ready
                // exactly when the next recorded effect was a STREAM_IN.
                let ready = if self.cfg.replay {
                    self.replay_stdin_wanted
                } else {
                    self.stdin_eof || !self.stdin.is_empty()
                };
                Ok(HostAction::Return(vec![Val::I32(if ready {
                    1
                } else {
                    0
                })]))
            }
            other => Ok(HostAction::Return(vec![Val::I32(
                -errno::ENOSYS + 0 * other,
            )])),
        }
    }

    // ---- gfx2d from POSIX apps (docs/ABI.md §7 kinds 10..13) ----------------
    // Synchronous gfx effects (frame, destroy texture) are recorded and queued
    // in `pending_effects`; the runtime applies them to the sink right after
    // the syscall returns. Async ones (create texture, viewport size) suspend
    // the call and are answered through `posix_replies`.

    fn sys_gfx_frame(&mut self, args: &[u8], memory: &[u8]) -> Result<HostAction, Trap> {
        let ptr = get_u32(args, 0)?;
        let len = get_u32(args, 4)?;
        let bytes = read_mem(memory, ptr, len)?;
        let f = Frame::new(effect::GFX_FRAME, 0, bytes);
        self.record_effect(&f);
        self.pending_effects.push(f);
        Ok(HostAction::Return(vec![Val::I32(0)]))
    }

    fn sys_gfx_create_texture(&mut self, args: &[u8], memory: &[u8]) -> Result<HostAction, Trap> {
        let handle = get_u32(args, 0)?;
        let w = get_u32(args, 4)?;
        let h = get_u32(args, 8)?;
        let ptr = get_u32(args, 12)?;
        let len = get_u32(args, 16)?;
        // fmt is appended in ABI 1.0 rev.3 (kinds table §7.1): 1 = RGBA8, 2 = RGB565.
        let fmt = if args.len() >= 24 {
            get_u32(args, 20)? as u8
        } else {
            abi::gfx::FMT_RGBA8
        };
        let px = read_mem(memory, ptr, len)?;
        let payload =
            abi::gfx::payload_gfx_create_texture_fmt(handle, w as u16, h as u16, fmt, &px);
        let req = self.alloc_req();
        let f = Frame::new(effect::GFX_CREATE_TEXTURE, req, payload);
        self.record_effect(&f);
        self.pending_effects.push(f);
        self.pending = Some(PendingSys {
            req_id: req,
            action: ResumeAction::ReturnValue,
            wake_ms: 0,
        });
        Ok(HostAction::Suspend)
    }

    fn sys_gfx_destroy_texture(&mut self, args: &[u8]) -> Result<HostAction, Trap> {
        let handle = get_u32(args, 0)?;
        let f = Frame::new(
            effect::GFX_DESTROY_TEXTURE,
            0,
            abi::gfx::payload_gfx_destroy_texture(handle),
        );
        self.record_effect(&f);
        self.pending_effects.push(f);
        Ok(HostAction::Return(vec![Val::I32(0)]))
    }

    fn sys_gfx_size(&mut self, args: &[u8]) -> Result<HostAction, Trap> {
        let w_ptr = get_u32(args, 0)?;
        let h_ptr = get_u32(args, 4)?;
        let req = self.alloc_req();
        let f = Frame::new(effect::GFX_SIZE, req, Vec::new());
        self.record_effect(&f);
        self.pending_effects.push(f);
        self.pending = Some(PendingSys {
            req_id: req,
            action: ResumeAction::GfxSize { w_ptr, h_ptr },
            wake_ms: 0,
        });
        Ok(HostAction::Suspend)
    }

    fn sys_write(&mut self, args: &[u8], memory: &mut [u8]) -> Result<HostAction, Trap> {
        // Layout: fd:i32, buf:u32, len:u32 [, offset:i64, path_ptr:u32, path_len:u32]
        let fd = get_u32(args, 0)? as i32;
        let buf = get_u32(args, 4)? as usize;
        let n = get_u32(args, 8)?;
        let data = read_mem(memory, buf as u32, n)?;
        if fd == 1 || fd == 2 {
            let f = Frame::new(
                effect::STREAM_OUT,
                0,
                abi::payload_stream_out(fd as u8, &data),
            );
            self.record_effect(&f);
            let payload = data.to_vec();
            self.push_stdout(fd as u8, &payload);
            return Ok(HostAction::Return(vec![Val::I32(n as i32)]));
        }
        // File write (extended layout with path): fd, buf, len, offset:i64, path_ptr:u32, path_len:u32
        if args.len() >= 28 {
            let offset = get_i64(args, 12)? as u64;
            let pp = get_u32(args, 20)?;
            let pl = get_u32(args, 24)?;
            let path = String::from_utf8_lossy(&read_mem(memory, pp, pl)?).to_string();
            let req = self.alloc_req();
            let f = Frame::new(
                effect::FS_WRITE,
                req,
                abi::payload_fs_write(&path, offset, &data),
            );
            self.record_effect(&f);
            let reply = if self.cfg.replay {
                self.take_replay_reply(req)?
            } else {
                self.fs_write_reply(&path, offset, &data, req)
            };
            self.finish_io(&reply, ResumeAction::WriteCount, memory)
        } else {
            Ok(HostAction::Return(vec![Val::I32(-errno::ENOSYS)]))
        }
    }

    fn sys_read(&mut self, args: &[u8], memory: &mut [u8]) -> Result<HostAction, Trap> {
        // Layout: fd:i32, buf:u32, len:u32, offset:i64, path_ptr:u32, path_len:u32
        let fd = get_u32(args, 0)? as i32;
        let buf = get_u32(args, 4)?;
        let len = get_u32(args, 8)?;
        let offset = get_i64(args, 12)? as u64;
        let pp = get_u32(args, 20)?;
        let pl = get_u32(args, 24)?;
        let path = String::from_utf8_lossy(&read_mem(memory, pp, pl)?).to_string();

        if fd != 0 {
            let req = self.alloc_req();
            let f = Frame::new(
                effect::FS_READ,
                req,
                abi::payload_fs_read(&path, offset, len),
            );
            self.record_effect(&f);
            let reply = if self.cfg.replay {
                self.take_replay_reply(req)?
            } else {
                self.fs_read_reply(&path, offset, len, req)
            };
            return self.finish_io(
                &reply,
                ResumeAction::ReadInto { dst: buf, max: len },
                memory,
            );
        }

        // stdin (fd 0)
        if self.cfg.replay {
            let req = self.alloc_req();
            let f = Frame::new(effect::STREAM_IN, req, abi::payload_stream_in(0, len));
            self.record_effect(&f);
            let reply = self.take_replay_reply(req)?;
            return self.finish_io(
                &reply,
                ResumeAction::ReadInto { dst: buf, max: len },
                memory,
            );
        }

        if self.stdin_eof || !self.stdin.is_empty() {
            let req = self.alloc_req();
            let f = Frame::new(effect::STREAM_IN, req, abi::payload_stream_in(0, len));
            self.record_effect(&f);
            let take = (self.stdin.len() as u32).min(len) as usize;
            let bytes: Vec<u8> = self.stdin.drain(..take).collect();
            let reply = Self::reply_ok(req, bytes.clone());
            self.record_input(&reply);
            let v = self.apply_reply(
                &reply,
                &ResumeAction::ReadInto { dst: buf, max: len },
                memory,
            )?;
            Ok(HostAction::Return(vec![Val::I32(v)]))
        } else {
            // Block: emit the effect and suspend.
            let req = self.alloc_req();
            let f = Frame::new(effect::STREAM_IN, req, abi::payload_stream_in(0, len));
            self.record_effect(&f);
            self.pending = Some(PendingSys {
                req_id: req,
                action: ResumeAction::ReadInto { dst: buf, max: len },
                wake_ms: 0,
            });
            Ok(HostAction::Suspend)
        }
    }

    fn sys_truncate(&mut self, args: &[u8], memory: &mut [u8]) -> Result<HostAction, Trap> {
        let pp = get_u32(args, 0)?;
        let pl = get_u32(args, 4)?;
        let size = get_i64(args, 8)? as u64;
        let path = String::from_utf8_lossy(&read_mem(memory, pp, pl)?).to_string();
        let req = self.alloc_req();
        let f = Frame::new(
            effect::FS_TRUNCATE,
            req,
            abi::payload_fs_truncate(&path, size),
        );
        self.record_effect(&f);
        let reply = if self.cfg.replay {
            self.take_replay_reply(req)?
        } else {
            match self.policy.truncate(&path, size) {
                Ok(()) => Self::reply_ok(req, Vec::new()),
                Err(code) => Self::reply_err(req, code),
            }
        };
        self.finish_io(&reply, ResumeAction::ReturnValue, memory)
    }

    fn sys_fs_stat(&mut self, args: &[u8], memory: &mut [u8]) -> Result<HostAction, Trap> {
        let pp = get_u32(args, 0)?;
        let pl = get_u32(args, 4)?;
        let out = get_u32(args, 8)?;
        let path = String::from_utf8_lossy(&read_mem(memory, pp, pl)?).to_string();
        let req = self.alloc_req();
        let f = Frame::new(effect::FS_STAT, req, abi::payload_fs_stat(&path));
        self.record_effect(&f);
        let reply = if self.cfg.replay {
            self.take_replay_reply(req)?
        } else {
            self.fs_stat_reply(&path, req)
        };
        self.finish_io(&reply, ResumeAction::StatOut { out }, memory)
    }

    fn sys_tty_size(&mut self, args: &[u8], memory: &mut [u8]) -> Result<HostAction, Trap> {
        let cols_ptr = get_u32(args, 0)?;
        let rows_ptr = get_u32(args, 4)?;
        let req = self.alloc_req();
        let f = Frame::new(effect::TTY_SIZE, req, Vec::new());
        self.record_effect(&f);
        let reply = if self.cfg.replay {
            self.take_replay_reply(req)?
        } else {
            Self::reply_ok(
                req,
                abi::payload_tty_size_reply(self.cfg.tty_cols, self.cfg.tty_rows),
            )
        };
        self.finish_io(&reply, ResumeAction::TtyOut { cols_ptr, rows_ptr }, memory)
    }

    pub fn take_replay_reply(&mut self, req_id: u64) -> Result<Frame, Trap> {
        let f = self
            .replay_inputs
            .pop_front()
            .ok_or_else(|| Trap::new(format!("replay exhausted before reply for req {req_id}")))?;
        if f.req_id != req_id {
            return Err(Trap::new(format!(
                "replay reply mismatch: expected req {req_id}, trace has {}",
                f.req_id
            )));
        }
        Ok(f)
    }

    /// Apply an immediate reply, record it in the trace (live mode) and
    /// return the import result.
    fn finish_io(
        &mut self,
        reply: &Frame,
        action: ResumeAction,
        memory: &mut [u8],
    ) -> Result<HostAction, Trap> {
        if !self.cfg.replay {
            self.record_input(reply);
        }
        let v = self.apply_reply(reply, &action, memory)?;
        Ok(HostAction::Return(vec![Val::I32(v)]))
    }

    /// Apply a reply frame to memory per `action`; returns the import value.
    pub fn apply_reply(
        &mut self,
        reply: &Frame,
        action: &ResumeAction,
        memory: &mut [u8],
    ) -> Result<i32, Trap> {
        if reply.kind == input::IO_ERR {
            let code = abi::parse_io_err(&reply.payload)
                .map(|(c, _)| c)
                .unwrap_or(io_err::IO);
            return Ok(-io_err_to_errno(code));
        }
        if reply.kind != input::IO_OK {
            return Err(Trap::new(format!(
                "unexpected reply frame kind {} (expected IO_OK/IO_ERR)",
                reply.kind
            )));
        }
        let p = &reply.payload;
        match action {
            ResumeAction::ReturnValue => Ok(0),
            ResumeAction::ReadInto { dst, max } => {
                let n = p.len().min(*max as usize);
                write_mem(memory, *dst as usize, &p[..n])?;
                Ok(n as i32)
            }
            ResumeAction::WriteCount => {
                if p.len() < 4 {
                    return Err(Trap::new("FS_WRITE reply shorter than 4 bytes"));
                }
                Ok(i32::from_le_bytes([p[0], p[1], p[2], p[3]]))
            }
            ResumeAction::StatOut { out } => {
                let (size, kind) = abi::parse_fs_stat_reply(p)
                    .map_err(|e| Trap::new(format!("bad stat reply: {e}")))?;
                let mut b = Vec::with_capacity(12);
                b.extend_from_slice(&(size as i64).to_le_bytes());
                b.extend_from_slice(&(kind as i32).to_le_bytes());
                write_mem(memory, *out as usize, &b)?;
                Ok(0)
            }
            ResumeAction::TtyOut { cols_ptr, rows_ptr } => {
                let (cols, rows) = abi::parse_tty_size_reply(p)
                    .map_err(|e| Trap::new(format!("bad tty reply: {e}")))?;
                write_mem(memory, *cols_ptr as usize, &cols.to_le_bytes())?;
                write_mem(memory, *rows_ptr as usize, &rows.to_le_bytes())?;
                Ok(0)
            }
            ResumeAction::GfxSize { w_ptr, h_ptr } => {
                let (w, h) = abi::gfx::parse_gfx_size_reply(p)
                    .map_err(|e| Trap::new(format!("bad gfx size reply: {e}")))?;
                write_mem(memory, *w_ptr as usize, &w.to_le_bytes())?;
                write_mem(memory, *h_ptr as usize, &h.to_le_bytes())?;
                Ok(0)
            }
            ResumeAction::Sleep => Ok(0),
        }
    }
}

impl Host for HostState {
    fn call(
        &mut self,
        module: &str,
        name: &str,
        args: &[Val],
        memory: &mut [u8],
    ) -> Result<HostAction, Trap> {
        if module == "sc" && name == "sys" {
            if args.len() != 3 {
                return Err(Trap::new(format!(
                    "sc.sys expects 3 args, got {}",
                    args.len()
                )));
            }
            let kind = args[0]
                .as_i32()
                .ok_or_else(|| Trap::new("sc.sys kind not i32"))?;
            let ptr = args[1]
                .as_i32()
                .ok_or_else(|| Trap::new("sc.sys ptr not i32"))? as u32;
            let len = args[2]
                .as_i32()
                .ok_or_else(|| Trap::new("sc.sys len not i32"))? as u32;
            return self.handle_sys(kind, ptr, len, memory);
        }
        // Unknown import: readable trap (the module is at fault).
        Err(Trap::new(format!(
            "unresolved import {}.{} (only sc.sys is provided)",
            module, name
        )))
    }
}

// ---- little-endian memory helpers ------------------------------------------

pub fn read_mem(memory: &[u8], ptr: u32, len: u32) -> Result<Vec<u8>, Trap> {
    let start = ptr as usize;
    let end = start
        .checked_add(len as usize)
        .ok_or_else(|| Trap::new("memory range overflow"))?;
    if end > memory.len() {
        return Err(Trap::new(format!(
            "guest memory OOB read: [{}, {}), memory {} bytes",
            start,
            end,
            memory.len()
        )));
    }
    Ok(memory[start..end].to_vec())
}

pub fn write_mem(memory: &mut [u8], ptr: usize, data: &[u8]) -> Result<(), Trap> {
    let end = ptr
        .checked_add(data.len())
        .ok_or_else(|| Trap::new("memory range overflow"))?;
    if end > memory.len() {
        return Err(Trap::new(format!(
            "guest memory OOB write: [{}, {}), memory {} bytes",
            ptr,
            end,
            memory.len()
        )));
    }
    memory[ptr..end].copy_from_slice(data);
    Ok(())
}

fn get_u32(args: &[u8], off: usize) -> Result<u32, Trap> {
    let b = args
        .get(off..off + 4)
        .ok_or_else(|| Trap::new(format!("syscall args too short (need {} bytes)", off + 4)))?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn get_i64(args: &[u8], off: usize) -> Result<i64, Trap> {
    let b = args
        .get(off..off + 8)
        .ok_or_else(|| Trap::new(format!("syscall args too short (need {} bytes)", off + 8)))?;
    Ok(i64::from_le_bytes([
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_reply_io_err_maps_errno() {
        let pol = Policy::new(std::env::temp_dir(), vec![".".into()]);
        let mut h = HostState::new(pol, HostConfig::default());
        let mut mem = vec![0u8; 16];
        let r = HostState::reply_err(1, io_err::NOT_FOUND);
        let v = h
            .apply_reply(&r, &ResumeAction::ReadInto { dst: 0, max: 4 }, &mut mem)
            .unwrap();
        assert_eq!(v, -errno::ENOENT);

        let r = HostState::reply_ok(1, b"abc".to_vec());
        let v = h
            .apply_reply(&r, &ResumeAction::ReadInto { dst: 2, max: 2 }, &mut mem)
            .unwrap();
        assert_eq!(v, 2);
        assert_eq!(&mem[2..4], b"ab");
    }
}
