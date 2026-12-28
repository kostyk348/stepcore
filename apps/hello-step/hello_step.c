/* hello-step: minimal direct step-core app (docs/ABI.md section 6).
 *
 * State (8 bytes): u32 tick counter, u32 key count.
 *
 *   IN_BOOT  -> LOG "hello-step: boot abi=1.0"
 *   IN_TICK  -> ticks++, LOG "tick N", async FS_WRITE("hello.log", offset, "tick N\n")
 *   IN_IO_OK -> LOG "io ok ..."
 *   IN_IO_ERR-> LOG "io err ..."
 *   IN_KEY   -> keys++, LOG "key <code>"
 *   IN_TEXT  -> LOG text
 */
#include "stepcore_sdk.h"

static uint8_t  in_buf[SC_STEP_IN_CAP];
static uint8_t  state_buf[SC_STEP_STATE_CAP];
static uint8_t  effects_buf[SC_STEP_EFF_CAP];
static sc_step_result_t result;

static uint32_t fs_offset;
static uint32_t fs_req_id = 1;
static sc_effects_t ew;

int sc_in_buf(void) { return (int)(uintptr_t)in_buf; }
int sc_state_buf(void) { return (int)(uintptr_t)state_buf; }

static uint32_t log_text(sc_effects_t *w, uint8_t level, const char *s, uint32_t n) {
    sc_eff_log(w, level, s, n);
    return n;
}

static uint32_t log_u32(sc_effects_t *w, uint8_t level, const char *prefix,
                        uint32_t value, const char *suffix) {
    char buf[64];
    uint32_t p = 0, sl = sc_str_len(prefix), i, n;
    for (i = 0; i < sl && p < sizeof(buf); i++) buf[p++] = prefix[i];
    p += sc_format_u32(buf + p, value);
    sl = sc_str_len(suffix);
    for (i = 0; i < sl && p < sizeof(buf); i++) buf[p++] = suffix[i];
    n = p;
    sc_eff_log(w, level, buf, n);
    return n;
}

int step(int in_len, int state_len) {
    uint32_t ticks = 0, keys = 0;
    sc_input_t in;

    if (state_len >= 8) {
        ticks = sc_get_u32(state_buf);
        keys = sc_get_u32(state_buf + 4);
    }

    sc_effects_init(&ew, effects_buf, SC_STEP_EFF_CAP);
    ew.next_req = fs_req_id;
    in = sc_input_parse(in_buf, (uint32_t)in_len);

    if (in.valid) {
        switch (in.kind) {
        case SC_IN_BOOT: {
            const char *msg = "hello-step: boot abi=1.0";
            log_text(&ew, 1, msg, sc_str_len(msg));
            break;
        }
        case SC_IN_TICK: {
            char line[32];
            uint32_t n, len;
            ticks++;
            line[0] = 't'; line[1] = 'i'; line[2] = 'c'; line[3] = 'k';
            line[4] = ' ';
            n = 5;
            n += sc_format_u32(line + n, ticks);
            sc_eff_log(&ew, 1, line, n);
            line[n++] = '\n';
            len = n;
            {
                uint32_t req = sc_effects_next_req(&ew);
                const char *path = "hello.log";
                sc_eff_fs_write(&ew, (uint64_t)req, path, 9u,
                                (uint64_t)fs_offset, line, len);
                fs_offset += len;
            }
            break;
        }
        case SC_IN_IO_OK: {
            log_u32(&ew, 1, "io_ok req=", (uint32_t)in.req_id, "");
            break;
        }
        case SC_IN_IO_ERR: {
            char msg[64];
            uint32_t p = 0, code = 0;
            const char *a = "io_err req=";
            const char *b = " code=";
            if (in.payload_len >= 4) code = sc_get_u32(in.payload);
            while (*a) msg[p++] = *a++;
            p += sc_format_u32(msg + p, (uint32_t)in.req_id);
            while (*b) msg[p++] = *b++;
            p += sc_format_u32(msg + p, code);
            sc_eff_log(&ew, 1, msg, p);
            break;
        }
        case SC_IN_KEY: {
            uint32_t code = 0;
            if (in.payload_len >= 4) code = sc_get_u32(in.payload);
            keys++;
            log_u32(&ew, 1, "key ", code, "");
            break;
        }
        case SC_IN_TEXT: {
            sc_eff_log(&ew, 1, (const char *)in.payload, in.payload_len);
            break;
        }
        default:
            break;
        }
    }

    sc_put_u32(state_buf, ticks);
    sc_put_u32(state_buf + 4, keys);
    fs_req_id = ew.next_req;
    result.new_state_len = 8;
    result.effects_ptr = (uint32_t)(uintptr_t)effects_buf;
    result.effects_len = sc_eff_finish(&ew);
    result.reserved = 0;
    return (int)(uintptr_t)&result;
}
