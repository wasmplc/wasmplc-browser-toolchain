/* setjmp/longjmp as wasm exceptions, and the collector rule that goes
 * with them (every program with Python tasks, wasmplc-toolchain/wasmplc-build/PYTHON.md §2a),
 * and the debugger by replay in every debug build, with or without
 * Python (PYTHON.md §10a). The compiler half of setjmp is
 * LLVM's wasm SjLj lowering, whose helpers are in wasm_eh_sjlj.c. See
 * setjmp.h. */
#include <stddef.h>
#include <stdint.h>
#include "setjmp.h"
#ifdef WASMPLC_HAS_PY
#include "py/mpstate.h"
#include "py/gc.h"
#endif

/* The three functions LLVM's lowering calls, and the tag, are in
 * wasm_eh_sjlj.c: a file that calls setjmp (this one does, in a debug
 * build) cannot also define them. */

/* Counters the hosts read (dbg_offset: the ABI the Asyncify runtime,
 * used until 2026-12-20, had; the hosts were not changed).
 * [6] counts collections run by the drive. */
static uint32_t dbg[10];
__attribute__((export_name("dbg_offset"), visibility("default")))
uint32_t dbg_offset(void) { return (uint32_t)(uintptr_t)dbg; }
unsigned int *wasmplc_dbg(void) { return (unsigned int *)dbg; }

/* GC. The collector finds live objects by scanning the C stack and the
 * registers. A wasm function's locals are neither: they are the engine's,
 * out of the program's reach. (The Asyncify setjmp, used until 2026-12-20,
 * copied the frames into linear memory, where the scan saw them; nothing
 * does that here.) So a
 * collection runs only when no Python frame is live:
 *
 * - gc_collect() while the bridge is inside Python (drive_depth > 0) only
 *   marks a collection pending;
 * - the drive runs it after the outermost entry returns, or when the
 *   highest block ever used passes three quarters of the heap, so a
 *   program that never asks still gets collected.
 *
 * Every way into Python is wasmplc_drive (the bridge's init, scan,
 * task and globals entries), so at depth 0 no Python frame exists and every
 * live object is reachable from the roots MicroPython keeps in linear
 * memory. When a run needs memory the heap cannot give, gc_alloc's own
 * collection is pending and MemoryError is raised: the run fails as it
 * would have with a full heap. Tested with a poisoning collector, a
 * script kept outside this repository.
 *
 * embed_util.c's gc_collect is the real collection, compiled under the
 * name wasmplc_gc_collect_now (wasm_eh.rs, GC_COLLECT_RENAME). */
static int drive_depth;
#ifdef WASMPLC_HAS_PY
void wasmplc_gc_collect_now(void);
static int gc_pending;

void gc_collect(void) {
    if (drive_depth) { gc_pending = 1; return; }
    wasmplc_gc_collect_now();
}
#endif

/* A debug build of ST with no Python in it (compilers.rs) has the
 * debugger below and no collector: its drive is the call. */
static void drive(void (*entry)(void)) {
    drive_depth++;
    entry();
    drive_depth--;
#ifdef WASMPLC_HAS_PY
    if (drive_depth == 0 && MP_STATE_MEM(area).gc_pool_start) {
        /* gc.c's BLOCKS_PER_ATB (private to it) is 4 */
        size_t blocks = MP_STATE_MEM(area).gc_alloc_table_byte_len * 4;
        if (gc_pending || MP_STATE_MEM(area).gc_last_used_block > blocks / 4 * 3) {
            gc_pending = 0;
            dbg[6]++;
            wasmplc_gc_collect_now();
        }
    }
#endif
}

#ifndef WASMPLC_PY_DEBUG
void wasmplc_drive(void (*entry)(void)) {
    drive(entry);
}
#else
/* ---- the debugger, by replay (PYTHON.md §10a) -----------------------
 *
 * The Asyncify debugger (until 2026-12-20) stopped by unwinding the run
 * into a buffer and resumed by rewinding into it, which needed the whole
 * call path instrumented. Here nothing is parked:
 *
 * - A run is a drive at depth 0 (a task's body, the IEC half of a tick).
 *   When a stop is possible in it (a breakpoint set, a step armed), the
 *   drive first copies the program's memory - all of it but the stack,
 *   which is empty between runs - into a buffer above it.
 * - Every statement that could stop counts itself (wasmplc_replay_event).
 *   A stop records its count and longjmps out of the run: through every
 *   MicroPython catch (each takes only its own jumps) to the drive, with
 *   the stack pointer put back by LLVM. Memory is left as the stop found
 *   it, for the host to read.
 * - A resume copies the snapshot back, except what was registered as
 *   kept (the control block, the log, the tick's bookkeeping), and runs
 *   the same entry again. Up to the counted statement it neither stops
 *   nor prints; from it on it is the run, and may stop again.
 *
 * A run is the same every time: a program has no imports, so all it
 * reads is its memory, which is restored, and its arguments, the same.
 *
 * While a stop stands the frames of the run are gone and its drive depth
 * is left raised, so no collection runs (the paused objects stay as
 * they were for the host's listing); the restore puts it back. */
#include "wasmplc_dbg.h"

extern char __stack_high;            /* wasm-ld: the stack is below this */

#define REPLAY_KEEP_MAX 16
static struct { uintptr_t at; uint32_t size; } replay_keep[REPLAY_KEEP_MAX];
static int replay_keep_n;

/* Everything a restore must not turn back about the replay itself. */
static struct {
    void (*entry)(void);   /* the run a stop stands in */
    uint32_t armed;        /* that run has a snapshot */
    uint32_t stopped;      /* a stop stands */
    uint32_t events;       /* statements counted in this run */
    uint32_t stop_event;   /* the one the standing stop is at */
    uint32_t skip_until;   /* replaying up to this one; 0: not replaying */
    uint32_t muted;
    uint32_t snapshots, replays, diverged;  /* for tests */
} rp;
static jmp_buf rp_abort;

/* __builtin_memcpy, not memcpy: a debug build of ST alone links no C
 * library (compilers.rs). With bulk memory it is one memory.copy. */
static uint8_t *snap;
static uint32_t snap_cap, snap_lo, snap_hi;

void wasmplc_replay_keep(volatile void *at, unsigned long size) {
    if (replay_keep_n == REPLAY_KEEP_MAX) {
        __builtin_trap();   /* a build error, not a program's */
    }
    /* sorted by address, for the restore */
    int i = replay_keep_n++;
    while (i > 0 && replay_keep[i - 1].at > (uintptr_t)at) {
        replay_keep[i] = replay_keep[i - 1];
        i--;
    }
    replay_keep[i].at = (uintptr_t)at;
    replay_keep[i].size = (uint32_t)size;
}

static void snap_take(void) {
    uint32_t lo = (uint32_t)(uintptr_t)&__stack_high;
    uint32_t hi = __builtin_wasm_memory_size(0) * 65536u;
    if (snap != NULL && (uint32_t)(uintptr_t)snap < hi) {
        /* not the buffer itself, nor what was added above it (malloc's,
         * which a restore leaves alone: Python allocates from its heap) */
        hi = (uint32_t)(uintptr_t)snap;
    }
    if (snap == NULL || hi - lo > snap_cap) {
        /* Pages of its own, above everything: memory only ever grows at
         * the end, so nothing else is placed there. (A buffer outgrown by
         * a later malloc is left behind; Python allocates from its own
         * heap, so this is the first take.) */
        uint32_t pages = (hi - lo + 65535u) / 65536u;
        int32_t at = (int32_t)__builtin_wasm_memory_grow(0, pages);
        if (at < 0) {
            __builtin_trap();   /* no room for the snapshot */
        }
        snap = (uint8_t *)(uintptr_t)((uint32_t)at * 65536u);
        snap_cap = pages * 65536u;
    }
    snap_lo = lo;
    snap_hi = hi;   /* set before the copy: the snapshot holds them */
    __builtin_memcpy(snap, (void *)(uintptr_t)lo, hi - lo);
    rp.snapshots++;
}

static void snap_restore(void) {
    uintptr_t at = snap_lo;
    for (int i = 0; i < replay_keep_n; i++) {
        uintptr_t k = replay_keep[i].at, end = k + replay_keep[i].size;
        if (end <= at || k >= snap_hi) {
            continue;
        }
        if (k > at) {
            __builtin_memcpy((void *)at, snap + (at - snap_lo), k - at);
        }
        at = end;
    }
    if (at < snap_hi) {
        __builtin_memcpy((void *)at, snap + (at - snap_lo), snap_hi - at);
    }
}

/* Runs the entry; a stop in it comes back here by longjmp. */
static void replay_run(void) {
    rp.events = 0;
    if (setjmp(rp_abort) == 0) {
        drive(rp.entry);
    }
}

static int rp_registered;

void wasmplc_drive(void (*entry)(void)) {
    /* Inside a run, or while a stop stands (the host listing globals):
     * a plain drive, and no stop can begin in it. */
    if (drive_depth != 0 || rp.stopped) {
        drive(entry);
        return;
    }
    if (!rp_registered) {
        rp_registered = 1;
        wasmplc_replay_keep(&rp, sizeof(rp));
        wasmplc_replay_keep(&wasmplc_dbg_ctl, sizeof(wasmplc_dbg_ctl));
    }
    rp.entry = entry;
    rp.skip_until = 0;
    rp.armed = wasmplc_dbg_ctl.bp_count != 0 || wasmplc_dbg_ctl.step_mode != DBG_STEP_OFF;
    if (rp.armed) {
        snap_take();
    }
    replay_run();
}

int wasmplc_replay_event(void) {
    uint32_t e = ++rp.events;
    if (rp.skip_until == 0) {
        return 1;
    }
    if (e == rp.skip_until) {
        /* The statement the stop was at: from here on it is the run. */
        rp.skip_until = 0;
        rp.muted = 0;
    }
    return 0;
}

int wasmplc_replay_muted(void) {
    return rp.muted;
}

void wasmplc_pause(void) {
    if (!rp.armed) {
        return;   /* no snapshot to come back by: go on */
    }
    rp.stopped = 1;
    rp.stop_event = rp.events;
    longjmp(rp_abort, 1);
}

int wasmplc_paused(void) {
    return (int)rp.stopped;
}

int wasmplc_resume(void) {
    if (!rp.stopped) {
        return 0;
    }
    snap_restore();
    rp.stopped = 0;
    wasmplc_dbg_ctl.paused = 0;
    rp.skip_until = rp.stop_event;
    rp.muted = 1;
    rp.replays++;
    replay_run();
    if (rp.skip_until != 0) {
        /* The run ended before the statement it stopped at: it did not
         * do the same again. Cannot happen in a program with no imports;
         * counted, so a test sees it. */
        rp.skip_until = 0;
        rp.muted = 0;
        rp.diverged++;
    }
    return (int)rp.stopped;
}

/* Test counters: snapshots, replays, divergences. */
__attribute__((export_name("wasmplc_replay_stats"), visibility("default")))
uint32_t wasmplc_replay_stats(uint32_t which) {
    return which == 0 ? rp.snapshots : which == 1 ? rp.replays : rp.diverged;
}
#endif
