//! Graphics sink abstraction for the gfx2d profile (docs/ABI.md §10).
//!
//! The runtime never renders by itself: it validates gfx effects and hands
//! them to a `GfxSink`. The headless host attaches a `stepcore-gfx` software
//! renderer; the desktop window host attaches a renderer that presents to a
//! window; replay attaches nothing (or a renderer to reproduce snapshots).

use stepcore_abi::gfx::GfxCmd;

pub trait GfxSink {
    /// Create or replace a texture (RGBA8, validated by the caller: handle != 0,
    /// 1..=1024 dims, rgba.len() == w*h*4).
    fn create_texture(&mut self, handle: u32, w: u16, h: u16, rgba: &[u8]) -> Result<(), String>;

    fn destroy_texture(&mut self, handle: u32);

    /// Execute one validated frame command list. Returns Ok(true) if the frame
    /// was presented (GFX_PRESENT executed).
    fn draw_frame(&mut self, cmds: &[GfxCmd], now_ms: u64) -> Result<bool, String>;

    /// Execute one validated `EFF_GFX_FRAME` payload straight from the wire
    /// bytes. The default decodes a `Vec<GfxCmd>`; sinks backed by the
    /// software renderer override it to stream commands without allocating.
    /// Returns Ok(true) if the frame was presented.
    fn draw_packet(&mut self, payload: &[u8], now_ms: u64) -> Result<bool, String> {
        let cmds = stepcore_abi::gfx::decode_gfx_frame(payload).map_err(|e| e.to_string())?;
        self.draw_frame(&cmds, now_ms)
    }

    /// Viewport size in pixels (answered to EFF_GFX_SIZE).
    fn size(&self) -> (u32, u32);
}
