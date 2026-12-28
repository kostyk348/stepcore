/* StepCore POSIX personality startup (docs/ABI.md section 7).
 *
 * The runtime writes the argument buffer before calling _start:
 *   argc:u32, then per argument len:u32 + bytes, then envc:u32 = 0.
 * _start decodes it into a NUL-terminated argv[], calls main() and exits via
 * the SC_EXIT syscall (exit() flushes stdio and runs atexit handlers).
 */
#include <stdint.h>
#include <stddef.h>

#define SC_ARGS_CAP 32768

static unsigned char sc_args_storage[SC_ARGS_CAP];

int sc_args_buf(void) {
    return (int)(uintptr_t)sc_args_storage;
}

extern int main(int argc, char **argv);
extern void exit(int status) __attribute__((noreturn));

static uint32_t rd32(const unsigned char *p) {
    return (uint32_t)p[0] | ((uint32_t)p[1] << 8) |
           ((uint32_t)p[2] << 16) | ((uint32_t)p[3] << 24);
}

void _start(void) {
    static char arg_copy[SC_ARGS_CAP];
    char *argv[256];
    const unsigned char *raw = sc_args_storage;
    uint32_t argc = rd32(raw);
    uint32_t off = 4;
    uint32_t pos = 0;
    uint32_t i;
    int n = 0;
    int rc;

    if (argc > 255) argc = 0;
    for (i = 0; i < argc; i++) {
        uint32_t len;
        uint32_t j;
        if (off + 4 > SC_ARGS_CAP) break;
        len = rd32(raw + off);
        off += 4;
        if (len > SC_ARGS_CAP - off || len >= SC_ARGS_CAP - pos) break;
        for (j = 0; j < len; j++) arg_copy[pos + j] = (char)raw[off + j];
        argv[n++] = arg_copy + pos;
        pos += len;
        arg_copy[pos++] = '\0';
        off += len;
    }
    argv[n] = NULL;
    rc = main(n, argv);
    exit(rc);
    for (;;) {}
}
