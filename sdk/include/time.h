#ifndef _SC_TIME_H
#define _SC_TIME_H

#include <stddef.h>
#include <sys/types.h>

#ifdef __cplusplus
extern "C" {
#endif

#ifndef _SC_TIME_T_DEFINED
#define _SC_TIME_T_DEFINED
typedef long long time_t;
#endif

typedef long clock_t;
#define CLOCKS_PER_SEC 1000000L

struct timespec {
    time_t tv_sec;
    long tv_nsec;
};

struct timeval;

time_t time(time_t *tloc);
clock_t clock(void);
int gettimeofday(struct timeval *tv, void *tz);

#ifdef __cplusplus
}
#endif

#endif /* _SC_TIME_H */
