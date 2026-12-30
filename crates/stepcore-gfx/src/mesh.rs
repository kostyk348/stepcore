//! `GFX_MESH` rasteriser (gfx2d v1.1, ADR 0005): textured triangle lists.
//!
//! Integer-only on 24.8 fixed-point coordinates so the Rust renderer and the
//! Windows 98 C host produce bit-identical pixels:
//!
//! - pixel centres at `(px*256 + 128, py*256 + 128)`;
//! - barycentric weights `w*65536 / area` (i64, area > 0 after winding fix);
//! - top-left fill rule (`A.y > B.y || (A.y == B.y && A.x > B.x)`): shared
//!   edges are filled exactly once;
//! - vertex colour = `(c0*bw0 + c1*bw1 + c2*bw2 + 32768) >> 16`;
//! - texture: bilinear, 8-bit weights, clamp-to-edge, texel coordinates
//!   interpolated the same way, then `texel * colour = (t*c + 127) / 255`;
//! - `MESH_FLAG_PREMUL`: `dst = src + dst*(255 - a)/255` (src already
//!   premultiplied, alpha becomes 255); otherwise source-over like `blend_px`.

use crate::{Framebuffer, Texture};
use stepcore_abi::gfx::{mesh_vertex, MESH_VERTEX};

#[derive(Clone, Copy)]
struct V {
    x: i64,
    y: i64,
    u: i64,
    v: i64,
    c: [i64; 4],
}

/// Load one vertex; coordinates are clamped to ±2^24 (65536 px / texels in
/// 24.8 fixed point) so the cross products below cannot overflow i64.
fn load(verts: &[u8], i: usize) -> V {
    let m = mesh_vertex(verts, i);
    let cl = |v: i32| (v as i64).clamp(-(1 << 24), 1 << 24);
    V {
        x: cl(m.x),
        y: cl(m.y),
        u: cl(m.u),
        v: cl(m.v),
        c: [
            (m.color & 0xFF) as i64,
            ((m.color >> 8) & 0xFF) as i64,
            ((m.color >> 16) & 0xFF) as i64,
            ((m.color >> 24) & 0xFF) as i64,
        ],
    }
}

#[inline]
fn cross(ax: i64, ay: i64, bx: i64, by: i64, px: i64, py: i64) -> i64 {
    (bx - ax) * (py - ay) - (by - ay) * (px - ax)
}

#[inline]
fn is_top_left(ax: i64, ay: i64, bx: i64, by: i64) -> bool {
    ay > by || (ay == by && ax > bx)
}

/// Floor division by a positive divisor (C: implement the same way, not `>>`).
fn fdiv(a: i64, b: i64) -> i64 {
    if a >= 0 {
        a / b
    } else {
        -((-a + b - 1) / b)
    }
}

/// Bilinear span for one axis: returns (texel index 0, texel index 1, weight).
fn span(u: i64, dim: i64) -> (i64, i64, i64) {
    let t = u - 128; // half a texel
    let i0 = fdiv(t, 256);
    let f = t - i0 * 256; // 0..=255
    let a = i0.clamp(0, dim - 1);
    let b = (i0 + 1).clamp(0, dim - 1);
    (a, b, f)
}

fn blend(fb: &mut Framebuffer, px: i64, py: i64, c: [i64; 4], premul: bool) {
    let idx = ((py as usize) * fb.width as usize + px as usize) * 4;
    let sa = c[3];
    if sa == 0 {
        return;
    }
    if premul {
        for k in 0..3 {
            let d = fb.rgba[idx + k] as i64;
            let out = c[k] + (d * (255 - sa) + 127) / 255;
            fb.rgba[idx + k] = out.clamp(0, 255) as u8;
        }
    } else if sa == 255 {
        for k in 0..3 {
            fb.rgba[idx + k] = c[k].clamp(0, 255) as u8;
        }
    } else {
        for k in 0..3 {
            let d = fb.rgba[idx + k] as i64;
            let out = (c[k] * sa + d * (255 - sa) + 127) / 255;
            fb.rgba[idx + k] = out.clamp(0, 255) as u8;
        }
    }
    fb.rgba[idx + 3] = 255;
}

/// Draw all triangles of a validated `GFX_MESH` payload.
/// `clip` is already intersected with the framebuffer: `(x0, y0, x1, y1)` px.
pub(crate) fn draw(
    fb: &mut Framebuffer,
    tex: Option<&Texture>,
    clip: (i64, i64, i64, i64),
    verts: &[u8],
    premul: bool,
) {
    let (cx0, cy0, cx1, cy1) = clip;
    if cx1 <= cx0 || cy1 <= cy0 {
        return;
    }
    let n = verts.len() / MESH_VERTEX;
    let mut t = 0usize;
    while t + 2 < n {
        let mut a = load(verts, t);
        let mut b = load(verts, t + 1);
        let mut c = load(verts, t + 2);
        t += 3;
        let mut area = cross(a.x, a.y, b.x, b.y, c.x, c.y);
        if area == 0 {
            continue;
        }
        if area < 0 {
            std::mem::swap(&mut b, &mut c);
            area = -area;
        }
        let minx = a.x.min(b.x).min(c.x);
        let maxx = a.x.max(b.x).max(c.x);
        let miny = a.y.min(b.y).min(c.y);
        let maxy = a.y.max(b.y).max(c.y);
        let px0 = fdiv(minx, 256).max(cx0);
        let px1 = (-fdiv(-maxx, 256)).min(cx1);
        let py0 = fdiv(miny, 256).max(cy0);
        let py1 = (-fdiv(-maxy, 256)).min(cy1);
        if px1 <= px0 || py1 <= py0 {
            continue;
        }
        let tl_ab = is_top_left(a.x, a.y, b.x, b.y);
        let tl_bc = is_top_left(b.x, b.y, c.x, c.y);
        let tl_ca = is_top_left(c.x, c.y, a.x, a.y);
        for py in py0..py1 {
            let sy = py * 256 + 128;
            for px in px0..px1 {
                let sx = px * 256 + 128;
                // w0 opposite a (edge b->c), w1 opposite b (edge c->a), w2 opposite c (edge a->b)
                let w0 = cross(b.x, b.y, c.x, c.y, sx, sy);
                if w0 < 0 || (w0 == 0 && !tl_bc) {
                    continue;
                }
                let w1 = cross(c.x, c.y, a.x, a.y, sx, sy);
                if w1 < 0 || (w1 == 0 && !tl_ca) {
                    continue;
                }
                let w2 = cross(a.x, a.y, b.x, b.y, sx, sy);
                if w2 < 0 || (w2 == 0 && !tl_ab) {
                    continue;
                }
                let bw0 = (w0 << 16) / area;
                let bw1 = (w1 << 16) / area;
                let bw2 = (w2 << 16) / area;
                let mut col = [0i64; 4];
                for k in 0..4 {
                    col[k] = (a.c[k] * bw0 + b.c[k] * bw1 + c.c[k] * bw2 + 32768) >> 16;
                }
                if let Some(tx) = tex {
                    let u = (a.u * bw0 + b.u * bw1 + c.u * bw2 + 32768) >> 16;
                    let v = (a.v * bw0 + b.v * bw1 + c.v * bw2 + 32768) >> 16;
                    let (x0, x1, fx) = span(u, tx.w as i64);
                    let (y0, y1, fy) = span(v, tx.h as i64);
                    let w = tx.w as usize;
                    for k in 0..4 {
                        let at = |x: i64, y: i64| -> i64 {
                            tx.rgba[((y as usize) * w + x as usize) * 4 + k] as i64
                        };
                        let top = at(x0, y0) * (256 - fx) + at(x1, y0) * fx;
                        let bot = at(x0, y1) * (256 - fx) + at(x1, y1) * fx;
                        let val = (top * (256 - fy) + bot * fy + 32768) >> 16;
                        col[k] = (val * col[k] + 127) / 255;
                    }
                }
                for k in 0..4 {
                    col[k] = col[k].clamp(0, 255);
                }
                blend(fb, px, py, col, premul);
            }
        }
    }
}
