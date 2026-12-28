/* mandel: Mandelbrot viewer utility as a step-core (profiles core+gfx2d).
 *
 * State: center_x, center_y (f64), zoom (f64, horizontal span; starts 3.2: classic full view),
 * next_req, viewport size, redraw flag.  A 160x120 RGBA8 texture (handle 10)
 * is computed from smooth escape-time iteration (64 iter max) and uploaded
 * with EFF_GFX_CREATE_TEXTURE; frames draw it scaled (nearest) to the viewport
 * with a text overlay "MANDELBROT zoom=... center=...,...".
 *
 *   IN_BOOT    -> EFF_GFX_SIZE(req 1), render + CREATE_TEXTURE(req 2),
 *                 draw first frame.
 *   IN_IO_OK   -> GFX_SIZE reply: store viewport, mark a redraw pending.
 *   IN_TICK    -> no effects unless a redraw is pending (then one frame).
 *   IN_KEY     -> LEFT/RIGHT/UP/DOWN pan 0.1 of the span, '+' zoom x0.7,
 *                 '-' zoom x1.4: recompute texture + CREATE_TEXTURE (same
 *                 handle 10, monotonic req_id) + redraw frame.  'q' or ESC
 *                 emits EFF_EXIT(0).  Other keys are ignored.
 *
 * Double math only (no libm): f64 +,-,*,/ and a polynomial log2.
 */
#include "stepcore_gfx.h"

#define MD_W 160
#define MD_H 120
#define MD_SPAN_Y 0.75 /* 120/160 */
#define MD_TEX_HANDLE 10u
#define MD_MAGIC 0x4D444C31u /* "MDL1" */
#define MD_MAX_ITER 64
#define MD_ZOOM_MIN 1e-8
#define MD_ZOOM_MAX 8.0

static uint8_t in_buf[SC_GFX_IN_CAP];
static uint8_t state_buf[SC_GFX_STATE_CAP];
static uint8_t effects_buf[SC_GFX_EFF_CAP];
static sc_step_result_t result;

static uint8_t tex[MD_W * MD_H * 4];

/* Freestanding safety net: the optimizer may turn byte loops into memcpy/memset. */
void *memcpy(void *dst, const void *src, unsigned long n) {
    uint8_t *d = (uint8_t *)dst;
    const uint8_t *s = (const uint8_t *)src;
    unsigned long i;
    for (i = 0; i < n; i++) d[i] = s[i];
    return dst;
}

void *memset(void *dst, int c, unsigned long n) {
    uint8_t *d = (uint8_t *)dst;
    unsigned long i;
    for (i = 0; i < n; i++) d[i] = (uint8_t)c;
    return dst;
}

typedef struct __attribute__((packed)) {
    uint32_t magic;
    uint32_t next_req;
    uint32_t gfx_ok;
    uint32_t redraw_pending;
    uint32_t view_w;
    uint32_t view_h;
    uint32_t size_req;
    double cx;
    double cy;
    double zoom;
} md_state_t;

int sc_in_buf(void) { return (int)(uintptr_t)in_buf; }
int sc_state_buf(void) { return (int)(uintptr_t)state_buf; }

static uint32_t md_put_str(char *dst, const char *s) {
    uint32_t n = 0;
    while (s[n]) { dst[n] = s[n]; n++; }
    return n;
}

static void md_defaults(md_state_t *s) {
    s->magic = MD_MAGIC;
    s->next_req = 1;
    s->gfx_ok = 0;
    s->redraw_pending = 0;
    s->view_w = 640;
    s->view_h = 480;
    s->size_req = 0;
    s->cx = -0.65;
    s->cy = 0.0;
    s->zoom = 3.2;
}

/* --- tiny float helpers (no libm) --------------------------------------- */

static double md_from_bits(uint64_t bits) {
    uint8_t b[8];
    double v = 0.0;
    uint32_t i;
    sc_put_u64(b, bits);
    for (i = 0; i < 8; i++) ((uint8_t *)&v)[i] = b[i];
    return v;
}

static uint64_t md_to_bits(double v) {
    const uint8_t *b = (const uint8_t *)&v;
    uint8_t t[8];
    uint32_t i;
    for (i = 0; i < 8; i++) t[i] = b[i];
    return sc_get_u64(t);
}

/* log2(x) for x > 0 via exponent extraction + atanh series for the mantissa. */
static double md_log2(double x) {
    uint64_t bits;
    int e;
    double m, u, q, q2, ln;
    if (x <= 0.0) return -1000.0;
    bits = md_to_bits(x);
    e = (int)((bits >> 52) & 0x7ffu) - 1023;
    bits = (bits & 0x000fffffffffffffull) | 0x3ff0000000000000ull;
    m = md_from_bits(bits); /* in [1, 2) */
    u = (m - 1.0) / (m + 1.0);
    q2 = u * u;
    ln = 2.0 * u * (1.0 + q2 * (1.0 / 3.0 + q2 * (1.0 / 5.0 + q2 * (1.0 / 7.0))));
    return (double)e + ln * 1.4426950408889634;
}

/* Format v with `decimals` fractional digits (no libc). */
static uint32_t md_fmt_fixed(char *dst, double v, int decimals) {
    uint32_t p = 0;
    int i;
    uint64_t us = 1, total, ip, fp, div;
    double scale;
    if (v < 0.0) { dst[p++] = '-'; v = -v; }
    if (!(v < 1.0e9)) v = 1.0e9; /* clamp NaN/overflow */
    for (i = 0; i < decimals; i++) us *= 10;
    scale = (double)us;
    total = (uint64_t)(v * scale + 0.5);
    ip = total / us;
    fp = total - ip * us;
    if (ip > 0xffffffffull) ip = 0xffffffffull;
    p += sc_format_u32(dst + p, (uint32_t)ip);
    dst[p++] = '.';
    div = us / 10u;
    for (i = 0; i < decimals; i++) {
        uint32_t d = (uint32_t)(fp / div);
        if (d > 9u) d = 9u;
        dst[p++] = (char)('0' + d);
        fp -= (uint64_t)d * div;
        div /= 10u;
    }
    return p;
}

/* --- Mandelbrot ---------------------------------------------------------- */

/* Exact interior tests: main cardioid and period-2 bulb. */
static int md_in_set(double x, double y) {
    double xm = x - 0.25;
    double q = xm * xm + y * y;
    double xp = x + 1.0;
    if (q * (q + xm) <= 0.25 * y * y) return 1;
    if (xp * xp + y * y <= 0.0625) return 1;
    return 0;
}

static double md_tri(double x) {
    double f, d;
    if (x < 0.0) x = 0.0;
    f = x - (double)(int)x;
    d = f - 0.5;
    if (d < 0.0) d = -d;
    d = 1.0 - 2.0 * d;
    if (d < 0.0) d = 0.0;
    if (d > 1.0) d = 1.0;
    return d;
}

static void md_render(const md_state_t *s) {
    double span_x = s->zoom;
    double span_y = s->zoom * MD_SPAN_Y;
    double x0 = s->cx - 0.5 * span_x;
    double y0 = s->cy + 0.5 * span_y;
    double dx = span_x / (double)MD_W;
    double dy = span_y / (double)MD_H;
    int px, py;

    for (py = 0; py < MD_H; py++) {
        double cre_y = y0 - ((double)py + 0.5) * dy;
        for (px = 0; px < MD_W; px++) {
            double cre = x0 + ((double)px + 0.5) * dx;
            uint8_t *p = tex + (py * MD_W + px) * 4;
            double zx = 0.0, zy = 0.0;
            int iter;

            if (md_in_set(cre, cre_y)) {
                p[0] = 6; p[1] = 8; p[2] = 18; p[3] = 255;
                continue;
            }
            for (iter = 0; iter < MD_MAX_ITER; iter++) {
                double x2 = zx * zx;
                double y2 = zy * zy;
                double nx;
                if (x2 + y2 > 4.0) break;
                nx = x2 - y2 + cre;
                zy = 2.0 * zx * zy + cre_y;
                zx = nx;
            }
            if (iter >= MD_MAX_ITER) {
                p[0] = 6; p[1] = 8; p[2] = 18; p[3] = 255;
                continue;
            }
            {
                double z2 = zx * zx + zy * zy;
                double l1, l2, t, u, cyc, r, g, b, lum;
                if (z2 < 4.0) z2 = 4.0;
                l1 = 0.5 * md_log2(z2);
                l2 = md_log2(l1);
                t = (double)iter + 1.0 - l2;
                if (t < 0.0) t = 0.0;
                if (t > 64.0) t = 64.0;
                u = t / 64.0;
                cyc = t * 0.05555555555555555 + 0.20;
                r = md_tri(cyc);
                g = md_tri(cyc + 0.3333333333333333);
                b = md_tri(cyc + 0.6666666666666666);
                lum = 0.18 + 0.82 * u;
                r *= lum;
                g *= lum;
                b = (0.30 + 0.70 * b) * lum;
                p[0] = (uint8_t)(r * 255.0 + 0.5);
                p[1] = (uint8_t)(g * 255.0 + 0.5);
                p[2] = (uint8_t)(b * 255.0 + 0.5);
                p[3] = 255;
            }
        }
    }
}

static void md_draw(const md_state_t *s, sc_effects_t *w) {
    gfx_frame_t f;
    char line[128];
    uint32_t n = 0;

    gfx_frame_begin(&f, w);
    gfx_clear(&f, gfx_rgba(0, 0, 0, 255));

    gfx_sprite(&f, MD_TEX_HANDLE, 0, 0, 0, 0,
               0, 0, (int32_t)s->view_w, (int32_t)s->view_h, 0xffffffffu, 0);

    n += md_put_str(line + n, "MANDELBROT zoom=");
    n += md_fmt_fixed(line + n, s->zoom, 8);
    n += md_put_str(line + n, " center=");
    n += md_fmt_fixed(line + n, s->cx, 8);
    n += md_put_str(line + n, ",");
    n += md_fmt_fixed(line + n, s->cy, 8);
    gfx_text(&f, 8, 8, gfx_rgba(255, 255, 255, 255), 1, line, n);

    gfx_present(&f);
    gfx_frame_end(&f);
}

int step(int in_len, int state_len) {
    md_state_t s;
    sc_effects_t ew;
    sc_input_t in;

    gfx_state_load(state_buf, (uint32_t)state_len, &s, sizeof(s));
    if (s.magic != MD_MAGIC) md_defaults(&s);

    gfx_effects_begin(&ew, effects_buf, SC_GFX_EFF_CAP);
    ew.next_req = s.next_req ? s.next_req : 1u;

    in = gfx_input_parse(in_buf, (uint32_t)in_len);
    if (in.valid) {
        switch (in.kind) {
        case SC_IN_BOOT: {
            uint64_t profiles = gfx_in_boot_profiles(&in);
            s.gfx_ok = gfx_has_gfx2d(profiles) ? 1u : 0u;
            if (!s.gfx_ok) {
                gfx_log_str(&ew, 1, "gfx2d unavailable");
                break;
            }
            s.redraw_pending = 0;
            md_render(&s);
            s.size_req = sc_effects_next_req(&ew);
            gfx_eff_size(&ew, s.size_req);
            {
                uint32_t r_tex = sc_effects_next_req(&ew);
                gfx_eff_create_texture(&ew, MD_TEX_HANDLE, r_tex,
                                       (uint16_t)MD_W, (uint16_t)MD_H, tex);
            }
            md_draw(&s, &ew);
            break;
        }
        case SC_IN_TICK:
            if (s.gfx_ok && s.redraw_pending) {
                md_draw(&s, &ew);
                s.redraw_pending = 0;
            }
            break;
        case SC_IN_KEY: {
            uint32_t code = gfx_in_key_code(&in);
            int changed = 0;
            if (code == 0) break;
            if (code == SC_KEY_ESC || code == 'q') {
                sc_eff_exit(&ew, 0);
                break;
            }
            if (!s.gfx_ok) break;
            switch (code) {
            case SC_KEY_LEFT:
                s.cx -= 0.1 * s.zoom;
                changed = 1;
                break;
            case SC_KEY_RIGHT:
                s.cx += 0.1 * s.zoom;
                changed = 1;
                break;
            case SC_KEY_UP:
                s.cy += 0.1 * s.zoom * MD_SPAN_Y;
                changed = 1;
                break;
            case SC_KEY_DOWN:
                s.cy -= 0.1 * s.zoom * MD_SPAN_Y;
                changed = 1;
                break;
            case '+':
                s.zoom *= 0.7;
                changed = 1;
                break;
            case '-':
                s.zoom *= 1.4;
                changed = 1;
                break;
            default:
                break;
            }
            if (changed) {
                uint32_t r_tex;
                if (s.zoom < MD_ZOOM_MIN) s.zoom = MD_ZOOM_MIN;
                if (s.zoom > MD_ZOOM_MAX) s.zoom = MD_ZOOM_MAX;
                md_render(&s);
                r_tex = sc_effects_next_req(&ew);
                gfx_eff_create_texture(&ew, MD_TEX_HANDLE, r_tex,
                                       (uint16_t)MD_W, (uint16_t)MD_H, tex);
                s.redraw_pending = 0;
                md_draw(&s, &ew);
            }
            break;
        }
        case SC_IN_IO_OK:
            /* GFX_SIZE reply: w:u32, h:u32; texture replies are ignored. */
            if (s.gfx_ok && s.size_req != 0 && in.req_id == (uint64_t)s.size_req &&
                in.payload_len >= 8) {
                uint32_t vw = sc_get_u32(in.payload);
                uint32_t vh = sc_get_u32(in.payload + 4);
                if (vw >= 1 && vh >= 1) {
                    s.view_w = vw;
                    s.view_h = vh;
                    s.redraw_pending = 1;
                }
            }
            break;
        default:
            break;
        }
    }

    s.next_req = ew.next_req ? ew.next_req : 1u;
    gfx_state_save(state_buf, &s, sizeof(s));
    return gfx_result(&result, (uint32_t)sizeof(s), effects_buf,
                      gfx_effects_finish(&ew));
}
