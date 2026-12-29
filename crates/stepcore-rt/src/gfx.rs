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

    /// Create or replace a texture from 16-bit RGB565 pixels (little-endian,
    /// `px.len() == w*h*2`). The default decodes to RGBA8 and calls
    /// `create_texture`, so sinks that only implement RGBA8 still work; the
    /// SDL 1.2 shim uploads its 16-bpp surface this way with no guest-side
    /// conversion.
    fn create_texture_rgb565(
        &mut self,
        handle: u32,
        w: u16,
        h: u16,
        px: &[u8],
    ) -> Result<(), String> {
        let mut rgba = Vec::with_capacity((w as usize) * (h as usize) * 4);
        for c in px.chunks_exact(2) {
            let v = u16::from_le_bytes([c[0], c[1]]);
            let r5 = ((v >> 11) & 0x1F) as u32;
            let g6 = ((v >> 5) & 0x3F) as u32;
            let b5 = (v & 0x1F) as u32;
            rgba.push(((r5 << 3) | (r5 >> 2)) as u8);
            rgba.push(((g6 << 2) | (g6 >> 4)) as u8);
            rgba.push(((b5 << 3) | (b5 >> 2)) as u8);
            rgba.push(0xFF);
        }
        self.create_texture(handle, w, h, &rgba)
    }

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
