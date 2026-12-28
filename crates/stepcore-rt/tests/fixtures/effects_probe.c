/* effects_probe.c — step-core fixture for runtime semantics tests.
 * Commands arrive as IN_TEXT payloads:
 *   "emit:<text>"  -> one async EFF_FS_WRITE(probe.txt, offset 0, <text>)
 *   "burst:<N>"    -> N async EFF_FS_WRITE effects (N <= 60)
 *   "emit-cancel"  -> FS_WRITE(req) followed by EFF_CANCEL(req)
 *   "emit-slow"    -> one async FS_WRITE that the test leaves unanswered
 *   "order"        -> LOG a, FS_WRITE(req1), LOG b, FS_STAT(req2), TTY_SIZE(req3)
 * Replies (IN_IO_OK / IN_IO_ERR) are logged as "ok req=N len=M" / "err req=N code=C".
 */
#include <stdint.h>

#define IN_BOOT 1
#define IN_TICK 2
#define IN_KEY 3
#define IN_TEXT 4
#define IN_IO_OK 7
#define IN_IO_ERR 8

#define EFF_LOG 1
#define EFF_FS_WRITE 3
#define EFF_FS_STAT 4
#define EFF_CANCEL 10
#define EFF_TTY_SIZE 14

static uint8_t in_buf[65536];
static uint8_t state_buf[65536];
static uint8_t eff_buf[262144];
static uint32_t res[4];

static uint32_t put_u32(uint8_t *p, uint32_t v) {
    p[0] = (uint8_t)(v & 0xff);
    p[1] = (uint8_t)((v >> 8) & 0xff);
    p[2] = (uint8_t)((v >> 16) & 0xff);
    p[3] = (uint8_t)((v >> 24) & 0xff);
    return 4;
}

static uint32_t eff_len = 4;
static uint32_t eff_count = 0;

static void put_u16(uint8_t *p, uint16_t v) {
    p[0] = (uint8_t)(v & 0xff);
    p[1] = (uint8_t)((v >> 8) & 0xff);
}

static void put_u64(uint8_t *p, uint64_t v) {
    for (int i = 0; i < 8; i++) p[i] = (uint8_t)((v >> (8 * i)) & 0xff);
}

static void copy(uint8_t *d, const uint8_t *s, uint32_t n) {
    for (uint32_t i = 0; i < n; i++) d[i] = s[i];
}

static uint32_t mem_len(const uint8_t *a, uint32_t n) {
    uint32_t i = 0;
    while (i < n && a[i] != 0) i++;
    return i;
}

static int starts_with(const uint8_t *p, uint32_t n, const char *pfx) {
    uint32_t i = 0;
    while (pfx[i]) {
        if (i >= n || p[i] != (uint8_t)pfx[i]) return 0;
        i++;
    }
    return 1;
}

static uint32_t parse_u32(const uint8_t *p, uint32_t n) {
    uint32_t v = 0;
    for (uint32_t i = 0; i < n && p[i] >= '0' && p[i] <= '9'; i++) v = v * 10 + (uint32_t)(p[i] - '0');
    return v;
}

/* append one effect frame; returns 0 if it would not fit */
static int emit(uint16_t kind, uint16_t flags, uint64_t req, const uint8_t *payload, uint32_t plen) {
    uint32_t need = 16 + plen;
    if (eff_len + need > sizeof(eff_buf)) return 0;
    uint8_t *f = eff_buf + eff_len;
    put_u16(f, kind);
    put_u16(f + 2, flags);
    put_u64(f + 4, req);
    put_u32(f + 12, plen);
    copy(f + 16, payload, plen);
    eff_len += need;
    eff_count++;
    return 1;
}

static void emit_log(const char *msg) {
    uint8_t p[256];
    uint32_t n = mem_len((const uint8_t *)msg, 200);
    p[0] = 1;
    copy(p + 1, (const uint8_t *)msg, n);
    emit(EFF_LOG, 0, 0, p, n + 1);
}

static int emit_fs_write(uint64_t req, const uint8_t *data, uint32_t dlen) {
    static const char path[] = "probe.txt";
    uint8_t p[2048];
    uint32_t n = 0;
    put_u16(p, (uint16_t)9);
    copy(p + 2, (const uint8_t *)path, 9);
    n = 11;
    put_u64(p + n, 0);
    n += 8;
    if (dlen > 2000) dlen = 2000;
    copy(p + n, data, dlen);
    n += dlen;
    return emit(EFF_FS_WRITE, 0, req, p, n);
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
        if (starts_with(pay, plen, "emit:")) {
            uint64_t r = next_req++;
            emit_fs_write(r, pay + 5, plen - 5);
        } else if (starts_with(pay, plen, "burst:")) {
            uint32_t n = parse_u32(pay + 6, plen - 6);
            if (n > 60) n = 60;
            for (uint32_t i = 0; i < n; i++) {
                uint64_t r = next_req++;
                uint8_t one = 'x';
                emit_fs_write(r, &one, 1);
            }
        } else if (starts_with(pay, plen, "emit-cancel")) {
            uint64_t r = next_req++;
            uint8_t one = 'q';
            emit_fs_write(r, &one, 1);
            uint8_t c[8];
            put_u64(c, r);
            emit(EFF_CANCEL, 0, 0, c, 8);
        } else if (starts_with(pay, plen, "emit-slow")) {
            uint64_t r = next_req++;
            uint8_t one = 's';
            emit_fs_write(r, &one, 1);
        } else if (starts_with(pay, plen, "order")) {
            emit_log("a");
            uint64_t r1 = next_req++;
            uint8_t one = 'o';
            emit_fs_write(r1, &one, 1);
            emit_log("b");
            uint64_t r2 = next_req++;
            uint8_t sp[16];
            put_u16(sp, 9);
            copy(sp + 2, (const uint8_t *)"probe.txt", 9);
            emit(EFF_FS_STAT, 0, r2, sp, 11);
            uint64_t r3 = next_req++;
            emit(EFF_TTY_SIZE, 0, r3, sp, 0);
        }
    } else if (kind == IN_IO_OK) {
        uint8_t p[128];
        uint32_t n = 0;
        const char *s = "ok req=";
        while (*s) p[n++] = (uint8_t)*s++;
        /* decimal req */
        uint64_t v = req;
        char digits[24];
        int d = 0;
        if (v == 0) digits[d++] = '0';
        while (v > 0) {
            digits[d++] = (char)('0' + (v % 10));
            v /= 10;
        }
        while (d > 0) p[n++] = (uint8_t)digits[--d];
        const char *t = " len=";
        while (*t) p[n++] = (uint8_t)*t++;
        uint32_t l = plen;
        d = 0;
        if (l == 0) digits[d++] = '0';
        while (l > 0) {
            digits[d++] = (char)('0' + (l % 10));
            l /= 10;
        }
        while (d > 0) p[n++] = (uint8_t)digits[--d];
        uint8_t ord[130];
        ord[0] = 1;
        copy(ord + 1, p, n);
        emit(EFF_LOG, 0, 0, ord, n + 1);
    } else if (kind == IN_IO_ERR) {
        uint8_t p[128];
        uint32_t n = 0;
        const char *s = "err req=";
        while (*s) p[n++] = (uint8_t)*s++;
        uint64_t v = req;
        char digits[24];
        int d = 0;
        if (v == 0) digits[d++] = '0';
        while (v > 0) {
            digits[d++] = (char)('0' + (v % 10));
            v /= 10;
        }
        while (d > 0) p[n++] = (uint8_t)digits[--d];
        const char *t = " code=";
        while (*t) p[n++] = (uint8_t)*t++;
        uint32_t c = plen >= 4 ? ((uint32_t)pay[0] | ((uint32_t)pay[1] << 8) |
                                  ((uint32_t)pay[2] << 16) | ((uint32_t)pay[3] << 24))
                               : 0;
        d = 0;
        if (c == 0) digits[d++] = '0';
        while (c > 0) {
            digits[d++] = (char)('0' + (c % 10));
            c /= 10;
        }
        while (d > 0) p[n++] = (uint8_t)digits[--d];
        uint8_t ord[130];
        ord[0] = 1;
        copy(ord + 1, p, n);
        emit(EFF_LOG, 0, 0, ord, n + 1);
    }

    put_u32(eff_buf, eff_count);
    put_u32(state_buf, next_req);
    res[0] = 4;
    res[1] = (uint32_t)(uintptr_t)eff_buf;
    res[2] = eff_len;
    res[3] = 0;
    return (int)(uintptr_t)res;
}
