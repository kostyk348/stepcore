/* sc98_host.c — a minimal StepCore host for Windows 98 SE (x86, 32-bit, GDI).
 *
 * StepCore's pitch is "one portable module format, thin hosts everywhere".
 * This is the retro host: a step-core module transpiled to C by `stepcore aot`
 * (wasm -> C) is compiled together with this file into one 32-bit PE that runs
 * on Windows 98: the interpreter is not needed on the machine at all, because
 * the wasm->C translation happened once, on a modern box.
 *
 * What is implemented (subset of ABI 1.0, docs/ABI.md):
 *   - IN_BOOT / IN_TICK / IN_KEY / IN_TEXT / IN_IO_OK / IN_IO_ERR frames
 *   - effects: LOG, EXIT, GFX_FRAME (clear/rect/sprite/text/present),
 *     GFX_CREATE_TEXTURE (RGBA8 + RGB565), GFX_DESTROY_TEXTURE, GFX_SIZE,
 *     answer-async protocol (replies are delivered back as input frames)
 *   - gfx2d software renderer in C ported 1:1 from crates/stepcore-gfx
 *     (same integer blend, same font asset -> byte-identical pixels)
 *   - GDI front end: StretchDIBits of a 640x480 RGB buffer, 60 Hz WM_TIMER,
 *     keyboard (printable via WM_CHAR, special keys via WM_KEYDOWN)
 *   - --selftest <script> <out.bmp>: no window, run a script file
 *     (`tick N` / `key NAME` / `txt ...`), write the framebuffer as 24-bit BMP,
 *     so the C host can be diffed pixel-for-pixel against the Rust runtime.
 *
 * Not implemented here (next phase): POSIX personality (syscall gate, fibers,
 * file sandbox), trace/replay, PNG output, high-DPI, mouse.
 */
#include <windows.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "aot_decl.h"
#include "font_data.h"

#ifndef SC_APP_NAME
#define SC_APP_NAME "app"
#endif
#ifndef SC_MEM_BYTES
#define SC_MEM_BYTES 8388608ull
#endif
#ifndef SC_STEP_US
#define SC_STEP_US 16000u
#endif

#define FB_W 640
#define FB_H 480
#define FB_BYTES ((size_t)FB_W * FB_H * 4)
#define MAX_TEX 16
#define PEND_CAP 64
#define STATE_CAP 65536
#define IN_CAP 65536
#define PROFILES_HEX 3ull /* core | gfx2d */

/* Key codes (docs/ABI.md section 2). */
#define KEY_ESC 0x110000u
#define KEY_ENTER 0x110001u
#define KEY_BACKSPACE 0x110002u
#define KEY_TAB 0x110003u
#define KEY_UP 0x110004u
#define KEY_DOWN 0x110005u
#define KEY_LEFT 0x110006u
#define KEY_RIGHT 0x110007u
#define KEY_DEL 0x110008u
#define KEY_HOME 0x110009u
#define KEY_END 0x11000Au
#define KEY_PGUP 0x11000Bu
#define KEY_PGDN 0x11000Cu

static uint8_t fb[FB_BYTES];
static uint8_t front[FB_BYTES];
static int frames_presented = 0;

struct texture {
    int used;
    uint32_t handle;
    int w;
    int h;
    uint8_t* rgba;
};
static struct texture texs[MAX_TEX];

struct pend {
    uint16_t kind;
    uint16_t flags;
    uint64_t req;
    uint32_t len;
    uint8_t* payload; /* malloc'd copy (IN_IO_OK replies up to 60000 bytes) */
};
static struct pend pendq[PEND_CAP];
static int pend_head = 0, pend_tail = 0;

static void* g_rt = NULL;
static int g_done = 0, g_faulted = 0, g_exit_code = 0;
static uint32_t g_state_len = 0;
static uint32_t g_in_off = 0, g_state_off = 0;
static const char* g_trap = "";

static uint16_t rd16(const uint8_t* p) {
    return (uint16_t)(p[0] | ((uint16_t)p[1] << 8));
}
static uint32_t rd32(const uint8_t* p) {
    return (uint32_t)p[0] | ((uint32_t)p[1] << 8) | ((uint32_t)p[2] << 16) |
           ((uint32_t)p[3] << 24);
}
static void wr16(uint8_t* p, uint16_t v) {
    p[0] = (uint8_t)v;
    p[1] = (uint8_t)(v >> 8);
}
static void wr32(uint8_t* p, uint32_t v) {
    p[0] = (uint8_t)v;
    p[1] = (uint8_t)(v >> 8);
    p[2] = (uint8_t)(v >> 16);
    p[3] = (uint8_t)(v >> 24);
}
static void wr64(uint8_t* p, uint64_t v) {
    int i;
    for (i = 0; i < 8; i++) p[i] = (uint8_t)(v >> (8 * i));
}

/* ---------------------------------------------------------------- renderer */
static int64_t max64(int64_t a, int64_t b) { return a > b ? a : b; }
static int64_t min64(int64_t a, int64_t b) { return a < b ? a : b; }

static void blend_px(int64_t x, int64_t y, const uint8_t src[4]) {
    uint32_t sa;
    size_t idx;
    int c;
    if (x < 0 || y < 0 || x >= FB_W || y >= FB_H) return;
    sa = src[3];
    if (sa == 0) return;
    idx = ((size_t)y * FB_W + (size_t)x) * 4;
    if (sa == 255) {
        fb[idx] = src[0];
        fb[idx + 1] = src[1];
        fb[idx + 2] = src[2];
        fb[idx + 3] = 255;
        return;
    }
    for (c = 0; c < 3; c++) {
        uint32_t s = src[c], d = fb[idx + c];
        fb[idx + c] = (uint8_t)((s * sa + d * (255 - sa) + 127) / 255);
    }
    fb[idx + 3] = 255;
}

static void fill_rect(int64_t x, int64_t y, int64_t w, int64_t h,
                      const uint8_t src[4]) {
    int64_t x0, y0, x1, y1, px, py;
    if (w <= 0 || h <= 0) return;
    x0 = max64(x, 0);
    y0 = max64(y, 0);
    x1 = min64(x + w, FB_W);
    y1 = min64(y + h, FB_H);
    for (py = y0; py < y1; py++)
        for (px = x0; px < x1; px++) blend_px(px, py, src);
}

static void draw_text(int64_t x, int64_t y, const uint8_t color[4], int64_t scale,
                      const uint8_t* text, uint32_t len) {
    int64_t cell_h = 16 * scale;
    int64_t start_x = x, pen_x = x;
    uint32_t i;
    if (scale < 1) scale = 1;
    if (scale > 16) scale = 16;
    cell_h = 16 * scale;
    for (i = 0; i < len; i++) {
        unsigned b = text[i];
        int gi, gx, gy, dx, dy;
        const uint8_t* glyph;
        if (b == '\n') {
            pen_x = start_x;
            y += cell_h;
            continue;
        }
        gi = (b >= 32 && b <= 126) ? (int)(b - 32) : (int)('?' - 32);
        glyph = SC_FONT + gi * 16;
        for (gy = 0; gy < 16; gy++) {
            unsigned row = glyph[gy];
            if (row == 0) continue;
            for (gx = 0; gx < 8; gx++) {
                if (!(row & (1u << (7 - gx)))) continue;
                for (dy = 0; dy < scale; dy++)
                    for (dx = 0; dx < scale; dx++)
                        blend_px(pen_x + (int64_t)gx * scale + dx,
                                 y + (int64_t)gy * scale + dy, color);
            }
        }
        pen_x += 8 * scale;
    }
}

static void draw_sprite(const uint8_t* pl) {
    uint32_t th;
    int64_t src_x, src_y, src_w, src_h, dst_x, dst_y, dst_w, dst_h;
    uint32_t tint_u, flags;
    uint8_t tint[4];
    struct texture* t = NULL;
    int64_t sx0, sy0, sw, sh, dx0, dy0, dx1, dy1, px, py;
    int tinted, i, k;
    th = rd32(pl);
    src_x = (int32_t)rd32(pl + 4);
    src_y = (int32_t)rd32(pl + 8);
    src_w = (int32_t)rd32(pl + 12);
    src_h = (int32_t)rd32(pl + 16);
    dst_x = (int32_t)rd32(pl + 20);
    dst_y = (int32_t)rd32(pl + 24);
    dst_w = (int32_t)rd32(pl + 28);
    dst_h = (int32_t)rd32(pl + 32);
    tint_u = rd32(pl + 36);
    flags = rd32(pl + 40);
    tint[0] = (uint8_t)tint_u;
    tint[1] = (uint8_t)(tint_u >> 8);
    tint[2] = (uint8_t)(tint_u >> 16);
    tint[3] = (uint8_t)(tint_u >> 24);
    for (i = 0; i < MAX_TEX; i++)
        if (texs[i].used && texs[i].handle == th) {
            t = &texs[i];
            break;
        }
    if (!t) return;
    {
        int64_t tw = t->w, thh = t->h;
        if (src_w == 0 || src_h == 0) {
            sx0 = 0;
            sy0 = 0;
            sw = tw;
            sh = thh;
        } else {
            int64_t x0 = src_x < 0 ? 0 : (src_x > tw ? tw : src_x);
            int64_t y0 = src_y < 0 ? 0 : (src_y > thh ? thh : src_y);
            int64_t x1 = src_x + src_w, y1 = src_y + src_h;
            if (x1 < 0) x1 = 0;
            if (x1 > tw) x1 = tw;
            if (y1 < 0) y1 = 0;
            if (y1 > thh) y1 = thh;
            sx0 = x0;
            sy0 = y0;
            sw = x1 - x0;
            sh = y1 - y0;
            if (sw < 0) sw = 0;
            if (sh < 0) sh = 0;
        }
    }
    if (sw <= 0 || sh <= 0 || dst_w <= 0 || dst_h <= 0) return;
    dx0 = max64(dst_x, 0);
    dy0 = max64(dst_y, 0);
    dx1 = min64(dst_x + dst_w, FB_W);
    dy1 = min64(dst_y + dst_h, FB_H);
    if (dx1 <= dx0 || dy1 <= dy0) return;
    tinted = (flags & 1u) != 0;
    for (py = dy0; py < dy1; py++) {
        int64_t ry = py - dst_y;
        int64_t sy = sy0 + ry * sh / dst_h;
        if (sy < sy0) sy = sy0;
        if (sy > sy0 + sh - 1) sy = sy0 + sh - 1;
        for (px = dx0; px < dx1; px++) {
            int64_t rx = px - dst_x;
            int64_t sx = sx0 + rx * sw / dst_w;
            uint8_t c[4];
            size_t idx;
            if (sx < sx0) sx = sx0;
            if (sx > sx0 + sw - 1) sx = sx0 + sw - 1;
            idx = ((size_t)sy * (size_t)t->w + (size_t)sx) * 4;
            c[0] = t->rgba[idx];
            c[1] = t->rgba[idx + 1];
            c[2] = t->rgba[idx + 2];
            c[3] = t->rgba[idx + 3];
            if (tinted) {
                for (k = 0; k < 4; k++)
                    c[k] = (uint8_t)(((uint32_t)c[k] * tint[k] + 127) / 255);
            }
            if (c[3] != 0) blend_px(px, py, c);
        }
    }
}

/* ---- GFX_MESH (gfx2d v1.1, ADR 0005): C port of crates/stepcore-gfx/src/mesh.rs.
 * Integer 24.8 arithmetic, identical rounding -> same pixels as the Rust renderer. */
typedef struct {
    int64_t x, y, u, v, c[4];
} mesh_v;
static int64_t mcross(int64_t ax, int64_t ay, int64_t bx, int64_t by, int64_t px,
                      int64_t py) {
    return (bx - ax) * (py - ay) - (by - ay) * (px - ax);
}
static int mtl(int64_t ax, int64_t ay, int64_t bx, int64_t by) {
    return ay > by || (ay == by && ax > bx);
}
static int64_t mfdiv(int64_t a, int64_t b) {
    return a >= 0 ? a / b : -((-a + b - 1) / b);
}
static int64_t mclamp(int64_t v, int64_t lo, int64_t hi) {
    return v < lo ? lo : (v > hi ? hi : v);
}
static void mload(const uint8_t* pl, int i, mesh_v* o) {
    const uint8_t* p = pl + (size_t)i * 20;
    int64_t lim = (int64_t)1 << 24;
    uint32_t col;
    o->x = mclamp((int32_t)rd32(p), -lim, lim);
    o->y = mclamp((int32_t)rd32(p + 4), -lim, lim);
    o->u = mclamp((int32_t)rd32(p + 8), -lim, lim);
    o->v = mclamp((int32_t)rd32(p + 12), -lim, lim);
    col = rd32(p + 16);
    o->c[0] = col & 0xFF;
    o->c[1] = (col >> 8) & 0xFF;
    o->c[2] = (col >> 16) & 0xFF;
    o->c[3] = (col >> 24) & 0xFF;
}
static void mspan(int64_t u, int64_t dim, int64_t* a, int64_t* b, int64_t* f) {
    int64_t t = u - 128, i0 = mfdiv(t, 256);
    *f = t - i0 * 256;
    *a = mclamp(i0, 0, dim - 1);
    *b = mclamp(i0 + 1, 0, dim - 1);
}
static void mblend(int px, int py, const int64_t c[4], int premul) {
    size_t idx = ((size_t)py * FB_W + (size_t)px) * 4;
    int64_t sa = c[3];
    int k;
    if (sa == 0) return;
    if (premul) {
        for (k = 0; k < 3; k++) {
            int64_t d = fb[idx + k];
            int64_t out = c[k] + (d * (255 - sa) + 127) / 255;
            fb[idx + k] = (uint8_t)mclamp(out, 0, 255);
        }
    } else if (sa == 255) {
        for (k = 0; k < 3; k++) fb[idx + k] = (uint8_t)mclamp(c[k], 0, 255);
    } else {
        for (k = 0; k < 3; k++) {
            int64_t d = fb[idx + k];
            int64_t out = (c[k] * sa + d * (255 - sa) + 127) / 255;
            fb[idx + k] = (uint8_t)mclamp(out, 0, 255);
        }
    }
    fb[idx + 3] = 255;
}
static void mdraw_tri(mesh_v a, mesh_v b, mesh_v c, const struct texture* tex, int64_t cx0,
                      int64_t cy0, int64_t cx1, int64_t cy1, int premul) {
    int64_t area = mcross(a.x, a.y, b.x, b.y, c.x, c.y);
    int64_t minx, maxx, miny, maxy, px0, px1, py0, py1, px, py;
    int tlab, tlbc, tlca;
    if (area == 0) return;
    if (area < 0) {
        mesh_v t = b;
        b = c;
        c = t;
        area = -area;
    }
    minx = a.x < b.x ? (a.x < c.x ? a.x : c.x) : (b.x < c.x ? b.x : c.x);
    maxx = a.x > b.x ? (a.x > c.x ? a.x : c.x) : (b.x > c.x ? b.x : c.x);
    miny = a.y < b.y ? (a.y < c.y ? a.y : c.y) : (b.y < c.y ? b.y : c.y);
    maxy = a.y > b.y ? (a.y > c.y ? a.y : c.y) : (b.y > c.y ? b.y : c.y);
    px0 = mfdiv(minx, 256) > cx0 ? mfdiv(minx, 256) : cx0;
    px1 = (-mfdiv(-maxx, 256)) < cx1 ? (-mfdiv(-maxx, 256)) : cx1;
    py0 = mfdiv(miny, 256) > cy0 ? mfdiv(miny, 256) : cy0;
    py1 = (-mfdiv(-maxy, 256)) < cy1 ? (-mfdiv(-maxy, 256)) : cy1;
    if (px1 <= px0 || py1 <= py0) return;
    tlab = mtl(a.x, a.y, b.x, b.y);
    tlbc = mtl(b.x, b.y, c.x, c.y);
    tlca = mtl(c.x, c.y, a.x, a.y);
    for (py = py0; py < py1; py++) {
        int64_t sy = py * 256 + 128;
        for (px = px0; px < px1; px++) {
            int64_t sx = px * 256 + 128, w0, w1, w2, bw0, bw1, bw2, col[4];
            int k;
            w0 = mcross(b.x, b.y, c.x, c.y, sx, sy);
            if (w0 < 0 || (w0 == 0 && !tlbc)) continue;
            w1 = mcross(c.x, c.y, a.x, a.y, sx, sy);
            if (w1 < 0 || (w1 == 0 && !tlca)) continue;
            w2 = mcross(a.x, a.y, b.x, b.y, sx, sy);
            if (w2 < 0 || (w2 == 0 && !tlab)) continue;
            bw0 = (w0 << 16) / area;
            bw1 = (w1 << 16) / area;
            bw2 = (w2 << 16) / area;
            for (k = 0; k < 4; k++)
                col[k] = (a.c[k] * bw0 + b.c[k] * bw1 + c.c[k] * bw2 + 32768) >> 16;
            if (tex) {
                int64_t u = (a.u * bw0 + b.u * bw1 + c.u * bw2 + 32768) >> 16;
                int64_t v = (a.v * bw0 + b.v * bw1 + c.v * bw2 + 32768) >> 16;
                int64_t x0, x1, fx, y0, y1, fy, w;
                x0 = x1 = fx = y0 = y1 = fy = 0;
                w = tex->w;
                mspan(u, tex->w, &x0, &x1, &fx);
                mspan(v, tex->h, &y0, &y1, &fy);
                for (k = 0; k < 4; k++) {
                    int64_t t00 = tex->rgba[((size_t)y0 * w + x0) * 4 + k];
                    int64_t t10 = tex->rgba[((size_t)y0 * w + x1) * 4 + k];
                    int64_t t01 = tex->rgba[((size_t)y1 * w + x0) * 4 + k];
                    int64_t t11 = tex->rgba[((size_t)y1 * w + x1) * 4 + k];
                    int64_t top = t00 * (256 - fx) + t10 * fx;
                    int64_t bot = t01 * (256 - fx) + t11 * fx;
                    int64_t val = (top * (256 - fy) + bot * fy + 32768) >> 16;
                    col[k] = (val * col[k] + 127) / 255;
                }
            }
            for (k = 0; k < 4; k++) col[k] = mclamp(col[k], 0, 255);
            mblend((int)px, (int)py, col, premul);
        }
    }
}
static void mesh_draw(const uint8_t* pl, uint32_t len, uint16_t flags) {
    uint32_t th, vcount, i;
    int64_t cx0, cy0, cx1, cy1;
    const struct texture* tex = NULL;
    int premul;
    if (len < 24) return;
    th = rd32(pl);
    vcount = rd32(pl + 20);
    if (vcount < 3 || vcount % 3 != 0 || vcount > 13104 ||
        (uint64_t)len != 24u + (uint64_t)vcount * 20u)
        return;
    if (th != 0) {
        int k;
        for (k = 0; k < MAX_TEX; k++)
            if (texs[k].used && texs[k].handle == th) {
                tex = &texs[k];
                break;
            }
        if (!tex) return;
    }
    cx0 = mclamp((int32_t)rd32(pl + 4), 0, FB_W);
    cy0 = mclamp((int32_t)rd32(pl + 8), 0, FB_H);
    cx1 = mclamp((int32_t)rd32(pl + 4) + (int32_t)rd32(pl + 12), 0, FB_W);
    cy1 = mclamp((int32_t)rd32(pl + 8) + (int32_t)rd32(pl + 16), 0, FB_H);
    premul = (flags & 1) != 0;
    for (i = 0; i + 2 < vcount; i += 3) {
        mesh_v a, b, c;
        mload(pl + 24, (int)i, &a);
        mload(pl + 24, (int)(i + 1), &b);
        mload(pl + 24, (int)(i + 2), &c);
        mdraw_tri(a, b, c, tex, cx0, cy0, cx1, cy1, premul);
    }
}

static void gfx_frame(const uint8_t* p, uint32_t len) {
    uint32_t count, pos, i;
    if (len < 4) return;
    count = rd32(p);
    pos = 4;
    for (i = 0; i < count; i++) {
        uint16_t op;
        uint16_t cflags;
        uint32_t clen;
        const uint8_t* pl;
        if ((uint64_t)pos + 8 > len) return;
        op = rd16(p + pos);
        cflags = rd16(p + pos + 2);
        clen = rd32(p + pos + 4);
        pos += 8;
        if ((uint64_t)pos + clen > len) return;
        pl = p + pos;
        pos += clen;
        switch (op) {
        case 1: { /* GfxClear: r,g,b,a bytes -> blend over everything */
            if (clen < 4) break;
            fill_rect(0, 0, FB_W, FB_H, pl);
            break;
        }
        case 2: { /* GfxRect: x,y,w,h i32, color u32 */
            uint32_t col;
            uint8_t c[4];
            if (clen < 20) break;
            col = rd32(pl + 16);
            c[0] = (uint8_t)col;
            c[1] = (uint8_t)(col >> 8);
            c[2] = (uint8_t)(col >> 16);
            c[3] = (uint8_t)(col >> 24);
            fill_rect((int32_t)rd32(pl), (int32_t)rd32(pl + 4),
                      (int32_t)rd32(pl + 8), (int32_t)rd32(pl + 12), c);
            break;
        }
        case 3: /* GfxSprite */
            if (clen >= 44) draw_sprite(pl);
            break;
        case 4: { /* GfxText: x,y i32, color u32, scale i32, len u32, utf8 */
            uint32_t col, tlen;
            uint8_t c[4];
            if (clen < 20) break;
            col = rd32(pl + 8);
            tlen = rd32(pl + 16);
            if ((uint64_t)20 + tlen > clen) break;
            c[0] = (uint8_t)col;
            c[1] = (uint8_t)(col >> 8);
            c[2] = (uint8_t)(col >> 16);
            c[3] = (uint8_t)(col >> 24);
            draw_text((int32_t)rd32(pl), (int32_t)rd32(pl + 4), c,
                      (int32_t)rd32(pl + 12), pl + 20, tlen);
            break;
        }
        case 5: /* GfxPresent */
            memcpy(front, fb, FB_BYTES);
            frames_presented++;
            break;
        case 6: /* GfxMesh: textured triangle list (gfx2d v1.1) */
            mesh_draw(pl, clen, cflags);
            break;
        default:
            break;
        }
    }
}

/* ----------------------------------------------------------------- effects */
static void pend_push(uint16_t kind, uint64_t req, const uint8_t* payload,
                      uint32_t len) {
    struct pend* e;
    if (pend_tail - pend_head >= PEND_CAP) {
        printf("[host] pending replies overflow, dropping one\n");
        return;
    }
    e = &pendq[pend_tail % PEND_CAP];
    e->kind = kind;
    e->flags = 0;
    e->req = req;
    e->len = len;
    e->payload = len ? (uint8_t*)malloc(len) : NULL;
    if (e->payload) memcpy(e->payload, payload, len);
    pend_tail++;
}

static void pend_err(uint64_t req, uint32_t code, const char* msg) {
    printf("[host] error reply req=%llu code=%u: %s\n", (unsigned long long)req, code, msg);
    uint8_t ep[48];
    uint32_t ml = (uint32_t)strlen(msg);
    if (ml > 40) ml = 40;
    wr32(ep, code);
    memcpy(ep + 4, msg, ml);
    pend_push(8 /* IN_IO_ERR */, req, ep, 4 + ml);
}

/* EFF_FS_READ reply: the file is opened relative to the current directory.
 * At most 60000 bytes per call (STEP_IN_CAP = 65536 minus the frame header);
 * a short/empty reply is the module's EOF. */
static void fs_read_reply(uint64_t req, const char* path, uint64_t off, uint32_t want) {
    FILE* f;
    long sz;
    uint32_t cap = want > 60000 ? 60000 : want;
    uint8_t* buf;
    size_t n;
    f = fopen(path, "rb");
    if (!f) {
        pend_err(req, 4 /* NOT_FOUND */, "fs_read: cannot open");
        return;
    }
    if (fseek(f, 0, SEEK_END) != 0) {
        fclose(f);
        pend_err(req, 5 /* IO */, "fs_read: seek");
        return;
    }
    sz = ftell(f);
    if (sz < 0) sz = 0;
    if (off >= (uint64_t)sz || cap == 0) {
        fclose(f);
        pend_push(7 /* IN_IO_OK */, req, NULL, 0);
        return;
    }
    if (fseek(f, (long)off, SEEK_SET) != 0) {
        fclose(f);
        pend_err(req, 5 /* IO */, "fs_read: seek");
        return;
    }
    buf = (uint8_t*)malloc(cap);
    if (!buf) {
        fclose(f);
        pend_err(req, 1, "fs_read: oom");
        return;
    }
    n = fread(buf, 1, cap, f);
    fclose(f);
    pend_push(7 /* IN_IO_OK */, req, buf, (uint32_t)n);
    free(buf);
}

static void create_texture(const uint8_t* pl, uint32_t plen, uint64_t req) {
    uint32_t handle;
    int w, h, slot = -1, i;
    unsigned fmt;
    size_t np;
    uint8_t* rgba = NULL;
    if (plen < 12) {
        pend_err(req, 6, "bad texture payload");
        return;
    }
    handle = rd32(pl);
    w = rd16(pl + 4);
    h = rd16(pl + 6);
    fmt = pl[8];
    if (handle == 0 || w < 1 || h < 1 || w > 1024 || h > 1024 ||
        (fmt != 1 && fmt != 2)) {
        pend_err(req, 6, "bad texture args");
        return;
    }
    np = (size_t)w * (size_t)h;
    if (pl[9] || pl[10] || pl[11] || (uint64_t)plen != 12u + np * (fmt == 1 ? 4u : 2u)) {
        pend_err(req, 6, "bad texture pixel length");
        return;
    }
    for (i = 0; i < MAX_TEX; i++)
        if (texs[i].used && texs[i].handle == handle) {
            slot = i;
            break;
        }
    if (slot < 0)
        for (i = 0; i < MAX_TEX; i++)
            if (!texs[i].used) {
                slot = i;
                break;
            }
    if (slot < 0) {
        pend_err(req, 1, "texture table full");
        return;
    }
    rgba = (uint8_t*)malloc(np * 4);
    if (!rgba) {
        pend_err(req, 1, "out of memory");
        return;
    }
    if (fmt == 1) {
        memcpy(rgba, pl + 12, np * 4);
    } else {
        size_t k;
        for (k = 0; k < np; k++) {
            uint16_t v = rd16(pl + 12 + k * 2);
            uint32_t r5 = (v >> 11) & 0x1Fu, g6 = (v >> 5) & 0x3Fu,
                     b5 = v & 0x1Fu;
            rgba[k * 4] = (uint8_t)((r5 << 3) | (r5 >> 2));
            rgba[k * 4 + 1] = (uint8_t)((g6 << 2) | (g6 >> 4));
            rgba[k * 4 + 2] = (uint8_t)((b5 << 3) | (b5 >> 2));
            rgba[k * 4 + 3] = 255;
        }
    }
    if (texs[slot].used) free(texs[slot].rgba);
    texs[slot].used = 1;
    texs[slot].handle = handle;
    texs[slot].w = w;
    texs[slot].h = h;
    texs[slot].rgba = rgba;
    pend_push(7 /* IN_IO_OK */, req, NULL, 0);
}

static void handle_effects(uint32_t eff_ptr, uint32_t eff_len) {
    const uint8_t* mem = sc_mem_ptr(g_rt);
    const uint8_t* p;
    uint32_t pos, count, i;
    if (eff_len < 4) return;
    p = mem + eff_ptr;
    count = rd32(p);
    pos = 4;
    for (i = 0; i < count && !g_faulted; i++) {
        uint16_t kind, flags;
        uint64_t req;
        uint32_t plen;
        const uint8_t* pl;
        if ((uint64_t)pos + 16 > eff_len) {
            g_faulted = 1;
            g_trap = "E-ABI: truncated effect header";
            return;
        }
        kind = rd16(p + pos);
        flags = rd16(p + pos + 2);
        req = 0;
        {
            int k;
            for (k = 7; k >= 0; k--) req = (req << 8) | p[pos + 4 + k];
        }
        plen = rd32(p + pos + 12);
        pos += 16;
        if ((uint64_t)pos + plen > eff_len) {
            g_faulted = 1;
            g_trap = "E-ABI: effect payload exceeds stream";
            return;
        }
        pl = p + pos;
        pos += plen;
        switch (kind) {
        case 1: /* EFF_LOG: level:u8, msg */
            if (plen >= 1)
                printf("[log:%u] %.*s\n", (unsigned)pl[0], (int)(plen - 1),
                       (const char*)(pl + 1));
            break;
        case 2: { /* EFF_FS_READ: path_len:u16, path, offset:u64, len:u32 */
            uint32_t pn;
            char path[260];
            uint64_t off = 0;
            uint32_t want;
            int bi;
            if (plen < 2) {
                pend_err(req, 6, "fs_read: short");
                break;
            }
            pn = rd16(pl);
            if (plen != 2 + pn + 12 || pn >= sizeof path) {
                pend_err(req, 6, "fs_read: bad payload");
                break;
            }
            memcpy(path, pl + 2, pn);
            path[pn] = 0;
            for (bi = 0; bi < 8; bi++)
                off |= ((uint64_t)pl[2 + pn + bi]) << (8 * bi);
            want = rd32(pl + 2 + pn + 8);
            fs_read_reply(req, path, off, want);
            break;
        }
        case 11: /* EFF_EXIT: code:i32 */
            if (plen >= 4) g_exit_code = (int)rd32(pl);
            g_done = 1;
            break;
        case 15: /* EFF_GFX_FRAME */
            gfx_frame(pl, plen);
            break;
        case 18: /* EFF_GFX_CREATE_TEXTURE */
            create_texture(pl, plen, req);
            break;
        case 19: /* EFF_GFX_DESTROY_TEXTURE */
            if (plen >= 4) {
                uint32_t hd = rd32(pl);
                int i2;
                for (i2 = 0; i2 < MAX_TEX; i2++)
                    if (texs[i2].used && texs[i2].handle == hd) {
                        free(texs[i2].rgba);
                        texs[i2].used = 0;
                    }
            }
            break;
        case 20: { /* EFF_GFX_SIZE -> IN_IO_OK w:u32,h:u32 */
            uint8_t rp[8];
            wr32(rp, FB_W);
            wr32(rp + 4, FB_H);
            pend_push(7, req, rp, 8);
            break;
        }
        default:
            if (req != 0)
                pend_err(req, 6, "unsupported effect");
            else
                printf("[host] unsupported sync effect %u\n", (unsigned)kind);
            break;
        }
    }
}

/* ------------------------------------------------------------ step machine */
static void deliver_frame(uint16_t kind, uint16_t flags, uint64_t req,
                          const uint8_t* payload, uint32_t plen) {
    uint8_t* mem;
    uint32_t flen, res, new_sl, eff_ptr, eff_len;
    uint64_t io[16];
    int rc, k;
    if (g_done || g_faulted) return;
    flen = 16 + plen;
    if (flen > IN_CAP) {
        g_faulted = 1;
        g_trap = "input frame exceeds IN_CAP";
        return;
    }
    mem = sc_mem_ptr(g_rt);
    wr16(mem + g_in_off, kind);
    wr16(mem + g_in_off + 2, flags);
    wr64(mem + g_in_off + 4, req);
    wr32(mem + g_in_off + 12, plen);
    if (plen) memcpy(mem + g_in_off + 16, payload, plen);
    memset(io, 0, sizeof io);
    io[0] = flen;
    io[1] = g_state_len;
    rc = sc_exp_step(g_rt, io);
    if (rc != 0) {
        g_faulted = 1;
        g_trap = sc_trap_msg(g_rt);
        return;
    }
    res = (uint32_t)io[0];
    if ((uint64_t)res + 16 > sc_mem_len(g_rt)) {
        g_faulted = 1;
        g_trap = "E-ABI: result record out of bounds";
        return;
    }
    new_sl = rd32(mem + res);
    eff_ptr = rd32(mem + res + 4);
    eff_len = rd32(mem + res + 8);
    if (new_sl > STATE_CAP || (uint64_t)eff_ptr + eff_len > sc_mem_len(g_rt)) {
        g_faulted = 1;
        g_trap = "E-ABI: result record out of range";
        return;
    }
    g_state_len = new_sl;
    handle_effects(eff_ptr, eff_len);
    (void)k;
}

static void run_frame(uint16_t kind, uint16_t flags, uint64_t req,
                      const uint8_t* payload, uint32_t plen) {
    deliver_frame(kind, flags, req, payload, plen);
    while (!g_done && !g_faulted && pend_head != pend_tail) {
        struct pend e = pendq[pend_head % PEND_CAP];
        pendq[pend_head % PEND_CAP].payload = NULL;
        pend_head++;
        deliver_frame(e.kind, e.flags, e.req, e.payload, e.len);
        free(e.payload);
    }
}

static void frame_boot(void) {
    uint8_t p[24];
    wr16(p, 1);
    wr16(p + 2, 0);
    wr64(p + 4, PROFILES_HEX);
    wr64(p + 12, (uint64_t)SC_MEM_BYTES);
    wr32(p + 20, (uint32_t)SC_STEP_US);
    run_frame(1 /* IN_BOOT */, 0, 0, p, 24);
}

static uint64_t g_now = 0;
static void frame_tick(uint32_t dt) {
    uint8_t p[12];
    g_now += dt;
    wr32(p, dt);
    wr64(p + 4, g_now);
    run_frame(2 /* IN_TICK */, 0, 0, p, 12);
}
static void frame_key(uint32_t code, uint32_t mods) {
    uint8_t p[8];
    wr32(p, code);
    wr32(p + 4, mods);
    run_frame(3 /* IN_KEY */, 0, 0, p, 8);
}
static void frame_text(const char* s) {
    run_frame(4 /* IN_TEXT */, 0, 0, (const uint8_t*)s, (uint32_t)strlen(s));
}

static int host_init(void) {
    uint64_t io[16];
    g_rt = sc_create();
    if (!g_rt) {
        printf("[host] sc_create failed\n");
        return 0;
    }
    memset(io, 0, sizeof io);
    sc_exp_sc_in_buf(g_rt, io);
    g_in_off = (uint32_t)io[0];
    memset(io, 0, sizeof io);
    sc_exp_sc_state_buf(g_rt, io);
    g_state_off = (uint32_t)io[0];
    return 1;
}

/* ------------------------------------------------------------- script/BMP */
static uint32_t key_from_name(const char* name, int* ok) {
    static const struct { const char* n; uint32_t c; } tab[] = {
        {"esc", KEY_ESC},       {"enter", KEY_ENTER},
        {"return", KEY_ENTER},  {"backspace", KEY_BACKSPACE},
        {"tab", KEY_TAB},       {"up", KEY_UP},
        {"down", KEY_DOWN},     {"left", KEY_LEFT},
        {"right", KEY_RIGHT},   {"del", KEY_DEL},
        {"home", KEY_HOME},     {"end", KEY_END},
        {"pgup", KEY_PGUP},     {"pgdn", KEY_PGDN},
        {"space", ' '},
    };
    size_t i;
    *ok = 1;
    for (i = 0; i < sizeof tab / sizeof tab[0]; i++)
        if (strcmp(name, tab[i].n) == 0) return tab[i].c;
    if (name[0] && !name[1]) return (uint32_t)(unsigned char)name[0];
    *ok = 0;
    return 0;
}

static int run_script(const char* path) {
    FILE* f = fopen(path, "rb");
    char line[512];
    if (!f) {
        printf("[host] cannot open script %s\n", path);
        return 0;
    }
    frame_boot();
    while (fgets(line, sizeof line, f) && !g_done && !g_faulted) {
        char* nl;
        size_t l = strlen(line);
        while (l > 0 && (line[l - 1] == '\n' || line[l - 1] == '\r')) {
            line[l - 1] = 0;
            l--;
        }
        if (l == 0) continue;
        if (strncmp(line, "tick ", 5) == 0) {
            frame_tick((uint32_t)strtoul(line + 5, NULL, 10));
        } else if (strncmp(line, "key ", 4) == 0) {
            int ok;
            char* name = line + 4;
            while (*name == ' ') name++;
            nl = strchr(name, ' ');
            if (nl) *nl = 0;
            {
                uint32_t c = key_from_name(name, &ok);
                if (ok)
                    frame_key(c, 0);
                else
                    printf("[host] unknown key '%s'\n", name);
            }
        } else if (strncmp(line, "txt ", 4) == 0) {
            frame_text(line + 4);
        } else {
            printf("[host] unknown script line: %s\n", line);
        }
    }
    fclose(f);
    return 1;
}

static int write_bmp(const char* path, const uint8_t* rgba, int w, int h) {
    int stride = (w * 3 + 3) & ~3;
    int y, x, pad;
    uint8_t hdr[54];
    FILE* f = fopen(path, "wb");
    if (!f) {
        printf("[host] cannot write %s\n", path);
        return 0;
    }
    memset(hdr, 0, sizeof hdr);
    {
        uint32_t fsize = 54u + (uint32_t)stride * (uint32_t)h;
        hdr[0] = 'B';
        hdr[1] = 'M';
        wr32(hdr + 2, fsize);
        wr32(hdr + 10, 54);
        wr32(hdr + 14, 40);
        wr32(hdr + 18, (uint32_t)w);
        wr32(hdr + 22, (uint32_t)h);
        wr16(hdr + 26, 1);
        wr16(hdr + 28, 24);
        wr32(hdr + 34, (uint32_t)stride * (uint32_t)h);
    }
    fwrite(hdr, 1, 54, f);
    for (y = h - 1; y >= 0; y--) {
        for (x = 0; x < w; x++) {
            const uint8_t* p = rgba + ((size_t)y * w + x) * 4;
            uint8_t b[3];
            b[0] = p[2];
            b[1] = p[1];
            b[2] = p[0];
            fwrite(b, 1, 3, f);
        }
        pad = stride - w * 3;
        while (pad-- > 0) fputc(0, f);
    }
    fclose(f);
    return 1;
}

/* ------------------------------------------------------------- GDI window */
static HWND g_hwnd = NULL;
static int g_windowed = 0;
static DWORD g_last_tick = 0;
static DWORD g_start_ms = 0;
static DWORD g_run_ms = 0;

static LRESULT CALLBACK wnd_proc(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp) {
    switch (msg) {
    case WM_TIMER:
        if (!g_done && !g_faulted) {
            DWORD now = GetTickCount();
            DWORD dt = now - g_last_tick;
            if (dt >= 16) {
                g_last_tick = now;
                if (dt > 100) dt = 16;
                frame_tick((uint32_t)dt);
                InvalidateRect(hwnd, NULL, FALSE);
            }
        }
        if (g_done || g_faulted) PostQuitMessage(0);
        if (g_run_ms && GetTickCount() - g_start_ms >= g_run_ms) PostQuitMessage(0);
        return 0;
    case WM_CHAR: {
        unsigned c = (unsigned)wp;
        if (c >= 32 && c <= 126 && !g_done && !g_faulted) frame_key(c, 0);
        return 0;
    }
    case WM_KEYDOWN: {
        uint32_t code = 0;
        switch (wp) {
        case VK_ESCAPE: code = KEY_ESC; break;
        case VK_RETURN: code = KEY_ENTER; break;
        case VK_BACK: code = KEY_BACKSPACE; break;
        case VK_TAB: code = KEY_TAB; break;
        case VK_UP: code = KEY_UP; break;
        case VK_DOWN: code = KEY_DOWN; break;
        case VK_LEFT: code = KEY_LEFT; break;
        case VK_RIGHT: code = KEY_RIGHT; break;
        case VK_DELETE: code = KEY_DEL; break;
        case VK_HOME: code = KEY_HOME; break;
        case VK_END: code = KEY_END; break;
        case VK_PRIOR: code = KEY_PGUP; break;
        case VK_NEXT: code = KEY_PGDN; break;
        default: break;
        }
        if (code && !g_done && !g_faulted) frame_key(code, 0);
        return 0;
    }
    case WM_PAINT: {
        PAINTSTRUCT ps;
        HDC hdc = BeginPaint(hwnd, &ps);
        HDC mem = CreateCompatibleDC(hdc);
        HBITMAP bmp;
        BITMAPINFO bi;
        void* bits = NULL;
        int y;
        memset(&bi, 0, sizeof bi);
        bi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
        bi.bmiHeader.biWidth = FB_W;
        bi.bmiHeader.biHeight = -FB_H; /* top-down */
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        bi.bmiHeader.biCompression = BI_RGB;
        bmp = CreateDIBSection(mem, &bi, DIB_RGB_COLORS, &bits, NULL, 0);
        if (bmp && bits) {
            uint8_t* d = (uint8_t*)bits;
            size_t i;
            for (i = 0; i < (size_t)FB_W * FB_H; i++) {
                d[i * 4] = front[i * 4 + 2];
                d[i * 4 + 1] = front[i * 4 + 1];
                d[i * 4 + 2] = front[i * 4];
                d[i * 4 + 3] = 0;
            }
            SelectObject(mem, bmp);
            BitBlt(hdc, 0, 0, FB_W, FB_H, mem, 0, 0, SRCCOPY);
            DeleteObject(bmp);
        }
        DeleteDC(mem);
        EndPaint(hwnd, &ps);
        (void)y;
        return 0;
    }
    case WM_CLOSE:
        DestroyWindow(hwnd);
        return 0;
    case WM_DESTROY:
        PostQuitMessage(0);
        return 0;
    default:
        return DefWindowProcA(hwnd, msg, wp, lp);
    }
}

static int run_windowed(void) {
    WNDCLASSA wc;
    RECT rc;
    RECT wr;
    MSG msg;
    memset(&wc, 0, sizeof wc);
    wc.lpfnWndProc = wnd_proc;
    wc.hInstance = GetModuleHandleA(NULL);
    wc.hCursor = LoadCursorA(NULL, (LPCSTR)IDC_ARROW);
    wc.hbrBackground = (HBRUSH)GetStockObject(BLACK_BRUSH);
    wc.lpszClassName = "StepCore98Wnd";
    if (!RegisterClassA(&wc)) {
        printf("[host] RegisterClass failed\n");
        return 0;
    }
    rc.left = 0;
    rc.top = 0;
    rc.right = FB_W;
    rc.bottom = FB_H;
    AdjustWindowRect(&rc, WS_OVERLAPPEDWINDOW, FALSE);
    g_hwnd = CreateWindowExA(0, "StepCore98Wnd", "StepCore 98 - " SC_APP_NAME,
                             WS_OVERLAPPEDWINDOW | WS_VISIBLE, CW_USEDEFAULT,
                             CW_USEDEFAULT, rc.right - rc.left,
                             rc.bottom - rc.top, NULL, NULL,
                             GetModuleHandleA(NULL), NULL);
    if (!g_hwnd) {
        printf("[host] CreateWindow failed\n");
        return 0;
    }
    frame_boot();
    g_last_tick = GetTickCount();
    g_start_ms = g_last_tick;
    SetTimer(g_hwnd, 1, 16, NULL);
    ShowWindow(g_hwnd, SW_SHOW);
    UpdateWindow(g_hwnd);
    g_windowed = 1;
    while (GetMessageA(&msg, NULL, 0, 0) > 0) {
        TranslateMessage(&msg);
        DispatchMessageA(&msg);
    }
    (void)wr;
    return 1;
}

#ifdef SC_GUI
/* GUI-subsystem build (-mwindows): no console window; the game window only. */
int WINAPI WinMain(HINSTANCE hInst, HINSTANCE hPrev, LPSTR cmdLine, int nShow) {
    (void)hInst; (void)hPrev; (void)cmdLine; (void)nShow;
    if (!host_init()) return 2;
    run_windowed();
    sc_destroy(g_rt);
    return g_faulted || (g_exit_code != 0) ? 3 : 0;
}
#else
int main(int argc, char** argv) {
    int rc = 0;
    if (argc >= 4 && strcmp(argv[1], "--selftest") == 0) {
        if (!host_init()) return 2;
        if (!run_script(argv[2])) return 2;
        printf("frames=%d state_len=%lu exit=%d fault=%d trap=%s\n",
               frames_presented, (unsigned long)g_state_len, g_exit_code,
               g_faulted, g_trap);
        if (!write_bmp(argv[3], fb, FB_W, FB_H)) return 2;
        rc = g_faulted || (g_exit_code != 0) ? 3 : 0;
    } else {
        if (argc >= 3 && strcmp(argv[1], "--run-ms") == 0)
            g_run_ms = (DWORD)strtoul(argv[2], NULL, 10);
        if (!host_init()) return 2;
        run_windowed();
        printf("frames=%d state_len=%lu exit=%d fault=%d trap=%s\n",
               frames_presented, (unsigned long)g_state_len, g_exit_code,
               g_faulted, g_trap);
        rc = g_faulted || (g_exit_code != 0) ? 3 : 0;
    }
    sc_destroy(g_rt);
    return rc;
}
#endif
