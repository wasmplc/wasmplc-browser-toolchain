/* wasmplc_dbg.h - the statement debugger's control block (wasmplc-core/spec/abi.md §2b,
 * "Statement stepping"). One in a module, whatever its tasks are written
 * in: the Python bridge's trace hook and a compiler glue's statement hook
 * test the same breakpoints and step mode, and write the same position.
 * Host-written and host-read at these offsets. */
#ifndef WASMPLC_DBG_H
#define WASMPLC_DBG_H

#include <stdint.h>

#define DBG_MAX_BP 16u
enum { DBG_STEP_OFF = 0, DBG_STEP_LINE = 1, DBG_STEP_OVER = 2, DBG_STEP_OUT = 3 };
#define DBG_NO_FILE 0xffffffffu

typedef struct {
    /* host-written control */
    uint32_t bp_count;
    struct { uint32_t file, line; } bp[DBG_MAX_BP]; /* a file of wasmplc.debug's `files` */
    uint32_t step_mode;  /* DBG_STEP_*; one stop, then off */
    int32_t step_depth;  /* the depth OVER and OUT are from */
    /* module-written, while stopped */
    uint32_t paused;
    uint32_t cur_file;   /* DBG_NO_FILE: not one of `files` */
    uint32_t cur_line;
    int32_t cur_depth;   /* 0 in a task's own body */
    uint32_t cur_task;   /* the task's index (wasmplc-core/spec/abi.md §3) */
} wasmplc_dbg_ctl_t;

/* The module's one block: the bridge's in a module with Python tasks, the
 * glue's in one without. */
extern volatile wasmplc_dbg_ctl_t wasmplc_dbg_ctl;

#endif
