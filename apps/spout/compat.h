/* StepCore build compat header for Spout (forced with -include).
 * The upstream sources rely on implicit declarations (pre-C99 style) and on
 * platform glue headers; nothing in the game sources is modified. */
#ifndef _SC_SPOUT_COMPAT_H
#define _SC_SPOUT_COMPAT_H

#include <unistd.h>
#include <fcntl.h>

void pceAppInit(void);
void pceAppProc(int cnt);
void pceAppExit(void);

#endif
