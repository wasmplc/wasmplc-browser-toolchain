/* WasmPLC Python DEBUG runtime config - the production config plus the
 * VM's per-line trace hooks (statement-level stepping, TODO.md's G0-G5
 * plan). A module built with this tree carries settrace instrumentation
 * and is simulator-only; the qstr tables depend on the config, so this
 * directory generates its OWN embed tree (micropython_embed/ here),
 * sibling to the production one:
 *
 *     make -C wasmplc-toolchain/wasmplc-build/mpy/debug MPY_DIR=/path/to/micropython
 */
#include "../mpconfigport.h"

/* Per-line/call/return trace events in the bytecode VM (py/profile.c).
 * The hook is installed from C (mp_prof_settrace) - the sys module
 * stays out. Forces MICROPY_PERSISTENT_CODE_SAVE=1 upstream, which is
 * dead weight (the .mpy writer) a debug build can afford. */
#define MICROPY_PY_SYS_SETTRACE      (1)
