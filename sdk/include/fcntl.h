#ifndef _SC_FCNTL_H
#define _SC_FCNTL_H

#include <sys/types.h>

#ifdef __cplusplus
extern "C" {
#endif

/* POSIX programs that include <fcntl.h> and use read/write/close expect
 * their declarations to be visible; pull in <unistd.h> like glibc does. */
#include <unistd.h>

#define O_RDONLY   0
#define O_WRONLY   1
#define O_RDWR     2
#define O_ACCMODE  3

#define O_CREAT    000100
#define O_EXCL     000200
#define O_NOCTTY   000400
#define O_TRUNC    001000
#define O_APPEND   002000
#define O_NONBLOCK 004000
#define O_DSYNC    010000
#define O_DIRECTORY 0200000
#define O_CLOEXEC  02000000

#define F_DUPFD 0
#define F_GETFD 1
#define F_SETFD 2
#define F_GETFL 3
#define F_SETFL 4

int open(const char *path, int flags, ...);
int fcntl(int fd, int cmd, ...);

#ifdef __cplusplus
}
#endif

#endif /* _SC_FCNTL_H */
