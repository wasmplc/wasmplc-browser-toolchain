/* iecf_glue.c - what makes iecf's C a module of WasmPLC's ABI (wasmplc-core/spec/abi.md).
 *
 * iecf writes portable C around one context structure and asks the
 * platform for three things (iecf's docs/c-output.md): a process image,
 * the time, and a scheduler of its task functions. This is that platform,
 * the same file for every project; what differs between projects is in
 * the generated iecf_layout.h (wasmplc-toolchain/wasmplc-build/src/iecf_module.rs).
 *
 * - The process image is used IN PLACE: the context is pointed at PI[],
 *   I then Q then M, and the program reads and writes the packed bytes
 *   itself. No shadow, no copy (wasmplc-core/spec/abi.md §2a's contract, met directly).
 * - The retain and aux regions are copies, as the ABI describes them:
 *   iecf keeps a TIME as 32-bit milliseconds and a DATE as 32-bit seconds,
 *   and the ABI has each as IEC's 64-bit nanoseconds (§6), so a value is
 *   converted where it is copied into or out of a region. Where each
 *   variable is in the context is not known when the module is built - an
 *   offset is the C compiler's - so it is found once, at init, by walking
 *   iecf's own symbol and type tables along the steps iecf_layout.h gives.
 * - The tasks run on a tick, the greatest common divisor of their
 *   intervals, each on the ticks its interval divides (wasmplc-core/spec/abi.md §3).
 * - A fault (a division by zero, an index out of its bounds: iecf stops
 *   the task and records where) is a trap, with its text in the log ring
 *   for the runtime to show (§2, log_offset).
 */
#include <stddef.h>
#include <stdint.h>

/* The program's elementary values, as variables and their types' leaves
 * (iecf_layout.h). A leaf is one value of a type - of a variable's own,
 * or of each element of an array - where it lies from the start of the
 * variable or element, in the context and in its region; a variable is
 * where it starts, how many elements it has, and which leaves are its.
 * The variables of one type share its leaves, and an array's elements
 * are one element's leaves, so the table grows with the types and the
 * variables, not with every element of every instance: a program fits
 * the one 64 KB page an ESP32-S3 gives it. Each place in the context is
 * a constant expression of iecf's symbol table as constants (its
 * docs/c-output.md §6, <P>_SYM_<i> and <P>_TYPE_<t>_...), worked out by
 * the C compiler: nothing of iecf's table is read at run time, so none
 * of it is linked in. The values in order - variable by variable,
 * element by element, leaf by leaf - are the ABI's (wasmplc-core/spec/abi.md §6). */
typedef struct {
    uint32_t at;     /* in the context, from its variable's or element's start */
    uint32_t offset; /* in its region, likewise */
    uint32_t stride; /* in its region, from one element to the next */
    uint16_t size;   /* in its region */
    uint16_t csize;  /* in the context */
    uint8_t conv;    /* WASMPLC_CONV_* */
    uint8_t fixed;   /* 1: not written from outside (a chart's own state) */
    uint16_t limits; /* a subrange's: 1 + its row in WASMPLC_RANGES, 0 none */
} wasmplc_leaf_t;

typedef struct {
    uint32_t at;     /* in the context */
    uint32_t offset; /* in its region, its first value's */
    uint32_t stride; /* in the context, from one element to the next */
    uint32_t count;  /* its elements; 1 for any other variable */
    uint32_t first;  /* its leaves, WASMPLC_LEAVES[first .. first + n) */
    uint16_t n;
    uint8_t region;  /* WASMPLC_REGION_* */
} wasmplc_var_t;

/* A subrange's limits (iecf's JSON, docs/c-output.md §6), as its base
 * integer's bits: compared signed or not. */
typedef struct {
    uint64_t low;
    uint64_t high;
    uint8_t is_signed;
} wasmplc_range_t;

#define WASMPLC_REGION_RETAIN 1u
#define WASMPLC_REGION_AUX 2u

#define WASMPLC_CONV_COPY 0u   /* the same bytes on both sides */
#define WASMPLC_CONV_MS 1u     /* signed 32-bit ms   <-> 64-bit ns (TIME) */
#define WASMPLC_CONV_UMS 2u    /* unsigned 32-bit ms <-> 64-bit ns (TOD) */
#define WASMPLC_CONV_US 3u     /* unsigned 32-bit s  <-> 64-bit ns (DATE, DT) */
#define WASMPLC_CONV_STRING 4u /* the same bytes; a written one is ended */

#include "iecf_layout.h" /* generated: the project's header, WASMPLC_* */

#define WASM_EXPORT(name) __attribute__((export_name(name), visibility("default")))

#define PI_RETAIN_MAGIC 0x50524F4Bu

static WASMPLC_CTX_T CTX;

#define PI_SIZE (WASMPLC_I_BYTES + WASMPLC_Q_BYTES + WASMPLC_M_BYTES)
/* Sized 1 at least, so a program with no address is still valid C. */
static uint8_t PI[PI_SIZE ? PI_SIZE : 1];
static uint64_t RET_[(WASMPLC_RETAIN_SIZE + 7u) / 8u + 1u]; /* aligned for any value */
static uint64_t AUX_[(WASMPLC_AUX_SIZE + 7u) / 8u + 1u];
#define RET ((uint8_t *)RET_)
#define AUX ((uint8_t *)AUX_)

/* One value as the glue reaches it: its leaf, and where it is in the
 * context and in its region. */
typedef struct {
    const wasmplc_leaf_t *leaf;
    uint8_t *at;
    uint8_t *to;
} wasmplc_value_t;

/* Variable v's element k's leaf j. */
static wasmplc_value_t value_of(const wasmplc_var_t *v, uint32_t k, uint32_t j)
{
    const wasmplc_leaf_t *leaf = &WASMPLC_LEAVES[v->first + j];
    uint8_t *region = v->region == WASMPLC_REGION_RETAIN ? RET : AUX;
    return (wasmplc_value_t){leaf, (uint8_t *)&CTX + v->at + k * v->stride + leaf->at,
                            region + v->offset + leaf->offset + k * leaf->stride};
}

/* The i-th value, in the ABI's order. */
static wasmplc_value_t value_at(uint32_t i)
{
    for (uint32_t x = 0; x < WASMPLC_VAR_COUNT; x++) {
        const wasmplc_var_t *v = &WASMPLC_VARS[x];
        uint32_t m = v->count * v->n;
        if (i < m)
            return value_of(v, i / v->n, i % v->n);
        i -= m;
    }
    return (wasmplc_value_t){NULL, NULL, NULL};
}

/* Each value, in the ABI's order: `i` its index, `val` it. */
#define FOR_VALUES(i, val)                                                        \
    for (uint32_t x_ = 0, i = 0; x_ < WASMPLC_VAR_COUNT; x_++)                     \
        for (uint32_t k_ = 0; k_ < WASMPLC_VARS[x_].count; k_++)                   \
            for (uint32_t j_ = 0; j_ < WASMPLC_VARS[x_].n; j_++, i++)              \
                for (wasmplc_value_t val = value_of(&WASMPLC_VARS[x_], k_, j_); val.leaf; val.leaf = NULL)
/* The copy out after each scan (backup), worked out once at the first
 * init from where each value is: an op copies n bytes as they are - a run
 * of values laid out alike on both sides, an array's elements, a
 * structure's fields and the padding between them - or converts one time
 * value, its WASMPLC_CONV_* in n's top byte; OP_LEAF there: leaf_out of
 * the value at from and to, its leaf WASMPLC_LEAVES[n's other bits], for
 * any other value - its places kept, not looked up again each scan. Each
 * region's ops in a row. */
#define OP_LEAF 0xFFu
typedef struct {
    const uint8_t *from;
    uint8_t *to;
    uint32_t n;
} wasmplc_op_t;
/* At most WASMPLC_OPS_MAX ops: a value past them in its region is copied
 * on its own, after them (OPS_REST, backup). 256 ops, 3 KB, are most
 * programs' whole plan - a run of values laid out alike is one op - where
 * an op for every value was 12 bytes a value, too many for the one 64 KB
 * page an ESP32-S3 gives a program of ~1,000 values. */
#define WASMPLC_OPS_MAX 256u
#define OPS_CAP (WASMPLC_LEAF_COUNT < WASMPLC_OPS_MAX ? (WASMPLC_LEAF_COUNT ? WASMPLC_LEAF_COUNT : 1u) : WASMPLC_OPS_MAX)
static wasmplc_op_t OPS[OPS_CAP];
/* Each region's first value the plan has no op for; WASMPLC_LEAF_COUNT, none. */
static uint32_t OPS_REST[3];
/* A region's ops are in order of their kind, each kind a loop of its own
 * (backup): OPS_AT[region][kind] the first of the kind, [OP_KINDS] the
 * end. The kinds: a copy of 1, 2, 4, 8 or another number of bytes, a time
 * of each conversion, a value through leaf_out. */
enum { K1, K2, K4, K8, KN, KMS, KUMS, KUS, KLEAF, OP_KINDS };
static uint32_t OPS_AT[3][OP_KINDS + 1];
static void plan(void);
static int g_resolved;

static uint8_t WRITE_BOX[256];

uint32_t wasmplc_current_task = 0;
uint32_t wasmplc_task_ran_mask = 0;
uint32_t wasmplc_task_runs = 0;

static uint64_t g_tick;
static uint64_t g_accum_ns;

#ifdef WASMPLC_HAS_PY
/* The Python tasks' bridge (generated py_bridge.c, spec/languages.md §4;
 * wasmplc-toolchain/wasmplc-build/PYTHON.md). Python tasks share this glue's tick: declared to
 * iecf as TASKs with no program, they are in its task table and so in
 * the tick's greatest common divisor, and wasmplc_py_tick runs each on
 * its divisor after the IEC tasks of the tick. The bridge enters Python
 * only through wasmplc_drive (mpy/eh/setjmp.h), so a
 * collection never runs while a Python frame is live. */
#include "py_layout.h" /* generated: WASMPLC_PY_FIRST_INDEX et al. */
extern void wasmplc_py_init(void);
extern void wasmplc_py_tick(unsigned long tick);
extern void wasmplc_py_task_run(uint32_t idx);
extern int wasmplc_py_faulted(void);
extern void wasmplc_py_retain_cold_init(void);
#ifdef WASMPLC_PY_DEBUG
extern int wasmplc_paused(void);
extern int wasmplc_py_tick_take_done(unsigned long tick);
/* The bridge's half of a resume: a stop in a Python task gone on from. */
extern uint32_t wasmplc_py_dbg_resume(void);
#endif
/* One log ring in a module, and with Python it is the HAL's
 * (mpy/wasmplc_hal.c), which exports it: a fault here is said there. */
extern void wasmplc_hal_log_reset(void);
extern void mp_hal_stdout_tx_strn_cooked(const char *str, size_t len);
static void log_reset(void) { wasmplc_hal_log_reset(); }
static void log_char(char c) { mp_hal_stdout_tx_strn_cooked(&c, 1); }
#else
/* ---- the log ring: the last fault's text (wasmplc-core/spec/abi.md §2) -------------- */
static char LOG[160];
static uint32_t g_log_len;
static void log_reset(void) { g_log_len = 0; }
static void log_char(char c)
{
    if (g_log_len < sizeof(LOG) - 1u)
        LOG[g_log_len++] = c;
}
#endif

static void log_text(const char *s)
{
    while (*s)
        log_char(*s++);
}

static void log_number(uint32_t n)
{
    char digits[10];
    uint32_t count = 0;
    do {
        digits[count++] = (char)('0' + n % 10u);
        n /= 10u;
    } while (n);
    while (count)
        log_char(digits[--count]);
}

static const char *fault_text(uint16_t code)
{
    switch (code) {
    case IECF_FAULT_DIVISION_BY_ZERO: return "division by zero";
    case IECF_FAULT_INDEX: return "array index out of its bounds";
    case IECF_FAULT_MUX: return "MUX: K selects no input";
    case IECF_FAULT_NEGATIVE: return "negative shift count";
    case IECF_FAULT_IMAGE: return "the process image is smaller than the program's addresses";
    case IECF_FAULT_NULL: return "NULL reference dereferenced";
    default: return "fault";
    }
}

/* The fault the program met, said in the ring, and a trap: the runtime
 * turns a trap into its FAULT state and reads the ring for the reason. */
static void fail(void)
{
    log_reset();
    log_text(fault_text(CTX.fault.code));
    if (CTX.fault.line) {
        log_text(" in ");
        log_text(WASMPLC_POU_NAMES[CTX.fault.pou]);
        log_text(", line ");
        log_number(CTX.fault.line);
    }
    log_text("\n");
    __builtin_trap();
}

/* ---- where each value is ------------------------------------------------ */
/* Each value's place is a constant (wasmplc_leaf_t.at), and that it is
 * the size iecf's C gives it the C compiler checked (iecf_layout.h,
 * wasmplc_sizes_agree); what is left is the copy's plan. */
static void resolve(void)
{
    plan();
    g_resolved = 1;
}

#define NS_PER_MS INT64_C(1000000)
#define NS_PER_S INT64_C(1000000000)

/* The program's value into its region, as the ABI has it (§6). */
static void leaf_out(const wasmplc_value_t *val)
{
    const wasmplc_leaf_t *leaf = val->leaf;
    const uint8_t *from = val->at;
    uint8_t *to = val->to;
    int64_t ns;
    switch (leaf->conv) {
    case WASMPLC_CONV_MS: {
        int32_t v;
        __builtin_memcpy(&v, from, 4);
        ns = (int64_t)v * NS_PER_MS;
        break;
    }
    case WASMPLC_CONV_UMS: {
        uint32_t v;
        __builtin_memcpy(&v, from, 4);
        ns = (int64_t)v * NS_PER_MS;
        break;
    }
    case WASMPLC_CONV_US: {
        uint32_t v;
        __builtin_memcpy(&v, from, 4);
        ns = (int64_t)v * NS_PER_S;
        break;
    }
    default:
        __builtin_memcpy(to, from, leaf->size);
        return;
    }
    __builtin_memcpy(to, &ns, 8);
}

/* A subrange's value from outside - written, or restored from the retain
 * region - within its limits, as iecf clamps the program's own stores
 * (IEC 61131-3 6.4.4.4): iecf's code may then count on them. `size`
 * bytes, little-endian as wasm is. */
static void keep_within(uint8_t *to, uint16_t size, const wasmplc_range_t *r)
{
    uint64_t u = 0;
    __builtin_memcpy(&u, to, size);
    if (r->is_signed) {
        int64_t v = size == 1 ? (int64_t)(int8_t)u
                  : size == 2 ? (int64_t)(int16_t)u
                  : size == 4 ? (int64_t)(int32_t)u
                              : (int64_t)u;
        int64_t lo = (int64_t)r->low, hi = (int64_t)r->high;
        v = v < lo ? lo : v > hi ? hi : v;
        u = (uint64_t)v;
    } else {
        u = u < r->low ? r->low : u > r->high ? r->high : u;
    }
    __builtin_memcpy(to, &u, size);
}

/* A value of the ABI's into the program's variable: what the variable
 * cannot hold becomes the nearest it can. */
static void leaf_in(const wasmplc_value_t *val, const uint8_t *from)
{
    const wasmplc_leaf_t *leaf = val->leaf;
    uint8_t *to = val->at;
    int64_t ns;
    switch (leaf->conv) {
    case WASMPLC_CONV_MS: {
        int32_t v;
        __builtin_memcpy(&ns, from, 8);
        ns /= NS_PER_MS;
        v = ns > INT32_MAX ? INT32_MAX : ns < INT32_MIN ? INT32_MIN : (int32_t)ns;
        __builtin_memcpy(to, &v, 4);
        return;
    }
    case WASMPLC_CONV_UMS:
    case WASMPLC_CONV_US: {
        uint32_t v;
        __builtin_memcpy(&ns, from, 8);
        ns /= leaf->conv == WASMPLC_CONV_UMS ? NS_PER_MS : NS_PER_S;
        v = ns > (int64_t)UINT32_MAX ? UINT32_MAX : ns < 0 ? 0u : (uint32_t)ns;
        __builtin_memcpy(to, &v, 4);
        return;
    }
    case WASMPLC_CONV_STRING:
        __builtin_memcpy(to, from, leaf->size - 1u);
        to[leaf->size - 1u] = 0u;
        return;
    default:
        __builtin_memcpy(to, from, leaf->size);
        if (leaf->limits)
            keep_within(to, leaf->csize, &WASMPLC_RANGES[leaf->limits - 1u]);
    }
}

/* The ops, region by region: a value copied as it is (its bytes the same
 * on both sides - a STRING's are, n + 1 zero-ended) joins the op before
 * when it lies after it at the same distance in the context as in the
 * region, so the bytes between are copied with it and land on no other
 * value: padding, 7 at most, and the holes of the times between.
 * iecf_module.rs lays a variable out as iecf's C does, a time leaving a
 * hole of its 32 bits there and its 64 after the variable's other
 * values, so a block of values with times among them is still one copy.
 * A time is an op of its own, converted after every copy (backup) - so
 * a copy that crosses its 64 bits, the distances agreeing by chance, is
 * put right by it - and so is any other value. */
static uint32_t op_kind(const wasmplc_op_t *op)
{
    switch (op->n >> 24) {
    case 0u: return op->n == 1u ? K1 : op->n == 2u ? K2 : op->n == 4u ? K4 : op->n == 8u ? K8 : KN;
    case WASMPLC_CONV_MS: return KMS;
    case WASMPLC_CONV_UMS: return KUMS;
    case WASMPLC_CONV_US: return KUS;
    default: return KLEAF;
    }
}

/* Each aux variable's bytes in the region, [VAR_LO, VAR_HI): from its
 * first element's values to its last's, worked out with the plan - so a
 * window skips a variable outside it with one compare (backup_rest). An
 * aux region is at most 16 KB (wasmplc-core/spec/abi.md §5a), so 16 bits each. */
static uint16_t VAR_LO[WASMPLC_VAR_COUNT ? WASMPLC_VAR_COUNT : 1u];
static uint16_t VAR_HI[WASMPLC_VAR_COUNT ? WASMPLC_VAR_COUNT : 1u];

static void plan(void)
{
    uint32_t k = 0;
    for (uint32_t x = 0; x < WASMPLC_VAR_COUNT; x++) {
        const wasmplc_var_t *v = &WASMPLC_VARS[x];
        uint32_t lo = UINT32_MAX, hi = 0;
        for (uint32_t j = 0; v->region == WASMPLC_REGION_AUX && v->count && j < v->n; j++) {
            const wasmplc_value_t a = value_of(v, 0, j), z = value_of(v, v->count - 1, j);
            const uint32_t o = (uint32_t)(a.to - AUX), e = (uint32_t)(z.to - AUX) + z.leaf->size;
            lo = o < lo ? o : lo;
            hi = e > hi ? e : hi;
        }
        VAR_LO[x] = (uint16_t)(lo > 0xFFFFu ? 0xFFFFu : lo);
        VAR_HI[x] = (uint16_t)(hi > 0xFFFFu ? 0xFFFFu : hi);
    }
    for (uint32_t region = WASMPLC_REGION_RETAIN; region <= WASMPLC_REGION_AUX; region++) {
        uint32_t first = k;
        wasmplc_op_t *open = NULL;
        uint32_t holes = 0; /* the times' bytes since the open op's last value */
        OPS_REST[region] = WASMPLC_LEAF_COUNT;
        FOR_VALUES(i, val) {
            const wasmplc_leaf_t *leaf = val.leaf;
            if (WASMPLC_VARS[x_].region != region)
                continue;
            uint8_t *to = val.to;
            int as_is = (leaf->conv == WASMPLC_CONV_COPY || leaf->conv == WASMPLC_CONV_STRING)
                        && leaf->size == leaf->csize;
            if (!as_is) {
                if (k == OPS_CAP) {
                    OPS_REST[region] = i;
                    goto planned;
                }
                int time = leaf->conv == WASMPLC_CONV_MS || leaf->conv == WASMPLC_CONV_UMS || leaf->conv == WASMPLC_CONV_US;
                OPS[k++] = time ? (wasmplc_op_t){val.at, to, (uint32_t)leaf->conv << 24}
                                : (wasmplc_op_t){val.at, to, OP_LEAF << 24 | (uint32_t)(leaf - WASMPLC_LEAVES)};
                if (time)
                    holes += leaf->csize;
                else
                    open = NULL;
                continue;
            }
            if (open) {
                size_t at = (size_t)(to - open->to);
                if (to >= open->to + open->n && at - open->n <= 7u + holes && val.at == open->from + at) {
                    open->n = (uint32_t)(at + leaf->size);
                    holes = 0;
                    continue;
                }
            }
            if (k == OPS_CAP) {
                OPS_REST[region] = i;
                goto planned;
            }
            OPS[k] = (wasmplc_op_t){val.at, to, leaf->size};
            open = &OPS[k++];
            holes = 0;
        }
    planned:;
        /* In order of kind: each kind swapped to the front of what is left. */
        uint32_t next = first;
        for (uint32_t kind = 0; kind < OP_KINDS; kind++) {
            OPS_AT[region][kind] = next;
            for (uint32_t j = next; j < k; j++) {
                if (op_kind(&OPS[j]) == kind) {
                    wasmplc_op_t t = OPS[next];
                    OPS[next++] = OPS[j];
                    OPS[j] = t;
                }
            }
        }
        OPS_AT[region][OP_KINDS] = k;
    }
}

/* The window of the aux region the host reads (aux_window, wasmplc-core/spec/abi.md
 * §5a): aux offsets [AUX_LO, AUX_HI). The whole region until the host
 * says otherwise; empty, nothing copied, when it asks for none. */
static uint32_t AUX_LO = 0, AUX_HI = UINT32_MAX;

/* An op's bytes in the region, for the window: where it writes, how
 * many. */
static uint32_t op_width(const wasmplc_op_t *op)
{
    switch (op->n >> 24) {
    case 0u: return op->n;
    case OP_LEAF: return WASMPLC_LEAVES[op->n & 0xFFFFFFu].size;
    default: return 8u; /* a time, the ABI's 64 bits */
    }
}

/* What the plan had no room for, a value at a time, from the first of
 * them - not the whole table walked to find it. In the window, if `w`. */
static void backup_rest(uint32_t region, int w)
{
    const uint32_t rest = OPS_REST[region];
    if (rest >= WASMPLC_LEAF_COUNT)
        return;
    for (uint32_t x = 0, i = 0; x < WASMPLC_VAR_COUNT; x++) {
        const wasmplc_var_t *v = &WASMPLC_VARS[x];
        const uint32_t m = v->count * v->n;
        if (v->region != region || i + m <= rest) {
            i += m;
            continue;
        }
        /* A variable wholly outside the window, skipped whole (VAR_LO). */
        if (w && (VAR_LO[x] >= AUX_HI || VAR_HI[x] <= AUX_LO)) {
            i += m;
            continue;
        }
        for (uint32_t e = 0; e < m; e++, i++) {
            if (i < rest)
                continue;
            wasmplc_value_t val = value_of(v, e / v->n, e % v->n);
            if (w) {
                const uint32_t o = (uint32_t)(val.to - AUX);
                if (o >= AUX_HI || o + val.leaf->size <= AUX_LO)
                    continue;
            }
            leaf_out(&val);
        }
    }
}

/* The aux ops that write in the window, picked when the window is set
 * (aux_window): the first WIN_OPS_MAX of them, by index; WIN_N past the
 * cap means more than that, and every op is tested each scan instead. */
#define WIN_OPS_MAX 64u
static uint16_t WIN_OPS[WIN_OPS_MAX];
static uint32_t WIN_N;

static int op_in_window(const wasmplc_op_t *op)
{
    const uint32_t o = (uint32_t)(op->to - AUX), n = op_width(op);
    return o < AUX_HI && o + n > AUX_LO;
}

static void pick_window_ops(void)
{
    const uint32_t *at = OPS_AT[WASMPLC_REGION_AUX];
    WIN_N = 0;
    for (uint32_t k = at[K1]; k < at[OP_KINDS]; k++) {
        if (!op_in_window(&OPS[k]))
            continue;
        if (WIN_N < WIN_OPS_MAX)
            WIN_OPS[WIN_N] = (uint16_t)k;
        WIN_N++;
    }
}

/* One aux op, in the window: a run that crosses an edge copied where it
 * meets it. */
static void window_op(const wasmplc_op_t *op)
{
    const uint32_t o = (uint32_t)(op->to - AUX), n = op_width(op);
    switch (op->n >> 24) {
    case 0u: {
        const uint32_t lo = o < AUX_LO ? AUX_LO - o : 0u;
        const uint32_t hi = o + n > AUX_HI ? AUX_HI - o : n;
        __builtin_memcpy(op->to + lo, op->from + lo, hi - lo);
        break;
    }
    case OP_LEAF: {
        wasmplc_value_t val = {&WASMPLC_LEAVES[op->n & 0xFFFFFFu], (uint8_t *)op->from, op->to};
        leaf_out(&val);
        break;
    }
    default: {
        wasmplc_value_t val = {NULL, (uint8_t *)op->from, op->to};
        wasmplc_leaf_t time = {0};
        time.conv = (uint8_t)(op->n >> 24);
        val.leaf = &time;
        leaf_out(&val);
        break;
    }
    }
}

/* The aux region's ops that write in the window, then the values past the
 * plan that lie in it. */
static void backup_window(void)
{
    if (WIN_N <= WIN_OPS_MAX) {
        for (uint32_t w = 0; w < WIN_N; w++)
            window_op(&OPS[WIN_OPS[w]]);
    } else {
        const uint32_t *at = OPS_AT[WASMPLC_REGION_AUX];
        for (uint32_t k = at[K1]; k < at[OP_KINDS]; k++)
            if (op_in_window(&OPS[k]))
                window_op(&OPS[k]);
    }
    backup_rest(WASMPLC_REGION_AUX, 1);
}

/* Every value of `region` out of the program, after each scan: each kind
 * of op in a loop of its own, the usual widths moved as one value - a
 * small memcpy of a size known only here would be a call, interpreted.
 * The aux region only in the host's window (aux_window), when it set
 * one. */
static void backup(uint32_t region)
{
    if (region == WASMPLC_REGION_AUX && (AUX_LO != 0 || AUX_HI < WASMPLC_AUX_SIZE)) {
        if (AUX_LO < AUX_HI)
            backup_window();
        return;
    }
    const uint32_t *at = OPS_AT[region];
    uint32_t k;
    for (k = at[K1]; k < at[K2]; k++)
        OPS[k].to[0] = OPS[k].from[0];
    for (; k < at[K4]; k++)
        __builtin_memcpy(OPS[k].to, OPS[k].from, 2);
    for (; k < at[K8]; k++)
        __builtin_memcpy(OPS[k].to, OPS[k].from, 4);
    for (; k < at[KN]; k++)
        __builtin_memcpy(OPS[k].to, OPS[k].from, 8);
    for (; k < at[KMS]; k++)
        __builtin_memcpy(OPS[k].to, OPS[k].from, OPS[k].n);
    /* The times: iecf's 32 bits, the ABI's 64-bit nanoseconds (§6). */
    for (; k < at[KUMS]; k++) {
        int32_t v;
        __builtin_memcpy(&v, OPS[k].from, 4);
        int64_t ns = (int64_t)v * NS_PER_MS;
        __builtin_memcpy(OPS[k].to, &ns, 8);
    }
    for (; k < at[KLEAF]; k++) {
        uint32_t v;
        __builtin_memcpy(&v, OPS[k].from, 4);
        int64_t ns = (int64_t)v * (k < at[KUS] ? NS_PER_MS : NS_PER_S);
        __builtin_memcpy(OPS[k].to, &ns, 8);
    }
    for (; k < at[OP_KINDS]; k++) {
        wasmplc_value_t val = {&WASMPLC_LEAVES[OPS[k].n & 0xFFFFFFu], (uint8_t *)OPS[k].from, OPS[k].to};
        leaf_out(&val);
    }
    backup_rest(region, 0);
}

/* The retain region into the program, then a warm start (IEC 61131-3
 * 6.5.6): iecf keeps what is RETAIN and sets every other variable to its
 * initial value - a function block kept whole in the region loses its
 * variables that are not RETAIN there, as the standard has it. */
static void restore(void)
{
    FOR_VALUES(i, val)
        if (WASMPLC_VARS[x_].region == WASMPLC_REGION_RETAIN)
            leaf_in(&val, val.to);
    WASMPLC_WARM(&CTX);
    if (CTX.fault.code != IECF_FAULT_NONE)
        fail();
}

/* ---- the exports (wasmplc-core/spec/abi.md §2) ---------------------------------------- */
WASM_EXPORT("pi_offset") uint32_t pi_offset(void) { return (uint32_t)(uintptr_t)&PI[0]; }
WASM_EXPORT("pi_size") uint32_t pi_size(void) { return (uint32_t)PI_SIZE; }
WASM_EXPORT("pi_io_size") uint32_t pi_io_size(void) { return (uint32_t)(WASMPLC_I_BYTES + WASMPLC_Q_BYTES); }
WASM_EXPORT("retain_offset") uint32_t retain_offset(void) { return (uint32_t)(uintptr_t)RET; }
WASM_EXPORT("retain_size") uint32_t retain_size(void) { return (uint32_t)WASMPLC_RETAIN_SIZE; }
WASM_EXPORT("aux_offset") uint32_t aux_offset(void) { return (uint32_t)(uintptr_t)AUX; }
WASM_EXPORT("aux_size") uint32_t aux_size(void) { return (uint32_t)WASMPLC_AUX_SIZE; }
/* The window of the aux region the host reads (wasmplc-core/spec/abi.md §5a): from
 * now on only offsets [off, off + size) are kept current between scans,
 * none for size 0 - and that window is brought up to date at once, so a
 * stopped program reads right too. 1. */
WASM_EXPORT("aux_window") uint32_t aux_window(uint32_t off, uint32_t size)
{
    const uint32_t end = (uint32_t)WASMPLC_AUX_SIZE;
    AUX_LO = off < end ? off : end;
    AUX_HI = size <= end - AUX_LO ? AUX_LO + size : end;
    if (AUX_LO == 0 && AUX_HI == end && size)
        AUX_HI = UINT32_MAX;
    pick_window_ops();
    if (AUX_LO < AUX_HI)
        backup(WASMPLC_REGION_AUX);
    return 1u;
}
#ifndef WASMPLC_HAS_PY
WASM_EXPORT("log_offset") uint32_t log_offset(void) { return (uint32_t)(uintptr_t)LOG; }
WASM_EXPORT("log_len") uint32_t log_len(void) { return g_log_len; }
#endif
WASM_EXPORT("write_box") uint32_t write_box(void) { return (uint32_t)(uintptr_t)WRITE_BOX; }
WASM_EXPORT("write_box_size") uint32_t write_box_size(void) { return (uint32_t)sizeof(WRITE_BOX); }
WASM_EXPORT("current_task_offset")
uint32_t current_task_offset(void) { return (uint32_t)(uintptr_t)&wasmplc_current_task; }
WASM_EXPORT("task_ran_mask_offset")
uint32_t task_ran_mask_offset(void) { return (uint32_t)(uintptr_t)&wasmplc_task_ran_mask; }
WASM_EXPORT("task_runs_offset")
uint32_t task_runs_offset(void) { return (uint32_t)(uintptr_t)&wasmplc_task_runs; }

WASM_EXPORT("retain_backup") void retain_backup(void)
{
    backup(WASMPLC_REGION_RETAIN);
}

WASM_EXPORT("retain_restore") void retain_restore(void)
{
    restore();
    backup(WASMPLC_REGION_RETAIN);
    backup(WASMPLC_REGION_AUX);
}

/* The box's bytes into one variable (wasmplc-core/spec/abi.md §5c), and the region
 * then says what the variable holds. */
WASM_EXPORT("write_var") uint32_t write_var(uint32_t region, uint32_t offset, uint32_t size)
{
    if (size > sizeof(WRITE_BOX) || !g_resolved)
        return 0;
    uint8_t *base = region == WASMPLC_REGION_RETAIN ? RET : AUX;
    FOR_VALUES(i, val) {
        if (WASMPLC_VARS[x_].region == region && val.to == base + offset) {
            if (val.leaf->size != size || val.leaf->fixed)
                return 0;
            leaf_in(&val, WRITE_BOX);
            leaf_out(&val);
            return 1;
        }
    }
    return 0;
}

/* ---- SFC manual mode (spec/debugging.md §2) ------------------------------
 * iecf's own hold (docs/c-output.md §3): while `sfc_hold` is set no chart
 * clears a transition, and the steps are moved from here with iecf's
 * own enter and leave. A step so entered is a step entered - its time
 * starts, a P action runs - so a manual move pulses as an automatic one
 * does. A start of the program clears the hold. */
WASM_EXPORT("wasmplc_sfc_step_count") uint32_t wasmplc_sfc_step_count(void)
{
    return WASMPLC_SFC_STEP_COUNT;
}

/* A step moved by hand is entered as by a transition (wasmplc-core/spec/abi.md §2b). */
WASM_EXPORT("wasmplc_sfc_edges") uint32_t wasmplc_sfc_edges(void) { return 1u; }

WASM_EXPORT("wasmplc_sfc_manual") void wasmplc_sfc_manual(uint32_t enable)
{
    CTX.sfc_hold = enable != 0u;
}

WASM_EXPORT("wasmplc_sfc_set_step") void wasmplc_sfc_set_step(uint32_t idx, uint32_t active)
{
    if (idx >= WASMPLC_SFC_STEP_COUNT || !g_resolved)
        return;
    wasmplc_value_t val = value_at(WASMPLC_SFC_STEPS[idx]);
    iecf_step_t *step = (iecf_step_t *)(void *)(val.at - offsetof(iecf_step_t, X));
    if (!active)
        iecf_step_leave(step);
    else if (!step->X) /* entering an active step is iecf's unsafe chart */
        iecf_step_enter(&CTX.flag, step, (int64_t)(g_tick * WASMPLC_TICK_NS));
    leaf_out(&val);
}

#ifdef WASMPLC_ST_DEBUG
/* ---- ST breakpoints (spec/debugging.md §2c) -------------------------------
 * A debug build: `iecf build --debug` calls iecf_debug_step before each
 * statement (its docs/c-output.md §9), and a stop is decided there. The
 * stop is the one the Python tasks' debugger has - a longjmp out of the
 * tick, which a resume replays from a snapshot of memory up to the
 * statement that stopped (mpy/eh/wasm_eh_setjmp.c, the same file in a
 * build with no Python: compilers.rs) - and so are the control block
 * and the exports a host drives it by: one debugger's protocol, whichever language
 * stopped. In a module with Python tasks both stop (wasmplc-core/spec/abi.md §2b):
 * the control block and the frame listing are the bridge's, the ST
 * files' indices come after the Python files', and the resume, below,
 * goes on through both halves of the tick. */
#include "wasmplc_dbg.h"
#include "setjmp.h" /* mpy/eh's: wasmplc_drive, wasmplc_pause, ... */
#define dbg_ctl wasmplc_dbg_ctl

#ifdef WASMPLC_HAS_PY
/* A file's index in wasmplc.debug's `files`: Python's first. */
#define DBG_FILE_BASE ((uint32_t)WASMPLC_PY_FILE_COUNT)
#else
#define DBG_FILE_BASE 0u
volatile wasmplc_dbg_ctl_t wasmplc_dbg_ctl;

WASM_EXPORT("wasmplc_dbg_ctl_offset") uint32_t wasmplc_dbg_ctl_offset(void)
{
    return (uint32_t)(uintptr_t)&dbg_ctl;
}

/* "name=value" lines of the paused frame, for Python. ST's variables are
 * the symbols, which the host reads as it always does - published before
 * the pause, below - so there is nothing to list here. */
static char dbg_enum_buf[4];
WASM_EXPORT("wasmplc_dbg_enum_offset") uint32_t wasmplc_dbg_enum_offset(void)
{
    return (uint32_t)(uintptr_t)dbg_enum_buf;
}
WASM_EXPORT("wasmplc_dbg_enum") uint32_t wasmplc_dbg_enum(void) { return 0u; }
#endif

/* The POUs running, outermost first. iecf refuses recursion, so an
 * instance is here once at most: a hook in one already here has returned
 * to it, one not here has been called (c-output.md §9). */
#define DBG_STACK 32
static struct { uint16_t pou; const void *self; } g_dbg_stack[DBG_STACK];
static int32_t g_dbg_depth; /* how many are in it */
/* The statement before this one, so that a line of several statements is
 * one stop. */
static uint32_t g_dbg_last_file = DBG_NO_FILE, g_dbg_last_line;
static int32_t g_dbg_last_depth;
static int g_dbg_quiet;     /* running outside the tick's drive: never stop */
static int g_dbg_tick_done; /* a resume finished the tick the pause was in */
#ifdef WASMPLC_HAS_PY
static int g_dbg_iec_half;  /* the stop is in the tick's IEC tasks, Python's still to run */
#endif

void iecf_debug_step(const void *c, uint16_t pou, uint32_t line, const void *self)
{
    (void)c;
    int32_t k = g_dbg_depth - 1;
    while (k >= 0 && !(g_dbg_stack[k].pou == pou && g_dbg_stack[k].self == self))
        k--;
    if (k >= 0) {
        g_dbg_depth = k + 1;
    } else if (g_dbg_depth < DBG_STACK) {
        g_dbg_stack[g_dbg_depth].pou = pou;
        g_dbg_stack[g_dbg_depth].self = self;
        g_dbg_depth++;
    }
    int32_t depth = g_dbg_depth - 1;

    /* The line in the user's file. */
    uint32_t file = DBG_NO_FILE, at = line;
    for (uint32_t f = 0; f < WASMPLC_DBG_FILE_COUNT; f++) {
        if (line >= WASMPLC_DBG_FILES[f][0] && line - WASMPLC_DBG_FILES[f][0] < WASMPLC_DBG_FILES[f][1]) {
            file = DBG_FILE_BASE + f;
            at = line - WASMPLC_DBG_FILES[f][0] + 1u;
            break;
        }
    }
    int same = file == g_dbg_last_file && at == g_dbg_last_line && depth == g_dbg_last_depth;
    g_dbg_last_file = file;
    g_dbg_last_line = at;
    g_dbg_last_depth = depth;
    if (g_dbg_quiet || same || file == DBG_NO_FILE)
        return;
#ifdef WASMPLC_DBG_REPLAY
    /* Replaying up to a stop (mpy/eh/wasm_eh_setjmp.c): counted, not
     * stopped at. */
    if (!wasmplc_replay_event())
        return;
#endif

    int hit = 0;
    switch (dbg_ctl.step_mode) {
    case DBG_STEP_LINE: hit = 1; break;
    case DBG_STEP_OVER: hit = depth <= dbg_ctl.step_depth; break;
    case DBG_STEP_OUT: hit = depth < dbg_ctl.step_depth; break;
    default: break;
    }
    for (uint32_t i = 0; !hit && i < dbg_ctl.bp_count && i < DBG_MAX_BP; i++)
        hit = dbg_ctl.bp[i].file == file && dbg_ctl.bp[i].line == at;
    if (!hit)
        return;
    dbg_ctl.cur_file = file;
    dbg_ctl.cur_line = at;
    dbg_ctl.cur_depth = depth;
    dbg_ctl.cur_task = wasmplc_current_task ? wasmplc_current_task - 1u : 0u;
    dbg_ctl.step_mode = DBG_STEP_OFF; /* a step is one stop */
    dbg_ctl.paused = 1;
    /* What the program has left so far, for the host to read while it
     * stands here: the regions are copies. The image is the image. */
    backup(WASMPLC_REGION_RETAIN);
    backup(WASMPLC_REGION_AUX);
    wasmplc_pause();
    /* A stop does not return: a resume replays the tick to this statement
     * and goes on past it. Only an unarmed pause returns here. */
    dbg_ctl.paused = 0;
}
#endif

static void run_task(uint32_t idx)
{
#ifdef WASMPLC_ST_DEBUG
    g_dbg_depth = 0;
    g_dbg_last_file = DBG_NO_FILE;
#endif
    wasmplc_current_task = idx + 1u;
    if (idx < 32u)
        wasmplc_task_ran_mask |= 1u << idx;
    wasmplc_task_runs++;
    /* The task's time is its tick's: the same for a tick run late, in a
     * scan that catches up, as for one run on time. */
    WASMPLC_TASKS[WASMPLC_TASK_ROW[idx]].run(&CTX, (int64_t)(g_tick * WASMPLC_TICK_NS));
    wasmplc_current_task = 0;
}

WASM_EXPORT("task_run") void task_run(uint32_t idx)
{
#ifdef WASMPLC_HAS_PY
    if (idx >= WASMPLC_PY_FIRST_INDEX) {
        wasmplc_py_task_run(idx - WASMPLC_PY_FIRST_INDEX);
        return;
    }
#endif
    if (idx < WASMPLC_TASK_COUNT) {
#ifdef WASMPLC_ST_DEBUG
        g_dbg_quiet = 1; /* a profile's run is outside the drive */
        run_task(idx);
        g_dbg_quiet = 0;
#else
        run_task(idx);
#endif
    }
}

/* The IEC tasks of the tick that is due. Its own function, and not
 * inlined: in a debug build it is the entry the drive runs and, on a
 * resume, replays up to the statement that stopped - so it must start
 * where the snapshot was taken, not part way into scan(). */
static __attribute__((noinline)) void tick_tasks(void)
{
    for (uint32_t i = 0; i < WASMPLC_TASK_COUNT; i++)
        if (g_tick % WASMPLC_DIVISOR[i] == 0u)
            run_task(i);
}

#ifdef WASMPLC_ST_DEBUG
/* Go on from a stop: 1 if it stopped again, 0 when the tick it was in is
 * finished - which the next scan() then counts, and does not run again. */
WASM_EXPORT("wasmplc_dbg_resume") uint32_t wasmplc_dbg_resume(void)
{
    if (!wasmplc_paused())
        return 0u;
#ifdef WASMPLC_HAS_PY
    /* A stop in a Python task: the bridge finishes that task and the
     * Python tasks after it, and says so to the next scan itself. */
    if (!g_dbg_iec_half) {
        uint32_t again = wasmplc_py_dbg_resume();
        backup(WASMPLC_REGION_RETAIN);
        backup(WASMPLC_REGION_AUX);
        return again;
    }
#endif
    if (wasmplc_resume())
        return 1u;
#ifdef WASMPLC_HAS_PY
    /* The IEC tasks of the tick are through: Python's, as scan() runs
     * them after. A stop there is the bridge's to go on from. */
    g_dbg_iec_half = 0;
    wasmplc_py_tick((unsigned long)g_tick);
    if (wasmplc_paused()) {
        /* What the IEC tasks left, for the host to read while it stands
         * in Python: the regions are copies. */
        backup(WASMPLC_REGION_RETAIN);
        backup(WASMPLC_REGION_AUX);
        return 1u;
    }
#endif
    g_dbg_tick_done = 1;
    backup(WASMPLC_REGION_RETAIN);
    backup(WASMPLC_REGION_AUX);
    return 0u;
}
#endif

WASM_EXPORT("init") void init(void)
{
#if defined(WASMPLC_ST_DEBUG) && defined(WASMPLC_DBG_REPLAY)
    /* Written after a stop, read by the resume: not turned back by a
     * replay debugger's restore. Once: the table is the runtime's. */
    static int kept;
    if (!kept) {
        kept = 1;
        wasmplc_replay_keep(&g_dbg_tick_done, sizeof(g_dbg_tick_done));
#ifdef WASMPLC_HAS_PY
        wasmplc_replay_keep(&g_dbg_iec_half, sizeof(g_dbg_iec_half));
#endif
    }
#endif
    g_tick = 0;
    g_accum_ns = 0;
    log_reset();
#ifdef WASMPLC_ST_DEBUG
    g_dbg_tick_done = 0;
#ifdef WASMPLC_HAS_PY
    g_dbg_iec_half = 0;
#endif
#endif
    wasmplc_current_task = 0;
    wasmplc_task_ran_mask = 0;
    wasmplc_task_runs = 0;
    CTX.image.i = PI;
    CTX.image.q = PI + WASMPLC_I_BYTES;
    CTX.image.m = PI + WASMPLC_I_BYTES + WASMPLC_Q_BYTES;
    CTX.image.i_size = WASMPLC_I_BYTES;
    CTX.image.q_size = WASMPLC_Q_BYTES;
    CTX.image.m_size = WASMPLC_M_BYTES;
    if (!g_resolved)
        resolve();
    /* The outputs and the memory start at 0, as a variable with no
     * initial value does: iecf writes an address its initial value only
     * where the program gives one. The inputs are the runtime's. */
    for (uint32_t b = WASMPLC_I_BYTES; b < PI_SIZE; b++)
        PI[b] = 0u;
    /* A cold start first, whatever follows: every variable has its
     * initial value, those no region carries too. */
    WASMPLC_INIT(&CTX);
    if (CTX.fault.code != IECF_FAULT_NONE)
        fail();
    uint32_t magic;
    __builtin_memcpy(&magic, RET, 4);
    if (magic == PI_RETAIN_MAGIC) {
        restore();
    } else {
        magic = PI_RETAIN_MAGIC;
        __builtin_memcpy(RET, &magic, 4);
#ifdef WASMPLC_HAS_PY
        /* Python's RETAIN keys are in the region itself, after iecf's
         * values, and nowhere else: a cold start is where their declared
         * defaults are written. */
        wasmplc_py_retain_cold_init();
#endif
    }
    backup(WASMPLC_REGION_RETAIN);
    backup(WASMPLC_REGION_AUX);
#ifdef WASMPLC_HAS_PY
    /* After the image and the regions hold the start's values, which a
     * module's body may read. A body that raised is a program that can
     * never scan: the trap here refuses the activation, and the
     * traceback is in the ring. */
    wasmplc_py_init();
    if (wasmplc_py_faulted())
        __builtin_trap();
#endif
}

WASM_EXPORT("scan") uint32_t scan(int32_t dt_us)
{
#if defined(WASMPLC_HAS_PY) && defined(WASMPLC_PY_DEBUG)
    /* Stopped at a breakpoint: nothing runs and no time passes; the
     * host goes on through the bridge's wasmplc_dbg_resume. */
    if (wasmplc_paused())
        return (uint32_t)g_tick;
#endif
#ifdef WASMPLC_ST_DEBUG
    /* Stopped at a statement: nothing runs and no time passes. */
    if (wasmplc_paused())
        return (uint32_t)g_tick;
#endif
    wasmplc_task_ran_mask = 0; /* both say what THIS scan ran (wasmplc-core/spec/abi.md §3b) */
    wasmplc_task_runs = 0;
    g_accum_ns += (uint64_t)dt_us * 1000u;
    while (g_accum_ns >= WASMPLC_TICK_NS && CTX.fault.code == IECF_FAULT_NONE) {
#if defined(WASMPLC_HAS_PY) && defined(WASMPLC_PY_DEBUG)
        /* This tick's Python half was finished by a resume, and its IEC
         * half ran before the pause. */
        if (wasmplc_py_tick_take_done((unsigned long)g_tick)) {
            g_tick++;
            g_accum_ns -= WASMPLC_TICK_NS;
            continue;
        }
#endif
#ifdef WASMPLC_ST_DEBUG
        if (g_dbg_tick_done) {
            g_dbg_tick_done = 0; /* a resume ran the rest of this tick */
            g_tick++;
            g_accum_ns -= WASMPLC_TICK_NS;
            continue;
        }
        wasmplc_drive(tick_tasks);
        /* A statement stopped the tick part way: it and its time are
         * kept for the resume. */
        if (wasmplc_paused()) {
#ifdef WASMPLC_HAS_PY
            g_dbg_iec_half = 1;
#endif
            return (uint32_t)g_tick;
        }
#else
        tick_tasks();
#endif
#ifdef WASMPLC_HAS_PY
        /* The IEC tasks of the tick first, then Python's. */
        wasmplc_py_tick((unsigned long)g_tick);
#ifdef WASMPLC_PY_DEBUG
        /* A breakpoint stopped the tick part way: it and its time are
         * kept for the resume. The regions hold what the IEC tasks of
         * the tick left (wasmplc-core/spec/abi.md §2b). */
        if (wasmplc_paused()) {
            backup(WASMPLC_REGION_RETAIN);
            backup(WASMPLC_REGION_AUX);
            return (uint32_t)g_tick;
        }
#endif
#endif
        g_tick++;
        g_accum_ns -= WASMPLC_TICK_NS;
    }
    /* The regions first, so what the program left is what is shown; then
     * the fault, if it met one. */
    backup(WASMPLC_REGION_RETAIN);
    backup(WASMPLC_REGION_AUX);
    if (CTX.fault.code != IECF_FAULT_NONE)
        fail();
#ifdef WASMPLC_HAS_PY
    /* An uncaught Python exception: its traceback is in the ring. */
    if (wasmplc_py_faulted())
        __builtin_trap();
#endif
    return (uint32_t)g_tick;
}
