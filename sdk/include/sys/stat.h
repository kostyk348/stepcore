#ifndef _SC_SYS_STAT_H
#define _SC_SYS_STAT_H

#include <sys/types.h>

#ifdef __cplusplus
extern "C" {
#endif

#define S_IREAD  0400
#define S_IWRITE 0200
#define S_IRUSR  S_IREAD
#define S_IWUSR  S_IWRITE
#define S_IRGRP  0040
#define S_IWGRP  0020
#define S_IROTH  0004
#define S_IWOTH  0002
#define S_IRWXU  (S_IRUSR | S_IWUSR)

#define S_IFMT   0170000
#define S_IFDIR  0040000
#define S_IFREG  0100000

#define S_ISDIR(m) (((m) & S_IFMT) == S_IFDIR)
#define S_ISREG(m) (((m) & S_IFMT) == S_IFREG)

struct stat {
    mode_t st_mode;
    off_t st_size;
};

int stat(const char *path, struct stat *buf);
int mkdir(const char *path, mode_t mode);

#ifdef __cplusplus
}
#endif

#endif /* _SC_SYS_STAT_H */
