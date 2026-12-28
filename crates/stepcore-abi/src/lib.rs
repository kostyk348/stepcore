//! StepCore ABI 1.0 wire formats (see docs/ABI.md).
//!
//! PUBLIC API IS FROZEN for the MVP: implement the bodies, do not change the
//! signatures or field names below (other crates compile against them).
//! You may add new items (constants, helper methods, tests).

#![forbid(unsafe_code)]

pub mod gfx;

use std::fmt;

pub const ABI_MAJOR: u16 = 1;
pub const ABI_MINOR: u16 = 0;

pub const STEP_IN_CAP: usize = 65536;
pub const STEP_STATE_CAP: usize = 65536;
pub const STEP_EFF_CAP: usize = 1_048_576;
pub const POSIX_ARGS_CAP: usize = 32768;

/// Size of the fixed frame header (`kind`, `flags`, `req_id`, `payload_len`).
pub const FRAME_HEADER_LEN: usize = 16;
/// Size of the `effects_stream` count prefix.
pub const EFFECTS_COUNT_LEN: usize = 4;
/// Size of the `IN_BOOT` payload (`abi_major:u16, abi_minor:u16, profiles:u64,
/// ram_bytes:u64, step_budget_us:u32`).
pub const BOOT_PAYLOAD_LEN: usize = 2 + 2 + 8 + 8 + 4;
/// Size of the `IN_TICK` payload (`dt_ms:u32, now_ms:u64`).
pub const TICK_PAYLOAD_LEN: usize = 12;
/// Size of the `IN_KEY` payload (`code:u32, mods:u32`).
pub const KEY_PAYLOAD_LEN: usize = 8;
/// Size of the `IN_BUDGET_PRESSURE` payload (`level:u8, free_bytes:u64`).
pub const BUDGET_PRESSURE_PAYLOAD_LEN: usize = 9;
/// Size of the `IN_LIFECYCLE` payload (`event:u32`).
pub const LIFECYCLE_PAYLOAD_LEN: usize = 4;
/// Size of the `EFF_FS_STAT` reply payload (`size:u64, kind:u8`).
pub const FS_STAT_REPLY_PAYLOAD_LEN: usize = 9;
/// Size of the `EFF_CANCEL` payload (`target_req_id:u64`).
pub const CANCEL_PAYLOAD_LEN: usize = 8;
/// Size of the `EFF_EXIT` payload (`code:i32`).
pub const EXIT_PAYLOAD_LEN: usize = 4;
/// Size of the `EFF_STREAM_IN` payload (`fd:u8, max_len:u32`).
pub const STREAM_IN_PAYLOAD_LEN: usize = 5;
/// Size of the `EFF_TTY_SIZE` reply payload (`cols:u16, rows:u16`).
pub const TTY_SIZE_REPLY_PAYLOAD_LEN: usize = 4;
/// Trace file magic (`SCTR`).
pub const TRACE_MAGIC: [u8; 4] = *b"SCTR";
/// Trace file format version.
pub const TRACE_VERSION: u8 = 1;
/// Maximum JSON nesting depth accepted by the strict parser.
pub const JSON_MAX_DEPTH: usize = 64;

/// Input frame kinds (`kind` field of an input_frame).
pub mod input {
    pub const BOOT: u16 = 1;
    pub const TICK: u16 = 2;
    pub const KEY: u16 = 3;
    pub const TEXT: u16 = 4;
    pub const POINTER: u16 = 5;
    pub const GAMEPAD: u16 = 6;
    pub const IO_OK: u16 = 7;
    pub const IO_ERR: u16 = 8;
    pub const NET_EVENT: u16 = 9;
    pub const BUDGET_PRESSURE: u16 = 10;
    pub const LIFECYCLE: u16 = 11;
}

/// Effect kinds (`kind` field of an effect).
pub mod effect {
    pub const LOG: u16 = 1;
    pub const FS_READ: u16 = 2;
    pub const FS_WRITE: u16 = 3;
    pub const FS_STAT: u16 = 4;
    pub const FS_LIST: u16 = 5;
    pub const NET_CONNECT: u16 = 6;
    pub const NET_SEND: u16 = 7;
    pub const NET_RECV: u16 = 8;
    pub const SPAWN: u16 = 9;
    pub const CANCEL: u16 = 10;
    pub const EXIT: u16 = 11;
    pub const STREAM_OUT: u16 = 12;
    pub const STREAM_IN: u16 = 13;
    pub const TTY_SIZE: u16 = 14;
    pub const GFX_FRAME: u16 = 15;
    pub const AUDIO_WRITE: u16 = 16;
    /// Set file length to `size` (fopen "w" truncation, ABI 1.0 addendum).
    pub const FS_TRUNCATE: u16 = 17;
    /// gfx2d: create/replace a texture (async, ABI §10).
    pub const GFX_CREATE_TEXTURE: u16 = 18;
    /// gfx2d: destroy a texture (sync).
    pub const GFX_DESTROY_TEXTURE: u16 = 19;
    /// gfx2d: ask for the viewport size (async, reply w:u32,h:u32).
    pub const GFX_SIZE: u16 = 20;
}

/// Error codes carried in `IN_IO_ERR` payloads.
pub mod io_err {
    pub const TIMEOUT: u32 = 1;
    pub const CANCELLED: u32 = 2;
    pub const DENIED: u32 = 3;
    pub const NOT_FOUND: u32 = 4;
    pub const IO: u32 = 5;
    pub const UNSUPPORTED: u32 = 6;
    pub const BACKPRESSURE: u32 = 7;
}

/// Profile bits for `IN_BOOT.profiles`.
pub mod profile {
    pub const CORE: u64 = 1 << 0;
    pub const GFX2D: u64 = 1 << 1;
    pub const GFX3D: u64 = 1 << 2;
    pub const AUDIO: u64 = 1 << 3;
    pub const NET: u64 = 1 << 4;
    pub const PLATFORM: u64 = 1 << 5;
    pub const LEGACY_THIN: u64 = 1 << 6;
    pub const MODERN_HOST: u64 = 1 << 7;
}

/// Special key codes for `IN_KEY.code` (printable keys use the Unicode codepoint).
pub mod key {
    pub const ESC: u32 = 0x11_0000;
    pub const ENTER: u32 = 0x11_0001;
    pub const BACKSPACE: u32 = 0x11_0002;
    pub const TAB: u32 = 0x11_0003;
    pub const UP: u32 = 0x11_0004;
    pub const DOWN: u32 = 0x11_0005;
    pub const LEFT: u32 = 0x11_0006;
    pub const RIGHT: u32 = 0x11_0007;
    pub const DEL: u32 = 0x11_0008;
    pub const HOME: u32 = 0x11_0009;
    pub const END: u32 = 0x11_000A;
    pub const PGUP: u32 = 0x11_000B;
    pub const PGDN: u32 = 0x11_000C;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AbiError {
    pub message: String,
}

impl AbiError {
    pub fn new(message: impl Into<String>) -> AbiError {
        AbiError {
            message: message.into(),
        }
    }
}

impl fmt::Display for AbiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for AbiError {}

// ---- low-level little-endian read helpers ----------------------------------

fn read_u16(buf: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([buf[off], buf[off + 1]])
}

fn read_u32(buf: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

fn read_u64(buf: &[u8], off: usize) -> u64 {
    let mut b = [0u8; 8];
    b.copy_from_slice(&buf[off..off + 8]);
    u64::from_le_bytes(b)
}

fn exact_len(name: &str, payload: &[u8], expected: usize) -> Result<(), AbiError> {
    if payload.len() != expected {
        return Err(AbiError::new(format!(
            "{}: expected {} bytes, got {}",
            name,
            expected,
            payload.len()
        )));
    }
    Ok(())
}

fn at_least(name: &str, payload: &[u8], minimum: usize) -> Result<(), AbiError> {
    if payload.len() < minimum {
        return Err(AbiError::new(format!(
            "{}: truncated: expected at least {} bytes, got {}",
            name,
            minimum,
            payload.len()
        )));
    }
    Ok(())
}

fn utf8_str<'a>(name: &str, bytes: &'a [u8]) -> Result<&'a str, AbiError> {
    std::str::from_utf8(bytes).map_err(|e| AbiError::new(format!("{}: invalid UTF-8: {}", name, e)))
}

fn path_len_u16(name: &str, len: usize) -> u16 {
    match u16::try_from(len) {
        Ok(v) => v,
        Err(_) => panic!(
            "{}: path length {} does not fit the u16 length prefix",
            name, len
        ),
    }
}

fn check_path_header<'a>(
    name: &'a str,
    payload: &'a [u8],
    trailing_fixed: usize,
) -> Result<(&'a str, &'a [u8]), AbiError> {
    at_least(name, payload, 2)?;
    let plen = read_u16(payload, 0) as usize;
    let head = match 2usize.checked_add(plen) {
        Some(v) => v,
        None => return Err(AbiError::new(format!("{}: path length overflow", name))),
    };
    let total = match head.checked_add(trailing_fixed) {
        Some(v) => v,
        None => return Err(AbiError::new(format!("{}: payload length overflow", name))),
    };
    if payload.len() < total {
        return Err(AbiError::new(format!(
            "{}: truncated: path_len {} needs {} bytes total, got {}",
            name,
            plen,
            total,
            payload.len()
        )));
    }
    let path = utf8_str(name, &payload[2..head])?;
    Ok((path, &payload[head..]))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub kind: u16,
    pub flags: u16,
    pub req_id: u64,
    pub payload: Vec<u8>,
}

impl Frame {
    pub fn new(kind: u16, req_id: u64, payload: Vec<u8>) -> Frame {
        Frame {
            kind,
            flags: 0,
            req_id,
            payload,
        }
    }
    pub fn encode(&self) -> Vec<u8> {
        let len = match u32::try_from(self.payload.len()) {
            Ok(v) => v,
            Err(_) => panic!("frame payload length {} exceeds u32", self.payload.len()),
        };
        let mut out = Vec::with_capacity(FRAME_HEADER_LEN + self.payload.len());
        out.extend_from_slice(&self.kind.to_le_bytes());
        out.extend_from_slice(&self.flags.to_le_bytes());
        out.extend_from_slice(&self.req_id.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&self.payload);
        out
    }
    /// Decode one frame from the head of `buf`; returns the frame and bytes consumed.
    pub fn decode(buf: &[u8]) -> Result<(Frame, usize), AbiError> {
        if buf.len() < FRAME_HEADER_LEN {
            return Err(AbiError::new(format!(
                "frame: truncated header: expected {} bytes, got {}",
                FRAME_HEADER_LEN,
                buf.len()
            )));
        }
        let kind = read_u16(buf, 0);
        let flags = read_u16(buf, 2);
        let req_id = read_u64(buf, 4);
        let payload_len = read_u32(buf, 12) as usize;
        let end = match FRAME_HEADER_LEN.checked_add(payload_len) {
            Some(v) => v,
            None => return Err(AbiError::new("frame: payload_len overflow")),
        };
        if end > buf.len() {
            return Err(AbiError::new(format!(
                "frame: payload_len {} exceeds remaining {} bytes",
                payload_len,
                buf.len() - FRAME_HEADER_LEN
            )));
        }
        let frame = Frame {
            kind,
            flags,
            req_id,
            payload: buf[FRAME_HEADER_LEN..end].to_vec(),
        };
        Ok((frame, end))
    }
}

/// Serialize one frame (same as `Frame::encode`).
pub fn encode_frame(frame: &Frame) -> Vec<u8> {
    frame.encode()
}

/// Decode exactly one frame; trailing bytes are an error.
pub fn decode_frame(buf: &[u8]) -> Result<Frame, AbiError> {
    let (f, used) = Frame::decode(buf)?;
    if used != buf.len() {
        return Err(AbiError::new(format!(
            "trailing bytes after frame: used {} of {}",
            used,
            buf.len()
        )));
    }
    Ok(f)
}

/// Encode an effects_stream: `count:u32` followed by frames.
pub fn encode_effects(frames: &[Frame]) -> Vec<u8> {
    let count = match u32::try_from(frames.len()) {
        Ok(v) => v,
        Err(_) => panic!("effects_stream frame count {} exceeds u32", frames.len()),
    };
    let mut total = EFFECTS_COUNT_LEN;
    for f in frames {
        total += FRAME_HEADER_LEN + f.payload.len();
    }
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&count.to_le_bytes());
    for f in frames {
        out.extend_from_slice(&f.encode());
    }
    out
}

/// Decode an effects_stream; rejects count mismatch and trailing bytes.
pub fn decode_effects(buf: &[u8]) -> Result<Vec<Frame>, AbiError> {
    if buf.len() < EFFECTS_COUNT_LEN {
        return Err(AbiError::new(format!(
            "effects_stream: truncated count: expected {} bytes, got {}",
            EFFECTS_COUNT_LEN,
            buf.len()
        )));
    }
    let count = read_u32(buf, 0);
    let mut frames: Vec<Frame> = Vec::new();
    let mut pos = EFFECTS_COUNT_LEN;
    for i in 0..count {
        if pos >= buf.len() {
            return Err(AbiError::new(format!(
                "effects_stream: count mismatch: declared {} effects, found {}",
                count, i
            )));
        }
        let (frame, used) = Frame::decode(&buf[pos..])
            .map_err(|e| AbiError::new(format!("effects_stream: effect {}: {}", i, e.message)))?;
        pos += used;
        frames.push(frame);
    }
    if pos != buf.len() {
        return Err(AbiError::new(format!(
            "effects_stream: trailing bytes: {} unused bytes after {} effects",
            buf.len() - pos,
            count
        )));
    }
    Ok(frames)
}

// ---- typed payload helpers -------------------------------------------------

pub fn payload_boot(
    abi_major: u16,
    abi_minor: u16,
    profiles: u64,
    ram_bytes: u64,
    step_budget_us: u32,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(BOOT_PAYLOAD_LEN);
    out.extend_from_slice(&abi_major.to_le_bytes());
    out.extend_from_slice(&abi_minor.to_le_bytes());
    out.extend_from_slice(&profiles.to_le_bytes());
    out.extend_from_slice(&ram_bytes.to_le_bytes());
    out.extend_from_slice(&step_budget_us.to_le_bytes());
    out
}

pub fn parse_boot(payload: &[u8]) -> Result<(u16, u16, u64, u64, u32), AbiError> {
    exact_len("boot", payload, BOOT_PAYLOAD_LEN)?;
    Ok((
        read_u16(payload, 0),
        read_u16(payload, 2),
        read_u64(payload, 4),
        read_u64(payload, 12),
        read_u32(payload, 20),
    ))
}

pub fn payload_tick(dt_ms: u32, now_ms: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(TICK_PAYLOAD_LEN);
    out.extend_from_slice(&dt_ms.to_le_bytes());
    out.extend_from_slice(&now_ms.to_le_bytes());
    out
}

pub fn parse_tick(payload: &[u8]) -> Result<(u32, u64), AbiError> {
    exact_len("tick", payload, TICK_PAYLOAD_LEN)?;
    Ok((read_u32(payload, 0), read_u64(payload, 4)))
}

pub fn payload_key(code: u32, mods: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(KEY_PAYLOAD_LEN);
    out.extend_from_slice(&code.to_le_bytes());
    out.extend_from_slice(&mods.to_le_bytes());
    out
}

pub fn parse_key(payload: &[u8]) -> Result<(u32, u32), AbiError> {
    exact_len("key", payload, KEY_PAYLOAD_LEN)?;
    Ok((read_u32(payload, 0), read_u32(payload, 4)))
}

pub fn payload_io_ok(data: &[u8]) -> Vec<u8> {
    data.to_vec()
}

pub fn payload_io_err(code: u32, msg: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + msg.len());
    out.extend_from_slice(&code.to_le_bytes());
    out.extend_from_slice(msg.as_bytes());
    out
}

pub fn parse_io_err(payload: &[u8]) -> Result<(u32, String), AbiError> {
    at_least("io_err", payload, 4)?;
    let code = read_u32(payload, 0);
    if !(io_err::TIMEOUT..=io_err::BACKPRESSURE).contains(&code) {
        return Err(AbiError::new(format!(
            "io_err: unknown error code {}",
            code
        )));
    }
    let msg = utf8_str("io_err", &payload[4..])?.to_string();
    Ok((code, msg))
}

pub fn payload_budget_pressure(level: u8, free_bytes: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(BUDGET_PRESSURE_PAYLOAD_LEN);
    out.push(level);
    out.extend_from_slice(&free_bytes.to_le_bytes());
    out
}

pub fn parse_budget_pressure(payload: &[u8]) -> Result<(u8, u64), AbiError> {
    exact_len("budget_pressure", payload, BUDGET_PRESSURE_PAYLOAD_LEN)?;
    let level = payload[0];
    if !(1..=3).contains(&level) {
        return Err(AbiError::new(format!(
            "budget_pressure: unknown level {}",
            level
        )));
    }
    Ok((level, read_u64(payload, 1)))
}

pub fn payload_lifecycle(event: u32) -> Vec<u8> {
    event.to_le_bytes().to_vec()
}

pub fn parse_lifecycle(payload: &[u8]) -> Result<u32, AbiError> {
    exact_len("lifecycle", payload, LIFECYCLE_PAYLOAD_LEN)?;
    let event = read_u32(payload, 0);
    if !(1..=5).contains(&event) {
        return Err(AbiError::new(format!("lifecycle: unknown event {}", event)));
    }
    Ok(event)
}

pub fn payload_log(level: u8, msg: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(1 + msg.len());
    out.push(level);
    out.extend_from_slice(msg.as_bytes());
    out
}

pub fn parse_log(payload: &[u8]) -> Result<(u8, String), AbiError> {
    at_least("log", payload, 1)?;
    let level = payload[0];
    let msg = utf8_str("log", &payload[1..])?.to_string();
    Ok((level, msg))
}

pub fn payload_fs_read(path: &str, offset: u64, len: u32) -> Vec<u8> {
    let pb = path.as_bytes();
    let plen = path_len_u16("fs_read", pb.len());
    let mut out = Vec::with_capacity(2 + pb.len() + 12);
    out.extend_from_slice(&plen.to_le_bytes());
    out.extend_from_slice(pb);
    out.extend_from_slice(&offset.to_le_bytes());
    out.extend_from_slice(&len.to_le_bytes());
    out
}

pub fn parse_fs_read(payload: &[u8]) -> Result<(String, u64, u32), AbiError> {
    let path_len = {
        at_least("fs_read", payload, 2)?;
        read_u16(payload, 0) as usize
    };
    let expected = 2 + path_len + 12;
    if payload.len() != expected {
        return Err(AbiError::new(format!(
            "fs_read: expected {} bytes (2 + path_len {} + 12), got {}",
            expected,
            path_len,
            payload.len()
        )));
    }
    let path = utf8_str("fs_read", &payload[2..2 + path_len])?.to_string();
    let offset = read_u64(payload, 2 + path_len);
    let len = read_u32(payload, 2 + path_len + 8);
    Ok((path, offset, len))
}

pub fn payload_fs_write(path: &str, offset: u64, data: &[u8]) -> Vec<u8> {
    let pb = path.as_bytes();
    let plen = path_len_u16("fs_write", pb.len());
    let mut out = Vec::with_capacity(2 + pb.len() + 8 + data.len());
    out.extend_from_slice(&plen.to_le_bytes());
    out.extend_from_slice(pb);
    out.extend_from_slice(&offset.to_le_bytes());
    out.extend_from_slice(data);
    out
}

pub fn parse_fs_write(payload: &[u8]) -> Result<(String, u64, Vec<u8>), AbiError> {
    let (path, rest) = check_path_header("fs_write", payload, 8)?;
    let offset = read_u64(rest, 0);
    Ok((path.to_string(), offset, rest[8..].to_vec()))
}

pub fn payload_fs_truncate(path: &str, size: u64) -> Vec<u8> {
    let pb = path.as_bytes();
    let mut out = Vec::with_capacity(2 + pb.len() + 8);
    out.extend_from_slice(&(pb.len() as u16).to_le_bytes());
    out.extend_from_slice(pb);
    out.extend_from_slice(&size.to_le_bytes());
    out
}

pub fn parse_fs_truncate(payload: &[u8]) -> Result<(String, u64), AbiError> {
    if payload.len() < 2 {
        return Err(AbiError::new("FS_TRUNCATE payload shorter than path_len"));
    }
    let plen = u16::from_le_bytes([payload[0], payload[1]]) as usize;
    if payload.len() != 2 + plen + 8 {
        return Err(AbiError::new(format!(
            "FS_TRUNCATE payload length {} != 2+{}+8",
            payload.len(),
            plen
        )));
    }
    let path = std::str::from_utf8(&payload[2..2 + plen])
        .map_err(|e| AbiError::new(format!("FS_TRUNCATE path utf8: {e}")))?
        .to_string();
    let mut b = [0u8; 8];
    b.copy_from_slice(&payload[2 + plen..2 + plen + 8]);
    Ok((path, u64::from_le_bytes(b)))
}

pub fn payload_fs_stat(path: &str) -> Vec<u8> {
    let pb = path.as_bytes();
    let plen = path_len_u16("fs_stat", pb.len());
    let mut out = Vec::with_capacity(2 + pb.len());
    out.extend_from_slice(&plen.to_le_bytes());
    out.extend_from_slice(pb);
    out
}

pub fn parse_fs_stat(payload: &[u8]) -> Result<String, AbiError> {
    let (path, rest) = check_path_header("fs_stat", payload, 0)?;
    if !rest.is_empty() {
        return Err(AbiError::new(format!(
            "fs_stat: trailing bytes: {} unused bytes",
            rest.len()
        )));
    }
    Ok(path.to_string())
}

pub fn payload_fs_stat_reply(size: u64, kind: u8) -> Vec<u8> {
    let mut out = Vec::with_capacity(FS_STAT_REPLY_PAYLOAD_LEN);
    out.extend_from_slice(&size.to_le_bytes());
    out.push(kind);
    out
}

pub fn parse_fs_stat_reply(payload: &[u8]) -> Result<(u64, u8), AbiError> {
    exact_len("fs_stat_reply", payload, FS_STAT_REPLY_PAYLOAD_LEN)?;
    let kind = payload[8];
    if kind != 1 && kind != 2 {
        return Err(AbiError::new(format!(
            "fs_stat_reply: unknown file kind {}",
            kind
        )));
    }
    Ok((read_u64(payload, 0), kind))
}

pub fn payload_cancel(target_req_id: u64) -> Vec<u8> {
    target_req_id.to_le_bytes().to_vec()
}

pub fn parse_cancel(payload: &[u8]) -> Result<u64, AbiError> {
    exact_len("cancel", payload, CANCEL_PAYLOAD_LEN)?;
    Ok(read_u64(payload, 0))
}

pub fn payload_exit(code: i32) -> Vec<u8> {
    code.to_le_bytes().to_vec()
}

pub fn parse_exit(payload: &[u8]) -> Result<i32, AbiError> {
    exact_len("exit", payload, EXIT_PAYLOAD_LEN)?;
    Ok(i32::from_le_bytes([
        payload[0], payload[1], payload[2], payload[3],
    ]))
}

pub fn payload_stream_out(fd: u8, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(1 + data.len());
    out.push(fd);
    out.extend_from_slice(data);
    out
}

pub fn parse_stream_out(payload: &[u8]) -> Result<(u8, Vec<u8>), AbiError> {
    at_least("stream_out", payload, 1)?;
    let fd = payload[0];
    if fd != 1 && fd != 2 {
        return Err(AbiError::new(format!("stream_out: invalid fd {}", fd)));
    }
    Ok((fd, payload[1..].to_vec()))
}

pub fn payload_stream_in(fd: u8, max_len: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(STREAM_IN_PAYLOAD_LEN);
    out.push(fd);
    out.extend_from_slice(&max_len.to_le_bytes());
    out
}

pub fn parse_stream_in(payload: &[u8]) -> Result<(u8, u32), AbiError> {
    exact_len("stream_in", payload, STREAM_IN_PAYLOAD_LEN)?;
    Ok((payload[0], read_u32(payload, 1)))
}

pub fn payload_tty_size_reply(cols: u16, rows: u16) -> Vec<u8> {
    let mut out = Vec::with_capacity(TTY_SIZE_REPLY_PAYLOAD_LEN);
    out.extend_from_slice(&cols.to_le_bytes());
    out.extend_from_slice(&rows.to_le_bytes());
    out
}

pub fn parse_tty_size_reply(payload: &[u8]) -> Result<(u16, u16), AbiError> {
    exact_len("tty_size_reply", payload, TTY_SIZE_REPLY_PAYLOAD_LEN)?;
    Ok((read_u16(payload, 0), read_u16(payload, 2)))
}

// ---- manifest --------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Personality {
    Step,
    Posix,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    pub abi_major: u16,
    pub abi_minor: u16,
    pub personality: Personality,
    pub entry: String,
    pub profiles: Vec<String>,
    pub optional_profiles: Vec<String>,
    pub allow_paths: Vec<String>,
    pub allow_net: Vec<String>,
    pub budget_mem_bytes: u64,
    pub budget_step_us: u32,
}

/// Profile names accepted in `profiles` / `optional_profiles` (docs/ABI.md §4).
pub const PROFILE_NAMES: [&str; 8] = [
    "core",
    "gfx2d",
    "gfx3d",
    "audio",
    "net",
    "platform",
    "legacy-thin",
    "modern-host",
];

fn is_known_profile(name: &str) -> bool {
    PROFILE_NAMES.contains(&name)
}

fn validate_manifest_path(field: &str, path: &str) -> Result<(), AbiError> {
    if path.is_empty() {
        return Err(AbiError::new(format!(
            "manifest: {} path must not be empty",
            field
        )));
    }
    if path.chars().any(|c| (c as u32) < 0x20 || c == '\u{7f}') {
        return Err(AbiError::new(format!(
            "manifest: {} path {:?} contains control characters",
            field, path
        )));
    }
    if path.starts_with('/') {
        return Err(AbiError::new(format!(
            "manifest: {} path {:?} must be sandbox-relative, not absolute",
            field, path
        )));
    }
    if path.contains('\\') {
        return Err(AbiError::new(format!(
            "manifest: {} path {:?} must use '/' separators",
            field, path
        )));
    }
    let bytes = path.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(AbiError::new(format!(
            "manifest: {} path {:?} must be sandbox-relative, not absolute",
            field, path
        )));
    }
    for component in path.split('/') {
        if component == ".." {
            return Err(AbiError::new(format!(
                "manifest: {} path {:?} must not contain '..'",
                field, path
            )));
        }
    }
    Ok(())
}

fn validate_net_entry(entry: &str) -> Result<(), AbiError> {
    let (host, port) = match entry.rsplit_once(':') {
        Some(v) => v,
        None => {
            return Err(AbiError::new(format!(
                "manifest: allow_net entry {:?} must be host:port",
                entry
            )))
        }
    };
    if host.is_empty()
        || host
            .chars()
            .any(|c| c.is_whitespace() || c == '/' || (c as u32) < 0x20)
    {
        return Err(AbiError::new(format!(
            "manifest: allow_net entry {:?} has an invalid host",
            entry
        )));
    }
    if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
        return Err(AbiError::new(format!(
            "manifest: allow_net entry {:?} has a non-numeric port",
            entry
        )));
    }
    let port_num: u32 = port.parse().map_err(|_| {
        AbiError::new(format!(
            "manifest: allow_net entry {:?} has an invalid port",
            entry
        ))
    })?;
    if port_num == 0 || port_num > 65535 {
        return Err(AbiError::new(format!(
            "manifest: allow_net entry {:?} port out of range",
            entry
        )));
    }
    Ok(())
}

fn parse_abi_string(s: &str) -> Result<(u16, u16), AbiError> {
    fn parse_part(label: &str, s: &str) -> Result<u16, AbiError> {
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
            return Err(AbiError::new(format!(
                "manifest: abi {} component {:?} is not an unsigned integer",
                label, s
            )));
        }
        if s.len() > 1 && s.starts_with('0') {
            return Err(AbiError::new(format!(
                "manifest: abi {} component {:?} has a leading zero",
                label, s
            )));
        }
        s.parse::<u16>().map_err(|_| {
            AbiError::new(format!(
                "manifest: abi {} component {:?} out of range",
                label, s
            ))
        })
    }
    let (major, minor) = match s.split_once('.') {
        Some(v) => v,
        None => {
            return Err(AbiError::new(format!(
                "manifest: abi must look like \"major.minor\", got {:?}",
                s
            )))
        }
    };
    if minor.contains('.') {
        return Err(AbiError::new(format!(
            "manifest: abi must look like \"major.minor\", got {:?}",
            s
        )));
    }
    Ok((parse_part("major", major)?, parse_part("minor", minor)?))
}

impl Manifest {
    /// Parse and validate `manifest.json` (strict JSON subset, unknown fields rejected).
    pub fn parse_json(text: &str) -> Result<Manifest, AbiError> {
        let value = json_parse(text)?;
        let items = match &value {
            Json::Obj(items) => items,
            _ => {
                return Err(AbiError::new(
                    "manifest: top-level JSON value must be an object",
                ))
            }
        };
        let mut name: Option<String> = None;
        let mut version: Option<String> = None;
        let mut abi: Option<(u16, u16)> = None;
        let mut personality: Option<Personality> = None;
        let mut entry: Option<String> = None;
        let mut profiles: Option<Vec<String>> = None;
        let mut optional_profiles: Vec<String> = Vec::new();
        let mut allow_paths: Vec<String> = Vec::new();
        let mut allow_net: Vec<String> = Vec::new();
        let mut budget: Option<(u64, u32)> = None;

        for (key, value) in items {
            match key.as_str() {
                "name" => name = Some(expect_str("manifest.name", value)?.to_string()),
                "version" => version = Some(expect_str("manifest.version", value)?.to_string()),
                "abi" => abi = Some(parse_abi_string(expect_str("manifest.abi", value)?)?),
                "personality" => {
                    let s = expect_str("manifest.personality", value)?;
                    personality = Some(match s {
                        "step" => Personality::Step,
                        "posix" => Personality::Posix,
                        other => {
                            return Err(AbiError::new(format!(
                            "manifest: unknown personality {:?} (expected \"step\" or \"posix\")",
                            other
                        )))
                        }
                    });
                }
                "entry" => entry = Some(expect_str("manifest.entry", value)?.to_string()),
                "profiles" => profiles = Some(expect_str_array("manifest.profiles", value)?),
                "optional_profiles" => {
                    optional_profiles = expect_str_array("manifest.optional_profiles", value)?
                }
                "allow_paths" => allow_paths = expect_str_array("manifest.allow_paths", value)?,
                "allow_net" => allow_net = expect_str_array("manifest.allow_net", value)?,
                "budget" => budget = Some(parse_budget_value(value)?),
                other => {
                    return Err(AbiError::new(format!(
                        "manifest: unknown field {:?}",
                        other
                    )))
                }
            }
        }

        let name =
            name.ok_or_else(|| AbiError::new("manifest: missing required field \"name\""))?;
        let version =
            version.ok_or_else(|| AbiError::new("manifest: missing required field \"version\""))?;
        let (abi_major, abi_minor) =
            abi.ok_or_else(|| AbiError::new("manifest: missing required field \"abi\""))?;
        let personality = personality
            .ok_or_else(|| AbiError::new("manifest: missing required field \"personality\""))?;
        let entry =
            entry.ok_or_else(|| AbiError::new("manifest: missing required field \"entry\""))?;
        let profiles = profiles
            .ok_or_else(|| AbiError::new("manifest: missing required field \"profiles\""))?;
        let (budget_mem_bytes, budget_step_us) =
            budget.ok_or_else(|| AbiError::new("manifest: missing required field \"budget\""))?;

        let manifest = Manifest {
            name,
            version,
            abi_major,
            abi_minor,
            personality,
            entry,
            profiles,
            optional_profiles,
            allow_paths,
            allow_net,
            budget_mem_bytes,
            budget_step_us,
        };
        manifest.validate()?;
        Ok(manifest)
    }
    pub fn validate(&self) -> Result<(), AbiError> {
        if self.name.trim().is_empty() {
            return Err(AbiError::new("manifest: name must not be empty"));
        }
        if self
            .name
            .chars()
            .any(|c| (c as u32) < 0x20 || c == '\u{7f}')
        {
            return Err(AbiError::new("manifest: name contains control characters"));
        }
        if self.version.trim().is_empty() {
            return Err(AbiError::new("manifest: version must not be empty"));
        }
        if self
            .version
            .chars()
            .any(|c| (c as u32) < 0x20 || c == '\u{7f}')
        {
            return Err(AbiError::new(
                "manifest: version contains control characters",
            ));
        }
        if self.abi_major != ABI_MAJOR || self.abi_minor > ABI_MINOR {
            return Err(AbiError::new(format!(
                "manifest: unsupported abi {}.{} (this host implements {}.{})",
                self.abi_major, self.abi_minor, ABI_MAJOR, ABI_MINOR
            )));
        }
        validate_manifest_path("entry", &self.entry)?;
        if self.profiles.is_empty() {
            return Err(AbiError::new("manifest: profiles must not be empty"));
        }
        let mut seen: Vec<&str> = Vec::new();
        for p in &self.profiles {
            if !is_known_profile(p) {
                return Err(AbiError::new(format!("manifest: unknown profile {:?}", p)));
            }
            if seen.contains(&p.as_str()) {
                return Err(AbiError::new(format!(
                    "manifest: duplicate profile {:?}",
                    p
                )));
            }
            seen.push(p.as_str());
        }
        let mut seen_optional: Vec<&str> = Vec::new();
        for p in &self.optional_profiles {
            if !is_known_profile(p) {
                return Err(AbiError::new(format!(
                    "manifest: unknown optional profile {:?}",
                    p
                )));
            }
            if seen.contains(&p.as_str()) || seen_optional.contains(&p.as_str()) {
                return Err(AbiError::new(format!(
                    "manifest: profile {:?} is listed more than once",
                    p
                )));
            }
            seen_optional.push(p.as_str());
        }
        let mut seen_paths: Vec<&str> = Vec::new();
        for p in &self.allow_paths {
            validate_manifest_path("allow_paths", p)?;
            if seen_paths.contains(&p.as_str()) {
                return Err(AbiError::new(format!(
                    "manifest: duplicate allow_paths entry {:?}",
                    p
                )));
            }
            seen_paths.push(p.as_str());
        }
        let mut seen_net: Vec<&str> = Vec::new();
        for n in &self.allow_net {
            validate_net_entry(n)?;
            if seen_net.contains(&n.as_str()) {
                return Err(AbiError::new(format!(
                    "manifest: duplicate allow_net entry {:?}",
                    n
                )));
            }
            seen_net.push(n.as_str());
        }
        if self.budget_mem_bytes == 0 {
            return Err(AbiError::new(
                "manifest: budget.mem_bytes must be greater than 0",
            ));
        }
        if self.budget_step_us == 0 {
            return Err(AbiError::new(
                "manifest: budget.step_us must be greater than 0",
            ));
        }
        Ok(())
    }
    pub fn to_json(&self) -> String {
        let mut s = String::new();
        s.push_str("{\n");
        s.push_str("  \"name\": ");
        s.push_str(&json_string(&self.name));
        s.push_str(",\n  \"version\": ");
        s.push_str(&json_string(&self.version));
        s.push_str(",\n  \"abi\": ");
        s.push_str(&json_string(&self.abi_string()));
        s.push_str(",\n  \"personality\": ");
        s.push_str(&json_string(match self.personality {
            Personality::Step => "step",
            Personality::Posix => "posix",
        }));
        s.push_str(",\n  \"entry\": ");
        s.push_str(&json_string(&self.entry));
        s.push_str(",\n  \"profiles\": ");
        s.push_str(&json_string_array(&self.profiles));
        s.push_str(",\n  \"optional_profiles\": ");
        s.push_str(&json_string_array(&self.optional_profiles));
        s.push_str(",\n  \"allow_paths\": ");
        s.push_str(&json_string_array(&self.allow_paths));
        s.push_str(",\n  \"allow_net\": ");
        s.push_str(&json_string_array(&self.allow_net));
        s.push_str(",\n  \"budget\": { \"mem_bytes\": ");
        s.push_str(&self.budget_mem_bytes.to_string());
        s.push_str(", \"step_us\": ");
        s.push_str(&self.budget_step_us.to_string());
        s.push_str(" }\n}\n");
        s
    }
    pub fn abi_string(&self) -> String {
        format!("{}.{}", self.abi_major, self.abi_minor)
    }
}

fn expect_str<'a>(field: &str, value: &'a Json) -> Result<&'a str, AbiError> {
    match value {
        Json::Str(s) => Ok(s),
        other => Err(AbiError::new(format!(
            "manifest: {} must be a string, got {}",
            field,
            json_kind(other)
        ))),
    }
}

fn expect_str_array(field: &str, value: &Json) -> Result<Vec<String>, AbiError> {
    let items = match value {
        Json::Arr(items) => items,
        other => {
            return Err(AbiError::new(format!(
                "manifest: {} must be an array of strings, got {}",
                field,
                json_kind(other)
            )))
        }
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        match item {
            Json::Str(s) => out.push(s.clone()),
            other => {
                return Err(AbiError::new(format!(
                    "manifest: {} entries must be strings, got {}",
                    field,
                    json_kind(other)
                )))
            }
        }
    }
    Ok(out)
}

fn expect_uint(field: &str, value: &Json, max: u64) -> Result<u64, AbiError> {
    match value {
        Json::Int(n) => {
            if *n < 0 {
                return Err(AbiError::new(format!(
                    "manifest: {} must not be negative (got {})",
                    field, n
                )));
            }
            let v = *n as u64;
            if v > max {
                return Err(AbiError::new(format!(
                    "manifest: {} value {} out of range (max {})",
                    field, n, max
                )));
            }
            Ok(v)
        }
        other => Err(AbiError::new(format!(
            "manifest: {} must be an integer, got {}",
            field,
            json_kind(other)
        ))),
    }
}

fn parse_budget_value(value: &Json) -> Result<(u64, u32), AbiError> {
    let items = match value {
        Json::Obj(items) => items,
        other => {
            return Err(AbiError::new(format!(
                "manifest: budget must be an object, got {}",
                json_kind(other)
            )))
        }
    };
    let mut mem: Option<u64> = None;
    let mut step: Option<u32> = None;
    for (key, value) in items {
        match key.as_str() {
            "mem_bytes" => {
                mem = Some(expect_uint(
                    "manifest.budget.mem_bytes",
                    value,
                    i64::MAX as u64,
                )?)
            }
            "step_us" => {
                step = Some(expect_uint("manifest.budget.step_us", value, u32::MAX as u64)? as u32)
            }
            other => {
                return Err(AbiError::new(format!(
                    "manifest: unknown field in budget: {:?}",
                    other
                )))
            }
        }
    }
    let mem = mem.ok_or_else(|| AbiError::new("manifest: budget.mem_bytes is required"))?;
    let step = step.ok_or_else(|| AbiError::new("manifest: budget.step_us is required"))?;
    Ok((mem, step))
}

fn json_kind(v: &Json) -> &'static str {
    match v {
        Json::Null => "null",
        Json::Bool(_) => "boolean",
        Json::Int(_) => "integer",
        Json::Str(_) => "string",
        Json::Arr(_) => "array",
        Json::Obj(_) => "object",
    }
}

/// Generic JSON value for the strict subset parser (objects keep insertion order).
#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Int(i64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(items) => items.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
}

/// Parse the strict JSON subset described in docs/ABI.md §5.
pub fn json_parse(text: &str) -> Result<Json, AbiError> {
    let mut p = JsonParser {
        text,
        bytes: text.as_bytes(),
        pos: 0,
    };
    p.skip_ws();
    if p.pos >= p.bytes.len() {
        return Err(AbiError::new("json: empty input"));
    }
    let value = p.parse_value(0)?;
    p.skip_ws();
    if p.pos != p.bytes.len() {
        return Err(AbiError::new(format!(
            "json: trailing characters at byte {}",
            p.pos
        )));
    }
    Ok(value)
}

struct JsonParser<'a> {
    text: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn err(&self, msg: impl AsRef<str>) -> AbiError {
        AbiError::new(format!("json at byte {}: {}", self.pos, msg.as_ref()))
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.peek() {
            match b {
                b' ' | b'\t' | b'\n' | b'\r' => self.pos += 1,
                _ => break,
            }
        }
    }

    fn parse_value(&mut self, depth: usize) -> Result<Json, AbiError> {
        self.skip_ws();
        let b = self
            .peek()
            .ok_or_else(|| self.err("unexpected end of input"))?;
        match b {
            b'{' => {
                if depth >= JSON_MAX_DEPTH {
                    return Err(self.err("nesting too deep"));
                }
                self.parse_object(depth + 1)
            }
            b'[' => {
                if depth >= JSON_MAX_DEPTH {
                    return Err(self.err("nesting too deep"));
                }
                self.parse_array(depth + 1)
            }
            b'"' => Ok(Json::Str(self.parse_string()?)),
            b't' => {
                self.expect_literal("true")?;
                Ok(Json::Bool(true))
            }
            b'f' => {
                self.expect_literal("false")?;
                Ok(Json::Bool(false))
            }
            b'n' => {
                self.expect_literal("null")?;
                Ok(Json::Null)
            }
            b'-' | b'0'..=b'9' => Ok(Json::Int(self.parse_int()?)),
            _ => Err(self.err(format!("unexpected character {:?}", b as char))),
        }
    }

    fn parse_object(&mut self, depth: usize) -> Result<Json, AbiError> {
        self.pos += 1; // '{'
        let mut items: Vec<(String, Json)> = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(Json::Obj(items));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(self.err("expected string key in object"));
            }
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(self.err("expected ':' after object key"));
            }
            self.pos += 1;
            let value = self.parse_value(depth)?;
            if items.iter().any(|(k, _)| k == &key) {
                return Err(self.err(format!("duplicate object key {:?}", key)));
            }
            items.push((key, value));
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                    self.skip_ws();
                    if self.peek() == Some(b'}') {
                        return Err(self.err("trailing comma before '}'"));
                    }
                }
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                Some(c) => {
                    return Err(self.err(format!(
                        "expected ',' or '}}' in object, found {:?}",
                        c as char
                    )))
                }
                None => return Err(self.err("unterminated object")),
            }
        }
        Ok(Json::Obj(items))
    }

    fn parse_array(&mut self, depth: usize) -> Result<Json, AbiError> {
        self.pos += 1; // '['
        let mut items: Vec<Json> = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(Json::Arr(items));
        }
        loop {
            let value = self.parse_value(depth)?;
            items.push(value);
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                    self.skip_ws();
                    if self.peek() == Some(b']') {
                        return Err(self.err("trailing comma before ']'"));
                    }
                }
                Some(b']') => {
                    self.pos += 1;
                    break;
                }
                Some(c) => {
                    return Err(self.err(format!(
                        "expected ',' or ']' in array, found {:?}",
                        c as char
                    )))
                }
                None => return Err(self.err("unterminated array")),
            }
        }
        Ok(Json::Arr(items))
    }

    fn parse_string(&mut self) -> Result<String, AbiError> {
        // Caller guarantees the current byte is '"'.
        self.pos += 1;
        let mut out = String::new();
        loop {
            let ch = match self.text[self.pos..].chars().next() {
                Some(c) => c,
                None => return Err(self.err("unterminated string")),
            };
            self.pos += ch.len_utf8();
            match ch {
                '"' => return Ok(out),
                '\\' => {
                    let esc = match self.text[self.pos..].chars().next() {
                        Some(c) => c,
                        None => return Err(self.err("unterminated escape")),
                    };
                    self.pos += esc.len_utf8();
                    match esc {
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        '/' => out.push('/'),
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        'u' => {
                            let hi = self.parse_hex4()?;
                            let scalar: u32 = if (0xD800..=0xDBFF).contains(&hi) {
                                if self.peek() != Some(b'\\')
                                    || self.bytes.get(self.pos + 1) != Some(&b'u')
                                {
                                    return Err(
                                        self.err("high surrogate not followed by \\u escape")
                                    );
                                }
                                self.pos += 2;
                                let lo = self.parse_hex4()?;
                                if !(0xDC00..=0xDFFF).contains(&lo) {
                                    return Err(self.err("invalid low surrogate"));
                                }
                                0x10000 + (((hi - 0xD800) as u32) << 10) + ((lo - 0xDC00) as u32)
                            } else if (0xDC00..=0xDFFF).contains(&hi) {
                                return Err(self.err("unexpected low surrogate"));
                            } else {
                                hi as u32
                            };
                            let c = char::from_u32(scalar)
                                .ok_or_else(|| self.err("invalid unicode scalar value"))?;
                            out.push(c);
                        }
                        other => return Err(self.err(format!("invalid escape \\{}", other))),
                    }
                }
                c if (c as u32) < 0x20 => {
                    return Err(self.err("unescaped control character in string"))
                }
                c => out.push(c),
            }
        }
    }

    fn parse_hex4(&mut self) -> Result<u16, AbiError> {
        if self.pos + 4 > self.bytes.len() {
            return Err(self.err("truncated \\u escape"));
        }
        let mut v: u16 = 0;
        for i in 0..4 {
            let b = self.bytes[self.pos + i];
            let d: u16 = match b {
                b'0'..=b'9' => (b - b'0') as u16,
                b'a'..=b'f' => (b - b'a' + 10) as u16,
                b'A'..=b'F' => (b - b'A' + 10) as u16,
                _ => return Err(self.err("invalid hex digit in \\u escape")),
            };
            v = (v << 4) | d;
        }
        self.pos += 4;
        Ok(v)
    }

    fn parse_int(&mut self) -> Result<i64, AbiError> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        let digits_start = self.pos;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.pos += 1;
        }
        if self.pos == digits_start {
            return Err(self.err("expected digits in number"));
        }
        if self.pos - digits_start > 1 && self.bytes[digits_start] == b'0' {
            return Err(self.err("leading zeros are not allowed in numbers"));
        }
        if let Some(b) = self.peek() {
            match b {
                b'.' => return Err(self.err("floats are not supported by the strict subset")),
                b'e' | b'E' => {
                    return Err(self.err("exponents are not supported by the strict subset"))
                }
                b'+' => return Err(self.err("'+' is not allowed in numbers")),
                _ => {}
            }
        }
        let s = &self.text[start..self.pos];
        s.parse::<i64>()
            .map_err(|_| self.err(format!("integer out of i64 range: {}", s)))
    }

    fn expect_literal(&mut self, lit: &str) -> Result<(), AbiError> {
        if self.text[self.pos..].starts_with(lit) {
            self.pos += lit.len();
            Ok(())
        } else {
            Err(self.err(format!("invalid literal, expected {}", lit)))
        }
    }
}

fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c == '\u{7f}' => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn json_string_array(items: &[String]) -> String {
    let mut out = String::new();
    out.push('[');
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        out.push_str(&json_string(item));
    }
    out.push(']');
    out
}

// ---- trace log -------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TraceRecord {
    /// Encoded input_frame bytes (as delivered to the process).
    Input(Vec<u8>),
    /// Encoded effects_stream bytes (as emitted by the process).
    Effects(Vec<u8>),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TraceLog {
    pub records: Vec<TraceRecord>,
}

impl TraceLog {
    pub fn push_input(&mut self, frame: &Frame) {
        self.records.push(TraceRecord::Input(frame.encode()));
    }
    pub fn push_effects(&mut self, frames: &[Frame]) {
        self.records
            .push(TraceRecord::Effects(encode_effects(frames)));
    }
    pub fn encode(&self) -> Vec<u8> {
        let mut total = 4 + 1;
        for rec in &self.records {
            total += 1 + 4 + trace_record_bytes(rec).len();
        }
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(&TRACE_MAGIC);
        out.push(TRACE_VERSION);
        for rec in &self.records {
            let (tag, bytes) = match rec {
                TraceRecord::Input(b) => (1u8, b),
                TraceRecord::Effects(b) => (2u8, b),
            };
            let len = match u32::try_from(bytes.len()) {
                Ok(v) => v,
                Err(_) => panic!("trace record length {} exceeds u32", bytes.len()),
            };
            out.push(tag);
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(bytes);
        }
        out
    }
    pub fn decode(buf: &[u8]) -> Result<TraceLog, AbiError> {
        if buf.len() < 5 {
            return Err(AbiError::new(format!(
                "trace: truncated header: expected at least 5 bytes, got {}",
                buf.len()
            )));
        }
        if buf[0..4] != TRACE_MAGIC {
            return Err(AbiError::new("trace: bad magic (expected \"SCTR\")"));
        }
        if buf[4] != TRACE_VERSION {
            return Err(AbiError::new(format!(
                "trace: unsupported version {} (expected {})",
                buf[4], TRACE_VERSION
            )));
        }
        let mut records = Vec::new();
        let mut pos = 5;
        while pos < buf.len() {
            if buf.len() - pos < 5 {
                return Err(AbiError::new(format!(
                    "trace: truncated record header at byte {}: {} bytes left",
                    pos,
                    buf.len() - pos
                )));
            }
            let tag = buf[pos];
            let len = read_u32(buf, pos + 1) as usize;
            let start = pos + 5;
            let end = match start.checked_add(len) {
                Some(v) => v,
                None => return Err(AbiError::new("trace: record length overflow")),
            };
            if end > buf.len() {
                return Err(AbiError::new(format!(
                    "trace: truncated record at byte {}: declared {} bytes, {} available",
                    pos,
                    len,
                    buf.len() - start
                )));
            }
            let bytes = buf[start..end].to_vec();
            match tag {
                1 => {
                    decode_frame(&bytes).map_err(|e| {
                        AbiError::new(format!("trace: invalid input frame record: {}", e.message))
                    })?;
                    records.push(TraceRecord::Input(bytes));
                }
                2 => {
                    decode_effects(&bytes).map_err(|e| {
                        AbiError::new(format!("trace: invalid effects record: {}", e.message))
                    })?;
                    records.push(TraceRecord::Effects(bytes));
                }
                other => {
                    return Err(AbiError::new(format!(
                        "trace: unknown record tag {} at byte {}",
                        other, pos
                    )))
                }
            }
            pos = end;
        }
        Ok(TraceLog { records })
    }
    /// Concatenated Effects record bytes' FNV-1a 64 digest.
    pub fn effects_digest(&self) -> u64 {
        let mut h = FNV_OFFSET_BASIS;
        for rec in &self.records {
            if let TraceRecord::Effects(bytes) = rec {
                h = fnv1a64_update(h, bytes);
            }
        }
        h
    }
}

fn trace_record_bytes(rec: &TraceRecord) -> &[u8] {
    match rec {
        TraceRecord::Input(b) | TraceRecord::Effects(b) => b,
    }
}

const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

fn fnv1a64_update(mut h: u64, data: &[u8]) -> u64 {
    for &b in data {
        h ^= b as u64;
        h = h.wrapping_mul(FNV_PRIME);
    }
    h
}

pub fn digest64(data: &[u8]) -> u64 {
    fnv1a64_update(FNV_OFFSET_BASIS, data)
}

pub fn hex64(v: u64) -> String {
    format!("{:016x}", v)
}

#[cfg(test)]
mod tests;
