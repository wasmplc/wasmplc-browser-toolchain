/* WasmPLC Python soft-task runtime - MicroPython embed config for a
 * freestanding wasm32 build (no emscripten, no WASI, zero imports).
 *
 * The production descendant of the spike's config
 * (wasmplc-server/benchmarks/python_inscan/mpconfigport.h) with one deliberate flip:
 * the COMPILER is OUT and the persistent-code LOADER is IN. A program's
 * Python is frozen to bytecode by mpy-cross at build time
 * (toolchain/py_tasks.py), so a syntax error fails the build instead of
 * faulting the device, and the module carries no parser.
 */
#include <port/mpconfigport_common.h>

#define MICROPY_CONFIG_ROM_LEVEL     (MICROPY_CONFIG_ROM_LEVEL_MINIMUM)

/* Bytecode arrives pre-compiled (.mpy); nothing on the device parses
 * Python source. */
#define MICROPY_ENABLE_COMPILER      (0)
#define MICROPY_PERSISTENT_CODE_LOAD (1)

/* Tracebacks carry file AND line ('File "super.py", line 12, in scan') -
 * the actionable half of a fault report. Off at the minimum ROM level;
 * the bytes it costs are line-number tables in the frozen bytecode. */
#define MICROPY_ENABLE_SOURCE_LINE   (1)

#define MICROPY_ENABLE_GC            (1)
#define MICROPY_PY_GC                (1)
#define MICROPY_PY_SYS               (0)

/* A supervisory task reads REAL/LREAL setpoints and TIME values (i64
 * microseconds - T#1h is 3.6e9 us, past 31-bit small ints), so floats
 * and big ints are in. The spike ran without either; these are the two
 * additions a real process-image binding forces. */
#define MICROPY_PY_BUILTINS_FLOAT    (1)
#define MICROPY_FLOAT_IMPL           (MICROPY_FLOAT_IMPL_DOUBLE)
#define MICROPY_LONGINT_IMPL         (MICROPY_LONGINT_IMPL_MPZ)

/* wasm has no architecture-specific non-local return, so MicroPython
 * falls back to setjmp/longjmp (py/nlr.h) - built as wasm exceptions
 * (wasmplc-toolchain/wasmplc-build/mpy/eh/, wasmplc-build's wasm_eh.rs), which the WasmPLC
 * WAMR fork runs in AOT and in its interpreter. Until 2026-12-20 they
 * were built on Binaryen's Asyncify instead (plain core wasm, but twice
 * the code and a 256 KB stack). */
#define MICROPY_NLR_SETJMP           (1)

/* No host time source in a zero-import module; the scan engine owns time. */
#define MICROPY_PY_TIME              (0)

/* Conservative GC register spill via setjmp. With wasm exceptions it
 * spills nothing the collector can use: a wasm function's locals are the
 * engine's, out of linear memory. What makes the scan sound now is that
 * a collection runs only when no Python frame is live
 * (wasmplc-toolchain/wasmplc-build/mpy/eh/wasm_eh_setjmp.c, "GC"). (Under Asyncify, until
 * 2026-12-20, this setjmp copied every instrumented frame's locals into
 * linear memory where the collector walked, and that was the argument.)
 * It stays set: it does no harm. */
#define MICROPY_GCREGS_SETJMP        (1)

/* Bound Python recursion in Python: the limit is WASMPLC_PY_STACK_LIMIT,
 * 24 KB of the 32 KB wasm stack (wasm_eh.rs), about 217 levels of
 * Python recursion - the check turns exceeding that into a catchable
 * RuntimeError instead of a raw out-of-bounds trap. (Under Asyncify each
 * nlr_buf_t held a ~8 KB stack capture and the stack took ~20 levels.) */
#define MICROPY_STACK_CHECK          (1)
