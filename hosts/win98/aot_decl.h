/* Declarations for the runtime API of a `stepcore aot`-generated C module
 * (a step-core app: hello-step / breakout / mandel). The generated file is
 * compiled as a separate translation unit and linked with the host. */
#ifndef SC98_AOT_DECL_H
#define SC98_AOT_DECL_H
#include <stdint.h>

void*       sc_create(void);
void        sc_destroy(void* rt);
uint8_t*    sc_mem_ptr(void* rt);
uint32_t    sc_mem_len(void* rt);
uint32_t    sc_mem_pages(void* rt);
const char* sc_trap_msg(void* rt);
int         sc_exp_sc_in_buf(void* rt, uint64_t* io);
int         sc_exp_sc_state_buf(void* rt, uint64_t* io);
int         sc_exp_step(void* rt, uint64_t* io);

#endif
