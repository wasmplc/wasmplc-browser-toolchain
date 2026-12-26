/* matiec_glue.c - static glue bridging matiec-generated C to WasmPLC's ABI.
 *
 * Compiled alongside matiec's own output (Config0.c, Res0.c - which
 * #include POUS.c/POUS.h internally) and matiec's lib/C headers. Not
 * generated per-project for the process image: it works for any project
 * by including that project's LOCATED_VARIABLES.h (on the include path)
 * through the same two-pass X-macro trick matiec's own reference host
 * (matiec/tests/plc.c) uses - except targeting struct fields instead of
 * independent globals, so WasmPLC's ABI (one contiguous, offset-
 * addressable process image, wasmplc-core/spec/abi.md §2) holds instead of matiec's
 * default "each located variable is its own global" layout.
 *
 * retain_t *is* per-project generated (wasmplc-toolchain/wasmplc-build/src/matiec_retain.rs writes
 * retain_layout.h + retain_bridge.c into the same build directory) -
 * unlike located variables, matiec has no reusable X-macro list of
 * VAR-RETAIN fields to hook generically, so building retain_t and the
 * field-by-field restore/backup functions needs real per-project
 * information (matiec's instance global name, field types).
 */
#include <stdarg.h>
#include <stdint.h>
#include "iec_std_lib.h"
#include "retain_layout.h" /* generated: retain_t, magic word included */
#include "aux_layout.h" /* generated: aux_t (wasmplc-toolchain/wasmplc-build/src/matiec_aux.rs) */

#define WASM_EXPORT(name) __attribute__((export_name(name), visibility("default")))

/* matiec's generated code reads this for TIME-typed operations (same
 * global matiec/tests/plc.c declares). */
TIME __CURRENT_TIME;

/* wasmplc-1 packed process image (wasmplc-core/spec/abi.md §2a). matiec's generated
 * code dereferences a whole-typed pointer per located variable, so it can
 * never address a packed bit directly -- instead its per-variable struct
 * lives on as a private SHADOW, and pi_copy_in()/pi_copy_out() below move
 * values between the shadow and the ABI-visible packed byte array PI[]
 * around each scan (the classic soft-PLC copy-in/copy-out). Aliasing then
 * holds by construction: %IX0.3 and %IB0 both source from I-space byte 0.
 *
 * The per-variable byte/bit constants come straight from the address
 * tokens in LOCATED_VARIABLES.h (the same tokens matiec_symbols.rs parses
 * for the symbol table); the space sizes the preprocessor can't fold
 * arrive via the generated pi_layout.h (wasmplc-build, from the same
 * layout pass -- one algorithm, one source of truth). */
#include "pi_layout.h" /* generated: WASMPLC_PI_I_BYTES/Q_BASE/M_BASE/SIZE */

#define __LOCATED_VAR(type, name, ...) type name;
typedef struct {
#include "LOCATED_VARIABLES.h"
} pi_shadow_t;
#undef __LOCATED_VAR

static pi_shadow_t SHADOW;
static pi_shadow_t SHADOW_PREV; /* snapshot after copy-in -- diff base for copy-out */

#define __LOCATED_VAR(type, name, ...) type *name = &SHADOW.name;
#include "LOCATED_VARIABLES.h"
#undef __LOCATED_VAR

/* Sized 1 minimum so the no-located-variables case stays a valid array;
 * pi_size() reports the real (possibly zero) ABI size regardless. */
uint8_t PI[WASMPLC_PI_SIZE ? WASMPLC_PI_SIZE : 1];

#define PI_BASE_I 0
#define PI_BASE_Q WASMPLC_PI_Q_BASE
#define PI_BASE_M WASMPLC_PI_M_BASE

/* copy-in: EVERY class (I, Q, and M), not inputs-only -- the packed image
 * is the authoritative state (host `write`s to outputs between scans must
 * survive into the shadow, and a program reading its own outputs must see
 * them). X-class loads one bit; B/W/D/L memcpy their bytes (type-agnostic,
 * no punning UB, little-endian by construction on wasm32). */
#define PI_IN_X(cls, name, byte, bit) \
    SHADOW.name = (uint8_t)((PI[PI_BASE_##cls + (byte)] >> (bit)) & 1u);
#define PI_IN_MEM(cls, name, byte) \
    __builtin_memcpy(&SHADOW.name, &PI[PI_BASE_##cls + (byte)], sizeof(SHADOW.name));
#define PI_IN_B PI_IN_MEM
#define PI_IN_W PI_IN_MEM
#define PI_IN_D PI_IN_MEM
#define PI_IN_L PI_IN_MEM

static void pi_copy_in(void)
{
#define __LOCATED_VAR(type, name, cls, sz, ...) PI_IN_##sz(cls, name, __VA_ARGS__)
#include "LOCATED_VARIABLES.h"
#undef __LOCATED_VAR
}

/* copy-out: Q and M only (inputs are the drivers' to write), and
 * diff-based -- a variable reaches the packed image only if the program
 * actually changed it this scan. That's what lets a wide view declared
 * for bulk READING (%QB0) coexist with individual bit writes (%QX0.1)
 * without the stale byte shadow clobbering the fresh bit every scan.
 * Conflicting writes to genuinely overlapping Q/M locations in one scan
 * resolve by declaration order, last one wins -- documented in
 * wasmplc-core/spec/abi.md §2a and warned about at build time (matiec_symbols.rs).
 * g_pi_force_out lifts the diff for init()'s one full mirror, so the
 * packed image holds the IEC cold defaults before the first publish. */
static int g_pi_force_out;

/* Freestanding wasm32 has no libc memcmp (and unlike memcpy, the builtin
 * has no native lowering -- wasm-ld: undefined symbol) -- a byte loop is
 * plenty for <=8-byte fields. */
static int pi_bytes_differ(const void *a, const void *b, unsigned long n)
{
    const unsigned char *pa = (const unsigned char *)a;
    const unsigned char *pb = (const unsigned char *)b;
    for (unsigned long i = 0; i < n; i++) {
        if (pa[i] != pb[i]) return 1;
    }
    return 0;
}

/* matiec compares strings with __builtin_memcmp (iec_lib_memcmp,
 * lib/C/iec_std_lib.h:78), which on freestanding wasm32 is a CALL to
 * memcmp - and there is no libc to answer it. So every `=`, `<` or `>`
 * between two STRINGs, and STRING_TO_BOOL, failed at LINK with "undefined
 * symbol: memcmp" (measured 2026-10-03). The C library's own contract:
 * the sign of the first differing byte, as unsigned char. Strings are at
 * most STR_MAX_LEN (126) bytes, so a byte loop is all it needs. */
int memcmp(const void *a, const void *b, unsigned long n)
{
    const unsigned char *pa = (const unsigned char *)a;
    const unsigned char *pb = (const unsigned char *)b;
    for (unsigned long i = 0; i < n; i++) {
        if (pa[i] != pb[i]) return pa[i] < pb[i] ? -1 : 1;
    }
    return 0;
}

/* THE MATH matiec's standard functions call. matiec DECLARES these
 * (lib/C/iec_std_lib.h:63-74) and defines none: since its 2025-08
 * "PLC only calls Runtime, not libC directly" change, generated code
 * calls the runtime instead of <math.h>, and the runtime is expected to
 * pass each one on to the C library - Beremiz's own runtimes do exactly
 * this, one line each (beremiz f28549b9, the plc_<os>_main.c of every
 * target).
 *
 * A program module has no C library, so every SQRT, SIN, ..., LN, LOG,
 * EXPT, STRING_TO_REAL and REAL_TO_INT failed at LINK with "undefined
 * symbol: iec_lib_...". The functions underneath come from
 * wasmplc-toolchain/modkit/libm/ (musl's, for a module without one) or, in a module
 * with Python tasks, from the wasi-libc that is linked in anyway.
 *
 * Prototypes here rather than <math.h>: this file is compiled with no C
 * library's headers at all. */
double acos(double);
double asin(double);
double atan(double);
double cos(double);
double exp(double);
double fmod(double, double);
double log(double);
double log10(double);
double pow(double, double);
double sin(double);
double sqrt(double);
double tan(double);

double iec_lib_acos(double x) { return acos(x); }
double iec_lib_asin(double x) { return asin(x); }
double iec_lib_atan(double x) { return atan(x); }
double iec_lib_cos(double x) { return cos(x); }
double iec_lib_exp(double x) { return exp(x); }
/* matiec calls it in exactly one place, __real_round(), with y=1, to
 * implement IEC's round-half-to-EVEN (examples/demo_real_to_int.st). */
double iec_lib_fmod(double x, double y) { return fmod(x, y); }
double iec_lib_log(double x) { return log(x); }
double iec_lib_log10(double x) { return log10(x); }
double iec_lib_pow(double x, double y) { return pow(x, y); }
double iec_lib_sin(double x) { return sin(x); }
double iec_lib_sqrt(double x) { return sqrt(x); }
double iec_lib_tan(double x) { return tan(x); }

/* And the text: every *_TO_STRING - INT_TO_STRING ("%lld"),
 * REAL_TO_STRING ("%.10g"), DWORD_TO_STRING ("16#%llx"), TIME, DATE, TOD
 * and DT ("T#%dd%dh%dm%ds%gms", "TOD#%2.2d:%2.2d:%09.6f", ...) - formats
 * through iec_lib_snprintf, which failed at LINK the same way. Beremiz
 * passes it to libc's vsnprintf; so does this, which is musl's from
 * wasmplc-toolchain/modkit/printf/ in a module without a C library (its README), or
 * wasi-libc's in one with Python tasks. */
int vsnprintf(char *, size_t, const char *, va_list);

int iec_lib_snprintf(char *s, size_t maxlen, const char *format, ...)
{
    va_list ap;
    int n;

    va_start(ap, format);
    n = vsnprintf(s, maxlen, format, ap);
    va_end(ap);
    return n;
}

#define PI_OUTCLS_I 0
#define PI_OUTCLS_Q 1
#define PI_OUTCLS_M 1
#define PI_OUT_X(cls, name, byte, bit) \
    if (PI_OUTCLS_##cls && (g_pi_force_out || SHADOW.name != SHADOW_PREV.name)) { \
        uint8_t m_ = (uint8_t)(1u << (bit)); \
        if (SHADOW.name) PI[PI_BASE_##cls + (byte)] |= m_; \
        else PI[PI_BASE_##cls + (byte)] &= (uint8_t)~m_; \
    }
#define PI_OUT_MEM(cls, name, byte) \
    if (PI_OUTCLS_##cls && (g_pi_force_out || \
            pi_bytes_differ(&SHADOW.name, &SHADOW_PREV.name, sizeof(SHADOW.name)))) \
        __builtin_memcpy(&PI[PI_BASE_##cls + (byte)], &SHADOW.name, sizeof(SHADOW.name));
#define PI_OUT_B PI_OUT_MEM
#define PI_OUT_W PI_OUT_MEM
#define PI_OUT_D PI_OUT_MEM
#define PI_OUT_L PI_OUT_MEM

static void pi_copy_out(void)
{
#define __LOCATED_VAR(type, name, cls, sz, ...) PI_OUT_##sz(cls, name, __VA_ARGS__)
#include "LOCATED_VARIABLES.h"
#undef __LOCATED_VAR
}

#define PI_RETAIN_MAGIC 0x50524F4Bu

retain_t RET;

/* generated by matiec_retain.rs's retain_bridge.c: field-by-field copies
 * between RET and matiec's real instance global - not a raw memcpy,
 * since RET's layout and the instance struct's layout are two different
 * (independently computed) things that happen to hold the same values. */
extern void wasmplc_retain_restore(retain_t *RET);
extern void wasmplc_retain_backup(retain_t *RET);

WASM_EXPORT("pi_offset") uint32_t pi_offset(void) { return (uint32_t)(uintptr_t)&PI[0]; }
WASM_EXPORT("pi_size") uint32_t pi_size(void) { return (uint32_t)WASMPLC_PI_SIZE; }
/* Where M begins: the bytes before it are I and Q, physical I/O, which a
 * controller refuses to take a write into (wasmplc-core/spec/abi.md §2a). */
WASM_EXPORT("pi_io_size") uint32_t pi_io_size(void) { return (uint32_t)WASMPLC_PI_M_BASE; }
WASM_EXPORT("retain_offset") uint32_t retain_offset(void) { return (uint32_t)(uintptr_t)&RET; }
WASM_EXPORT("retain_size") uint32_t retain_size(void) { return (uint32_t)sizeof(RET); }

/* Retain migration hooks for changed-layout online change (wasmplc-core/spec/abi.md §5).
 * The host can't reach into matiec's per-instance globals, and RET's
 * layout differs from theirs, so these two exports let scan engine drive the
 * field-by-field bridge during an activate that migrates a changed retain
 * layout:
 *   retain_backup  - copy the (freshly cold-initialized) instance globals
 *                    into RET, so RET holds this module's IEC cold defaults
 *                    for every retained variable. The host calls this right
 *                    after a cold init to materialize defaults it can then
 *                    selectively overwrite with carried-over values.
 *   retain_restore - copy RET back into the instance globals. The host
 *                    calls this after overlaying carried values into RET,
 *                    pushing the migrated state (carried where matched,
 *                    cold-default where newly added) into the live program.
 * On a same-layout swap neither is needed - the host raw-copies RET and
 * init()'s magic-word path restores it (see init() below). */
WASM_EXPORT("retain_backup") void retain_backup(void) { wasmplc_retain_backup(&RET); }
WASM_EXPORT("retain_restore") void retain_restore(void) { wasmplc_retain_restore(&RET); }

/* Non-located, non-retained variables (plain PROGRAM locals + FB
 * interface members like a TON timer's ET/Q) -- wasmplc-toolchain/wasmplc-build/src/matiec_aux.rs.
 * Backup-only: unlike RET, nothing here is persisted state to restore on
 * init, it's recomputed live by the program every scan, so there's no
 * aux_restore counterpart. One field at a time can be written, below. */
aux_t AUX;
extern void wasmplc_aux_backup_window(aux_t *AUX, unsigned lo, unsigned hi);

/* The window of the aux region the host reads (wasmplc-core/spec/abi.md §5a): aux
 * offsets [AUX_LO, AUX_HI). The whole region until the host says
 * otherwise; empty, nothing copied, when it asks for none. */
static uint32_t AUX_LO = 0, AUX_HI = UINT32_MAX;

/* The aux region out of the program: whole, or the host's window. */
static void aux_backup(void)
{
    if (AUX_LO < AUX_HI)
        wasmplc_aux_backup_window(&AUX, AUX_LO, AUX_HI);
}

WASM_EXPORT("aux_offset") uint32_t aux_offset(void) { return (uint32_t)(uintptr_t)&AUX; }
WASM_EXPORT("aux_size") uint32_t aux_size(void) { return (uint32_t)sizeof(AUX); }
/* From now on only aux offsets [off, off + size) are kept current between
 * scans, none for size 0 - and that window is brought up to date at once,
 * so a stopped program reads right too (wasmplc-core/spec/abi.md §5a). 1. */
WASM_EXPORT("aux_window") uint32_t aux_window(uint32_t off, uint32_t size)
{
    const uint32_t end = (uint32_t)sizeof(AUX);
    AUX_LO = off < end ? off : end;
    AUX_HI = size <= end - AUX_LO ? AUX_LO + size : end;
    aux_backup();
    return 1u;
}

/* A WRITE TO A VARIABLE WITH NO ADDRESS (wasmplc-core/spec/abi.md §5c): a program's
 * plain VAR, a VAR RETAIN, a global, a function block's input - what an
 * operator's setpoint is, on every vendor's PLC. The host cannot reach
 * matiec's instance globals, so it puts the value's bytes in WRITE_BOX and
 * names where they go; the generated wasmplc_<region>_write copies them
 * into the region AND the variable the program reads. Between scans only,
 * like every call into the module. 1 when written, 0 when that region
 * holds no writable variable of that size at that offset. */
#define WASMPLC_REGION_RETAIN 1u
#define WASMPLC_REGION_AUX 2u
static uint8_t WRITE_BOX[256]; /* a matiec STRING, the largest value, is 127 */
extern int wasmplc_retain_write(retain_t *RET, uint32_t offset, const void *bytes, uint32_t size);
extern int wasmplc_aux_write(aux_t *AUX, uint32_t offset, const void *bytes, uint32_t size);

WASM_EXPORT("write_box") uint32_t write_box(void) { return (uint32_t)(uintptr_t)WRITE_BOX; }
WASM_EXPORT("write_box_size") uint32_t write_box_size(void) { return (uint32_t)sizeof(WRITE_BOX); }
WASM_EXPORT("write_var") uint32_t write_var(uint32_t region, uint32_t offset, uint32_t size)
{
    if (size > sizeof(WRITE_BOX))
        return 0;
    if (region == WASMPLC_REGION_RETAIN)
        return wasmplc_retain_write(&RET, offset, WRITE_BOX, size) ? 1u : 0u;
    if (region == WASMPLC_REGION_AUX)
        return wasmplc_aux_write(&AUX, offset, WRITE_BOX, size) ? 1u : 0u;
    return 0;
}

/* Which task is executing right now, 1-based into wasmplc.tasks; 0 between
 * tasks (wasmplc-core/spec/abi.md §3b). Maintained by the generated __wrap_ shims that
 * matiec_tasks.rs puts around each task's POU body, so matiec's own
 * dispatch in config_run__ is untouched.
 *
 * It exists for the one reader that cannot ask politely: the scan
 * watchdog. When a scan never returns, the RT thread is stuck inside this
 * module and no export can be called - so the answer to "which task hung"
 * has to be a plain value in linear memory the host can read from
 * outside. Nothing else consumes it; it is written twice per task
 * execution and never read by the program. */
uint32_t wasmplc_current_task = 0;
WASM_EXPORT("current_task_offset")
uint32_t current_task_offset(void) { return (uint32_t)(uintptr_t)&wasmplc_current_task; }

/* Which tasks executed during the scan that is running now: bit (i-1) for
 * the same 1-based index (wasmplc-core/spec/abi.md §3b). Cleared at the top of every
 * scan(), so after scan() returns it describes exactly that scan.
 *
 * The host has the only clock - a module imports nothing, not even time -
 * so it can measure a scan but cannot see inside one. This mask is what
 * lets it attribute a scan's cost: when exactly one task ran, the scan's
 * duration IS that task's duration, which is what per-task overrun
 * detection needs. Tasks past 32 are not represented; a CONFIGURATION
 * with that many is beyond anything this scope contemplates. */
uint32_t wasmplc_task_ran_mask = 0;
WASM_EXPORT("task_ran_mask_offset")
uint32_t task_ran_mask_offset(void) { return (uint32_t)(uintptr_t)&wasmplc_task_ran_mask; }

/* How many task bodies executed during this scan - NOT how many distinct
 * tasks (the mask answers that). The two differ whenever the scan engine's
 * period is longer than matiec's common tick: the catch-up loop below
 * runs config_run__ once per elapsed tick, so a 1 ms task driven by a
 * 10 ms scan executes ten times inside one scan().
 *
 * Without this the host cannot tell "one execution that took 3 ms" from
 * "ten executions of 300 us each", and charging the second against a
 * 1 ms period faults a task that is comfortably meeting it. Cleared with
 * the mask at the top of every scan(). */
uint32_t wasmplc_task_runs = 0;
WASM_EXPORT("task_runs_offset")
uint32_t task_runs_offset(void) { return (uint32_t)(uintptr_t)&wasmplc_task_runs; }

extern void config_init__(void);
extern void config_run__(unsigned long tick);

/* Generated by wasmplc-toolchain/wasmplc-build/src/matiec_tasks.rs (task_bridge.c) -- calls task
 * `idx`'s body function directly, bypassing matiec's own tick-modulo
 * gating in RES0_run__ entirely. Purely additive: scan() below never
 * calls this, so it costs nothing on the normal RUN hot path. Only
 * the scan engine's opt-in `profile` protocol command (spec/scan engine-
 * protocol.md) calls it, once per due task per simulated tick, timing
 * each call itself -- the ABI's zero-imports rule means wasm can't read
 * a clock, so per-task timing can only happen host-side, around a
 * host-initiated call like this one. */
extern void wasmplc_task_run(unsigned int idx);

#ifdef WASMPLC_HAS_PY
/* The Python soft-task bridge (generated py_bridge.c, spec/languages.md
 * §4): Python tasks ride matiec's own tick - wasmplc_py_tick fires each
 * one on its divisor inside the catch-up loop below, exactly the gate
 * matiec generates for its own tasks. Every one of these entry points
 * enters Python through wasmplc_drive() (wasmplc-toolchain/wasmplc-build/mpy/eh/setjmp.h),
 * which runs any deferred collection once no
 * Python frame is live. */
#include "py_layout.h" /* generated: WASMPLC_PY_FIRST_INDEX et al. */
extern void wasmplc_py_init(void);
extern void wasmplc_py_tick(unsigned long tick);
extern void wasmplc_py_task_run(uint32_t idx);
extern int wasmplc_py_faulted(void);
extern void wasmplc_py_retain_cold_init(void);
#ifdef WASMPLC_PY_DEBUG
/* Statement-level stepping (debug builds, spec/debugging.md §2b): a
 * breakpoint stops the tick part way by replay (a longjmp out of it;
 * wasmplc-toolchain/wasmplc-build/mpy/eh/wasm_eh_setjmp.c). While the stop stands, scan() is a no-op - the world holds, time does not
 * accumulate, and the host continues via the bridge's
 * wasmplc_dbg_resume export, never via scan(). */
extern int wasmplc_paused(void);
extern int wasmplc_py_tick_take_done(unsigned long tick);
/* The bridge's resume: the stopped task gone on from, and the Python
 * tasks of the tick after it. */
extern uint32_t wasmplc_py_dbg_resume(void);
#endif
#endif

WASM_EXPORT("task_run")
void task_run(uint32_t idx)
{
#ifdef WASMPLC_HAS_PY
    if (idx >= WASMPLC_PY_FIRST_INDEX) {
        wasmplc_py_task_run(idx - WASMPLC_PY_FIRST_INDEX);
        return;
    }
#endif
    wasmplc_task_run(idx);
}

static unsigned long g_tick;

/* matiec's standard-library FBs that carry elapsed time (TON/TOF/TP and
 * friends, matiec/lib/timer.txt) treat __CURRENT_TIME as a free-running
 * absolute clock -- e.g. TON does `START_TIME := CURRENT_TIME` on a
 * rising edge, then `ET := CURRENT_TIME - START_TIME` every scan after.
 * That only produces a real elapsed duration if CURRENT_TIME keeps
 * growing across calls; accumulated in g_current_time_ns (integer
 * nanoseconds, no float drift) and split into __CURRENT_TIME's
 * {tv_sec, tv_nsec} representation below. Reset alongside g_tick on
 * init() so a fresh instance gets a fresh time origin. */
static uint64_t g_current_time_ns;

/* The time scan() has accumulated towards the next tick (below). Reset
 * by init() with the rest: a scan that traps inside the catch-up loop
 * leaves the tick it was running unconsumed here, and a cold restart
 * that kept it would run the task twice on its first scan. */
static uint64_t g_accum_ns;

WASM_EXPORT("init")
void init(void)
{
    g_tick = 0;
    g_current_time_ns = 0;
    g_accum_ns = 0;
    wasmplc_current_task = 0;
    wasmplc_task_ran_mask = 0;
    wasmplc_task_runs = 0;
    __CURRENT_TIME.tv_sec = 0;
    __CURRENT_TIME.tv_nsec = 0;
    /* config_init__() unconditionally resets every variable - including
     * VAR RETAIN ones - to its IEC cold default (matiec sets a flag bit
     * for retain bookkeeping, but doesn't itself skip re-initialization).
     * So: let it run first, then restore over the top when our own magic
     * says there's real retained state to restore - same "init() then
     * selectively overwrite" shape wasmplc-core/spec/abi.md §5 describes, just applied
     * after matiec's init instead of guarding it. */
    config_init__();
    if (RET.magic == PI_RETAIN_MAGIC) {
        wasmplc_retain_restore(&RET);
    } else {
        RET.magic = PI_RETAIN_MAGIC;
#ifdef WASMPLC_HAS_PY
        /* Python RETAIN keys live in the region itself (write-through,
         * no instance global to restore into), so a cold start is the
         * one moment their declared defaults must be materialized -
         * which is also what hands an ADDED key its default through
         * the scan engine's migration flow (cold init -> backup -> overlay ->
         * restore, wasmplc-core/spec/abi.md §5). */
        wasmplc_py_retain_cold_init();
#endif
    }
    /* One full (non-diffed) Q/M mirror so the packed image reflects the
     * IEC cold defaults config_init__ just set, before the first scan or
     * shm publish ever looks at it. */
    g_pi_force_out = 1;
    pi_copy_out();
    g_pi_force_out = 0;
#ifdef WASMPLC_HAS_PY
    /* After the image holds its cold defaults, so the VM's own init (and
     * a future __init__-style hook) reads real values, never stale ones. */
    wasmplc_py_init();
    if (wasmplc_py_faulted()) {
        /* A module body that failed - an import that raised, a
         * module-level exception - is a program that can never execute a
         * scan. Trap HERE, inside init, because that is what makes the
         * ACTIVATION fail: the scan engine's cmd_activate refuses on a trapped
         * init BEFORE it tears down the outgoing program's I/O drivers,
         * so the device keeps running what it was running instead of
         * swapping in a program whose first scan would fault it.
         *
         * Nothing is lost by trapping early: py_fault already reset the
         * log ring and printed the traceback into it, so the file and
         * line still reach the operator through the same surface a
         * scan-time fault uses. */
        __builtin_trap();
    }
#endif
}

/* matiec computes common_ticktime__ (the fastest configured TASK's
 * period, in ns) and derives every other task's tick-modulo divisor
 * relative to it (e.g. a 50ms task alongside a 10ms one gets divisor 5) -
 * config_run__(tick) assumes tick advances exactly once per
 * common_ticktime__. WasmPLC's own scan() period (the scan engine's --dt-us) is
 * a separate, unrelated number - advancing tick once per scan() call
 * regardless of elapsed time would silently mis-time any config with
 * more than one TASK the moment the two periods don't match. Accumulate
 * real elapsed time instead and only advance tick when a full
 * common_ticktime__ has actually elapsed, catching up with more than one
 * config_run__() per scan() if WasmPLC is running slower than matiec's
 * fastest task expects. */
extern unsigned long long common_ticktime__;

WASM_EXPORT("scan")
uint32_t scan(int32_t dt_us)
{
#if defined(WASMPLC_HAS_PY) && defined(WASMPLC_PY_DEBUG)
    if (wasmplc_paused()) {
        /* Stopped at a breakpoint: nothing runs, nothing accrues. */
        return (uint32_t)g_tick;
    }
#endif
    /* Copy-in first, snapshot second: the program body sees the packed
     * image's current truth (driver inputs AND host writes), and copy-out
     * below diffs against exactly what this scan started from. */
    pi_copy_in();
    SHADOW_PREV = SHADOW;

    wasmplc_task_ran_mask = 0; /* both describe THIS scan only (wasmplc-core/spec/abi.md §3b) */
    wasmplc_task_runs = 0;

    g_current_time_ns += (uint64_t)dt_us * 1000u;
    __CURRENT_TIME.tv_sec = (int64_t)(g_current_time_ns / 1000000000ull);
    __CURRENT_TIME.tv_nsec = (int32_t)(g_current_time_ns % 1000000000ull);
    g_accum_ns += (uint64_t)dt_us * 1000u;
    while (common_ticktime__ > 0 && g_accum_ns >= common_ticktime__) {
#ifdef WASMPLC_HAS_PY
#ifdef WASMPLC_PY_DEBUG
        if (wasmplc_py_tick_take_done(g_tick)) {
            /* This tick's python half was finished out-of-band by a
             * resume; its IEC half ran before the pause. Just advance. */
            g_tick++;
            g_accum_ns -= common_ticktime__;
            continue;
        }
#endif
        /* Python tasks share matiec's tick: the IEC tasks due this tick
         * run first (interlocks before supervision), then the bridge
         * fires any Python task whose divisor matches. */
        config_run__(g_tick);
        wasmplc_py_tick(g_tick);
#ifdef WASMPLC_PY_DEBUG
        if (wasmplc_paused()) {
            /* A breakpoint stopped this tick mid-way: keep g_tick AND
             * the accumulated time (the tick is unfinished - the resume
             * path completes it), hold the world. The retain and aux
             * regions get what the IEC tasks of the tick left, for the
             * host to read while it stands (wasmplc-core/spec/abi.md §2b). The image
             * does not: a Python task reads it as last published, and
             * must go on reading the same after the stop - it is copied
             * out when the tick is whole (wasmplc_dbg_resume, below). */
            wasmplc_retain_backup(&RET);
            aux_backup();
            return (uint32_t)g_tick;
        }
#endif
        g_tick++;
#else
        config_run__(g_tick++);
#endif
        g_accum_ns -= common_ticktime__;
    }
    pi_copy_out();
    /* Keep RET current every scan so the scan engine's raw retain-byte copy
     * (wasmplc-runtime-linux/spec/scan-engine-protocol.md §2, activate online) carries this
     * scan's values forward, not whatever was there at last restore. */
    wasmplc_retain_backup(&RET);
    aux_backup();
#ifdef WASMPLC_HAS_PY
    if (wasmplc_py_faulted()) {
        /* An uncaught Python exception is a wasm trap, which scan engine
         * turns into a recoverable FAULT (stop+reset); the traceback is
         * in the module's log ring. Trapping HERE - after copy-out and
         * the backups - publishes the last coherent state first. */
        __builtin_trap();
    }
#endif
    return (uint32_t)g_tick;
}

#if defined(WASMPLC_HAS_PY) && defined(WASMPLC_PY_DEBUG)
/* Go on from a stop: 1 if it stopped again, 0 when the tick it was in is
 * finished (wasmplc-core/spec/abi.md §2b). The bridge finishes the Python tasks; the
 * tick then being whole, what its IEC tasks wrote to the image goes out
 * here - the next scan() copies the image in first, and would lose it.
 * SHADOW_PREV is still what the scan that stopped started from. */
WASM_EXPORT("wasmplc_dbg_resume")
uint32_t wasmplc_dbg_resume(void)
{
    if (!wasmplc_paused())
        return 0u;
    uint32_t again = wasmplc_py_dbg_resume();
    if (!again)
        pi_copy_out();
    wasmplc_retain_backup(&RET);
    aux_backup();
    return again;
}
#endif
