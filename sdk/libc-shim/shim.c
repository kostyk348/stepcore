/* StepCore POSIX personality libc shim (docs/ABI.md section 7).
 *
 * Built freestanding for wasm32.  The only external symbol is sc.sys; every
 * libc entry point here ultimately goes through that single gate.  The shim
 * owns the fd table (path, mode, offset), the stdio FILE objects, the heap
 * allocator (over __heap_base and memory.grow) and the formatting core.
 */
#include <stdint.h>
#include <stddef.h>
#include <stdarg.h>
#include <sc_syscalls.h>
#include <errno.h>
#include <stdlib.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>
#include <ctype.h>
#include <time.h>
#include <sys/time.h>
#include <sys/ioctl.h>
#include <termios.h>
#include <signal.h>
#include <setjmp.h>
#include <fcntl.h>
#include <sys/select.h>

/* ------------------------------------------------------------------ */
/* errno                                                              */
/* ------------------------------------------------------------------ */
int errno;

/* ------------------------------------------------------------------ */
/* fd table                                                           */
/* ------------------------------------------------------------------ */
#define SHIM_MAX_FD    16
#define SHIM_PATH_MAX  256

typedef struct shim_fd {
    int used;
    int console;
    int readable;
    int writable;
    int append;
    char path[SHIM_PATH_MAX];
    uint32_t path_len;
    int64_t offset;
    int64_t size;
} shim_fd_t;

static shim_fd_t fdtab[SHIM_MAX_FD] = {
    [0] = { .used = 1, .console = 1, .readable = 1 },
    [1] = { .used = 1, .console = 1, .writable = 1 },
    [2] = { .used = 1, .console = 1, .writable = 1 },
};

static int shim_fd_valid(int fd) {
    return fd >= 0 && fd < SHIM_MAX_FD && fdtab[fd].used;
}

/* SC_FS_STAT wrapper: returns 0 / -1 with errno. */
static int shim_stat_path(const char *path, int64_t *size, int32_t *kind) {
    size_t plen = strlen(path);
    sc_fs_stat_args_t a;
    sc_fs_stat_reply_t rep;
    int r;
    if (plen > 0xffffffffu) { errno = ENAMETOOLONG; return -1; }
    memset(&rep, 0, sizeof(rep));
    a.path_ptr = (uint32_t)(uintptr_t)path;
    a.path_len = (uint32_t)plen;
    a.out_ptr = (uint32_t)(uintptr_t)&rep;
    r = sc_sys(SC_KIND_FS_STAT, (int)(uintptr_t)&a, (int)sizeof(a));
    if (r < 0) { errno = -r; return -1; }
    if (size) *size = rep.size;
    if (kind) *kind = rep.kind;
    return 0;
}

static int shim_fd_alloc(const char *path, int readable, int writable, int append) {
    size_t len = strlen(path);
    int fd;
    if (len >= SHIM_PATH_MAX) { errno = ENAMETOOLONG; return -1; }
    for (fd = 3; fd < SHIM_MAX_FD; fd++) {
        if (fdtab[fd].used) continue;
        fdtab[fd].used = 1;
        fdtab[fd].console = 0;
        fdtab[fd].readable = readable;
        fdtab[fd].writable = writable;
        fdtab[fd].append = append;
        memcpy(fdtab[fd].path, path, len + 1);
        fdtab[fd].path_len = (uint32_t)len;
        fdtab[fd].offset = 0;
        fdtab[fd].size = 0;
        return fd;
    }
    errno = EMFILE;
    return -1;
}

/* SC_TRUNCATE wrapper (docs/ABI.md section 7, kind 9). */
static int shim_truncate_path(const char *path, int64_t size) {
    size_t plen = strlen(path);
    sc_truncate_args_t a;
    int r;
    if (plen > 0xffffffffu) { errno = ENAMETOOLONG; return -1; }
    a.path_ptr = (uint32_t)(uintptr_t)path;
    a.path_len = (uint32_t)plen;
    a.size = size;
    r = sc_sys(SC_KIND_TRUNCATE, (int)(uintptr_t)&a, (int)sizeof(a));
    if (r < 0) { errno = -r; return -1; }
    return 0;
}

/* Open helper used by open() and fopen().  File creation happens lazily on
 * the first EFF_FS_WRITE issued by the host; truncation is explicit through
 * SC_TRUNCATE so fopen("w")/O_TRUNC actually drop old bytes at open time. */
static int shim_open_file(const char *path, int readable, int writable,
                          int append, int truncate, int must_exist) {
    int fd;
    int64_t sz = 0;
    int32_t kind = 0;
    int have = 0;

    fd = shim_fd_alloc(path, readable, writable, append);
    if (fd < 0) return -1;

    if (shim_stat_path(path, &sz, &kind) == 0) {
        have = 1;
    } else if (must_exist) {
        int e = errno;
        fdtab[fd].used = 0;
        errno = e;
        return -1;
    }
    if (have && kind == 2) { /* directory */
        fdtab[fd].used = 0;
        errno = EISDIR;
        return -1;
    }
    if (!have) sz = 0;
    if (truncate) {
        if (shim_truncate_path(path, 0) != 0) {
            int e = errno;
            fdtab[fd].used = 0;
            errno = e;
            return -1;
        }
        sz = 0;
    }
    fdtab[fd].size = sz;
    fdtab[fd].offset = append ? sz : 0;
    return fd;
}

/* Raw SC_READ for a descriptor.  Returns >=0 bytes, or -errno. */
static long shim_raw_read(shim_fd_t *f, void *buf, uint32_t len) {
    sc_read_args_t a;
    a.fd = 0;
    a.buf = (uint32_t)(uintptr_t)buf;
    a.len = len;
    if (f->console) {
        a.fd = 0; /* console read is stdin */
        a.offset = 0;
        a.path_ptr = 0;
        a.path_len = 0;
    } else {
        a.fd = (int32_t)(f - fdtab);
        a.offset = f->offset;
        a.path_ptr = (uint32_t)(uintptr_t)f->path;
        a.path_len = f->path_len;
    }
    return (long)sc_sys(SC_KIND_READ, (int)(uintptr_t)&a, (int)sizeof(a));
}

/* Raw SC_WRITE for a descriptor.  Console writes use the 12-byte layout;
 * regular files pass the SC_READ-shaped extension carrying path + offset. */
static long shim_raw_write(shim_fd_t *f, const void *buf, uint32_t len) {
    if (f->console) {
        sc_write_args_t a;
        a.fd = (int32_t)(f - fdtab);
        a.buf = (uint32_t)(uintptr_t)buf;
        a.len = len;
        return (long)sc_sys(SC_KIND_WRITE, (int)(uintptr_t)&a, (int)sizeof(a));
    } else {
        sc_write_file_args_t a;
        a.fd = (int32_t)(f - fdtab);
        a.buf = (uint32_t)(uintptr_t)buf;
        a.len = len;
        a.offset = f->append ? (int64_t)-1 : f->offset;
        a.path_ptr = (uint32_t)(uintptr_t)f->path;
        a.path_len = f->path_len;
        return (long)sc_sys(SC_KIND_WRITE, (int)(uintptr_t)&a, (int)sizeof(a));
    }
}

static ssize_t shim_do_read(int fd, void *buf, size_t count) {
    shim_fd_t *f;
    long r;
    if (!shim_fd_valid(fd) || !fdtab[fd].readable) { errno = EBADF; return -1; }
    if (count == 0) return 0;
    if (count > 0x7fffffffu) count = 0x7fffffffu;
    f = &fdtab[fd];
    r = shim_raw_read(f, buf, (uint32_t)count);
    if (r < 0) { errno = (int)(-r); return -1; }
    if (!f->console) f->offset += r;
    return (ssize_t)r;
}

static ssize_t shim_do_write(int fd, const void *buf, size_t count) {
    shim_fd_t *f;
    ssize_t total = 0;
    if (!shim_fd_valid(fd) || !fdtab[fd].writable) { errno = EBADF; return -1; }
    if (count == 0) return 0;
    f = &fdtab[fd];
    if (f->console) {
        uint32_t chunk = count > 0x7fffffffu ? 0x7fffffffu : (uint32_t)count;
        long r = shim_raw_write(f, buf, chunk);
        if (r < 0) { errno = (int)(-r); return -1; }
        if (r == 0) return (ssize_t)chunk; /* EFF_STREAM_OUT is sync */
        return (ssize_t)r;
    }
    while ((size_t)total < count) {
        size_t left = count - (size_t)total;
        uint32_t chunk = left > 0x7fffffffu ? 0x7fffffffu : (uint32_t)left;
        long r = shim_raw_write(f, (const uint8_t *)buf + total, chunk);
        if (r < 0) {
            if (total > 0) return total;
            errno = (int)(-r);
            return -1;
        }
        if (r == 0) {
            if (total > 0) return total;
            errno = EIO;
            return -1;
        }
        total += r;
        f->offset += r;
        if (f->offset > f->size) f->size = f->offset;
        if ((uint32_t)r < chunk) {
            /* partial transfer: loop to finish; if host keeps returning
             * short writes the loop still advances by r > 0. */
            continue;
        }
    }
    return total;
}

ssize_t read(int fd, void *buf, size_t count) {
    return shim_do_read(fd, buf, count);
}

ssize_t write(int fd, const void *buf, size_t count) {
    return shim_do_write(fd, buf, count);
}

int close(int fd) {
    if (!shim_fd_valid(fd)) { errno = EBADF; return -1; }
    if (fd >= 3) {
        fdtab[fd].used = 0;
        fdtab[fd].path_len = 0;
        fdtab[fd].path[0] = 0;
    }
    return 0;
}

off_t lseek(int fd, off_t offset, int whence) {
    shim_fd_t *f;
    int64_t base;
    if (!shim_fd_valid(fd)) { errno = EBADF; return -1; }
    f = &fdtab[fd];
    if (f->console) { errno = ESPIPE; return -1; }
    switch (whence) {
    case SEEK_SET: base = 0; break;
    case SEEK_CUR: base = f->offset; break;
    case SEEK_END: base = f->size; break;
    default: errno = EINVAL; return -1;
    }
    if (offset > 0 && base > (int64_t)0x7fffffffffffffffLL - offset) {
        errno = EINVAL; return -1;
    }
    if (base + offset < 0) { errno = EINVAL; return -1; }
    f->offset = base + offset;
    return (off_t)f->offset;
}

int ftruncate(int fd, off_t length) {
    if (!shim_fd_valid(fd) || fd < 3) { errno = EBADF; return -1; }
    if (length < 0) { errno = EINVAL; return -1; }
    if (shim_truncate_path(fdtab[fd].path, length) != 0) return -1;
    fdtab[fd].size = length;
    return 0;
}

int truncate(const char *path, off_t length) {
    if (length < 0) { errno = EINVAL; return -1; }
    return shim_truncate_path(path, length);
}

int isatty(int fd) {
    if (fd >= 0 && fd <= 2) return 1;
    errno = ENOTTY;
    return 0;
}

/* The console is always reported readable on fd 0 immediately; callers such
 * as kilo's key loop then block inside read(0).  No host suspension here. */
int select(int nfds, fd_set *readfds, fd_set *writefds,
           fd_set *exceptfds, struct timeval *timeout) {
    int ready = 0;
    (void)timeout;
    if (readfds) {
        int readable = (nfds > 0) && FD_ISSET(0, readfds);
        FD_ZERO(readfds);
        if (readable) {
            FD_SET(0, readfds);
            ready = 1;
        }
    }
    if (writefds) FD_ZERO(writefds);
    if (exceptfds) FD_ZERO(exceptfds);
    return ready;
}

int open(const char *path, int flags, ...) {
    int acc = flags & O_ACCMODE;
    int readable = (acc == O_RDONLY || acc == O_RDWR);
    int writable = (acc == O_WRONLY || acc == O_RDWR);
    int append = (flags & O_APPEND) != 0;
    int trunc = (flags & O_TRUNC) != 0;
    int must_exist = (flags & O_CREAT) == 0;
    if (!readable && !writable) { errno = EINVAL; return -1; }
    return shim_open_file(path, readable, writable, append, trunc, must_exist);
}

int fcntl(int fd, int cmd, ...) {
    (void)fd;
    (void)cmd;
    errno = ENOSYS;
    return -1;
}

/* ------------------------------------------------------------------ */
/* string                                                             */
/* ------------------------------------------------------------------ */
void *memcpy(void *dst, const void *src, size_t n) {
    unsigned char *d = (unsigned char *)dst;
    const unsigned char *s = (const unsigned char *)src;
    size_t i;
    for (i = 0; i < n; i++) d[i] = s[i];
    return dst;
}

void *memmove(void *dst, const void *src, size_t n) {
    unsigned char *d = (unsigned char *)dst;
    const unsigned char *s = (const unsigned char *)src;
    size_t i;
    if (d == s || n == 0) return dst;
    if (d < s) {
        for (i = 0; i < n; i++) d[i] = s[i];
    } else {
        for (i = n; i > 0; i--) d[i - 1] = s[i - 1];
    }
    return dst;
}

void *memset(void *dst, int c, size_t n) {
    unsigned char *d = (unsigned char *)dst;
    size_t i;
    for (i = 0; i < n; i++) d[i] = (unsigned char)c;
    return dst;
}

int memcmp(const void *a, const void *b, size_t n) {
    const unsigned char *x = (const unsigned char *)a;
    const unsigned char *y = (const unsigned char *)b;
    size_t i;
    for (i = 0; i < n; i++) {
        if (x[i] != y[i]) return (int)x[i] - (int)y[i];
    }
    return 0;
}

void *memchr(const void *s, int c, size_t n) {
    const unsigned char *p = (const unsigned char *)s;
    size_t i;
    for (i = 0; i < n; i++) if (p[i] == (unsigned char)c) return (void *)(p + i);
    return NULL;
}

size_t strlen(const char *s) {
    size_t n = 0;
    while (s[n]) n++;
    return n;
}

char *strcpy(char *dst, const char *src) {
    char *d = dst;
    while ((*d++ = *src++) != 0) {}
    return dst;
}

char *strncpy(char *dst, const char *src, size_t n) {
    size_t i = 0;
    while (i < n && src[i]) { dst[i] = src[i]; i++; }
    while (i < n) { dst[i] = 0; i++; }
    return dst;
}

char *strcat(char *dst, const char *src) {
    char *d = dst + strlen(dst);
    while ((*d++ = *src++) != 0) {}
    return dst;
}

char *strncat(char *dst, const char *src, size_t n) {
    char *d = dst + strlen(dst);
    size_t i = 0;
    while (i < n && src[i]) { d[i] = src[i]; i++; }
    d[i] = 0;
    return dst;
}

int strcmp(const char *a, const char *b) {
    while (*a && *a == *b) { a++; b++; }
    return (int)(unsigned char)*a - (int)(unsigned char)*b;
}

int strncmp(const char *a, const char *b, size_t n) {
    size_t i;
    for (i = 0; i < n; i++) {
        unsigned char ca = (unsigned char)a[i];
        unsigned char cb = (unsigned char)b[i];
        if (ca != cb) return (int)ca - (int)cb;
        if (ca == 0) return 0;
    }
    return 0;
}

static int shim_lower(int c) {
    return (c >= 'A' && c <= 'Z') ? c + ('a' - 'A') : c;
}

int strcasecmp(const char *a, const char *b) {
    for (;; a++, b++) {
        int ca = shim_lower((unsigned char)*a);
        int cb = shim_lower((unsigned char)*b);
        if (ca != cb) return ca - cb;
        if (!ca) return 0;
    }
}

int strncasecmp(const char *a, const char *b, size_t n) {
    size_t i;
    for (i = 0; i < n; i++) {
        int ca = shim_lower((unsigned char)a[i]);
        int cb = shim_lower((unsigned char)b[i]);
        if (ca != cb) return ca - cb;
        if (!ca) return 0;
    }
    return 0;
}

char *strchr(const char *s, int c) {
    char ch = (char)c;
    while (*s) {
        if (*s == ch) return (char *)s;
        s++;
    }
    if (ch == 0) return (char *)s;
    return NULL;
}

char *strrchr(const char *s, int c) {
    char ch = (char)c;
    const char *last = NULL;
    while (*s) {
        if (*s == ch) last = s;
        s++;
    }
    if (ch == 0) return (char *)s;
    return (char *)last;
}

char *strstr(const char *haystack, const char *needle) {
    size_t nl;
    if (!*needle) return (char *)haystack;
    nl = strlen(needle);
    while (*haystack) {
        if (strncmp(haystack, needle, nl) == 0) return (char *)haystack;
        haystack++;
    }
    return NULL;
}

char *strdup(const char *s) {
    size_t n = strlen(s) + 1;
    char *p = (char *)malloc(n);
    if (!p) return NULL;
    memcpy(p, s, n);
    return p;
}

char *strndup(const char *s, size_t n) {
    size_t len = 0;
    char *p;
    while (len < n && s[len]) len++;
    p = (char *)malloc(len + 1);
    if (!p) return NULL;
    memcpy(p, s, len);
    p[len] = 0;
    return p;
}

char *strerror(int errnum) {
    switch (errnum) {
    case 0: return "Success";
    case EPERM: return "Operation not permitted";
    case ENOENT: return "No such file or directory";
    case EINTR: return "Interrupted system call";
    case EIO: return "Input/output error";
    case EBADF: return "Bad file descriptor";
    case EAGAIN: return "Resource temporarily unavailable";
    case ENOMEM: return "Cannot allocate memory";
    case EACCES: return "Permission denied";
    case EFAULT: return "Bad address";
    case EBUSY: return "Device or resource busy";
    case EEXIST: return "File exists";
    case ENOTDIR: return "Not a directory";
    case EISDIR: return "Is a directory";
    case EINVAL: return "Invalid argument";
    case ENFILE: return "Too many open files in system";
    case EMFILE: return "Too many open files";
    case ENOTTY: return "Inappropriate ioctl for device";
    case EFBIG: return "File too large";
    case ENOSPC: return "No space left on device";
    case ESPIPE: return "Illegal seek";
    case EROFS: return "Read-only file system";
    case EPIPE: return "Broken pipe";
    case EDOM: return "Numerical argument out of domain";
    case ERANGE: return "Numerical result out of range";
    case ENAMETOOLONG: return "File name too long";
    case ENOSYS: return "Function not implemented";
    case ELOOP: return "Too many levels of symbolic links";
    case ENOTSUP: return "Operation not supported";
    case ETIMEDOUT: return "Connection timed out";
    case ECANCELED: return "Operation canceled";
    default: return "Unknown error";
    }
}

/* ------------------------------------------------------------------ */
/* ctype                                                              */
/* ------------------------------------------------------------------ */
int isdigit(int c) { return c >= '0' && c <= '9'; }
int isalpha(int c) { return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z'); }
int isalnum(int c) { return isalpha(c) || isdigit(c); }
int isspace(int c) { return c == ' ' || c == '\t' || c == '\n' || c == '\r' || c == '\f' || c == '\v'; }
int isprint(int c) { return c >= 0x20 && c <= 0x7e; }
int isupper(int c) { return c >= 'A' && c <= 'Z'; }
int islower(int c) { return c >= 'a' && c <= 'z'; }
int isxdigit(int c) { return isdigit(c) || (c >= 'a' && c <= 'f') || (c >= 'A' && c <= 'F'); }
int ispunct(int c) { return isprint(c) && !isalnum(c) && c != ' '; }
int iscntrl(int c) { return (c >= 0 && c < 0x20) || c == 0x7f; }
int isgraph(int c) { return c > 0x20 && c <= 0x7e; }
int isblank(int c) { return c == ' ' || c == '\t'; }
int toupper(int c) { return islower(c) ? c - 'a' + 'A' : c; }
int tolower(int c) { return isupper(c) ? c - 'A' + 'a' : c; }

/* ------------------------------------------------------------------ */
/* malloc: bump + address-ordered free list over memory.grow          */
/* ------------------------------------------------------------------ */
extern unsigned char __heap_base;

typedef struct shim_block {
    uint32_t size;              /* payload capacity, multiple of 16 */
    uint32_t free;
    struct shim_block *next;
    uint32_t pad;
} shim_block_t;

#define BLK_HDR 16u
#if defined(__wasm32__)
_Static_assert(sizeof(shim_block_t) == BLK_HDR, "shim block header must be 16 bytes");
#endif

static shim_block_t *heap_head;
static shim_block_t *heap_tail;
static uintptr_t heap_top;

static void heap_init(void) {
    if (heap_top == 0) {
        uintptr_t b = (uintptr_t)&__heap_base;
        b = (b + 15u) & ~(uintptr_t)15u;
        heap_top = b;
    }
}

static int heap_grow_to(uintptr_t need_end) {
    uintptr_t mem_end = (uintptr_t)__builtin_wasm_memory_size(0) * 65536u;
    uintptr_t delta;
    uint32_t pages;
    long old;
    if (need_end <= mem_end) return 0;
    delta = need_end - mem_end;
    pages = (uint32_t)((delta + 65535u) / 65536u);
    if (pages == 0) return 0;
    old = (long)__builtin_wasm_memory_grow(0, (long)pages);
    if (old < 0) { errno = ENOMEM; return -1; }
    return 0;
}

static uint32_t align16(uint32_t n) {
    return (n + 15u) & ~15u;
}

void *malloc(size_t size) {
    uint32_t need;
    shim_block_t *cur;
    if (size == 0) size = 1;
    if (size > 0x7ffffff0u) { errno = ENOMEM; return NULL; }
    need = align16((uint32_t)size);
    heap_init();

    for (cur = heap_head; cur; cur = cur->next) {
        if (cur->free && cur->size >= need) {
            if (cur->size >= need + BLK_HDR + 16u) {
                shim_block_t *rem = (shim_block_t *)((uint8_t *)(cur + 1) + need);
                rem->size = cur->size - need - BLK_HDR;
                rem->free = 1;
                rem->next = cur->next;
                rem->pad = 0;
                cur->size = need;
                cur->next = rem;
                if (heap_tail == cur) heap_tail = rem;
            }
            cur->free = 0;
            return (void *)(cur + 1);
        }
    }

    {
        uintptr_t blk_addr = heap_top;
        uintptr_t end = blk_addr + BLK_HDR + need;
        if (heap_grow_to(end) != 0) return NULL;
        cur = (shim_block_t *)blk_addr;
        cur->size = need;
        cur->free = 0;
        cur->next = NULL;
        cur->pad = 0;
        if (heap_tail) heap_tail->next = cur;
        else heap_head = cur;
        heap_tail = cur;
        heap_top = end;
        return (void *)(cur + 1);
    }
}

void free(void *ptr) {
    shim_block_t *b;
    shim_block_t *prev;
    shim_block_t *cur;
    if (!ptr) return;
    b = ((shim_block_t *)ptr) - 1;
    b->free = 1;
    while (b->next && b->next->free) {
        shim_block_t *n = b->next;
        b->size += BLK_HDR + n->size;
        b->next = n->next;
        if (heap_tail == n) heap_tail = b;
    }
    prev = NULL;
    for (cur = heap_head; cur && cur != b; cur = cur->next) prev = cur;
    if (prev && prev->free) {
        prev->size += BLK_HDR + b->size;
        prev->next = b->next;
        if (heap_tail == b) heap_tail = prev;
    }
}

void *calloc(size_t nmemb, size_t size) {
    size_t total;
    void *p;
    if (size == 0 || nmemb == 0) return malloc(1);
    if (nmemb > ((size_t)-1) / size) { errno = ENOMEM; return NULL; }
    total = nmemb * size;
    p = malloc(total);
    if (!p) return NULL;
    memset(p, 0, total);
    return p;
}

void *realloc(void *ptr, size_t size) {
    shim_block_t *b;
    void *n;
    size_t oldcap;
    if (!ptr) return malloc(size);
    if (size == 0) { free(ptr); return NULL; }
    if (size > 0x7ffffff0u) { errno = ENOMEM; return NULL; }
    b = ((shim_block_t *)ptr) - 1;
    if (b->size >= align16((uint32_t)size)) return ptr;
    n = malloc(size);
    if (!n) return NULL;
    oldcap = b->size;
    memcpy(n, ptr, oldcap);
    free(ptr);
    return n;
}

/* ------------------------------------------------------------------ */
/* parse helpers: strtol / strtoul / strtod                           */
/* ------------------------------------------------------------------ */
static int shim_digit_val(int c) {
    if (c >= '0' && c <= '9') return c - '0';
    if (c >= 'a' && c <= 'z') return c - 'a' + 10;
    if (c >= 'A' && c <= 'Z') return c - 'A' + 10;
    return -1;
}

/* Parse an unsigned magnitude.  base must be 2..36. */
static unsigned long long shim_parse_ull(const char *nptr, char **endptr,
                                         int base, int *neg, int *any,
                                         int *overflow) {
    const char *p = nptr;
    unsigned long long v = 0;
    int of = 0;
    int n = 0;

    *neg = 0;
    *any = 0;
    *overflow = 0;
    while (isspace((unsigned char)*p)) p++;
    if (*p == '+' || *p == '-') {
        *neg = (*p == '-');
        p++;
    }
    if (base == 0) {
        if (p[0] == '0' && (p[1] == 'x' || p[1] == 'X')) {
            base = 16;
            p += 2;
        } else if (p[0] == '0') {
            base = 8;
        } else {
            base = 10;
        }
    } else if (base == 16 && p[0] == '0' && (p[1] == 'x' || p[1] == 'X')) {
        p += 2;
    }
    for (;;) {
        int d = shim_digit_val((unsigned char)*p);
        if (d < 0 || d >= base) break;
        *any = 1;
        n++;
        if (!of) {
            if (v > (~0ULL - (unsigned long long)d) / (unsigned long long)base) {
                of = 1;
                v = ~0ULL;
            } else {
                v = v * (unsigned long long)base + (unsigned long long)d;
            }
        }
        p++;
    }
    (void)n;
    *overflow = of;
    if (*any) {
        if (endptr) *endptr = (char *)p;
    } else {
        if (endptr) *endptr = (char *)nptr;
    }
    return v;
}

long long strtoll(const char *s, char **endptr, int base) {
    int neg = 0, any = 0, of = 0;
    unsigned long long v;
    if (base != 0 && (base < 2 || base > 36)) {
        errno = EINVAL;
        if (endptr) *endptr = (char *)s;
        return 0;
    }
    v = shim_parse_ull(s, endptr, base, &neg, &any, &of);
    if (!any) return 0;
    if (neg) {
        if (of || v > 0x8000000000000000ULL) {
            errno = ERANGE;
            return (-0x7fffffffffffffffLL - 1);
        }
        if (v == 0x8000000000000000ULL) return (-0x7fffffffffffffffLL - 1);
        return -(long long)v;
    }
    if (of || v > 0x7fffffffffffffffULL) {
        errno = ERANGE;
        return 0x7fffffffffffffffLL;
    }
    return (long long)v;
}

unsigned long long strtoull(const char *s, char **endptr, int base) {
    int neg = 0, any = 0, of = 0;
    unsigned long long v;
    if (base != 0 && (base < 2 || base > 36)) {
        errno = EINVAL;
        if (endptr) *endptr = (char *)s;
        return 0;
    }
    v = shim_parse_ull(s, endptr, base, &neg, &any, &of);
    if (!any) return 0;
    if (of) { errno = ERANGE; return ~0ULL; }
    if (neg) v = 0ULL - v;
    return v;
}

long strtol(const char *s, char **endptr, int base) {
    int neg = 0, any = 0, of = 0;
    unsigned long long v;
    if (base != 0 && (base < 2 || base > 36)) {
        errno = EINVAL;
        if (endptr) *endptr = (char *)s;
        return 0;
    }
    v = shim_parse_ull(s, endptr, base, &neg, &any, &of);
    if (!any) return 0;
    if (neg) {
        if (of || v > 0x80000000ULL) { errno = ERANGE; return (-0x7fffffffL - 1); }
        if (v == 0x80000000ULL) return (-0x7fffffffL - 1);
        return -(long)v;
    }
    if (of || v > 0x7fffffffULL) { errno = ERANGE; return 0x7fffffffL; }
    return (long)v;
}

unsigned long strtoul(const char *s, char **endptr, int base) {
    int neg = 0, any = 0, of = 0;
    unsigned long long v;
    if (base != 0 && (base < 2 || base > 36)) {
        errno = EINVAL;
        if (endptr) *endptr = (char *)s;
        return 0;
    }
    v = shim_parse_ull(s, endptr, base, &neg, &any, &of);
    if (!any) return 0;
    if (of || v > 0xffffffffULL) { errno = ERANGE; return 0xffffffffUL; }
    if (neg) v = 0ULL - v;
    return (unsigned long)v;
}

int atoi(const char *s) { return (int)strtol(s, NULL, 10); }
long atol(const char *s) { return strtol(s, NULL, 10); }
long long atoll(const char *s) { return strtoll(s, NULL, 10); }

double strtod(const char *s, char **endptr) {
    const char *p = s;
    int neg = 0;
    double val = 0.0;
    int any = 0;
    while (isspace((unsigned char)*p)) p++;
    if (*p == '+' || *p == '-') { neg = (*p == '-'); p++; }
    while (isdigit((unsigned char)*p)) {
        val = val * 10.0 + (double)(*p - '0');
        any = 1;
        p++;
    }
    if (*p == '.') {
        double frac = 0.1;
        p++;
        while (isdigit((unsigned char)*p)) {
            val += (double)(*p - '0') * frac;
            frac *= 0.1;
            any = 1;
            p++;
        }
    }
    if (!any) {
        if (endptr) *endptr = (char *)s;
        return 0.0;
    }
    if (*p == 'e' || *p == 'E') {
        const char *ep = p + 1;
        int eneg = 0, eany = 0, exp = 0;
        if (*ep == '+' || *ep == '-') { eneg = (*ep == '-'); ep++; }
        while (isdigit((unsigned char)*ep)) {
            eany = 1;
            if (exp < 100000) exp = exp * 10 + (*ep - '0');
            ep++;
        }
        if (eany) {
            int i;
            if (exp > 400) exp = 400;
            for (i = 0; i < exp; i++) {
                if (eneg) val /= 10.0; else val *= 10.0;
            }
            p = ep;
        }
    }
    if (endptr) *endptr = (char *)p;
    return neg ? -val : val;
}

/* ------------------------------------------------------------------ */
/* rand                                                               */
/* ------------------------------------------------------------------ */
static uint32_t rng_state;
static int rng_seeded;

void srand(unsigned int seed) {
    rng_state = (uint32_t)seed;
    rng_seeded = 1;
}

int rand(void) {
    if (!rng_seeded) {
        int r = sc_sys(SC_KIND_RAND, 0, 0);
        rng_state = (r < 0) ? 1u : (uint32_t)r;
        rng_seeded = 1;
    }
    rng_state = rng_state * 1103515245u + 12345u;
    return (int)((rng_state >> 1) & 0x7fffffffu);
}

/* getenv: the sandbox has no environment; HOME is reported as a path that
 * lies outside the sandbox (absolute) so config files under $HOME are
 * denied by the capability policy and programs fall back to defaults. */
char *getenv(const char *name) {
    if (name && strcmp(name, "HOME") == 0) return (char *)"/home/stepcore";
    return NULL;
}

/* ------------------------------------------------------------------ */
/* setjmp / longjmp (see setjmp.h: longjmp is unsupported)            */
/* ------------------------------------------------------------------ */
int setjmp(jmp_buf env) {
    (void)env;
    return 0;
}

void longjmp(jmp_buf env, int val) {
    (void)env;
    (void)val;
    fprintf(stderr, "longjmp: not supported by this runtime (process exits)\n");
    exit(99);
}

/* mkdir: directories cannot be created through the effects ABI (files are
 * created by FS_WRITE; missing parents are made by the host). Fails cleanly. */
int mkdir(const char *path, mode_t mode) {
    (void)path;
    (void)mode;
    errno = EACCES;
    return -1;
}

/* ------------------------------------------------------------------ */
/* qsort / abs                                                        */
/* ------------------------------------------------------------------ */
static void shim_swap(unsigned char *a, unsigned char *b, size_t n) {
    size_t i;
    for (i = 0; i < n; i++) {
        unsigned char t = a[i];
        a[i] = b[i];
        b[i] = t;
    }
}

void qsort(void *base, size_t nmemb, size_t size,
           int (*compar)(const void *, const void *)) {
    unsigned char *b = (unsigned char *)base;
    size_t i, j;
    if (nmemb < 2 || size == 0) return;
    for (i = 1; i < nmemb; i++) {
        j = i;
        while (j > 0 && compar(b + (j - 1) * size, b + j * size) > 0) {
            shim_swap(b + (j - 1) * size, b + j * size, size);
            j--;
        }
    }
}

int abs(int x) { return x < 0 ? -x : x; }
long labs(long x) { return x < 0 ? -x : x; }
long long llabs(long long x) { return x < 0 ? -x : x; }

/* ------------------------------------------------------------------ */
/* stdio FILE objects                                                 */
/* ------------------------------------------------------------------ */
#define SHIM_POOL_FILES 16
#define SHIM_RBUF_SIZE 1024
#define SHIM_WBUF_SIZE 1024

struct FILE {
    int fd;
    int inuse;
    int line_buffered;
    int eof;
    int err;
    int has_ungot;
    int ungot;
    size_t rpos;
    size_t rlen;
    size_t wlen;
    unsigned char rbuf[SHIM_RBUF_SIZE];
    unsigned char wbuf[SHIM_WBUF_SIZE];
};

static FILE _stdin_file  = { .fd = 0, .inuse = 1 };
static FILE _stdout_file = { .fd = 1, .inuse = 1, .line_buffered = 1 };
static FILE _stderr_file = { .fd = 2, .inuse = 1, .line_buffered = 1 };

FILE *stdin  = &_stdin_file;
FILE *stdout = &_stdout_file;
FILE *stderr = &_stderr_file;

static FILE file_pool[SHIM_POOL_FILES];

static int shim_flush_stream(FILE *f) {
    if (!f || !f->inuse) return 0;
    if (f->wlen) {
        ssize_t w = shim_do_write(f->fd, f->wbuf, f->wlen);
        if (w != (ssize_t)f->wlen) {
            f->err = 1;
            f->wlen = 0;
            return -1;
        }
        f->wlen = 0;
    }
    return 0;
}

static int shim_stream_writable(FILE *f) {
    if (!f || f->fd < 0 || f->fd >= SHIM_MAX_FD) return 0;
    return fdtab[f->fd].writable;
}

static int shim_stream_readable(FILE *f) {
    if (!f || f->fd < 0 || f->fd >= SHIM_MAX_FD) return 0;
    return fdtab[f->fd].readable;
}

FILE *fopen(const char *path, const char *mode) {
    int readable = 0, writable = 0, append = 0, trunc = 0, must_exist = 0;
    FILE *f = NULL;
    int fd, i;
    char m = mode ? mode[0] : 0;
    int plus = mode && strchr(mode, '+') != NULL;
    if (m == 'r') {
        readable = 1; writable = plus; must_exist = 1;
    } else if (m == 'w') {
        readable = plus; writable = 1; trunc = 1;
    } else if (m == 'a') {
        readable = plus; writable = 1; append = 1;
    } else {
        errno = EINVAL;
        return NULL;
    }
    for (i = 0; i < SHIM_POOL_FILES; i++) {
        if (!file_pool[i].inuse) { f = &file_pool[i]; break; }
    }
    if (!f) { errno = EMFILE; return NULL; }
    fd = shim_open_file(path, readable, writable, append, trunc, must_exist);
    if (fd < 0) return NULL;
    memset(f, 0, sizeof(*f));
    f->fd = fd;
    f->inuse = 1;
    f->line_buffered = 0;
    return f;
}

int fclose(FILE *f) {
    int rc;
    int fd;
    int is_std;
    if (!f) return EOF;
    rc = shim_flush_stream(f);
    fd = f->fd;
    is_std = (f == &_stdin_file || f == &_stdout_file || f == &_stderr_file);
    if (!is_std) {
        if (fd >= 3) close(fd);
        f->inuse = 0;
    }
    return rc == 0 ? 0 : EOF;
}

int fflush(FILE *stream) {
    if (stream == NULL) {
        int rc = 0;
        if (shim_flush_stream(&_stdout_file) != 0) rc = -1;
        if (shim_flush_stream(&_stderr_file) != 0) rc = -1;
        for (int i = 0; i < SHIM_POOL_FILES; i++) {
            if (file_pool[i].inuse) {
                if (shim_flush_stream(&file_pool[i]) != 0) rc = -1;
            }
        }
        return rc == 0 ? 0 : EOF;
    }
    if (!stream->inuse) return EOF;
    return shim_flush_stream(stream) == 0 ? 0 : EOF;
}

int ungetc(int c, FILE *stream) {
    if (!stream || c == EOF) return EOF;
    stream->ungot = (unsigned char)c;
    stream->has_ungot = 1;
    stream->eof = 0;
    return (unsigned char)c;
}

int fgetc(FILE *stream) {
    unsigned char c;
    ssize_t r;
    if (!stream || !stream->inuse) return EOF;
    if (stream->has_ungot) {
        stream->has_ungot = 0;
        return stream->ungot;
    }
    if (!shim_stream_readable(stream)) { stream->err = 1; errno = EBADF; return EOF; }
    if (stream->fd == 0) {
        r = shim_do_read(stream->fd, &c, 1);
        if (r < 0) { stream->err = 1; return EOF; }
        if (r == 0) { stream->eof = 1; return EOF; }
        return (int)c;
    }
    if (stream->rpos >= stream->rlen) {
        r = shim_do_read(stream->fd, stream->rbuf, SHIM_RBUF_SIZE);
        if (r < 0) { stream->err = 1; return EOF; }
        if (r == 0) { stream->eof = 1; return EOF; }
        stream->rpos = 0;
        stream->rlen = (size_t)r;
    }
    return (int)stream->rbuf[stream->rpos++];
}

int getc(FILE *stream) { return fgetc(stream); }
int getchar(void) { return fgetc(stdin); }

int fputc(int c, FILE *stream) {
    unsigned char ch = (unsigned char)c;
    if (fwrite(&ch, 1, 1, stream) != 1) return EOF;
    return (int)ch;
}

int putc(int c, FILE *stream) { return fputc(c, stream); }
int putchar(int c) { return fputc(c, stdout); }

int fputs(const char *s, FILE *stream) {
    size_t n = strlen(s);
    if (n == 0) return 0;
    return fwrite(s, 1, n, stream) == n ? 0 : EOF;
}

int puts(const char *s) {
    if (fputs(s, stdout) == EOF) return EOF;
    if (fputc('\n', stdout) == EOF) return EOF;
    return 0;
}

char *fgets(char *s, int size, FILE *stream) {
    int i = 0;
    int c;
    if (!s || size <= 0) return NULL;
    while (i < size - 1) {
        c = fgetc(stream);
        if (c == EOF) break;
        s[i++] = (char)c;
        if (c == '\n') break;
    }
    s[i] = 0;
    if (i == 0) return NULL;
    return s;
}

size_t fread(void *ptr, size_t size, size_t nmemb, FILE *stream) {
    size_t total, got = 0;
    unsigned char *out = (unsigned char *)ptr;
    if (!stream || !stream->inuse || size == 0 || nmemb == 0) return 0;
    if (size > ((size_t)-1) / nmemb) { stream->err = 1; errno = ENOMEM; return 0; }
    total = size * nmemb;
    if (!shim_stream_readable(stream)) { stream->err = 1; errno = EBADF; return 0; }
    while (got < total) {
        if (stream->rpos < stream->rlen) {
            size_t avail = stream->rlen - stream->rpos;
            size_t chunk = total - got;
            if (chunk > avail) chunk = avail;
            memcpy(out + got, stream->rbuf + stream->rpos, chunk);
            stream->rpos += chunk;
            got += chunk;
            continue;
        }
        if (stream->fd == 0) {
            size_t want = total - got;
            ssize_t r;
            if (want > 0x7fffffffu) want = 0x7fffffffu;
            r = shim_do_read(stream->fd, out + got, want);
            if (r < 0) { stream->err = 1; break; }
            if (r == 0) { stream->eof = 1; break; }
            got += (size_t)r;
        } else {
            ssize_t r = shim_do_read(stream->fd, stream->rbuf, SHIM_RBUF_SIZE);
            if (r < 0) { stream->err = 1; break; }
            if (r == 0) { stream->eof = 1; break; }
            stream->rpos = 0;
            stream->rlen = (size_t)r;
        }
    }
    return got / size;
}

size_t fwrite(const void *ptr, size_t size, size_t nmemb, FILE *stream) {
    size_t total, done = 0;
    const unsigned char *src = (const unsigned char *)ptr;
    if (!stream || !stream->inuse || size == 0 || nmemb == 0) return 0;
    if (size > ((size_t)-1) / nmemb) { stream->err = 1; errno = ENOMEM; return 0; }
    total = size * nmemb;
    if (!shim_stream_writable(stream)) { stream->err = 1; errno = EBADF; return 0; }
    while (done < total) {
        size_t space, chunk, i;
        int do_flush = 0;
        if (stream->wlen == SHIM_WBUF_SIZE) {
            if (shim_flush_stream(stream) != 0) break;
        }
        space = SHIM_WBUF_SIZE - stream->wlen;
        chunk = total - done;
        if (chunk > space) chunk = space;
        memcpy(stream->wbuf + stream->wlen, src + done, chunk);
        stream->wlen += chunk;
        if (stream->line_buffered) {
            for (i = 0; i < chunk; i++) {
                if (src[done + i] == '\n') { do_flush = 1; break; }
            }
        }
        done += chunk;
        if (do_flush || stream->wlen == SHIM_WBUF_SIZE) {
            if (shim_flush_stream(stream) != 0) break;
        }
    }
    return done / size;
}

int feof(FILE *stream) { return stream ? stream->eof : 0; }
int ferror(FILE *stream) { return stream ? stream->err : 0; }
void clearerr(FILE *stream) { if (stream) { stream->eof = 0; stream->err = 0; } }

ssize_t getline(char **lineptr, size_t *n, FILE *stream) {
    size_t cap;
    ssize_t len = 0;
    if (!lineptr || !n || !stream) { errno = EINVAL; return -1; }
    if (*lineptr == NULL || *n == 0) {
        cap = 128;
        *lineptr = (char *)malloc(cap);
        if (!*lineptr) { errno = ENOMEM; return -1; }
        *n = cap;
    }
    cap = *n;
    for (;;) {
        int c = fgetc(stream);
        if (c == EOF) {
            if (len == 0) return -1;
            break;
        }
        if ((size_t)len + 1 >= cap) {
            char *nb;
            size_t ncap = cap * 2;
            nb = (char *)realloc(*lineptr, ncap);
            if (!nb) { errno = ENOMEM; return -1; }
            *lineptr = nb;
            *n = ncap;
            cap = ncap;
        }
        (*lineptr)[len++] = (char)c;
        if (c == '\n') break;
    }
    (*lineptr)[len] = 0;
    return len;
}

/* ------------------------------------------------------------------ */
/* printf family: vsnprintf core                                      */
/* ------------------------------------------------------------------ */
typedef struct outbuf {
    char *buf;
    size_t size;
    size_t pos;
} outbuf_t;

static void ob_putc(outbuf_t *o, char c) {
    if (o->size && o->pos + 1 < o->size) o->buf[o->pos] = c;
    o->pos++;
}

static void ob_repeat(outbuf_t *o, char c, size_t n) {
    size_t i;
    for (i = 0; i < n; i++) ob_putc(o, c);
}

static void ob_puts_n(outbuf_t *o, const char *s, size_t n) {
    size_t i;
    for (i = 0; i < n; i++) ob_putc(o, s[i]);
}

static void fmt_unsigned(outbuf_t *o, unsigned long long mag, int base,
                         int upper, int neg, int plus, int space, int alt,
                         int width, int prec, int left, int zero, int pointer) {
    char tmp[32];
    int n = 0;
    int value_zero = (mag == 0);
    char pfx[4];
    int plen = 0;
    int zeros, total, pad, i;

    if (mag == 0) {
        if (prec != 0) tmp[n++] = '0';
    } else {
        while (mag) {
            unsigned d = (unsigned)(mag % (unsigned)base);
            tmp[n++] = (char)(d < 10 ? ('0' + d) : ((upper ? 'A' : 'a') + (int)d - 10));
            mag /= (unsigned)base;
        }
    }
    if (alt && base == 8) {
        if (n == 0) {
            if (prec <= 0) tmp[n++] = '0';
        } else if (prec <= n && tmp[n - 1] != '0') {
            tmp[n++] = '0';
        }
    }
    if (pointer) {
        pfx[plen++] = '0';
        pfx[plen++] = 'x';
    } else {
        if (neg) pfx[plen++] = '-';
        else if (plus) pfx[plen++] = '+';
        else if (space) pfx[plen++] = ' ';
        if (alt && base == 16 && !value_zero) {
            pfx[plen++] = '0';
            pfx[plen++] = upper ? 'X' : 'x';
        }
    }
    zeros = (prec > n) ? (prec - n) : 0;
    total = plen + zeros + n;
    pad = (width > total) ? (width - total) : 0;

    if (left) {
        ob_puts_n(o, pfx, (size_t)plen);
        ob_repeat(o, '0', (size_t)zeros);
        for (i = n - 1; i >= 0; i--) ob_putc(o, tmp[i]);
        ob_repeat(o, ' ', (size_t)pad);
    } else if (zero && prec < 0) {
        ob_puts_n(o, pfx, (size_t)plen);
        ob_repeat(o, '0', (size_t)(pad + zeros));
        for (i = n - 1; i >= 0; i--) ob_putc(o, tmp[i]);
    } else {
        ob_repeat(o, ' ', (size_t)pad);
        ob_puts_n(o, pfx, (size_t)plen);
        ob_repeat(o, '0', (size_t)zeros);
        for (i = n - 1; i >= 0; i--) ob_putc(o, tmp[i]);
    }
}

int vsnprintf(char *buf, size_t size, const char *fmt, va_list ap) {
    outbuf_t o;
    const char *p = fmt;
    va_list cur;

    o.buf = buf;
    o.size = size;
    o.pos = 0;
    if (!fmt) return 0;
    va_copy(cur, ap);

    while (*p) {
        int left = 0, zero = 0, plus = 0, space = 0, alt = 0;
        int width = 0, prec = -1, lmod = 0;
        char spec;

        if (*p != '%') {
            ob_putc(&o, *p++);
            continue;
        }
        p++;
        for (;;) {
            if (*p == '-') left = 1;
            else if (*p == '0') zero = 1;
            else if (*p == '+') plus = 1;
            else if (*p == ' ') space = 1;
            else if (*p == '#') alt = 1;
            else break;
            p++;
        }
        if (*p == '*') {
            int w = va_arg(cur, int);
            p++;
            if (w < 0) {
                left = 1;
                width = (w == (-0x7fffffff - 1)) ? 0x7fffffff : -w;
            } else {
                width = w;
            }
            if (width > 1000000) width = 1000000;
        } else {
            while (*p >= '0' && *p <= '9') {
                if (width < 1000000) width = width * 10 + (*p - '0');
                p++;
            }
        }
        if (*p == '.') {
            p++;
            prec = 0;
            if (*p == '*') {
                int pr = va_arg(cur, int);
                p++;
                prec = pr < 0 ? -1 : pr;
                if (prec > 1000000) prec = 1000000;
            } else {
                while (*p >= '0' && *p <= '9') {
                    if (prec < 1000000) prec = prec * 10 + (*p - '0');
                    p++;
                }
            }
        }
        if (*p == 'h') {
            p++;
            if (*p == 'h') { p++; lmod = -2; } else lmod = -1;
        } else if (*p == 'l') {
            p++;
            if (*p == 'l') { p++; lmod = 2; } else lmod = 1;
        } else if (*p == 'z') {
            p++; lmod = 3;
        } else if (*p == 'j') {
            p++; lmod = 4;
        } else if (*p == 't') {
            p++; lmod = 5;
        }
        spec = *p;
        if (!spec) break;
        p++;

        if (spec == '%') {
            ob_putc(&o, '%');
        } else if (spec == 'c') {
            char ch = (char)va_arg(cur, int);
            int pad = (width > 1) ? width - 1 : 0;
            if (!left) ob_repeat(&o, ' ', (size_t)pad);
            ob_putc(&o, ch);
            if (left) ob_repeat(&o, ' ', (size_t)pad);
        } else if (spec == 's') {
            const char *s = va_arg(cur, const char *);
            size_t len = 0;
            int pad;
            if (!s) s = "(null)";
            if (prec >= 0) {
                while (len < (size_t)prec && s[len]) len++;
            } else {
                len = strlen(s);
            }
            pad = (width > (int)len) ? width - (int)len : 0;
            if (!left) ob_repeat(&o, ' ', (size_t)pad);
            ob_puts_n(&o, s, len);
            if (left) ob_repeat(&o, ' ', (size_t)pad);
        } else if (spec == 'd' || spec == 'i') {
            long long sval;
            unsigned long long mag;
            int neg;
            switch (lmod) {
            case 2: case 4: sval = va_arg(cur, long long); break;
            case 1: sval = (long long)va_arg(cur, long); break;
            case 3: sval = (long long)(int32_t)va_arg(cur, uint32_t); break;
            default: sval = (long long)va_arg(cur, int); break;
            }
            neg = (sval < 0);
            if (neg) {
                mag = (unsigned long long)(-(sval + 1));
                mag += 1ULL;
            } else {
                mag = (unsigned long long)sval;
            }
            fmt_unsigned(&o, mag, 10, 0, neg, plus, space, alt,
                         width, prec, left, zero, 0);
        } else if (spec == 'u' || spec == 'x' || spec == 'X' || spec == 'o') {
            unsigned long long uval;
            int base = (spec == 'u') ? 10 : (spec == 'o') ? 8 : 16;
            switch (lmod) {
            case 2: case 4: uval = va_arg(cur, unsigned long long); break;
            case 1: uval = (unsigned long long)va_arg(cur, unsigned long); break;
            case 3: uval = (unsigned long long)va_arg(cur, uint32_t); break;
            default: uval = (unsigned long long)va_arg(cur, unsigned int); break;
            }
            fmt_unsigned(&o, uval, base, spec == 'X', 0, plus, space, alt,
                         width, prec, left, zero, 0);
        } else if (spec == 'p') {
            uintptr_t v = (uintptr_t)va_arg(cur, void *);
            fmt_unsigned(&o, (unsigned long long)v, 16, 0, 0, 0, 0, 0,
                         width, prec, left, zero, 1);
        } else if (spec == 'n') {
            switch (lmod) {
            case 2: case 4: *va_arg(cur, long long *) = (long long)o.pos; break;
            case 1: *va_arg(cur, long *) = (long)o.pos; break;
            case 3: *va_arg(cur, uint32_t *) = (uint32_t)o.pos; break;
            default: *va_arg(cur, int *) = (int)o.pos; break;
            }
        } else {
            ob_putc(&o, '%');
            ob_putc(&o, spec);
        }
    }
    va_end(cur);
    if (size && buf) {
        if (o.pos < size) buf[o.pos] = 0;
        else buf[size - 1] = 0;
    }
    if (o.pos > 0x7fffffffu) return 0x7fffffff;
    return (int)o.pos;
}

int snprintf(char *buf, size_t size, const char *fmt, ...) {
    va_list ap;
    int r;
    va_start(ap, fmt);
    r = vsnprintf(buf, size, fmt, ap);
    va_end(ap);
    return r;
}

int vsprintf(char *buf, const char *fmt, va_list ap) {
    return vsnprintf(buf, (size_t)-1, fmt, ap);
}

int sprintf(char *buf, const char *fmt, ...) {
    va_list ap;
    int r;
    va_start(ap, fmt);
    r = vsprintf(buf, fmt, ap);
    va_end(ap);
    return r;
}

int vfprintf(FILE *stream, const char *fmt, va_list ap) {
    va_list ap2;
    int n;
    char stackbuf[512];
    char *buf = stackbuf;
    size_t w;
    if (!stream) return -1;
    va_copy(ap2, ap);
    n = vsnprintf(NULL, 0, fmt, ap2);
    va_end(ap2);
    if (n < 0) return -1;
    if ((size_t)n + 1 > sizeof(stackbuf)) {
        buf = (char *)malloc((size_t)n + 1);
        if (!buf) { errno = ENOMEM; return -1; }
    }
    vsnprintf(buf, (size_t)n + 1, fmt, ap);
    w = fwrite(buf, 1, (size_t)n, stream);
    if (buf != stackbuf) free(buf);
    if (w != (size_t)n) return -1;
    return n;
}

int fprintf(FILE *stream, const char *fmt, ...) {
    va_list ap;
    int r;
    va_start(ap, fmt);
    r = vfprintf(stream, fmt, ap);
    va_end(ap);
    return r;
}

int vprintf(const char *fmt, va_list ap) {
    return vfprintf(stdout, fmt, ap);
}

int printf(const char *fmt, ...) {
    va_list ap;
    int r;
    va_start(ap, fmt);
    r = vfprintf(stdout, fmt, ap);
    va_end(ap);
    return r;
}

void perror(const char *s) {
    const char *e = strerror(errno);
    if (s && *s) fprintf(stderr, "%s: %s\n", s, e);
    else fprintf(stderr, "%s\n", e);
}

/* ------------------------------------------------------------------ */
/* sscanf (subset sufficient for getCursorPosition and friends)       */
/* ------------------------------------------------------------------ */
int sscanf(const char *str, const char *fmt, ...) {
    va_list ap;
    const char *s = str;
    const char *f = fmt;
    int matched = 0;

    va_start(ap, fmt);
    while (*f) {
        if (isspace((unsigned char)*f)) {
            while (isspace((unsigned char)*f)) f++;
            while (isspace((unsigned char)*s)) s++;
            continue;
        }
        if (*f != '%') {
            if (*s != *f) break;
            s++;
            f++;
            continue;
        }
        f++;
        if (*f == '%') {
            if (*s != '%') break;
            s++;
            f++;
            continue;
        }
        {
            int suppress = 0;
            int width = 0;
            int lmod = 0;
            char spec;
            if (*f == '*') { suppress = 1; f++; }
            while (*f >= '0' && *f <= '9') { width = width * 10 + (*f - '0'); f++; }
            if (*f == 'h') {
                f++;
                if (*f == 'h') { f++; lmod = -2; } else lmod = -1;
            } else if (*f == 'l') {
                f++;
                if (*f == 'l') { f++; lmod = 2; } else lmod = 1;
            } else if (*f == 'z') { f++; lmod = 3; }
            else if (*f == 'j') { f++; lmod = 4; }
            else if (*f == 't') { f++; lmod = 5; }
            spec = *f;
            if (!spec) break;
            f++;

            if (spec == 'd' || spec == 'i' || spec == 'u' || spec == 'x' ||
                spec == 'X' || spec == 'o') {
                int base = (spec == 'u') ? 10 : (spec == 'd') ? 10 :
                           (spec == 'i') ? 0 : (spec == 'o') ? 8 : 16;
                char *end = NULL;
                if (spec == 'd' || spec == 'i') {
                    long long v = strtoll(s, &end, base);
                    if (end == s) break;
                    s = end;
                    if (!suppress) {
                        switch (lmod) {
                        case 2: case 4: *va_arg(ap, long long *) = v; break;
                        case 1: case 3: *va_arg(ap, long *) = (long)v; break;
                        case -1: *va_arg(ap, short *) = (short)v; break;
                        case -2: *va_arg(ap, signed char *) = (signed char)v; break;
                        default: *va_arg(ap, int *) = (int)v; break;
                        }
                        matched++;
                    }
                } else {
                    unsigned long long v = strtoull(s, &end, base);
                    if (end == s) break;
                    s = end;
                    if (!suppress) {
                        switch (lmod) {
                        case 2: case 4: *va_arg(ap, unsigned long long *) = v; break;
                        case 1: case 3: *va_arg(ap, unsigned long *) = (unsigned long)v; break;
                        case -1: *va_arg(ap, unsigned short *) = (unsigned short)v; break;
                        case -2: *va_arg(ap, unsigned char *) = (unsigned char)v; break;
                        default: *va_arg(ap, unsigned int *) = (unsigned int)v; break;
                        }
                        matched++;
                    }
                }
            } else if (spec == 's') {
                const char *start;
                size_t count = 0;
                while (isspace((unsigned char)*s)) s++;
                if (*s == 0) break;
                start = s;
                while (*s && !isspace((unsigned char)*s) &&
                       (width == 0 || count < (size_t)width)) {
                    s++;
                    count++;
                }
                if (!suppress) {
                    char *dst = va_arg(ap, char *);
                    memcpy(dst, start, count);
                    dst[count] = 0;
                    matched++;
                }
            } else if (spec == 'c') {
                int w = width ? width : 1;
                int i;
                char *dst = suppress ? NULL : va_arg(ap, char *);
                for (i = 0; i < w; i++) {
                    if (*s == 0) break;
                    if (dst) dst[i] = *s;
                    s++;
                }
                if (i == 0) break;
                if (!suppress) matched++;
            } else {
                break;
            }
        }
    }
    va_end(ap);
    return matched;
}

/* ------------------------------------------------------------------ */
/* exit / atexit / abort                                              */
/* ------------------------------------------------------------------ */
#define SHIM_MAX_ATEXIT 32
static void (*atexit_funcs[SHIM_MAX_ATEXIT])(void);
static int atexit_count;

int atexit(void (*func)(void)) {
    if (!func || atexit_count >= SHIM_MAX_ATEXIT) return -1;
    atexit_funcs[atexit_count++] = func;
    return 0;
}

void _Exit(int status) {
    sc_exit_args_t a;
    a.code = status;
    sc_sys(SC_KIND_EXIT, (int)(uintptr_t)&a, (int)sizeof(a));
    for (;;) {}
}

void exit(int status) {
    while (atexit_count > 0) {
        void (*fn)(void) = atexit_funcs[--atexit_count];
        fn();
    }
    fflush(NULL);
    _Exit(status);
}

void abort(void) {
    _Exit(134);
}

/* ------------------------------------------------------------------ */
/* time / sleep                                                       */
/* ------------------------------------------------------------------ */
static int64_t shim_now_us(void) {
    int64_t now = 0;
    int r = sc_sys(SC_KIND_NOW_US, (int)(uintptr_t)&now, (int)sizeof(now));
    if (r < 0) { errno = -r; return -1; }
    return now;
}

time_t time(time_t *tloc) {
    int64_t us = shim_now_us();
    time_t s;
    if (us < 0) return (time_t)-1;
    s = (time_t)(us / 1000000LL);
    if (tloc) *tloc = s;
    return s;
}

clock_t clock(void) {
    int64_t us = shim_now_us();
    if (us < 0) return (clock_t)-1;
    return (clock_t)us;
}

int gettimeofday(struct timeval *tv, void *tz) {
    int64_t us;
    (void)tz;
    us = shim_now_us();
    if (us < 0) return -1;
    if (tv) {
        tv->tv_sec = (time_t)(us / 1000000LL);
        tv->tv_usec = (suseconds_t)(us % 1000000LL);
    }
    return 0;
}

int usleep(useconds_t usec) {
    sc_sleep_args_t a;
    int r;
    a.us = (uint32_t)usec;
    r = sc_sys(SC_KIND_SLEEP, (int)(uintptr_t)&a, (int)sizeof(a));
    if (r < 0) { errno = -r; return -1; }
    return 0;
}

unsigned int sleep(unsigned int seconds) {
    if (seconds > 0xffffffffu / 1000000u) seconds = 0xffffffffu / 1000000u;
    if (usleep((useconds_t)(seconds * 1000000u)) != 0) return seconds;
    return 0;
}

/* ------------------------------------------------------------------ */
/* termios / ioctl                                                    */
/* ------------------------------------------------------------------ */
int tcgetattr(int fd, struct termios *term) {
    (void)fd;
    if (term) memset(term, 0, sizeof(*term));
    return 0;
}

int tcsetattr(int fd, int optional_actions, const struct termios *term) {
    (void)fd;
    (void)optional_actions;
    (void)term;
    return 0;
}

int tcflush(int fd, int queue_selector) {
    (void)fd;
    (void)queue_selector;
    return 0;
}

int tcdrain(int fd) {
    (void)fd;
    return 0;
}

int cfgetispeed(const struct termios *t) { return t ? (int)t->c_ispeed : 0; }
int cfgetospeed(const struct termios *t) { return t ? (int)t->c_ospeed : 0; }

int ioctl(int fd, unsigned long request, ...) {
    va_list ap;
    struct winsize *ws;
    (void)fd;
    va_start(ap, request);
    ws = va_arg(ap, struct winsize *);
    va_end(ap);
    if (request != TIOCGWINSZ || !ws) {
        errno = ENOTTY;
        return -1;
    }
    {
        uint16_t cols = 0, rows = 0;
        sc_tty_size_args_t a;
        int r;
        a.cols_ptr = (uint32_t)(uintptr_t)&cols;
        a.rows_ptr = (uint32_t)(uintptr_t)&rows;
        r = sc_sys(SC_KIND_TTY_SIZE, (int)(uintptr_t)&a, (int)sizeof(a));
        if (r < 0) { errno = -r; return -1; }
        ws->ws_row = rows;
        ws->ws_col = cols;
        ws->ws_xpixel = 0;
        ws->ws_ypixel = 0;
    }
    return 0;
}

/* ------------------------------------------------------------------ */
/* signal (stored, never delivered in MVP)                            */
/* ------------------------------------------------------------------ */
#define SHIM_NSIG 65
static sighandler_t shim_signals[SHIM_NSIG];

sighandler_t signal(int signum, sighandler_t handler) {
    sighandler_t old;
    if (signum <= 0 || signum >= SHIM_NSIG || signum == SIGKILL || signum == SIGSTOP) {
        errno = EINVAL;
        return SIG_ERR;
    }
    old = shim_signals[signum];
    if (old == (sighandler_t)0) old = SIG_DFL;
    shim_signals[signum] = handler;
    return old;
}

int raise(int signum) {
    (void)signum;
    return 0;
}
