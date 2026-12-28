#ifndef _SC_SYS_TYPES_H
#define _SC_SYS_TYPES_H

#include <stddef.h>
#include <stdint.h>

typedef int ssize_t;
typedef long long off_t;
typedef int pid_t;
typedef unsigned int mode_t;
typedef unsigned int uid_t;
typedef unsigned int gid_t;

#ifndef _SC_TIME_T_DEFINED
#define _SC_TIME_T_DEFINED
typedef long long time_t;
#endif

#ifndef _SC_SUSECONDS_T_DEFINED
#define _SC_SUSECONDS_T_DEFINED
typedef long long suseconds_t;
#endif

typedef unsigned int useconds_t;

#endif /* _SC_SYS_TYPES_H */
