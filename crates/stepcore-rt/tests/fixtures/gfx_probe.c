/* gfx_probe.c — step-core fixture for gfx2d runtime tests (docs/ABI.md §10).
 * IN_TEXT commands:
 *   "size"        -> EFF_GFX_SIZE (async)
 *   "upload"      -> EFF_GFX_CREATE_TEXTURE handle 1, 2x2 RGBA (async)
 *   "upload-big"  -> EFF_GFX_CREATE_TEXTURE handle 2, 1025x1 RGBA (async; denied by host)
 *   "frame"       -> EFF_GFX_FRAME: clear, rect, sprite(tex 1, whole), text "hi", present
 *   "bad-frame"   -> EFF_GFX_FRAME with unknown op 99 (E-ABI fault expected)
 *   "bad-create"  -> EFF_GFX_CREATE_TEXTURE whose pixel count does not match (E-ABI fault)
 *   "destroy"     -> EFF_GFX_DESTROY_TEXTURE handle 1
 * Replies are logged like effects_probe.c ("ok req=N len=M" / "err req=N code=C").
 */
#include <stdint.h>

#define IN_TEXT 4
#define IN_IO_OK 7
#define IN_IO_ERR 8

#define EFF_LOG 1
#define EFF_GFX_FRAME 15
#define EFF_GFX_CREATE_TEXTURE 18
#define EFF_GFX_DESTROY_TEXTURE 19
#define EFF_GFX_SIZE 20

static uint8_t in_buf[65536];
static uint8_t state_buf[65536];
static uint8_t eff_buf[262144];
static uint32_t res[4];

static uint32_t eff_len = 4;
static uint32_t eff_count = 0;

static void put_u16(uint8_t *p, uint16_t v) { p[0] = (uint8_t)v; p[1] = (uint8_t)(v >> 8); }
static void put_u32(uint8_t *p, uint32_t v) {
    p[0] = (uint8_t)v; p[1] = (uint8_t)(v >> 8);
    p[2] = (uint8_t)(v >> 16); p[3] = (uint8_t)(v >> 24);
}
static void put_u64(uint8_t *p, uint64_t v) {
    for (int i = 0; i < 8; i++) p[i] = (uint8_t)(v >> (8 * i));
}
static void copy(uint8_t *d, const uint8_t *s, uint32_t n) {
    for (uint32_t i = 0; i < n; i++) d[i] = s[i];
}
static int starts_with(const uint8_t *p, uint32_t n, const char *pfx) {
    uint32_t i = 0;
    while (pfx[i]) {
        if (i >= n || p[i] != (uint8_t)pfx[i]) return 0;
        i++;
    }
    return 1;
}

static int emit(uint16_t kind, uint64_t req, const uint8_t *payload, uint32_t plen) {
    uint32_t need = 16 + plen;
    if (eff_len + need > sizeof(eff_buf)) return 0;
    uint8_t *f = eff_buf + eff_len;
    put_u16(f, kind);
    put_u16(f + 2, 0);
    put_u64(f + 4, req);
    put_u32(f + 12, plen);
    copy(f + 16, payload, plen);
    eff_len += need;
    eff_count++;
    return 1;
}

static void emit_log(const char *msg) {
    uint8_t p[256];
    uint32_t n = 0;
    while (msg[n] && n < 200) n++;
    p[0] = 1;
    copy(p + 1, (const uint8_t *)msg, n);
    emit(EFF_LOG, 0, p, n + 1);
}

static void emit_log_num(const char *prefix, uint64_t v, const char *mid, uint64_t w, uint8_t lvl) {
    uint8_t p[200];
    uint32_t n = 0;
    p[n++] = lvl;
    for (const char *s = prefix; *s; s++) p[n++] = (uint8_t)*s;
    char d[24];
    int k = 0;
    if (v == 0) d[k++] = '0';
    while (v > 0) { d[k++] = (char)('0' + (v % 10)); v /= 10; }
    while (k > 0) p[n++] = (uint8_t)d[--k];
    for (const char *s = mid; *s; s++) p[n++] = (uint8_t)*s;
    k = 0;
    if (w == 0) d[k++] = '0';
    while (w > 0) { d[k++] = (char)('0' + (w % 10)); w /= 10; }
    while (k > 0) p[n++] = (uint8_t)d[--k];
    emit(EFF_LOG, 0, p, n);
}

/* append one gfx frame command into a frame buffer */
static uint32_t frame_add(uint8_t *fb, uint32_t pos, uint16_t op, const uint8_t *payload, uint32_t plen) {
    put_u16(fb + pos, op);
    put_u16(fb + pos + 2, 0);
    put_u32(fb + pos + 4, plen);
    if (plen) copy(fb + pos + 8, payload, plen);
    return pos + 8 + plen;
}

static void cmd_clear(uint8_t *fb, uint32_t *pos, uint8_t r, uint8_t g, uint8_t b, uint8_t a) {
    uint8_t p[4] = {r, g, b, a};
    *pos = frame_add(fb, *pos, 1, p, 4);
}
static void cmd_rect(uint8_t *fb, uint32_t *pos, int32_t x, int32_t y, int32_t w, int32_t h, uint32_t color) {
    uint8_t p[20];
    put_u32(p, (uint32_t)x); put_u32(p + 4, (uint32_t)y);
    put_u32(p + 8, (uint32_t)w); put_u32(p + 12, (uint32_t)h);
    put_u32(p + 16, color);
    *pos = frame_add(fb, *pos, 2, p, 20);
}
static void cmd_sprite(uint8_t *fb, uint32_t *pos, uint32_t tex, int32_t sx, int32_t sy, int32_t sw, int32_t sh,
                       int32_t dx, int32_t dy, int32_t dw, int32_t dh, uint32_t tint, uint32_t flags) {
    uint8_t p[44];
    put_u32(p, tex);
    put_u32(p + 4, (uint32_t)sx); put_u32(p + 8, (uint32_t)sy);
    put_u32(p + 12, (uint32_t)sw); put_u32(p + 16, (uint32_t)sh);
    put_u32(p + 20, (uint32_t)dx); put_u32(p + 24, (uint32_t)dy);
    put_u32(p + 28, (uint32_t)dw); put_u32(p + 32, (uint32_t)dh);
    put_u32(p + 36, tint); put_u32(p + 40, flags);
    *pos = frame_add(fb, *pos, 3, p, 44);
}
static void cmd_text(uint8_t *fb, uint32_t *pos, int32_t x, int32_t y, uint32_t color, int32_t scale, const char *s) {
    uint8_t p[64];
    uint32_t l = 0;
    while (s[l] && l < 32) l++;
    put_u32(p, (uint32_t)x); put_u32(p + 4, (uint32_t)y);
    put_u32(p + 8, color); put_u32(p + 12, (uint32_t)scale);
    put_u32(p + 16, l);
    copy(p + 20, (const uint8_t *)s, l);
    *pos = frame_add(fb, *pos, 4, p, 20 + l);
}

int sc_in_buf(void) { return (int)(uintptr_t)in_buf; }
int sc_state_buf(void) { return (int)(uintptr_t)state_buf; }

int step(int in_len, int state_len) {
    (void)in_len;
    eff_len = 4;
    eff_count = 0;
    uint32_t next_req = 1;
    if (state_len >= 4) {
        next_req = (uint32_t)state_buf[0] | ((uint32_t)state_buf[1] << 8) |
                   ((uint32_t)state_buf[2] << 16) | ((uint32_t)state_buf[3] << 24);
    }
    uint16_t kind = (uint16_t)(in_buf[0] | (in_buf[1] << 8));
    uint64_t req = 0;
    for (int i = 0; i < 8; i++) req |= ((uint64_t)in_buf[4 + i]) << (8 * i);
    uint32_t plen = (uint32_t)in_buf[12] | ((uint32_t)in_buf[13] << 8) |
                    ((uint32_t)in_buf[14] << 16) | ((uint32_t)in_buf[15] << 24);
    const uint8_t *pay = in_buf + 16;

    if (kind == IN_TEXT) {
        if (starts_with(pay, plen, "size")) {
            emit(EFF_GFX_SIZE, next_req++, 0, 0);
        } else if (starts_with(pay, plen, "upload-big")) {
            static uint8_t big[12 + 1025 * 4];
            put_u32(big, 2);
            put_u16(big + 4, 1025);
            put_u16(big + 6, 1);
            big[8] = 1;
            big[9] = big[10] = big[11] = 0;
            for (int i = 12; i < 12 + 1025 * 4; i++) big[i] = (uint8_t)i;
            emit(EFF_GFX_CREATE_TEXTURE, next_req++, big, sizeof(big));
        } else if (starts_with(pay, plen, "bad-create")) {
            uint8_t p[16];
            put_u32(p, 3);
            put_u16(p + 4, 2);
            put_u16(p + 6, 2);
            p[8] = 1;
            p[9] = p[10] = p[11] = 0;
            emit(EFF_GFX_CREATE_TEXTURE, next_req++, p, sizeof(p));
        } else if (starts_with(pay, plen, "upload")) {
            uint8_t p[12 + 16];
            put_u32(p, 1);
            put_u16(p + 4, 2);
            put_u16(p + 6, 2);
            p[8] = 1;
            p[9] = p[10] = p[11] = 0;
            /* 2x2: red, green, blue, white */
            uint8_t px[16] = {255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255};
            copy(p + 12, px, 16);
            emit(EFF_GFX_CREATE_TEXTURE, next_req++, p, sizeof(p));
        } else if (starts_with(pay, plen, "frame")) {
            uint8_t fb[256];
            uint32_t pos = 4;
            int count = 0;
            cmd_clear(fb, &pos, 10, 20, 30, 255);
            count++;
            cmd_rect(fb, &pos, 1, 2, 3, 4, 0xFF00FF00u);
            count++;
            cmd_sprite(fb, &pos, 1, 0, 0, 0, 0, 5, 6, 10, 10, 0, 1);
            count++;
            cmd_text(fb, &pos, 0, 0, 0xFFFFFFFFu, 1, "hi");
            count++;
            pos = frame_add(fb, pos, 5, 0, 0);
            count++;
            put_u32(fb, (uint32_t)count);
            emit(EFF_GFX_FRAME, 0, fb, pos);
        } else if (starts_with(pay, plen, "bad-frame")) {
            uint8_t fb[64];
            put_u32(fb, 1);
            put_u16(fb + 4, 99);
            put_u16(fb + 6, 0);
            put_u32(fb + 8, 0);
            emit(EFF_GFX_FRAME, 0, fb, 12);
        } else if (starts_with(pay, plen, "destroy")) {
            uint8_t p[4];
            put_u32(p, 1);
            emit(EFF_GFX_DESTROY_TEXTURE, 0, p, 4);
        } else {
            emit_log("plain");
        }
    } else if (kind == IN_IO_OK) {
        emit_log_num("ok req=", req, " len=", plen, 1);
    } else if (kind == IN_IO_ERR) {
        uint32_t code = plen >= 4 ? ((uint32_t)pay[0] | ((uint32_t)pay[1] << 8) |
                                     ((uint32_t)pay[2] << 16) | ((uint32_t)pay[3] << 24))
                                  : 0;
        emit_log_num("err req=", req, " code=", code, 1);
    }

    put_u32(eff_buf, eff_count);
    put_u32(state_buf, next_req);
    res[0] = 4;
    res[1] = (uint32_t)(uintptr_t)eff_buf;
    res[2] = eff_len;
    res[3] = 0;
    return (int)(uintptr_t)res;
}
