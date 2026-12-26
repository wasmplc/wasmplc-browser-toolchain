/* The runtime half of LLVM's wasm setjmp/longjmp lowering
 * (-mllvm -wasm-enable-sjlj): the same three functions as wasi-libc's
 * setjmp/wasm32/rt.c, which a WasmPLC program does not link (rt.c needs
 * the tag imported). Its own file: a translation unit that calls setjmp
 * gets these declared by the lowering and cannot define them too. See
 * setjmp.h and wasm_eh_setjmp.c. */
#include <stdint.h>
#include "setjmp.h"

/* LLVM's "alternative translation" (llvm#84137): the jmp_buf records which
 * invocation of which function set it, and at which label; a longjmp
 * throws a pointer to {env, val} inside it with the tag __c_longjmp. */
struct jb {
    void *invocation;
    uint32_t label;
    struct { void *env; int val; } arg;
};
_Static_assert(sizeof(struct jb) <= sizeof(jmp_buf), "jmp_buf too small");

/* The tag LLVM's lowering catches and __builtin_wasm_throw(1, ...) throws:
 * one i32, the address of {env, val}. Defined here, not imported, so the
 * program keeps zero imports. */
__asm__(".globl __c_longjmp\n.tagtype __c_longjmp i32\n__c_longjmp:\n");

void __wasm_setjmp(void *env, uint32_t label, void *invocation) {
    ((struct jb *)env)->invocation = invocation;
    ((struct jb *)env)->label = label;
}
uint32_t __wasm_setjmp_test(void *env, void *invocation) {
    struct jb *j = env;
    return j->invocation == invocation ? j->label : 0;
}
void __wasm_longjmp(void *env, int val) {
    struct jb *j = env;
    j->arg.env = env;
    j->arg.val = val ? val : 1;
    __builtin_wasm_throw(1 /* C longjmp tag */, &j->arg);
}
