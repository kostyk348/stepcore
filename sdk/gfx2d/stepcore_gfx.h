/* StepCore gfx2d SDK (docs/ABI.md sections 3, 6, 10).
 *
 * Header-only helpers for step-core modules that use the gfx2d profile:
 *   - effect encoding: LOG, EFF_GFX_CREATE_TEXTURE (async),
 *     EFF_GFX_DESTROY_TEXTURE (sync), EFF_GFX_SIZE (async) and
 *     EFF_GFX_FRAME (sync) with an incremental command-buffer builder;
 *   - input-frame accessors (kind/payload, key code, boot profiles, tick dt);
 *   - state-buffer load/save and the 16-byte step result record.
 *
 * No libc, no imports, no floating point required by this header.
 *
 * Shared buffer capacities used by the gfx2d apps:
 *   input 64 KiB, state 64 KiB, effects 256 KiB.
 */
#ifndef STEPCORE_GFX_H
#define STEPCORE_GFX_H

#include "stepcore_sdk.h"

/* Shared buffer capacities. */
#define SC_GFX_IN_CAP       65536u
#define SC_GFX_STATE_CAP    65536u
#define SC_GFX_EFF_CAP      262144u

/* gfx2d frame limits (docs/ABI.md section 10.1). */
#define SC_GFX_FRAME_CAP    262144u
#define SC_GFX_CMD_MAX      4096u

/* gfx2d effect kinds (docs/ABI.md section 3). */
#define SC_GFX_EFF_FRAME           15
#define SC_GFX_EFF_CREATE_TEXTURE  18
#define SC_GFX_EFF_DESTROY_TEXTURE 19
#define SC_GFX_EFF_SIZE            20

/* GFX_FRAME opcodes (docs/ABI.md section 10.1). */
#define SC_GFX_OP_CLEAR   1
#define SC_GFX_OP_RECT    2
#define SC_GFX_OP_SPRITE  3
#define SC_GFX_OP_TEXT    4
#define SC_GFX_OP_PRESENT 5

/* gfx2d texture format (docs/ABI.md section 10.2). */
#define SC_GFX_FMT_RGBA8  1

/* Key codes (docs/ABI.md section 2). */
#define SC_KEY_ESC       0x110000u
#define SC_KEY_ENTER     0x110001u
#define SC_KEY_BACKSPACE 0x110002u
#define SC_KEY_TAB       0x110003u
#define SC_KEY_UP        0x110004u
#define SC_KEY_DOWN      0x110005u
#define SC_KEY_LEFT      0x110006u
#define SC_KEY_RIGHT     0x110007u

/* Sprite flags (GFX_SPRITE). */
#define SC_GFX_SPRITE_TINT 1u

/* Colors: u32 little-endian = R | G<<8 | B<<16 | A<<24 (alpha 255 opaque). */
static inline uint32_t gfx_rgba(uint8_t r, uint8_t g, uint8_t b, uint8_t a) {
    return (uint32_t)r | ((uint32_t)g << 8) | ((uint32_t)b << 16) |
           ((uint32_t)a << 24);
}

/* --- Input frame helpers ------------------------------------------------ */

static inline sc_input_t gfx_input_parse(const uint8_t *in_buf, uint32_t in_len) {
    return sc_input_parse(in_buf, in_len);
}

static inline uint64_t gfx_in_boot_profiles(const sc_input_t *in) {
    if (!in->valid || in->kind != SC_IN_BOOT || in->payload_len < 12u) return 0;
    return sc_get_u64(in->payload + 4); /* abi_major:u16, abi_minor:u16, profiles:u64 */
}

static inline int gfx_has_gfx2d(uint64_t profiles) {
    return (profiles & SC_PROFILE_GFX2D) != 0;
}

static inline uint32_t gfx_in_tick_dt(const sc_input_t *in) {
    if (!in->valid || in->kind != SC_IN_TICK || in->payload_len < 4u) return 0;
    return sc_get_u32(in->payload);
}

static inline uint64_t gfx_in_tick_now(const sc_input_t *in) {
    if (!in->valid || in->kind != SC_IN_TICK || in->payload_len < 12u) return 0;
    return sc_get_u64(in->payload + 4);
}

static inline uint32_t gfx_in_key_code(const sc_input_t *in) {
    if (!in->valid || in->kind != SC_IN_KEY || in->payload_len < 4u) return 0;
    return sc_get_u32(in->payload);
}

static inline uint32_t gfx_in_io_err_code(const sc_input_t *in) {
    if (!in->valid || in->kind != SC_IN_IO_ERR || in->payload_len < 4u) return 0;
    return sc_get_u32(in->payload);
}

/* --- State-buffer accessors -------------------------------------------- */

/* Copy up to state_len bytes into dst, zero-filling the remainder. */
static inline void gfx_state_load(const uint8_t *state_buf, uint32_t state_len,
                                  void *dst, uint32_t n) {
    uint8_t *d = (uint8_t *)dst;
    uint32_t i;
    for (i = 0; i < n; i++)
        d[i] = (i < state_len) ? state_buf[i] : 0u;
}

static inline void gfx_state_save(uint8_t *state_buf, const void *src, uint32_t n) {
    const uint8_t *s = (const uint8_t *)src;
    uint32_t i;
    for (i = 0; i < n; i++) state_buf[i] = s[i];
}

/* Scalar little-endian helpers for raw state buffers. */
static inline uint32_t gfx_get_u32(const uint8_t *p) { return sc_get_u32(p); }
static inline void gfx_put_u32(uint8_t *p, uint32_t v) { sc_put_u32(p, v); }

/* IEEE-754 f64 in wasm is little-endian; these copy the 8 byte pattern. */
static inline double gfx_get_f64(const uint8_t *p) {
    uint8_t tmp[8];
    double v = 0.0;
    uint32_t i;
    sc_put_u64(tmp, sc_get_u64(p));
    for (i = 0; i < 8; i++) ((uint8_t *)&v)[i] = tmp[i];
    return v;
}

static inline void gfx_put_f64(uint8_t *p, double v) {
    const uint8_t *b = (const uint8_t *)&v;
    uint32_t i;
    for (i = 0; i < 8; i++) p[i] = b[i];
}

/* --- Effects stream helpers --------------------------------------------- */

static inline void gfx_effects_begin(sc_effects_t *w, uint8_t *buf, uint32_t cap) {
    sc_effects_init(w, buf, cap);
}

static inline uint32_t gfx_effects_finish(sc_effects_t *w) {
    return sc_eff_finish(w);
}

static inline int gfx_log(sc_effects_t *w, uint8_t level,
                          const char *msg, uint32_t msg_len) {
    return sc_eff_log(w, level, msg, msg_len);
}

static inline int gfx_log_str(sc_effects_t *w, uint8_t level, const char *msg) {
    return sc_eff_log(w, level, msg, sc_str_len(msg));
}

/* Async EFF_GFX_CREATE_TEXTURE (req_id != 0; 0 allocates the next one).
 * Payload: handle:u32, w:u16, h:u16, fmt:u8 (=1 RGBA8), 3 reserved zero bytes,
 * then w*h*4 RGBA8 pixel bytes. */
static inline int gfx_eff_create_texture(sc_effects_t *w, uint32_t handle,
                                         uint32_t req_id, uint16_t tw, uint16_t th,
                                         const uint8_t *rgba) {
    uint8_t *p;
    uint32_t plen, npix, i;
    if (tw == 0 || th == 0 || handle == 0 || !rgba) return 0;
    npix = (uint32_t)tw * (uint32_t)th * 4u;
    plen = 12u + npix;
    if (req_id == 0) req_id = sc_effects_next_req(w);
    p = sc_eff_begin(w, SC_GFX_EFF_CREATE_TEXTURE, (uint64_t)req_id, plen);
    if (!p) return 0;
    sc_put_u32(p, handle);
    sc_put_u16(p + 4, tw);
    sc_put_u16(p + 6, th);
    p[8] = (uint8_t)SC_GFX_FMT_RGBA8;
    p[9] = 0;
    p[10] = 0;
    p[11] = 0;
    for (i = 0; i < npix; i++) p[12u + i] = rgba[i];
    return 1;
}

/* Sync EFF_GFX_DESTROY_TEXTURE (req_id = 0), payload handle:u32. */
static inline int gfx_eff_destroy_texture(sc_effects_t *w, uint32_t handle) {
    uint8_t *p = sc_eff_begin(w, SC_GFX_EFF_DESTROY_TEXTURE, 0, 4);
    if (!p) return 0;
    sc_put_u32(p, handle);
    return 1;
}

/* Async EFF_GFX_SIZE (req_id != 0; 0 allocates the next one), empty payload.
 * Reply: IN_IO_OK with w:u32, h:u32. */
static inline int gfx_eff_size(sc_effects_t *w, uint32_t req_id) {
    if (req_id == 0) req_id = sc_effects_next_req(w);
    return sc_eff_begin(w, SC_GFX_EFF_SIZE, (uint64_t)req_id, 0) != 0;
}

/* --- EFF_GFX_FRAME command builder -------------------------------------- *
 *
 * Usage:
 *   gfx_frame_begin(&f, &ew);
 *   gfx_clear(&f, gfx_rgba(0, 0, 0, 255));
 *   gfx_rect(&f, x, y, w, h, color);
 *   gfx_sprite(&f, tex, sx, sy, sw, sh, dx, dy, dw, dh, tint, flags);
 *   gfx_text(&f, x, y, color, scale, "hi", 2);
 *   gfx_present(&f);
 *   gfx_frame_end(&f);
 *
 * Commands are appended directly to the effects stream after a reserved
 * EFF_GFX_FRAME header.  frame_end writes cmd_count and patches the payload
 * length; if the frame overflowed the buffer or the command budget it is
 * rolled back and the step simply produces no frame.
 */
typedef struct gfx_frame {
    sc_effects_t *w;
    uint32_t start;    /* offset of the EFF_GFX_FRAME effect header */
    uint32_t payload;  /* offset of [cmd_count:u32] */
    uint32_t cmds;
    int active;
    int overflow;
} gfx_frame_t;

static inline void gfx_frame_begin(gfx_frame_t *f, sc_effects_t *w) {
    uint8_t *p;
    f->w = w;
    f->start = 0;
    f->payload = 0;
    f->cmds = 0;
    f->active = 0;
    f->overflow = 0;
    if (w->overflow) { f->overflow = 1; return; }
    if (w->cap < SC_STEP_FRAME_HDR + 4u || w->cap - w->pos < SC_STEP_FRAME_HDR + 4u) {
        f->overflow = 1;
        return;
    }
    f->start = w->pos;
    p = sc_eff_begin(w, SC_GFX_EFF_FRAME, 0, 4);
    if (!p) { f->overflow = 1; return; }
    f->payload = f->start + SC_STEP_FRAME_HDR;
    f->active = 1;
    sc_put_u32(p, 0); /* cmd_count placeholder */
}

/* Reserve one command [op:u16][flags:u16][len:u32][payload:len]; returns the
 * payload pointer or NULL on overflow/budget exhaustion. */
static inline uint8_t *gfx_cmd_begin(gfx_frame_t *f, uint16_t op, uint32_t len) {
    sc_effects_t *w;
    uint32_t start;
    if (!f->active || f->overflow) return 0;
    w = f->w;
    if (w->overflow) { f->overflow = 1; return 0; }
    if (f->cmds >= SC_GFX_CMD_MAX) { f->overflow = 1; return 0; }
    start = w->pos;
    if (w->cap - start < 8u + len) { f->overflow = 1; return 0; }
    if ((start - f->payload) + 8u + len > SC_GFX_FRAME_CAP) {
        f->overflow = 1;
        return 0;
    }
    sc_put_u16(w->buf + start, op);
    sc_put_u16(w->buf + start + 2, 0);
    sc_put_u32(w->buf + start + 4, len);
    w->pos = start + 8u + len;
    f->cmds++;
    return w->buf + start + 8u;
}

/* Close the frame: write cmd_count, patch the effect payload length, and on
 * overflow roll the effect header back out of the stream. */
static inline int gfx_frame_end(gfx_frame_t *f) {
    sc_effects_t *w = f->w;
    if (!f->active) return 0;
    f->active = 0;
    if (f->overflow) {
        w->pos = f->start;
        if (w->count > 0) w->count--;
        return 0;
    }
    sc_put_u32(w->buf + f->payload, f->cmds);
    sc_put_u32(w->buf + f->payload - 4, w->pos - f->payload);
    return 1;
}

/* GFX_CLEAR: fill the framebuffer. */
static inline int gfx_clear(gfx_frame_t *f, uint32_t rgba) {
    uint8_t *p = gfx_cmd_begin(f, SC_GFX_OP_CLEAR, 4);
    if (!p) return 0;
    sc_put_u32(p, rgba);
    return 1;
}

/* GFX_RECT: filled rect, alpha-blended. */
static inline int gfx_rect(gfx_frame_t *f, int32_t x, int32_t y,
                           int32_t w, int32_t h, uint32_t color) {
    uint8_t *p = gfx_cmd_begin(f, SC_GFX_OP_RECT, 20);
    if (!p) return 0;
    sc_put_u32(p, (uint32_t)x);
    sc_put_u32(p + 4, (uint32_t)y);
    sc_put_u32(p + 8, (uint32_t)w);
    sc_put_u32(p + 12, (uint32_t)h);
    sc_put_u32(p + 16, color);
    return 1;
}

/* GFX_SPRITE: src_w==0 || src_h==0 means the whole texture; nearest scaling;
 * flags & 1 multiplies RGB by tint; source alpha is blended over destination. */
static inline int gfx_sprite(gfx_frame_t *f, uint32_t tex,
                             int32_t sx, int32_t sy, int32_t sw, int32_t sh,
                             int32_t dx, int32_t dy, int32_t dw, int32_t dh,
                             uint32_t tint, uint32_t flags) {
    uint8_t *p = gfx_cmd_begin(f, SC_GFX_OP_SPRITE, 44);
    if (!p) return 0;
    sc_put_u32(p, tex);
    sc_put_u32(p + 4, (uint32_t)sx);
    sc_put_u32(p + 8, (uint32_t)sy);
    sc_put_u32(p + 12, (uint32_t)sw);
    sc_put_u32(p + 16, (uint32_t)sh);
    sc_put_u32(p + 20, (uint32_t)dx);
    sc_put_u32(p + 24, (uint32_t)dy);
    sc_put_u32(p + 28, (uint32_t)dw);
    sc_put_u32(p + 32, (uint32_t)dh);
    sc_put_u32(p + 36, tint);
    sc_put_u32(p + 40, flags);
    return 1;
}

/* GFX_TEXT: built-in 8x16 font, scale clamped 1..16, alpha-blended. */
static inline int gfx_text(gfx_frame_t *f, int32_t x, int32_t y,
                           uint32_t color, int32_t scale,
                           const char *utf8, uint32_t len) {
    uint8_t *p;
    uint32_t i;
    if (len > 0xffffffffu - 20u) return 0;
    p = gfx_cmd_begin(f, SC_GFX_OP_TEXT, 20u + len);
    if (!p) return 0;
    sc_put_u32(p, (uint32_t)x);
    sc_put_u32(p + 4, (uint32_t)y);
    sc_put_u32(p + 8, color);
    sc_put_u32(p + 12, (uint32_t)scale);
    sc_put_u32(p + 16, len);
    for (i = 0; i < len; i++) p[20u + i] = (uint8_t)utf8[i];
    return 1;
}

static inline int gfx_text_str(gfx_frame_t *f, int32_t x, int32_t y,
                               uint32_t color, int32_t scale, const char *utf8) {
    return gfx_text(f, x, y, color, scale, utf8, sc_str_len(utf8));
}

/* GFX_PRESENT: empty payload. */
static inline int gfx_present(gfx_frame_t *f) {
    return gfx_cmd_begin(f, SC_GFX_OP_PRESENT, 0) != 0;
}

/* --- Step result record -------------------------------------------------- */

/* Fill the 16-byte record [new_state_len][eff_ptr][eff_len][reserved] and
 * return its pointer, ready to be returned from step(). */
static inline int gfx_result(sc_step_result_t *r, uint32_t new_state_len,
                             const uint8_t *effects_buf, uint32_t effects_len) {
    r->new_state_len = new_state_len;
    r->effects_ptr = (uint32_t)(uintptr_t)effects_buf;
    r->effects_len = effects_len;
    r->reserved = 0;
    return (int)(uintptr_t)r;
}

#endif /* STEPCORE_GFX_H */
