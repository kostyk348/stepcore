//! gfx2d command buffer and texture payloads (docs/ABI.md §10).
//!
//! Frame packet: `[cmd_count:u32]` then `cmd_count` commands
//! `[op:u16][flags:u16][len:u32][payload:len]`. The codec is strict: unknown
//! ops, truncated commands and wrong payload lengths are errors (parse, don't
//! validate), so the renderer never sees a half-valid command.

use crate::AbiError;

pub const OP_CLEAR: u16 = 1;
pub const OP_RECT: u16 = 2;
pub const OP_SPRITE: u16 = 3;
pub const OP_TEXT: u16 = 4;
pub const OP_PRESENT: u16 = 5;

/// Max `EFF_GFX_FRAME` payload in bytes.
pub const FRAME_CAP: usize = 262_144;
/// Max commands per frame.
pub const MAX_CMDS: usize = 4096;
/// Texture pixel format: RGBA8.
pub const FMT_RGBA8: u8 = 1;
/// 16-bit RGB565 little-endian pixels (2 bytes per pixel); converted to RGBA8
/// by the sink on upload. Used by the SDL 1.2 shim: the guest's video surface
/// is RGB565 natively, so `SDL_Flip` uploads it with no guest-side conversion.
pub const FMT_RGB565: u8 = 2;
/// Max texture width/height in pixels.
pub const MAX_TEX_DIM: u32 = 1024;
/// `GFX_SPRITE` flag: multiply RGB by tint.
pub const FLAG_TINT: u16 = 1;
/// Fixed cell size of the built-in bitmap font.
pub const FONT_W: u32 = 8;
pub const FONT_H: u32 = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GfxCmd {
    pub op: u16,
    pub flags: u16,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpriteArgs {
    pub tex: u32,
    pub src: Rect,
    pub dst: Rect,
    pub tint: u32,
    pub flags: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextArgs {
    pub x: i32,
    pub y: i32,
    pub color: u32,
    pub scale: i32,
    pub text: String,
}

pub fn encode_gfx_frame(cmds: &[GfxCmd]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + cmds.iter().map(|c| 8 + c.payload.len()).sum::<usize>());
    out.extend_from_slice(&(cmds.len() as u32).to_le_bytes());
    for c in cmds {
        out.extend_from_slice(&c.op.to_le_bytes());
        out.extend_from_slice(&c.flags.to_le_bytes());
        out.extend_from_slice(&(c.payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&c.payload);
    }
    out
}

fn need_u32(b: &[u8], off: usize) -> Result<u32, AbiError> {
    b.get(off..off + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or_else(|| AbiError::new(format!("gfx payload short at offset {}", off)))
}

fn need_i32(b: &[u8], off: usize) -> Result<i32, AbiError> {
    Ok(need_u32(b, off)? as i32)
}

/// Borrowed view of one gfx command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CmdRef<'a> {
    pub op: u16,
    pub flags: u16,
    pub payload: &'a [u8],
}

/// Streaming decoder over an `EFF_GFX_FRAME` payload: yields borrowed
/// commands and validates each payload shape (strict, same rules as
/// `decode_gfx_frame`) without allocating. Call `finish()` after the loop to
/// reject trailing bytes.
pub struct FrameView<'a> {
    bytes: &'a [u8],
    pos: usize,
    total: u32,
    seen: u32,
}

impl<'a> FrameView<'a> {
    pub fn new(bytes: &'a [u8]) -> Result<FrameView<'a>, AbiError> {
        if bytes.len() > FRAME_CAP {
            return Err(AbiError::new(format!(
                "gfx frame {} bytes exceeds FRAME_CAP {}",
                bytes.len(),
                FRAME_CAP
            )));
        }
        let count = need_u32(bytes, 0)? as u32;
        if count as usize > MAX_CMDS {
            return Err(AbiError::new(format!(
                "gfx frame cmd_count {} exceeds MAX_CMDS {}",
                count, MAX_CMDS
            )));
        }
        Ok(FrameView {
            bytes,
            pos: 4,
            total: count,
            seen: 0,
        })
    }

    pub fn count(&self) -> u32 {
        self.total
    }

    /// Next validated command, or `None` when the declared count is exhausted.
    pub fn next(&mut self) -> Result<Option<CmdRef<'a>>, AbiError> {
        if self.seen >= self.total {
            return Ok(None);
        }
        let i = self.seen;
        if self.pos + 8 > self.bytes.len() {
            return Err(AbiError::new(format!(
                "gfx frame truncated before cmd {} at offset {}",
                i, self.pos
            )));
        }
        let op = u16::from_le_bytes([self.bytes[self.pos], self.bytes[self.pos + 1]]);
        let flags = u16::from_le_bytes([self.bytes[self.pos + 2], self.bytes[self.pos + 3]]);
        let len = u32::from_le_bytes([
            self.bytes[self.pos + 4],
            self.bytes[self.pos + 5],
            self.bytes[self.pos + 6],
            self.bytes[self.pos + 7],
        ]) as usize;
        self.pos += 8;
        let end = self
            .pos
            .checked_add(len)
            .ok_or_else(|| AbiError::new("gfx cmd length overflow"))?;
        if end > self.bytes.len() {
            return Err(AbiError::new(format!(
                "gfx cmd {} payload len {} exceeds frame ({} bytes left)",
                i,
                len,
                self.bytes.len() - self.pos
            )));
        }
        let payload = &self.bytes[self.pos..end];
        self.pos = end;
        self.seen += 1;
        // validate payload shape now (parse, don't validate)
        match op {
            OP_CLEAR => {
                parse_clear(payload)?;
            }
            OP_RECT => {
                parse_rect(payload)?;
            }
            OP_SPRITE => {
                parse_sprite(payload)?;
            }
            OP_TEXT => {
                parse_text_ref(payload)?;
            }
            OP_PRESENT => {
                if !payload.is_empty() {
                    return Err(AbiError::new("GFX_PRESENT payload must be empty"));
                }
            }
            other => {
                return Err(AbiError::new(format!(
                    "gfx cmd {}: unknown op {}",
                    i, other
                )));
            }
        }
        Ok(Some(CmdRef { op, flags, payload }))
    }

    /// Reject trailing bytes after the declared commands.
    pub fn finish(self) -> Result<(), AbiError> {
        if self.pos != self.bytes.len() {
            return Err(AbiError::new(format!(
                "gfx frame has {} trailing bytes after {} cmds",
                self.bytes.len() - self.pos,
                self.total
            )));
        }
        Ok(())
    }
}

pub fn decode_gfx_frame(bytes: &[u8]) -> Result<Vec<GfxCmd>, AbiError> {
    let mut view = FrameView::new(bytes)?;
    let mut out = Vec::with_capacity((view.count() as usize).min(256));
    while let Some(c) = view.next()? {
        out.push(GfxCmd {
            op: c.op,
            flags: c.flags,
            payload: c.payload.to_vec(),
        });
    }
    view.finish()?;
    Ok(out)
}

fn color_bytes(color: u32) -> [u8; 4] {
    color.to_le_bytes()
}

pub fn cmd_clear(rgba: [u8; 4]) -> GfxCmd {
    GfxCmd {
        op: OP_CLEAR,
        flags: 0,
        payload: rgba.to_vec(),
    }
}

pub fn cmd_rect(x: i32, y: i32, w: i32, h: i32, color: u32) -> GfxCmd {
    let mut p = Vec::with_capacity(20);
    p.extend_from_slice(&x.to_le_bytes());
    p.extend_from_slice(&y.to_le_bytes());
    p.extend_from_slice(&w.to_le_bytes());
    p.extend_from_slice(&h.to_le_bytes());
    p.extend_from_slice(&color_bytes(color));
    GfxCmd {
        op: OP_RECT,
        flags: 0,
        payload: p,
    }
}

pub fn cmd_sprite(tex: u32, src: Rect, dst: Rect, tint: u32, flags: u16) -> GfxCmd {
    let mut p = Vec::with_capacity(44);
    p.extend_from_slice(&tex.to_le_bytes());
    for v in [src.x, src.y, src.w, src.h, dst.x, dst.y, dst.w, dst.h] {
        p.extend_from_slice(&v.to_le_bytes());
    }
    p.extend_from_slice(&color_bytes(tint));
    p.extend_from_slice(&(flags as u32).to_le_bytes());
    GfxCmd {
        op: OP_SPRITE,
        flags,
        payload: p,
    }
}

pub fn cmd_text(x: i32, y: i32, color: u32, scale: i32, text: &str) -> GfxCmd {
    let b = text.as_bytes();
    let mut p = Vec::with_capacity(20 + b.len());
    p.extend_from_slice(&x.to_le_bytes());
    p.extend_from_slice(&y.to_le_bytes());
    p.extend_from_slice(&color_bytes(color));
    p.extend_from_slice(&scale.to_le_bytes());
    p.extend_from_slice(&(b.len() as u32).to_le_bytes());
    p.extend_from_slice(b);
    GfxCmd {
        op: OP_TEXT,
        flags: 0,
        payload: p,
    }
}

pub fn cmd_present() -> GfxCmd {
    GfxCmd {
        op: OP_PRESENT,
        flags: 0,
        payload: Vec::new(),
    }
}

pub fn parse_clear(p: &[u8]) -> Result<[u8; 4], AbiError> {
    if p.len() != 4 {
        return Err(AbiError::new(format!(
            "GFX_CLEAR payload must be 4 bytes, got {}",
            p.len()
        )));
    }
    Ok([p[0], p[1], p[2], p[3]])
}

pub fn parse_rect(p: &[u8]) -> Result<(Rect, u32), AbiError> {
    if p.len() != 20 {
        return Err(AbiError::new(format!(
            "GFX_RECT payload must be 20 bytes, got {}",
            p.len()
        )));
    }
    let r = Rect {
        x: need_i32(p, 0)?,
        y: need_i32(p, 4)?,
        w: need_i32(p, 8)?,
        h: need_i32(p, 12)?,
    };
    Ok((r, need_u32(p, 16)?))
}

pub fn parse_sprite(p: &[u8]) -> Result<SpriteArgs, AbiError> {
    if p.len() != 44 {
        return Err(AbiError::new(format!(
            "GFX_SPRITE payload must be 44 bytes, got {}",
            p.len()
        )));
    }
    Ok(SpriteArgs {
        tex: need_u32(p, 0)?,
        src: Rect {
            x: need_i32(p, 4)?,
            y: need_i32(p, 8)?,
            w: need_i32(p, 12)?,
            h: need_i32(p, 16)?,
        },
        dst: Rect {
            x: need_i32(p, 20)?,
            y: need_i32(p, 24)?,
            w: need_i32(p, 28)?,
            h: need_i32(p, 32)?,
        },
        tint: need_u32(p, 36)?,
        flags: need_u32(p, 40)? as u16,
    })
}

pub fn parse_text(p: &[u8]) -> Result<TextArgs, AbiError> {
    let (x, y, color, scale, text) = parse_text_ref(p)?;
    Ok(TextArgs {
        x,
        y,
        color,
        scale,
        text: text.to_string(),
    })
}

/// Borrowed `parse_text`: the text is a slice of `p` (no String allocation).
pub fn parse_text_ref(p: &[u8]) -> Result<(i32, i32, u32, i32, &str), AbiError> {
    if p.len() < 20 {
        return Err(AbiError::new(format!(
            "GFX_TEXT payload shorter than 20 bytes: {}",
            p.len()
        )));
    }
    let len = need_u32(p, 16)? as usize;
    if p.len() != 20 + len {
        return Err(AbiError::new(format!(
            "GFX_TEXT payload len {} != 20 + {}",
            p.len(),
            len
        )));
    }
    let text = std::str::from_utf8(&p[20..])
        .map_err(|e| AbiError::new(format!("GFX_TEXT utf8: {}", e)))?;
    Ok((
        need_i32(p, 0)?,
        need_i32(p, 4)?,
        need_u32(p, 8)?,
        need_i32(p, 12)?,
        text,
    ))
}

pub fn payload_gfx_create_texture(handle: u32, w: u16, h: u16, rgba: &[u8]) -> Vec<u8> {
    payload_gfx_create_texture_fmt(handle, w, h, FMT_RGBA8, rgba)
}

/// Same with an explicit pixel format (`FMT_RGBA8`: 4 bytes/px; `FMT_RGB565`:
/// 2 bytes/px little-endian).
pub fn payload_gfx_create_texture_fmt(handle: u32, w: u16, h: u16, fmt: u8, px: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(12 + px.len());
    out.extend_from_slice(&handle.to_le_bytes());
    out.extend_from_slice(&w.to_le_bytes());
    out.extend_from_slice(&h.to_le_bytes());
    out.push(fmt);
    out.extend_from_slice(&[0u8; 3]);
    out.extend_from_slice(px);
    out
}

/// Decode `EFF_GFX_CREATE_TEXTURE` payload -> (handle, w, h, fmt, pixels).
pub fn parse_gfx_create_texture(p: &[u8]) -> Result<(u32, u16, u16, u8, &[u8]), AbiError> {
    if p.len() < 12 {
        return Err(AbiError::new(format!(
            "GFX_CREATE_TEXTURE payload shorter than 12 bytes: {}",
            p.len()
        )));
    }
    let handle = need_u32(p, 0)?;
    let w = u16::from_le_bytes([p[4], p[5]]);
    let h = u16::from_le_bytes([p[6], p[7]]);
    let fmt = p[8];
    if p[9] != 0 || p[10] != 0 || p[11] != 0 {
        return Err(AbiError::new("GFX_CREATE_TEXTURE reserved bytes must be 0"));
    }
    let bpp = match fmt {
        FMT_RGB565 => 2,
        _ => 4,
    };
    let expect = (w as usize) * (h as usize) * bpp;
    if p.len() != 12 + expect {
        return Err(AbiError::new(format!(
            "GFX_CREATE_TEXTURE pixels {} bytes != w*h*{} ({})",
            p.len() - 12,
            bpp,
            expect
        )));
    }
    Ok((handle, w, h, fmt, &p[12..]))
}

pub fn payload_gfx_destroy_texture(handle: u32) -> Vec<u8> {
    handle.to_le_bytes().to_vec()
}

pub fn parse_gfx_destroy_texture(p: &[u8]) -> Result<u32, AbiError> {
    if p.len() != 4 {
        return Err(AbiError::new(format!(
            "GFX_DESTROY_TEXTURE payload must be 4 bytes, got {}",
            p.len()
        )));
    }
    need_u32(p, 0)
}

pub fn payload_gfx_size_reply(w: u32, h: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(8);
    out.extend_from_slice(&w.to_le_bytes());
    out.extend_from_slice(&h.to_le_bytes());
    out
}

pub fn parse_gfx_size_reply(p: &[u8]) -> Result<(u32, u32), AbiError> {
    if p.len() != 8 {
        return Err(AbiError::new(format!(
            "GFX_SIZE reply must be 8 bytes, got {}",
            p.len()
        )));
    }
    Ok((need_u32(p, 0)?, need_u32(p, 4)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_roundtrip() {
        let cmds = vec![
            cmd_clear([10, 20, 30, 255]),
            cmd_rect(1, 2, 30, 40, 0xFF00_FF00),
            cmd_sprite(
                7,
                Rect {
                    x: 0,
                    y: 0,
                    w: 0,
                    h: 0,
                },
                Rect {
                    x: 5,
                    y: 6,
                    w: 16,
                    h: 16,
                },
                0x00FF_FFFF,
                FLAG_TINT,
            ),
            cmd_text(10, 20, 0xFFFF_FFFF, 2, "hi step"),
            cmd_present(),
        ];
        let bytes = encode_gfx_frame(&cmds);
        let back = decode_gfx_frame(&bytes).unwrap();
        assert_eq!(back, cmds);
    }

    #[test]
    fn rejects_bad_frames() {
        assert!(decode_gfx_frame(&[]).is_err());
        // unknown op
        let bad = GfxCmd {
            op: 99,
            flags: 0,
            payload: vec![],
        };
        assert!(decode_gfx_frame(&encode_gfx_frame(&[bad])).is_err());
        // truncated
        let bytes = encode_gfx_frame(&[cmd_rect(0, 0, 1, 1, 0)]);
        for cut in 0..bytes.len() {
            assert!(
                decode_gfx_frame(&bytes[..cut]).is_err(),
                "cut {} must fail",
                cut
            );
        }
        // trailing bytes
        let mut b = encode_gfx_frame(&[cmd_present()]);
        b.push(0);
        assert!(decode_gfx_frame(&b).is_err());
        // wrong payload lengths
        assert!(parse_clear(&[1, 2, 3]).is_err());
        assert!(parse_rect(&[0; 19]).is_err());
        assert!(parse_sprite(&[0; 43]).is_err());
        assert!(parse_text(&[0; 19]).is_err());
    }

    #[test]
    fn texture_payload_roundtrip() {
        let px = [255u8, 0, 0, 255, 0, 255, 0, 255];
        let p = payload_gfx_create_texture(42, 2, 1, &px);
        let (h, w, hh, fmt, pix) = parse_gfx_create_texture(&p).unwrap();
        assert_eq!((h, w, hh, fmt), (42, 2, 1, FMT_RGBA8));
        assert_eq!(pix, &px);
        // wrong pixel count rejected
        assert!(parse_gfx_create_texture(&p[..p.len() - 1]).is_err());
        assert_eq!(
            parse_gfx_destroy_texture(&payload_gfx_destroy_texture(9)).unwrap(),
            9
        );
        assert_eq!(
            parse_gfx_size_reply(&payload_gfx_size_reply(640, 480)).unwrap(),
            (640, 480)
        );
    }
}
