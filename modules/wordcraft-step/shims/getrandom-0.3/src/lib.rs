//! Deterministic stand-in for `getrandom` 0.3.4.
//!
//! Why: `craft-offcrypto` (encrypted .docx) and `zip` request getrandom's
//! `wasm_js` feature, which on wasm32 compiles wasm-bindgen glue and leaves JS
//! imports (`__wbindgen_describe`, `__wbindgen_throw`) in the module. A
//! StepCore module has no JS host: it must import nothing. This shim emits a
//! fixed-seed splitmix64 stream instead — deterministic, which is what replay
//! wants anyway. It is never on the document render path; only code that
//! *writes* an encrypted zip/docx would consume it.

use core::fmt;
use core::sync::atomic::{AtomicU64, Ordering};

static CTR: AtomicU64 = AtomicU64::new(0x0BAD_5EED_1234_5678);

fn next_u64() -> u64 {
    let c = CTR.fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed).wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = c;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Error(pub(crate) u16);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "deterministic getrandom shim (no OS entropy)")
    }
}

impl std::error::Error for Error {}

pub fn fill(dest: &mut [u8]) -> Result<(), Error> {
    for chunk in dest.chunks_mut(8) {
        let v = next_u64().to_le_bytes();
        chunk.copy_from_slice(&v[..chunk.len()]);
    }
    Ok(())
}

pub fn getrandom(dest: &mut [u8]) -> Result<(), Error> {
    fill(dest)
}

pub fn u32() -> Result<u32, Error> {
    Ok(next_u64() as u32)
}

pub fn u64() -> Result<u64, Error> {
    Ok(next_u64())
}
