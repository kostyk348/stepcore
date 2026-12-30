//! StepCore gfx2d software renderer (docs/ABI.md §10).
//!
//! Integer-only, deterministic 2D renderer: framebuffer RGBA8, filled rects,
//! textured sprites (nearest sampling, optional tint), 8x16 bitmap text, and a
//! zero-dependency PNG snapshot writer/reader (stored-deflate PNGs).
//!
//! PUBLIC API IS FROZEN for the 0.2.0 slice: implement the bodies, do not
//! change the signatures or field names (stepcore-rt and stepcore-cli compile
//! against them). You may add items and private modules.
//!
//! The built-in font asset is `assets/font.bin`: 95 glyphs (ASCII 32..=126),
//! 16 bytes per glyph, 8 pixels per row, bit 7 = leftmost pixel.

mod png;

use std::collections::BTreeMap;

use stepcore_abi::gfx::{
    parse_clear, parse_mesh, parse_rect, parse_sprite, parse_text_ref, FrameView, GfxCmd,
    FLAG_TINT, MESH_FLAG_PREMUL, OP_CLEAR, OP_MESH, OP_PRESENT, OP_RECT, OP_SPRITE, OP_TEXT,
};

mod mesh;

/// Pixels per font cell horizontally / vertically.
pub const FONT_W: u32 = 8;
pub const FONT_H: u32 = 16;
/// Raw bitmap of the built-in font (95 glyphs x 16 rows).
pub const FONT_DATA: &[u8] = include_bytes!("../assets/font.bin");

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Framebuffer {
    pub width: u32,
    pub height: u32,
    /// RGBA8, row-major, len = width * height * 4.
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameOutcome {
    /// At least one `GFX_PRESENT` was executed in this frame.
    pub presented: bool,
}

pub(crate) struct Texture {
    pub(crate) w: u32,
    pub(crate) h: u32,
    pub(crate) rgba: Vec<u8>,
}

pub struct Renderer {
    fb: Framebuffer,
    textures: BTreeMap<u32, Texture>,
    /// Presented snapshot, kept as a reusable buffer (no per-present clone).
    last_presented: Framebuffer,
    has_presented: bool,
    frames_presented: u64,
}

fn framebuffer_len(width: u32, height: u32) -> usize {
    (width as u64)
        .saturating_mul(height as u64)
        .saturating_mul(4)
        .min(usize::MAX as u64) as usize
}

/// Source-over blend of one pixel onto the framebuffer. Out-of-bounds is a
/// no-op. The framebuffer is treated as opaque: after any blending its alpha
/// byte is 255 (a fully transparent source leaves the destination untouched).
fn blend_px(fb: &mut Framebuffer, x: i64, y: i64, src: [u8; 4]) {
    if x < 0 || y < 0 || x >= fb.width as i64 || y >= fb.height as i64 {
        return;
    }
    let sa = src[3] as u32;
    if sa == 0 {
        return;
    }
    let idx = ((y as usize) * (fb.width as usize) + (x as usize)) * 4;
    if sa == 255 {
        fb.rgba[idx] = src[0];
        fb.rgba[idx + 1] = src[1];
        fb.rgba[idx + 2] = src[2];
        fb.rgba[idx + 3] = 255;
        return;
    }
    for c in 0..3 {
        let s = src[c] as u32;
        let d = fb.rgba[idx + c] as u32;
        fb.rgba[idx + c] = ((s * sa + d * (255 - sa) + 127) / 255) as u8;
    }
    fb.rgba[idx + 3] = 255;
}

/// Blend a pixel given its flat index into the RGBA buffer.
fn blend_idx(rgba: &mut [u8], idx: usize, src: [u8; 4]) {
    let sa = src[3] as u32;
    if sa == 0 {
        return;
    }
    if sa == 255 {
        rgba[idx] = src[0];
        rgba[idx + 1] = src[1];
        rgba[idx + 2] = src[2];
        rgba[idx + 3] = 255;
        return;
    }
    for c in 0..3 {
        let s = src[c] as u32;
        let d = rgba[idx + c] as u32;
        rgba[idx + c] = ((s * sa + d * (255 - sa) + 127) / 255) as u8;
    }
    rgba[idx + 3] = 255;
}

fn fill_rect(fb: &mut Framebuffer, x: i64, y: i64, w: i64, h: i64, src: [u8; 4]) {
    if w <= 0 || h <= 0 {
        return;
    }
    let x0 = x.max(0);
    let y0 = y.max(0);
    let x1 = x.saturating_add(w).min(fb.width as i64);
    let y1 = y.saturating_add(h).min(fb.height as i64);
    for py in y0..y1 {
        for px in x0..x1 {
            blend_px(fb, px, py, src);
        }
    }
}

fn color_bytes(color: u32) -> [u8; 4] {
    color.to_le_bytes()
}

impl Renderer {
    pub fn new(width: u32, height: u32) -> Renderer {
        let len = framebuffer_len(width, height);
        Renderer {
            fb: Framebuffer {
                width,
                height,
                rgba: vec![0u8; len],
            },
            textures: BTreeMap::new(),
            last_presented: Framebuffer {
                width,
                height,
                rgba: vec![0u8; len],
            },
            has_presented: false,
            frames_presented: 0,
        }
    }

    pub fn width(&self) -> u32 {
        self.fb.width
    }

    pub fn height(&self) -> u32 {
        self.fb.height
    }

    /// Current back buffer.
    pub fn framebuffer(&self) -> &Framebuffer {
        &self.fb
    }

    /// Copy of the framebuffer as of the last `GFX_PRESENT` (None before any present).
    pub fn last_presented(&self) -> Option<&Framebuffer> {
        if self.has_presented {
            Some(&self.last_presented)
        } else {
            None
        }
    }

    pub fn frames_presented(&self) -> u64 {
        self.frames_presented
    }

    /// Create or replace a texture (RGBA8, w*h*4 == rgba.len(), w,h in 1..=1024, handle != 0).
    /// On invalid arguments returns Err and leaves existing textures unchanged.
    /// Replacing an existing handle with the same dimensions reuses its pixel
    /// buffer, so periodic texture updates (mandel recompute, tile animation)
    /// do not allocate per upload.
    pub fn create_texture(
        &mut self,
        handle: u32,
        w: u16,
        h: u16,
        rgba: &[u8],
    ) -> Result<(), String> {
        if handle == 0 {
            return Err("gfx create_texture: handle 0 is reserved".to_string());
        }
        if w == 0 || h == 0 || w as u32 > 1024 || h as u32 > 1024 {
            return Err(format!(
                "gfx create_texture: invalid dimensions {}x{} (must be 1..=1024)",
                w, h
            ));
        }
        let expect = (w as usize) * (h as usize) * 4;
        if rgba.len() != expect {
            return Err(format!(
                "gfx create_texture: rgba len {} != w*h*4 ({})",
                rgba.len(),
                expect
            ));
        }
        if let Some(t) = self.textures.get_mut(&handle) {
            if t.w == w as u32 && t.h == h as u32 && t.rgba.len() == expect {
                t.rgba.copy_from_slice(rgba);
                return Ok(());
            }
        }
        self.textures.insert(
            handle,
            Texture {
                w: w as u32,
                h: h as u32,
                rgba: rgba.to_vec(),
            },
        );
        Ok(())
    }

    pub fn destroy_texture(&mut self, handle: u32) {
        self.textures.remove(&handle);
    }

    pub fn texture_count(&self) -> usize {
        self.textures.len()
    }

    /// Decode an `EFF_GFX_FRAME` payload (cmd_count + cmds) and execute it.
    pub fn draw_frame(&mut self, frame_payload: &[u8]) -> Result<FrameOutcome, String> {
        self.draw_packet(frame_payload)
    }

    /// Execute an encoded `EFF_GFX_FRAME` payload without materialising a
    /// `Vec<GfxCmd>`: commands are validated and drawn straight from the
    /// borrowed bytes (no heap allocation per frame).
    pub fn draw_packet(&mut self, frame_payload: &[u8]) -> Result<FrameOutcome, String> {
        let mut view = FrameView::new(frame_payload).map_err(|e| e.to_string())?;
        let mut presented = false;
        while let Some(c) = view.next().map_err(|e| e.to_string())? {
            if self.exec_cmd(c.op, c.flags, c.payload)? {
                presented = true;
            }
        }
        view.finish().map_err(|e| e.to_string())?;
        Ok(FrameOutcome { presented })
    }

    /// Execute already-decoded commands (same semantics as draw_frame).
    pub fn draw_cmds(&mut self, cmds: &[GfxCmd]) -> Result<FrameOutcome, String> {
        let mut presented = false;
        for cmd in cmds {
            if self.exec_cmd(cmd.op, cmd.flags, &cmd.payload)? {
                presented = true;
            }
        }
        Ok(FrameOutcome { presented })
    }

    /// Execute one validated command; returns true when it presented a frame.
    fn exec_cmd(&mut self, op: u16, flags: u16, payload: &[u8]) -> Result<bool, String> {
        match op {
            OP_CLEAR => {
                let c = parse_clear(payload).map_err(|e| e.to_string())?;
                for px in self.fb.rgba.chunks_exact_mut(4) {
                    px.copy_from_slice(&c);
                }
            }
            OP_RECT => {
                let (r, color) = parse_rect(payload).map_err(|e| e.to_string())?;
                fill_rect(
                    &mut self.fb,
                    r.x as i64,
                    r.y as i64,
                    r.w as i64,
                    r.h as i64,
                    color_bytes(color),
                );
            }
            OP_SPRITE => {
                let a = parse_sprite(payload).map_err(|e| e.to_string())?;
                self.draw_sprite(a)?;
            }
            OP_TEXT => {
                let (x, y, color, scale, text) =
                    parse_text_ref(payload).map_err(|e| e.to_string())?;
                self.draw_text(x, y, color, scale, text);
            }
            OP_MESH => {
                self.draw_mesh(flags, payload)?;
            }
            OP_PRESENT => {
                self.last_presented.rgba.copy_from_slice(&self.fb.rgba);
                self.has_presented = true;
                self.frames_presented += 1;
                return Ok(true);
            }
            other => {
                return Err(format!("gfx: unknown op {}", other));
            }
        }
        Ok(false)
    }

    fn draw_sprite(&mut self, a: stepcore_abi::gfx::SpriteArgs) -> Result<(), String> {
        let tex = self
            .textures
            .get(&a.tex)
            .ok_or_else(|| format!("gfx sprite: unknown texture handle {}", a.tex))?;
        let tint = color_bytes(a.tint);

        let tw = tex.w as i64;
        let th = tex.h as i64;
        // Resolve the source rectangle.
        let (sx0, sy0, sw, sh) = if a.src.w == 0 || a.src.h == 0 {
            (0i64, 0i64, tw, th)
        } else {
            let x0 = (a.src.x as i64).clamp(0, tw);
            let y0 = (a.src.y as i64).clamp(0, th);
            let x1 = (a.src.x as i64 + a.src.w as i64).clamp(0, tw);
            let y1 = (a.src.y as i64 + a.src.h as i64).clamp(0, th);
            (x0, y0, (x1 - x0).max(0), (y1 - y0).max(0))
        };
        if sw <= 0 || sh <= 0 {
            return Ok(());
        }
        let dw = a.dst.w as i64;
        let dh = a.dst.h as i64;
        if dw <= 0 || dh <= 0 {
            return Ok(());
        }
        let dx0 = (a.dst.x as i64).max(0);
        let dy0 = (a.dst.y as i64).max(0);
        let dx1 = (a.dst.x as i64 + dw).min(self.fb.width as i64);
        let dy1 = (a.dst.y as i64 + dh).min(self.fb.height as i64);
        if dx1 <= dx0 || dy1 <= dy0 {
            return Ok(());
        }
        let tinted = a.flags & FLAG_TINT != 0;
        let fb_w = self.fb.width as i64;
        let fb_h = self.fb.height as i64;
        let fb_rgba = &mut self.fb.rgba;
        for py in dy0..dy1 {
            let ry = py - a.dst.y as i64;
            let sy = (sy0 + ry * sh / dh).clamp(sy0, sy0 + sh - 1) as usize;
            for px in dx0..dx1 {
                if px < 0 || py < 0 || px >= fb_w || py >= fb_h {
                    continue;
                }
                let rx = px - a.dst.x as i64;
                let sx = (sx0 + rx * sw / dw).clamp(sx0, sx0 + sw - 1) as usize;
                let idx = (sy * tw as usize + sx) * 4;
                let mut c = [
                    tex.rgba[idx],
                    tex.rgba[idx + 1],
                    tex.rgba[idx + 2],
                    tex.rgba[idx + 3],
                ];
                if tinted {
                    for k in 0..3 {
                        c[k] = ((c[k] as u32 * tint[k] as u32 + 127) / 255) as u8;
                    }
                    c[3] = ((c[3] as u32 * tint[3] as u32 + 127) / 255) as u8;
                }
                if c[3] != 0 {
                    let out_idx = ((py as usize) * (self.fb.width as usize) + px as usize) * 4;
                    blend_idx(fb_rgba, out_idx, c);
                }
            }
        }
        Ok(())
    }

    /// `GFX_MESH` (gfx2d v1.1): textured triangle list, see `mesh.rs`.
    fn draw_mesh(&mut self, flags: u16, payload: &[u8]) -> Result<(), String> {
        let (th, clip, verts) = parse_mesh(payload).map_err(|e| e.to_string())?;
        let tex = if th == 0 {
            None
        } else {
            Some(
                self.textures
                    .get(&th)
                    .ok_or_else(|| format!("gfx mesh: unknown texture handle {}", th))?,
            )
        };
        let fw = self.fb.width as i64;
        let fh = self.fb.height as i64;
        let x0 = (clip.x as i64).clamp(0, fw);
        let y0 = (clip.y as i64).clamp(0, fh);
        let x1 = (clip.x as i64 + clip.w as i64).clamp(0, fw);
        let y1 = (clip.y as i64 + clip.h as i64).clamp(0, fh);
        mesh::draw(
            &mut self.fb,
            tex,
            (x0, y0, x1, y1),
            verts,
            flags & MESH_FLAG_PREMUL != 0,
        );
        Ok(())
    }

    fn draw_text(&mut self, x: i32, y: i32, color_u32: u32, scale_i32: i32, text: &str) {
        let scale = scale_i32.clamp(1, 16) as i64;
        let color = color_bytes(color_u32);
        let cell_w = 8 * scale;
        let cell_h = 16 * scale;
        let start_x = x as i64;
        let mut pen_x = start_x;
        let mut y = y as i64;
        for &b in text.as_bytes() {
            if b == b'\n' {
                pen_x = start_x;
                y += cell_h;
                continue;
            }
            let glyph_idx = if (32..=126).contains(&b) {
                (b - 32) as usize
            } else {
                (b'?' - 32) as usize
            };
            let off = glyph_idx * 16;
            let glyph = &FONT_DATA[off..off + 16];
            for gy in 0..16usize {
                let row = glyph[gy];
                if row == 0 {
                    continue;
                }
                for gx in 0..8usize {
                    if row & (1 << (7 - gx)) == 0 {
                        continue;
                    }
                    let px_base = pen_x + gx as i64 * scale;
                    let py_base = y + gy as i64 * scale;
                    for dy in 0..scale {
                        for dx in 0..scale {
                            blend_px(&mut self.fb, px_base + dx, py_base + dy, color);
                        }
                    }
                }
            }
            pen_x += cell_w;
        }
    }
}

/// Encode an opaque or alpha RGBA8 frame as a PNG (8-bit RGBA, filter 0, zlib
/// stream made of stored deflate blocks — deterministic, no compression).
pub fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    png::encode_png(width, height, rgba)
}

/// Decode a PNG produced by `encode_png` (stored deflate blocks, RGBA8).
/// Returns (width, height, rgba). Any other PNG returns a clear Err.
pub fn decode_png(png: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    png::decode_png(png)
}

#[cfg(test)]
mod tests {
    use super::*;
    use stepcore_abi::gfx::{
        cmd_clear, cmd_present, cmd_rect, cmd_sprite, cmd_text, encode_gfx_frame, Rect, FLAG_TINT,
    };

    fn px(r: &Renderer, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * r.width() + x) * 4) as usize;
        [
            r.framebuffer().rgba[i],
            r.framebuffer().rgba[i + 1],
            r.framebuffer().rgba[i + 2],
            r.framebuffer().rgba[i + 3],
        ]
    }

    #[test]
    fn mesh_solid_textured_clip_premul() {
        use stepcore_abi::gfx::{encode_mesh, MeshVertex, MESH_FLAG_PREMUL};
        let mut r = Renderer::new(32, 32);
        let red = 0xFF00_00FFu32; // R=255 G=0 B=0 A=255
        let v = |x: i32, y: i32, u: i32, vv: i32, c: u32| MeshVertex {
            x: x * 256,
            y: y * 256,
            u,
            v: vv,
            color: c,
        };
        let clip = Rect {
            x: 0,
            y: 0,
            w: 32,
            h: 32,
        };
        let quad = [
            v(4, 4, 0, 0, red),
            v(20, 4, 0, 0, red),
            v(20, 20, 0, 0, red),
            v(4, 4, 0, 0, red),
            v(20, 20, 0, 0, red),
            v(4, 20, 0, 0, red),
        ];
        r.draw_cmds(&[
            cmd_clear([0, 0, 0, 255]),
            encode_mesh(0, clip, 0, &quad),
            cmd_present(),
        ])
        .unwrap();
        assert_eq!(px(&r, 4, 4), [255, 0, 0, 255]);
        assert_eq!(px(&r, 19, 9), [255, 0, 0, 255]);
        assert_eq!(px(&r, 20, 20), [0, 0, 0, 255]);
        assert_eq!(px(&r, 3, 4), [0, 0, 0, 255]);

        // clip rect cuts the right half away
        let clip2 = Rect {
            x: 0,
            y: 0,
            w: 10,
            h: 32,
        };
        r.draw_cmds(&[cmd_clear([0, 0, 0, 255]), encode_mesh(0, clip2, 0, &quad)])
            .unwrap();
        assert_eq!(px(&r, 9, 9), [255, 0, 0, 255]);
        assert_eq!(px(&r, 10, 9), [0, 0, 0, 255]);

        // textured quad over [0,8)x[0,8): 2x2 texture TL red, TR green, BL blue, BR white
        let tex = vec![
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
        ];
        r.create_texture(5, 2, 2, &tex).unwrap();
        let tq = [
            v(0, 0, 0, 0, 0xFFFF_FFFF),
            v(8, 0, 512, 0, 0xFFFF_FFFF),
            v(8, 8, 512, 512, 0xFFFF_FFFF),
            v(0, 0, 0, 0, 0xFFFF_FFFF),
            v(8, 8, 512, 512, 0xFFFF_FFFF),
            v(0, 8, 0, 512, 0xFFFF_FFFF),
        ];
        r.draw_cmds(&[cmd_clear([0, 0, 0, 255]), encode_mesh(5, clip, 0, &tq)])
            .unwrap();
        assert_eq!(px(&r, 1, 1), [255, 0, 0, 255]);
        assert_eq!(px(&r, 6, 1), [0, 255, 0, 255]);
        assert_eq!(px(&r, 1, 6), [0, 0, 255, 255]);
        assert_eq!(px(&r, 6, 6), [255, 255, 255, 255]);

        // premultiplied half-alpha red (128,0,0,128) over white -> 128 + 255*127/255 = 255 (R), 127 (G,B)
        let half = 0x8000_0080u32;
        let pq = [
            v(4, 4, 0, 0, half),
            v(20, 4, 0, 0, half),
            v(20, 20, 0, 0, half),
            v(4, 4, 0, 0, half),
            v(20, 20, 0, 0, half),
            v(4, 20, 0, 0, half),
        ];
        r.draw_cmds(&[
            cmd_clear([255, 255, 255, 255]),
            encode_mesh(0, clip, MESH_FLAG_PREMUL, &pq),
        ])
        .unwrap();
        assert_eq!(px(&r, 8, 8), [255, 127, 127, 255]);
        assert_eq!(px(&r, 1, 1), [255, 255, 255, 255]);
    }

    #[test]
    fn new_framebuffer_zeroed() {
        let r = Renderer::new(4, 3);
        assert_eq!(r.width(), 4);
        assert_eq!(r.height(), 3);
        assert_eq!(r.framebuffer().rgba.len(), 48);
        assert!(r.framebuffer().rgba.iter().all(|&b| b == 0));
        assert_eq!(r.frames_presented(), 0);
        assert!(r.last_presented().is_none());
    }

    #[test]
    fn clear_writes_exact_bytes() {
        let mut r = Renderer::new(3, 2);
        let out = r.draw_cmds(&[cmd_clear([1, 2, 3, 4])]).unwrap();
        assert!(!out.presented);
        for chunk in r.framebuffer().rgba.chunks_exact(4) {
            assert_eq!(chunk, &[1, 2, 3, 4]);
        }
    }

    #[test]
    fn rect_blend_arithmetic() {
        let mut r = Renderer::new(2, 1);
        // color 0xFFFF0000 -> LE bytes [0,0,255,255] = opaque blue
        r.draw_cmds(&[cmd_clear([0, 0, 0, 255]), cmd_rect(0, 0, 1, 1, 0xFFFF_0000)])
            .unwrap();
        assert_eq!(px(&r, 0, 0), [0, 0, 255, 255]);
        assert_eq!(px(&r, 1, 0), [0, 0, 0, 255]);

        // 50% source over opaque black, rounded
        let mut r = Renderer::new(1, 1);
        r.draw_cmds(&[cmd_rect(0, 0, 1, 1, 0xFF00_0000)]).unwrap();
        assert_eq!(px(&r, 0, 0), [0, 0, 0, 255]);
        // 0x80FFFF80 -> R=0x80,G=0xFF,B=0xFF,A=0x80
        r.draw_cmds(&[cmd_rect(0, 0, 1, 1, 0x80FF_FF80)]).unwrap();
        let exp_r = ((128u32 * 128 + 0 * 127 + 127) / 255) as u8;
        let exp_gb = ((255u32 * 128 + 0 * 127 + 127) / 255) as u8;
        assert_eq!(px(&r, 0, 0), [exp_r, exp_gb, exp_gb, 255]);

        // alpha 0 leaves destination untouched
        r.draw_cmds(&[cmd_rect(0, 0, 1, 1, 0x00FF_FF00)]).unwrap();
        assert_eq!(px(&r, 0, 0), [exp_r, exp_gb, exp_gb, 255]);

        // blend over a framebuffer whose alpha was set by CLEAR (e.g. 7):
        // after a blend the alpha byte becomes 255.
        let mut r = Renderer::new(1, 1);
        r.draw_cmds(&[
            cmd_clear([10, 20, 30, 7]),
            cmd_rect(0, 0, 1, 1, 0x8000_0000), // black with alpha 0x80
        ])
        .unwrap();
        assert_eq!(px(&r, 0, 0)[3], 255);
    }

    #[test]
    fn rect_clipping_negative_and_extreme() {
        let mut r = Renderer::new(4, 4);
        r.draw_cmds(&[
            cmd_clear([0, 0, 0, 255]),
            cmd_rect(-2, -2, 4, 4, 0xFFFF_FFFF), // white covers (0..2, 0..2)
            cmd_rect(3, 3, 10, 10, 0xFFFF_FFFF), // covers (3,3)
            cmd_rect(0, 0, -5, 3, 0xFFFF_FFFF),  // negative w: nothing
            cmd_rect(1, 1, 2, -2, 0xFFFF_FFFF),  // negative h: nothing
            cmd_rect(i32::MIN, i32::MIN, i32::MAX, i32::MAX, 0xFFFF_FFFF), // huge: no panic
            cmd_rect(i32::MAX, i32::MAX, i32::MAX, i32::MAX, 0xFFFF_FFFF), // offscreen
        ])
        .unwrap();
        assert_eq!(px(&r, 0, 0), [255, 255, 255, 255]);
        assert_eq!(px(&r, 1, 1), [255, 255, 255, 255]);
        assert_eq!(px(&r, 2, 2), [0, 0, 0, 255]);
        assert_eq!(px(&r, 3, 3), [255, 255, 255, 255]);
    }

    #[test]
    fn draw_frame_roundtrip_and_present() {
        let mut r = Renderer::new(8, 8);
        let cmds = vec![
            cmd_clear([0, 0, 0, 255]),
            cmd_rect(1, 1, 2, 2, 0xFF00_00FF), // LE bytes [255,0,0,255] red
        ];
        let payload = encode_gfx_frame(&cmds);
        let out = r.draw_frame(&payload).unwrap();
        assert!(!out.presented);
        assert!(r.last_presented().is_none());
        assert_eq!(r.frames_presented(), 0);
        assert_eq!(px(&r, 1, 1), [255, 0, 0, 255]);
        let mut expected = Vec::with_capacity(8 * 8 * 4);
        for _ in 0..8 * 8 {
            expected.extend_from_slice(&[0, 0, 0, 255]);
        }
        for y in 1..3 {
            for x in 1..3 {
                let i = (y * 8 + x) * 4;
                expected[i..i + 4].copy_from_slice(&[255, 0, 0, 255]);
            }
        }
        assert_eq!(r.framebuffer().rgba, expected);

        // multiple presents in one frame: each counts, last copy wins
        let out = r
            .draw_frame(&encode_gfx_frame(&[
                cmd_present(),
                cmd_clear([0, 255, 0, 255]),
                cmd_present(),
                cmd_clear([9, 9, 9, 255]),
            ]))
            .unwrap();
        assert!(out.presented);
        assert_eq!(r.frames_presented(), 2);
        assert_eq!(r.last_presented().unwrap().rgba[0..4], [0, 255, 0, 255]);
        assert_eq!(r.framebuffer().rgba[0..4], [9, 9, 9, 255]);
        assert_eq!(r.last_presented().unwrap().width, 8);

        // frame without present leaves last_presented untouched
        let out = r.draw_cmds(&[cmd_clear([1, 1, 1, 255])]).unwrap();
        assert!(!out.presented);
        assert_eq!(r.last_presented().unwrap().rgba[0..4], [0, 255, 0, 255]);
        assert_eq!(r.frames_presented(), 2);
    }

    #[test]
    fn draw_frame_rejects_bad_payload() {
        let mut r = Renderer::new(2, 2);
        assert!(r.draw_frame(&[]).is_err());
        assert!(r.draw_frame(&[1, 2, 3]).is_err());
        let mut bad = encode_gfx_frame(&[cmd_rect(0, 0, 1, 1, 0)]);
        bad.push(0);
        assert!(r.draw_frame(&bad).is_err());
    }

    #[test]
    fn textures_create_destroy_limits() {
        let mut r = Renderer::new(1, 1);
        assert!(r.create_texture(0, 1, 1, &[0; 4]).is_err());
        assert!(r.create_texture(1, 0, 1, &[]).is_err());
        assert!(r.create_texture(1, 1, 0, &[]).is_err());
        assert!(r.create_texture(1, 2, 2, &[0; 15]).is_err());
        assert_eq!(r.texture_count(), 0);

        r.create_texture(1, 2, 2, &[0; 16]).unwrap();
        assert_eq!(r.texture_count(), 1);
        // failed replacement leaves old texture
        assert!(r.create_texture(1, 2, 2, &[0; 10]).is_err());
        assert_eq!(r.texture_count(), 1);
        // successful replacement
        r.create_texture(1, 1, 1, &[1, 2, 3, 4]).unwrap();
        assert_eq!(r.texture_count(), 1);

        r.create_texture(2, 1, 1, &[0; 4]).unwrap();
        assert_eq!(r.texture_count(), 2);
        r.destroy_texture(999); // unknown: no-op
        assert_eq!(r.texture_count(), 2);
        r.destroy_texture(2);
        assert_eq!(r.texture_count(), 1);

        // 1024x1024 accepted, 1025 rejected
        let big = vec![0u8; 1024 * 1024 * 4];
        r.create_texture(5, 1024, 1024, &big).unwrap();
        assert!(r.create_texture(6, 1025, 1, &vec![0u8; 1025 * 4]).is_err());
        assert!(r.create_texture(6, 1, 1025, &vec![0u8; 1025 * 4]).is_err());
    }

    #[test]
    fn sprite_whole_texture_missing_handle() {
        let mut r = Renderer::new(4, 4);
        let missing = cmd_sprite(
            42,
            Rect {
                x: 0,
                y: 0,
                w: 0,
                h: 0,
            },
            Rect {
                x: 0,
                y: 0,
                w: 4,
                h: 4,
            },
            0xFFFF_FFFF,
            0,
        );
        let err = r.draw_cmds(&[missing]).unwrap_err();
        assert!(err.contains("42"), "err must name the handle: {}", err);

        let mut tex = Vec::new();
        tex.extend_from_slice(&[255, 0, 0, 255]);
        tex.extend_from_slice(&[0, 255, 0, 255]);
        tex.extend_from_slice(&[0, 0, 255, 255]);
        tex.extend_from_slice(&[255, 255, 255, 255]);
        r.create_texture(7, 2, 2, &tex).unwrap();
        r.draw_cmds(&[
            cmd_clear([0, 0, 0, 255]),
            cmd_sprite(
                7,
                Rect {
                    x: 1,
                    y: 1,
                    w: 0,
                    h: 0,
                }, // ignored: whole texture
                Rect {
                    x: 0,
                    y: 0,
                    w: 4,
                    h: 4,
                },
                0xFFFF_FFFF,
                0,
            ),
        ])
        .unwrap();
        assert_eq!(px(&r, 0, 0), [255, 0, 0, 255]);
        assert_eq!(px(&r, 1, 1), [255, 0, 0, 255]);
        assert_eq!(px(&r, 2, 0), [0, 255, 0, 255]);
        assert_eq!(px(&r, 0, 2), [0, 0, 255, 255]);
        assert_eq!(px(&r, 3, 3), [255, 255, 255, 255]);
    }

    #[test]
    fn sprite_src_rect_clamp_and_dst_clip() {
        let mut r = Renderer::new(4, 4);
        let mut tex = Vec::new();
        for c in [
            [255u8, 0, 0, 255],
            [0, 255, 0, 255],
            [0, 0, 255, 255],
            [255, 255, 255, 255],
        ] {
            tex.extend_from_slice(&c);
        }
        r.create_texture(1, 4, 1, &tex).unwrap();
        // src x=-1 w=2 -> clamped to [0,1] (1px wide: red); dst partly offscreen
        r.draw_cmds(&[
            cmd_clear([0, 0, 0, 255]),
            cmd_sprite(
                1,
                Rect {
                    x: -1,
                    y: 0,
                    w: 2,
                    h: 1,
                },
                Rect {
                    x: -1,
                    y: 0,
                    w: 4,
                    h: 1,
                },
                0xFFFF_FFFF,
                0,
            ),
        ])
        .unwrap();
        assert_eq!(px(&r, 0, 0), [255, 0, 0, 255]);
        assert_eq!(px(&r, 3, 0), [0, 0, 0, 255]);

        // negative dst w draws nothing; full src maps 1:1
        r.draw_cmds(&[
            cmd_clear([0, 0, 0, 255]),
            cmd_sprite(
                1,
                Rect {
                    x: 0,
                    y: 0,
                    w: 10,
                    h: 1,
                },
                Rect {
                    x: 0,
                    y: 0,
                    w: -1,
                    h: 1,
                },
                0xFFFF_FFFF,
                0,
            ),
            cmd_sprite(
                1,
                Rect {
                    x: 0,
                    y: 0,
                    w: 4,
                    h: 1,
                },
                Rect {
                    x: 0,
                    y: 0,
                    w: 4,
                    h: 1,
                },
                0xFFFF_FFFF,
                0,
            ),
        ])
        .unwrap();
        assert_eq!(px(&r, 0, 0), [255, 0, 0, 255]);
        assert_eq!(px(&r, 1, 0), [0, 255, 0, 255]);
        assert_eq!(px(&r, 2, 0), [0, 0, 255, 255]);
        assert_eq!(px(&r, 3, 0), [255, 255, 255, 255]);

        // src rect fully outside texture draws nothing
        r.draw_cmds(&[
            cmd_clear([0, 0, 0, 255]),
            cmd_sprite(
                1,
                Rect {
                    x: 10,
                    y: 0,
                    w: 2,
                    h: 1,
                },
                Rect {
                    x: 0,
                    y: 0,
                    w: 4,
                    h: 1,
                },
                0xFFFF_FFFF,
                0,
            ),
        ])
        .unwrap();
        assert_eq!(px(&r, 0, 0), [0, 0, 0, 255]);
    }

    #[test]
    fn sprite_tint_and_alpha_blend() {
        let mut r = Renderer::new(2, 2);
        // 1x1 semi-transparent white (alpha 128)
        r.create_texture(3, 1, 1, &[255, 255, 255, 128]).unwrap();
        r.draw_cmds(&[
            cmd_clear([0, 0, 0, 255]),
            cmd_sprite(
                3,
                Rect {
                    x: 0,
                    y: 0,
                    w: 0,
                    h: 0,
                },
                Rect {
                    x: 0,
                    y: 0,
                    w: 2,
                    h: 1,
                },
                0xFFFF_FFFF,
                0,
            ),
        ])
        .unwrap();
        let e = ((255u32 * 128 + 127) / 255) as u8;
        assert_eq!(px(&r, 0, 0), [e, e, e, 255]);
        assert_eq!(px(&r, 1, 0), [e, e, e, 255]);

        // tint LE bytes [255,128,0,255]: white -> RGB [255,128,0], alpha 128*255/255=128
        r.draw_cmds(&[
            cmd_clear([0, 255, 0, 255]),
            cmd_sprite(
                3,
                Rect {
                    x: 0,
                    y: 0,
                    w: 0,
                    h: 0,
                },
                Rect {
                    x: 0,
                    y: 0,
                    w: 1,
                    h: 1,
                },
                0xFF00_80FF,
                FLAG_TINT,
            ),
        ])
        .unwrap();
        let sa = ((128u32 * 255 + 127) / 255) as u32;
        let sr = 255u32;
        let sg = ((255u32 * 128 + 127) / 255) as u32;
        let sb = 0u32;
        let out = |s: u32, d: u32| ((s * sa + d * (255 - sa) + 127) / 255) as u8;
        assert_eq!(px(&r, 0, 0), [out(sr, 0), out(sg, 255), out(sb, 0), 255]);
    }

    #[test]
    fn text_blank_space_draws_nothing() {
        let mut r = Renderer::new(16, 16);
        r.draw_cmds(&[
            cmd_clear([0, 0, 0, 255]),
            cmd_text(0, 0, 0xFFFF_FFFF, 1, " "),
        ])
        .unwrap();
        for c in r.framebuffer().rgba.chunks_exact(4) {
            assert_eq!(c, &[0, 0, 0, 255]);
        }
    }

    #[test]
    fn text_glyph_pixels_and_scale() {
        let glyph_idx = (b'A' - 32) as usize;
        let glyph = &FONT_DATA[glyph_idx * 16..glyph_idx * 16 + 16];
        assert!(glyph.iter().any(|&b| b != 0));
        let mut r = Renderer::new(16, 32);
        r.draw_cmds(&[
            cmd_clear([0, 0, 0, 255]),
            cmd_text(0, 0, 0xFF00_00FF, 1, "A"), // bytes [255,0,0,255] red
        ])
        .unwrap();
        for gy in 0..16u32 {
            for gx in 0..8u32 {
                let on = glyph[gy as usize] & (1 << (7 - gx)) != 0;
                let want = if on { [255, 0, 0, 255] } else { [0, 0, 0, 255] };
                assert_eq!(px(&r, gx, gy), want, "cell ({},{})", gx, gy);
            }
        }

        // scale 2 doubles cells
        let mut r = Renderer::new(16, 32);
        r.draw_cmds(&[
            cmd_clear([0, 0, 0, 255]),
            cmd_text(0, 0, 0xFF00_00FF, 2, "A"),
        ])
        .unwrap();
        for gy in 0..16u32 {
            for gx in 0..8u32 {
                let on = glyph[gy as usize] & (1 << (7 - gx)) != 0;
                if on {
                    for dy in 0..2 {
                        for dx in 0..2 {
                            assert_eq!(px(&r, gx * 2 + dx, gy * 2 + dy), [255, 0, 0, 255]);
                        }
                    }
                }
            }
        }

        // scale 0 clamps to 1
        let mut r2 = Renderer::new(16, 16);
        r2.draw_cmds(&[cmd_text(0, 0, 0xFFFF_FFFF, 0, "A")])
            .unwrap();
        let mut r3 = Renderer::new(16, 16);
        r3.draw_cmds(&[cmd_text(0, 0, 0xFFFF_FFFF, 1, "A")])
            .unwrap();
        assert_eq!(r2.framebuffer().rgba, r3.framebuffer().rgba);

        // huge scale clamps to 16 without panic
        let mut big = Renderer::new(64, 64);
        big.draw_cmds(&[cmd_text(-500, -500, 0xFFFF_FFFF, 100, "A")])
            .unwrap();
    }

    #[test]
    fn text_newline_and_non_ascii() {
        let mut r = Renderer::new(32, 48);
        r.draw_cmds(&[
            cmd_clear([0, 0, 0, 255]),
            cmd_text(0, 0, 0xFFFF_FFFF, 1, "A\nB"),
        ])
        .unwrap();
        let b_idx = (b'B' - 32) as usize;
        let glyph_b = &FONT_DATA[b_idx * 16..b_idx * 16 + 16];
        for gy in 0..16u32 {
            for gx in 0..8u32 {
                let on = glyph_b[gy as usize] & (1 << (7 - gx)) != 0;
                let want = if on {
                    [255, 255, 255, 255]
                } else {
                    [0, 0, 0, 255]
                };
                assert_eq!(px(&r, gx, 16 + gy), want, "B ({},{})", gx, gy);
            }
        }

        // non-ASCII byte renders '?'
        let mut r = Renderer::new(16, 16);
        r.draw_cmds(&[
            cmd_clear([0, 0, 0, 255]),
            cmd_text(0, 0, 0xFFFF_FFFF, 1, "\u{00e9}"),
        ])
        .unwrap();
        let mut r2 = Renderer::new(16, 16);
        r2.draw_cmds(&[
            cmd_clear([0, 0, 0, 255]),
            cmd_text(0, 0, 0xFFFF_FFFF, 1, "??"),
        ])
        .unwrap();
        assert_eq!(r.framebuffer().rgba, r2.framebuffer().rgba);
    }

    #[test]
    fn png_checksum_vectors() {
        assert_eq!(png::adler32(b"Wikipedia"), 0x11E6_0398);
        assert_eq!(png::crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(png::crc32(b""), 0);
        assert_eq!(png::adler32(b""), 1);
    }

    #[test]
    fn png_roundtrip_and_determinism() {
        let (w, h) = (7u32, 5u32);
        let mut rgba = Vec::new();
        for y in 0..h {
            for x in 0..w {
                rgba.extend_from_slice(&[
                    (x * 37 % 256) as u8,
                    (y * 61 % 256) as u8,
                    ((x + y) * 19 % 256) as u8,
                    if (x + y) % 2 == 0 { 255 } else { 128 },
                ]);
            }
        }
        let png = encode_png(w, h, &rgba);
        assert_eq!(&png[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        let (dw, dh, drgba) = decode_png(&png).unwrap();
        assert_eq!((dw, dh), (w, h));
        assert_eq!(drgba, rgba);
        assert_eq!(png, encode_png(w, h, &rgba));

        // large image exercises multiple stored blocks
        let (lw, lh) = (200u32, 100u32);
        let lrgba: Vec<u8> = (0..(lw * lh * 4) as usize)
            .map(|i| (i * 13 % 251) as u8)
            .collect();
        let lp = encode_png(lw, lh, &lrgba);
        let (dlw, dlh, dlrgba) = decode_png(&lp).unwrap();
        assert_eq!((dlw, dlh), (lw, lh));
        assert_eq!(dlrgba, lrgba);

        // zero-size and mismatched input must not panic
        let _ = encode_png(0, 0, &[]);
        let short = encode_png(2, 2, &[1, 2, 3]);
        let (sw, sh, _) = decode_png(&short).unwrap();
        assert_eq!((sw, sh), (2, 2));
        let long = encode_png(1, 1, &[1, 2, 3, 4, 5, 6, 7, 8]);
        let (_, _, one) = decode_png(&long).unwrap();
        assert_eq!(one, [1, 2, 3, 4]);
    }

    #[test]
    fn decode_png_rejects_bad_and_never_panics() {
        assert!(decode_png(&[]).is_err());
        assert!(decode_png(b"not a png").is_err());
        let good = encode_png(2, 2, &[9u8; 16]);
        // every truncation fails cleanly
        for cut in 0..good.len() {
            assert!(decode_png(&good[..cut]).is_err(), "cut {}", cut);
        }
        // single byte corruption: must never panic
        for i in 0..good.len() {
            let mut bad = good.clone();
            bad[i] ^= 0x01;
            let _ = decode_png(&bad);
        }
        // deterministic pseudo-random fuzz, no panic
        let mut state = 0x1234_5678u32;
        let mut next = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            state
        };
        for len in 0..300usize {
            let buf: Vec<u8> = (0..len).map(|_| next() as u8).collect();
            let _ = decode_png(&buf);
            let mut with_sig = good[..8].to_vec();
            with_sig.extend_from_slice(&buf);
            let _ = decode_png(&with_sig);
            let mut with_prefix = good[..33].to_vec();
            with_prefix.extend_from_slice(&buf);
            let _ = decode_png(&with_prefix);
        }
        // valid-signature PNG with a compressed deflate block is rejected clearly
        let mut p = good.clone();
        // IHDR chunk: 8 + 12 + 13 = 33; IDAT length at 33..37, type 37..41, data 41..
        assert_eq!(&p[37..41], b"IDAT");
        let idat_len = u32::from_be_bytes([p[33], p[34], p[35], p[36]]) as usize;
        p[41 + 2] = 0x01 | 0x02; // bfinal=1, btype=1 (fixed Huffman)
        let data_start = 41;
        let data_end = data_start + idat_len;
        let mut crc = png::crc32_update(0xFFFF_FFFF, b"IDAT");
        crc = png::crc32_update(crc, &p[data_start..data_end]) ^ 0xFFFF_FFFF;
        p[data_end..data_end + 4].copy_from_slice(&crc.to_be_bytes());
        let err = decode_png(&p).unwrap_err();
        assert!(
            err.contains("deflate"),
            "error should mention deflate: {}",
            err
        );
    }
}
