#ifndef _SC_SETJMP_H
#define _SC_SETJMP_H

/* StepCore libc-shim setjmp/longjmp: setjmp stores nothing and returns 0;
 * longjmp is not supported (no non-local jump across wasm frames) and exits
 * with status 99 after a diagnostic.  Programs that only use setjmp as a
 * "restart point" marker still compile and run until a restart is requested. */

typedef long jmp_buf[8];

#ifdef __cplusplus
extern "C" {
#endif

int setjmp(jmp_buf env);
void longjmp(jmp_buf env, int val);

#ifdef __cplusplus
}
#endif

#endif /* _SC_SETJMP_H */
