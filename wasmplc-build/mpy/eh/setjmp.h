/* setjmp.h - setjmp/longjmp as WASM EXCEPTIONS, for every program with
 * Python tasks and every debug build (wasmplc-toolchain/wasmplc-build/PYTHON.md §2a). Shadows
 * wasi-libc's: this directory is first on the include path. (Until
 * 2026-12-20 a ../setjmp.h built them with Asyncify instead; it is gone.)
 *
 * Every translation unit is compiled with `-mexception-handling -mllvm
 * -wasm-enable-sjlj`: LLVM turns each function that calls setjmp into a
 * try/catch of the tag __c_longjmp, and each longjmp into a throw of it.
 * The engine unwinds the frames - V8 natively, WAMR AOT in the WasmPLC
 * fork (wasm-micro-runtime-eh, doc/aot_exception_handling.md). Nothing is
 * saved or rewound, so jmp_buf is four words, not a copy of the stack.
 * The runtime half is wasm_eh_setjmp.c. */
#ifndef WASMPLC_EH_SETJMP_H
#define WASMPLC_EH_SETJMP_H

/* {function invocation id, label, {env, val}}: see wasm_eh_setjmp.c */
typedef void *jmp_buf[4];

int setjmp(jmp_buf env) __attribute__((returns_twice));
_Noreturn void longjmp(jmp_buf env, int val);

/* The bridge enters Python through this: it runs `entry`, then any
 * collection deferred while Python was running (wasm_eh_setjmp.c, GC).
 * (asyncify_drive until 2026-12-20, from the Asyncify runtime this
 * replaced.) */
void wasmplc_drive(void (*entry)(void));

#ifdef WASMPLC_PY_DEBUG
/* The debugger, by REPLAY (wasm_eh_setjmp.c): a stop abandons the run
 * that met it, and a resume runs it again from a snapshot of memory
 * taken when it started, silently up to the stop, then on. (Until
 * 2026-12-20 the second and third were wasmplc_asyncify_paused and
 * _resume, from the Asyncify debugger, which parked and rewound the
 * run.) */
void wasmplc_pause(void);              /* stop here: does not return when it stops */
int wasmplc_paused(void);     /* a stop is standing */
int wasmplc_resume(void);     /* go on from it: 1 if it stopped again */
/* For the hooks: call once per statement that could stop, before
 * deciding; 0 while a resume is replaying up to its stop. */
int wasmplc_replay_event(void);
/* 1 while replaying: what the run already printed is not printed again. */
int wasmplc_replay_muted(void);
/* State written after a stop, which a resume must not turn back. */
void wasmplc_replay_keep(volatile void *at, unsigned long size);
#endif

#endif
