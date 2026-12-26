/* demo_mixer_logic.c - hand-written stand-in for matiec output.
 *
 * Structurally what a compiled ST program looks like against the
 * process_image.h the module kit's gen_layout.rs generates: init()/scan()
 * reading and writing PI/RET fields by name, no knowledge of their byte
 * offsets (that's the generator's job, not the logic's).
 *
 * Build via wasmplc-build spec, not directly - it needs process_image.h/.c
 * generated first. See wasmplc-toolchain/wasmplc-build/README.md.
 */
#include "process_image.h"

#define WASM_EXPORT(name) __attribute__((export_name(name), visibility("default")))

WASM_EXPORT("init")
void init(void)
{
    PI.dout0 = 0;
    PI.dout1 = 0;
    PI.ao0 = 0;
    PI.pv = 0.0f;
    PI.out = 0.0f;
    PI.scan_count = 0;
    PI.status_word = 0;

    /* Retained state: initialize only if the region is virgin - a slot
     * swap copies the old retain bytes in (magic included) before
     * calling init(), so this branch preserves state across it. */
    if (RET.magic != PI_RETAIN_MAGIC) {
        RET.magic = PI_RETAIN_MAGIC;
        RET.retained_counter = 0;
        RET.totalizer_ul = 0;
        RET.pid_integral = 0.0f;
    }
}

WASM_EXPORT("scan")
uint32_t scan(int32_t dt_us)
{
    /* A seal-in: dout0 follows di0 once set, cleared by di1. */
    if (PI.di0) PI.dout0 = 1;
    if (PI.di1) PI.dout0 = 0;
    PI.dout1 = PI.di0 && !PI.di1;

    PI.ao0 = PI.ai0;

    /* One-pole filter toward setpoint, folded into the retained integral
     * so online-change continuity is actually exercised, same as the
     * Phase 0 harness's PID. */
    float err = PI.sp - PI.pv;
    RET.pid_integral += err * ((float)dt_us / 1000000.0f);
    PI.pv += err * 0.1f;
    PI.out = PI.pv + RET.pid_integral * 0.01f;

    RET.totalizer_ul += (int64_t)(PI.pv > 0 ? PI.pv : 0);

    PI.scan_count++;
    RET.retained_counter++;
    PI.status_word = PI.scan_count ^ (uint32_t)RET.retained_counter;
    return PI.status_word;
}
