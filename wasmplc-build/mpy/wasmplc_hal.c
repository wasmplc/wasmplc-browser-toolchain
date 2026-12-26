/* wasmplc_hal.c - replaces the embed port's mphalport.c.
 *
 * The generated one implements Python's stdout with printf, which drags
 * wasi-libc's whole vfprintf in and with it every WASI import. A wasmplc
 * module has ZERO imports (wasmplc-core/spec/abi.md §1), and a PLC task's print()
 * output belongs in the device log rather than on a stdout that does not
 * exist - so it lands in a ring buffer the host can read out of linear
 * memory, which is the shape the real thing wants too.
 */
#include <stdint.h>
#include "py/mpconfig.h"
#include "py/mphal.h"

#define LOG_CAP 1024
static char log_buf[LOG_CAP];
static uint32_t log_len;

__attribute__((export_name("log_offset"), visibility("default")))
uint32_t log_offset(void) { return (uint32_t)(uintptr_t)log_buf; }
__attribute__((export_name("log_len"), visibility("default")))
uint32_t log_length(void) { return log_len; }

#if defined(WASMPLC_PY_DEBUG) && defined(WASMPLC_DBG_REPLAY)
/* A replay debugger (mpy/eh/wasm_eh_setjmp.c): the log is not turned
 * back by a resume, and what a replayed run prints up to its stop was
 * printed the first time. */
extern int wasmplc_replay_muted(void);
extern void wasmplc_replay_keep(volatile void *at, unsigned long size);
void wasmplc_hal_log_keep(void) {
    wasmplc_replay_keep(log_buf, sizeof(log_buf));
    wasmplc_replay_keep(&log_len, sizeof(log_len));
}
#define LOG_MUTED() wasmplc_replay_muted()
#else
#define LOG_MUTED() 0
#endif

void mp_hal_stdout_tx_strn_cooked(const char *str, size_t len) {
    if (LOG_MUTED()) return;
    for (size_t i = 0; i < len && log_len < LOG_CAP; i++) log_buf[log_len++] = str[i];
}

/* Called by the bridge's fault handler BEFORE it prints a traceback, so
 * the whole ring is exactly that fault's report - which is the contract
 * the scan engine's fault surfacing reads it under (fault_reason_for_trap),
 * and what keeps a 1 KB append-only buffer from wedging full of stale
 * tracebacks after the first few faults. */
void wasmplc_hal_log_reset(void) {
    log_len = 0;
}

/* The embed port's stdin is unused - a PLC task never reads one. */
int mp_hal_stdin_rx_chr(void) { return -1; }
