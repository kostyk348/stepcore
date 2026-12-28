/* StepCore step-core SDK (docs/ABI.md section 6).
 *
 * Header-only helpers for modules with personality "step": byte-order safe
 * wire encoding, input-frame parsing, an effects-stream builder and the
 * 16-byte step result record.  No libc, no imports.
 */
#ifndef STEPCORE_SDK_H
#define STEPCORE_SDK_H

#include <stdint.h>

/* Host-enforced capacities (docs/ABI.md section 6). */
#define SC_STEP_IN_CAP      65536u
#define SC_STEP_STATE_CAP   65536u
#define SC_STEP_EFF_CAP     1048576u /* STEP_EFF_CAP */
#define SC_STEP_FRAME_HDR   16u

/* Input frame kinds (docs/ABI.md section 2). */
#define SC_IN_BOOT    1
#define SC_IN_TICK    2
#define SC_IN_KEY     3
#define SC_IN_TEXT    4
#define SC_IN_POINTER 5
#define SC_IN_GAMEPAD 6
#define SC_IN_IO_OK   7
#define SC_IN_IO_ERR  8
#define SC_IN_NET_EVENT 9
#define SC_IN_BUDGET_PRESSURE 10
#define SC_IN_LIFECYCLE 11

/* Effect kinds (docs/ABI.md section 3). */
#define SC_EFF_LOG      1
#define SC_EFF_FS_READ  2
#define SC_EFF_FS_WRITE 3
#define SC_EFF_FS_STAT  4
#define SC_EFF_FS_LIST  5
#define SC_EFF_EXIT     11
#define SC_EFF_STREAM_OUT 12
#define SC_EFF_STREAM_IN  13
#define SC_EFF_TTY_SIZE   14

/* Profile bits (docs/ABI.md section 4). */
#define SC_PROFILE_CORE        (1ull << 0)
#define SC_PROFILE_GFX2D       (1ull << 1)
#define SC_PROFILE_GFX3D       (1ull << 2)
#define SC_PROFILE_AUDIO       (1ull << 3)
#define SC_PROFILE_NET         (1ull << 4)
#define SC_PROFILE_PLATFORM    (1ull << 5)
#define SC_PROFILE_LEGACY_THIN (1ull << 6)
#define SC_PROFILE_MODERN_HOST (1ull << 7)

/* Little-endian byte helpers. */
static inline uint16_t sc_get_u16(const uint8_t *p) {
    return (uint16_t)((uint16_t)p[0] | ((uint16_t)p[1] << 8));
}
static inline uint32_t sc_get_u32(const uint8_t *p) {
    return (uint32_t)p[0] | ((uint32_t)p[1] << 8) |
           ((uint32_t)p[2] << 16) | ((uint32_t)p[3] << 24);
}
static inline uint64_t sc_get_u64(const uint8_t *p) {
    return (uint64_t)sc_get_u32(p) | ((uint64_t)sc_get_u32(p + 4) << 32);
}
static inline void sc_put_u16(uint8_t *p, uint16_t v) {
    p[0] = (uint8_t)(v & 0xff);
    p[1] = (uint8_t)((v >> 8) & 0xff);
}
static inline void sc_put_u32(uint8_t *p, uint32_t v) {
    p[0] = (uint8_t)(v & 0xff);
    p[1] = (uint8_t)((v >> 8) & 0xff);
    p[2] = (uint8_t)((v >> 16) & 0xff);
    p[3] = (uint8_t)((v >> 24) & 0xff);
}
static inline void sc_put_u64(uint8_t *p, uint64_t v) {
    sc_put_u32(p, (uint32_t)(v & 0xffffffffu));
    sc_put_u32(p + 4, (uint32_t)(v >> 32));
}

static inline uint32_t sc_str_len(const char *s) {
    uint32_t n = 0;
    while (s[n]) n++;
    return n;
}

/* Format an unsigned decimal into dst (no NUL), returns length. */
static inline uint32_t sc_format_u32(char *dst, uint32_t v) {
    char tmp[10];
    uint32_t n = 0, i;
    if (v == 0) { dst[0] = '0'; return 1; }
    while (v) { tmp[n++] = (char)('0' + (v % 10u)); v /= 10u; }
    for (i = 0; i < n; i++) dst[i] = tmp[n - 1u - i];
    return n;
}

/* One decoded input frame (header + payload pointer into sc_in_buf). */
typedef struct sc_input {
    uint16_t kind;
    uint16_t flags;
    uint64_t req_id;
    const uint8_t *payload;
    uint32_t payload_len;
    int valid;
} sc_input_t;

static inline sc_input_t sc_input_parse(const uint8_t *buf, uint32_t len) {
    sc_input_t in;
    in.kind = 0;
    in.flags = 0;
    in.req_id = 0;
    in.payload = 0;
    in.payload_len = 0;
    in.valid = 0;
    if (len < SC_STEP_FRAME_HDR) return in;
    in.kind = sc_get_u16(buf);
    in.flags = sc_get_u16(buf + 2);
    in.req_id = sc_get_u64(buf + 4);
    in.payload_len = sc_get_u32(buf + 12);
    if (in.payload_len > len - SC_STEP_FRAME_HDR) return in;
    in.payload = buf + SC_STEP_FRAME_HDR;
    in.valid = 1;
    return in;
}

/* Effects-stream builder.  Layout: [count:u32][frame...] */
typedef struct sc_effects {
    uint8_t *buf;
    uint32_t cap;
    uint32_t pos;
    uint32_t count;
    uint32_t next_req;
    int overflow;
} sc_effects_t;

static inline void sc_effects_init(sc_effects_t *w, uint8_t *buf, uint32_t cap) {
    w->buf = buf;
    w->cap = cap;
    w->pos = 4; /* reserve count:u32 */
    w->count = 0;
    w->next_req = 1;
    w->overflow = 0;
}

static inline uint32_t sc_effects_next_req(sc_effects_t *w) {
    uint32_t r = w->next_req++;
    if (w->next_req == 0) w->next_req = 1; /* nonzero */
    return r;
}

/* Reserve a frame of payload_len bytes; returns payload pointer or NULL. */
static inline uint8_t *sc_eff_begin(sc_effects_t *w, uint16_t kind,
                                    uint64_t req_id, uint32_t payload_len) {
    uint32_t avail, start;
    if (w->overflow) return 0;
    if (w->pos > w->cap) { w->overflow = 1; return 0; }
    avail = w->cap - w->pos;
    if (avail < SC_STEP_FRAME_HDR || payload_len > avail - SC_STEP_FRAME_HDR) {
        w->overflow = 1;
        return 0;
    }
    start = w->pos;
    w->pos += SC_STEP_FRAME_HDR + payload_len;
    w->count++;
    sc_put_u16(w->buf + start, kind);
    sc_put_u16(w->buf + start + 2, 0);
    sc_put_u64(w->buf + start + 4, req_id);
    sc_put_u32(w->buf + start + 12, payload_len);
    return w->buf + start + SC_STEP_FRAME_HDR;
}

/* Finish the stream (writes the count) and return its total length. */
static inline uint32_t sc_eff_finish(sc_effects_t *w) {
    if (w->cap >= 4) sc_put_u32(w->buf, w->count);
    return w->pos;
}

/* EFF_LOG payload: level:u8, msg:utf8.  Synchronous, req_id = 0. */
static inline int sc_eff_log(sc_effects_t *w, uint8_t level,
                             const char *msg, uint32_t msg_len) {
    uint8_t *p;
    uint32_t i;
    if (msg_len > 0xffffffffu - 1u) return 0;
    p = sc_eff_begin(w, SC_EFF_LOG, 0, 1u + msg_len);
    if (!p) return 0;
    p[0] = level;
    for (i = 0; i < msg_len; i++) p[1u + i] = (uint8_t)msg[i];
    return 1;
}

/* EFF_FS_WRITE payload: path_len:u16, path, offset:u64, data... */
static inline int sc_eff_fs_write(sc_effects_t *w, uint64_t req_id,
                                  const char *path, uint32_t path_len,
                                  uint64_t offset,
                                  const char *data, uint32_t data_len) {
    uint8_t *p;
    uint32_t plen, i;
    if (path_len > 0xffffu) return 0;
    if (path_len > 0xffffffffu - data_len - 10u) return 0;
    plen = 2u + path_len + 8u + data_len;
    p = sc_eff_begin(w, SC_EFF_FS_WRITE, req_id, plen);
    if (!p) return 0;
    sc_put_u16(p, (uint16_t)path_len);
    for (i = 0; i < path_len; i++) p[2u + i] = (uint8_t)path[i];
    sc_put_u64(p + 2u + path_len, offset);
    for (i = 0; i < data_len; i++) p[10u + path_len + i] = (uint8_t)data[i];
    return 1;
}

/* EFF_FS_READ payload: path_len:u16, path, offset:u64, len:u32 */
static inline int sc_eff_fs_read(sc_effects_t *w, uint64_t req_id,
                                 const char *path, uint32_t path_len,
                                 uint64_t offset, uint32_t len) {
    uint8_t *p;
    uint32_t i;
    if (path_len > 0xffffu || path_len > 0xffffffffu - 14u) return 0;
    p = sc_eff_begin(w, SC_EFF_FS_READ, req_id, 2u + path_len + 12u);
    if (!p) return 0;
    sc_put_u16(p, (uint16_t)path_len);
    for (i = 0; i < path_len; i++) p[2u + i] = (uint8_t)path[i];
    sc_put_u64(p + 2u + path_len, offset);
    sc_put_u32(p + 10u + path_len, len);
    return 1;
}

/* EFF_STREAM_OUT payload: fd:u8, bytes... (fd 1 or 2) */
static inline int sc_eff_stream_out(sc_effects_t *w, uint8_t fd,
                                    const char *data, uint32_t data_len) {
    uint8_t *p;
    uint32_t i;
    p = sc_eff_begin(w, SC_EFF_STREAM_OUT, 0, 1u + data_len);
    if (!p) return 0;
    p[0] = fd;
    for (i = 0; i < data_len; i++) p[1u + i] = (uint8_t)data[i];
    return 1;
}

/* EFF_EXIT payload: code:i32 (synchronous, req_id = 0, host does not reply). */
static inline int sc_eff_exit(sc_effects_t *w, int32_t code) {
    uint8_t *p = sc_eff_begin(w, SC_EFF_EXIT, 0, 4);
    if (!p) return 0;
    sc_put_u32(p, (uint32_t)code);
    return 1;
}

/* Result record returned by step(). */
typedef struct __attribute__((packed)) sc_step_result {
    uint32_t new_state_len;
    uint32_t effects_ptr;
    uint32_t effects_len;
    uint32_t reserved;
} sc_step_result_t;

#if defined(__STDC_VERSION__) && __STDC_VERSION__ >= 201112L
_Static_assert(sizeof(sc_step_result_t) == 16, "sc_step_result size");
#endif

#endif /* STEPCORE_SDK_H */
