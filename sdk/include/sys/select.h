#ifndef _SC_SYS_SELECT_H
#define _SC_SYS_SELECT_H

#include <sys/types.h>

#ifdef __cplusplus
extern "C" {
#endif

#define FD_SETSIZE 128

struct timeval;

typedef struct {
    unsigned long fds_bits[4];
} fd_set;

#define FD_ZERO(set) do { int _i; for (_i = 0; _i < 4; _i++) (set)->fds_bits[_i] = 0; } while (0)
#define FD_SET(fd, set) do { int _f = (fd); if (_f >= 0 && _f < FD_SETSIZE) (set)->fds_bits[_f / 32] |= (1UL << (_f % 32)); } while (0)
#define FD_CLR(fd, set) do { int _f = (fd); if (_f >= 0 && _f < FD_SETSIZE) (set)->fds_bits[_f / 32] &= ~(1UL << (_f % 32)); } while (0)
#define FD_ISSET(fd, set) (((fd) >= 0 && (fd) < FD_SETSIZE) ? (((set)->fds_bits[(fd) / 32] & (1UL << ((fd) % 32))) != 0) : 0)

int select(int nfds, fd_set *readfds, fd_set *writefds,
           fd_set *exceptfds, struct timeval *timeout);

#ifdef __cplusplus
}
#endif

#endif /* _SC_SYS_SELECT_H */
