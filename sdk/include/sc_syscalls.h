/* StepCore POSIX personality syscall gate (docs/ABI.md section 7).
 *
 * The single import is module "sc", function "sys(kind, ptr, len) -> i32".
 * Every argument structure is a packed little-endian byte layout; wasm32 is
 * little-endian, so the packed structs below map directly onto the wire
 * format.  We still use uint8_t/uint32_t members and packed attributes so no
 * compiler padding can sneak in.
 */
#ifndef SC_SYSCALLS_H
#define SC_SYSCALLS_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define SC_SYS_MODULE "sc"
#define SC_SYS_NAME   "sys"

#if defined(__wasm__) || defined(__wasm32__)
#define SC_SYS_IMPORT __attribute__((__import_module__("sc"), __import_name__("sys")))
#else
#define SC_SYS_IMPORT
#endif

/* sys(kind: i32, ptr: i32, len: i32) -> i32: >= 0 on success, -errno on error. */
int sc_sys(int kind, int ptr, int len) SC_SYS_IMPORT;

enum sc_sys_kind {
    SC_KIND_WRITE    = 1,
    SC_KIND_READ     = 2,
    SC_KIND_FS_STAT  = 3,
    SC_KIND_TTY_SIZE = 4,
    SC_KIND_NOW_US   = 5,
    SC_KIND_RAND     = 6,
    SC_KIND_EXIT     = 7,
    SC_KIND_SLEEP    = 8,
    SC_KIND_TRUNCATE = 9,
    /* gfx2d (docs/ABI.md section 7, kinds 10..13): POSIX apps drive the same
     * gfx2d command buffer as step cores. */
    SC_KIND_GFX_FRAME           = 10,
    SC_KIND_GFX_CREATE_TEXTURE  = 11,
    SC_KIND_GFX_DESTROY_TEXTURE = 12,
    SC_KIND_GFX_SIZE            = 13,
    /* 14 SC_POLL_IN: non-blocking "is stdin readable?" (1 = yes/eof, 0 = no). */
    SC_KIND_POLL_IN             = 14
};

/* 1 SC_WRITE {fd:i32, buf:u32, len:u32} */
typedef struct __attribute__((packed)) sc_write_args {
    int32_t  fd;
    uint32_t buf;
    uint32_t len;
} sc_write_args_t;

/* For fd >= 3 the shim resolves the fd to path + offset.  The runtime reads
 * the same layout as SC_READ: {fd, buf, len, offset:i64, path_ptr, path_len}.
 * The first three fields are identical to the console struct, so a runtime
 * that only looks at {fd,buf,len} sees a well-formed SC_WRITE header. */
typedef struct __attribute__((packed)) sc_write_file_args {
    int32_t  fd;
    uint32_t buf;
    uint32_t len;
    int64_t  offset;
    uint32_t path_ptr;
    uint32_t path_len;
} sc_write_file_args_t;

/* 2 SC_READ {fd:i32, buf:u32, len:u32, offset:i64, path_ptr:u32, path_len:u32} */
typedef struct __attribute__((packed)) sc_read_args {
    int32_t  fd;
    uint32_t buf;
    uint32_t len;
    int64_t  offset;
    uint32_t path_ptr;
    uint32_t path_len;
} sc_read_args_t;

/* 3 SC_FS_STAT {path_ptr:u32, path_len:u32, out_ptr:u32} */
typedef struct __attribute__((packed)) sc_fs_stat_args {
    uint32_t path_ptr;
    uint32_t path_len;
    uint32_t out_ptr;
} sc_fs_stat_args_t;

/* Reply payload written at out_ptr: size:i64, kind:i32 (12 bytes). */
typedef struct __attribute__((packed)) sc_fs_stat_reply {
    int64_t  size;
    int32_t  kind;
} sc_fs_stat_reply_t;

/* 4 SC_TTY_SIZE {cols_ptr:u32, rows_ptr:u32} -> u16 at each pointer. */
typedef struct __attribute__((packed)) sc_tty_size_args {
    uint32_t cols_ptr;
    uint32_t rows_ptr;
} sc_tty_size_args_t;

/* 5 SC_NOW_US {out_ptr:u32} -> i64 microseconds at out_ptr. */
typedef struct __attribute__((packed)) sc_now_us_args {
    uint32_t out_ptr;
} sc_now_us_args_t;

/* 7 SC_EXIT {code:i32} */
typedef struct __attribute__((packed)) sc_exit_args {
    int32_t code;
} sc_exit_args_t;

/* 8 SC_SLEEP {us:u32} */
typedef struct __attribute__((packed)) sc_sleep_args {
    uint32_t us;
} sc_sleep_args_t;

/* 9 SC_TRUNCATE {path_ptr:u32, path_len:u32, size:i64} -> EFF_FS_TRUNCATE */
typedef struct __attribute__((packed)) sc_truncate_args {
    uint32_t path_ptr;
    uint32_t path_len;
    int64_t  size;
} sc_truncate_args_t;

/* 10 SC_GFX_FRAME {ptr:u32, len:u32} -> EFF_GFX_FRAME (synchronous).
 * `ptr` points at a gfx2d command buffer (docs/ABI.md section 10.1). */
typedef struct __attribute__((packed)) sc_gfx_frame_args {
    uint32_t ptr;
    uint32_t len;
} sc_gfx_frame_args_t;

/* 11 SC_GFX_CREATE_TEXTURE {handle:u32, w:u32, h:u32, ptr:u32, len:u32}
 * -> EFF_GFX_CREATE_TEXTURE (async); returns 0 or -errno. */
/* fmt: 1 = RGBA8 (len = w*h*4), 2 = RGB565 little-endian (len = w*h*2). */
typedef struct __attribute__((packed)) sc_gfx_create_texture_args {
    uint32_t handle;
    uint32_t w;
    uint32_t h;
    uint32_t ptr;
    uint32_t len;
    uint32_t fmt;
} sc_gfx_create_texture_args_t;

/* 12 SC_GFX_DESTROY_TEXTURE {handle:u32} -> EFF_GFX_DESTROY_TEXTURE (sync). */
typedef struct __attribute__((packed)) sc_gfx_destroy_texture_args {
    uint32_t handle;
} sc_gfx_destroy_texture_args_t;

/* 13 SC_GFX_SIZE {w_ptr:u32, h_ptr:u32} -> EFF_GFX_SIZE (async); writes
 * u32 width and u32 height at the two pointers on resume. */
typedef struct __attribute__((packed)) sc_gfx_size_args {
    uint32_t w_ptr;
    uint32_t h_ptr;
} sc_gfx_size_args_t;

#if defined(__STDC_VERSION__) && __STDC_VERSION__ >= 201112L
_Static_assert(sizeof(sc_write_args_t) == 12, "sc_write_args size");
_Static_assert(sizeof(sc_write_file_args_t) == 28, "sc_write_file_args size");
_Static_assert(sizeof(sc_read_args_t) == 28, "sc_read_args size");
_Static_assert(sizeof(sc_fs_stat_args_t) == 12, "sc_fs_stat_args size");
_Static_assert(sizeof(sc_fs_stat_reply_t) == 12, "sc_fs_stat_reply size");
_Static_assert(sizeof(sc_tty_size_args_t) == 8, "sc_tty_size_args size");
_Static_assert(sizeof(sc_exit_args_t) == 4, "sc_exit_args size");
_Static_assert(sizeof(sc_sleep_args_t) == 4, "sc_sleep_args size");
_Static_assert(sizeof(sc_truncate_args_t) == 16, "sc_truncate_args size");
_Static_assert(sizeof(sc_gfx_frame_args_t) == 8, "sc_gfx_frame_args size");
_Static_assert(sizeof(sc_gfx_create_texture_args_t) == 24, "sc_gfx_create_texture_args size");
_Static_assert(sizeof(sc_gfx_destroy_texture_args_t) == 4, "sc_gfx_destroy_texture_args size");
_Static_assert(sizeof(sc_gfx_size_args_t) == 8, "sc_gfx_size_args size");
#endif

#ifdef __cplusplus
}
#endif

#endif /* SC_SYSCALLS_H */
