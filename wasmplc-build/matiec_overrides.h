/* matiec_overrides.h - the IEC standard functions where WasmPLC's answer
 * differs from matiec's own, and why each does: spec/standard-functions.md.
 * Also the names matiec's code generator writes and its library does not
 * define, pointed at the library's own function (the end of this file).
 *
 * wasmplc-build force-includes it (-include) into the C files that hold the
 * program's code - the ones that #include POUS.c: Config0.c, Res0.c and
 * task_bridge.c - and into nothing else.
 *
 * HOW, without touching iec2c's output or matiec's library: matiec's
 * header comes FIRST, so every function it defines is defined under its
 * own name; only then does a macro send the generated code's calls to
 * ours. matiec's version is still compiled, and no call reaches it. Its
 * include guard makes the generated files' own #include of it a no-op. */
#ifndef WASMPLC_MATIEC_OVERRIDES_H
#define WASMPLC_MATIEC_OVERRIDES_H

#include "iec_std_lib.h"

/* REAL_TO_STRING and LREAL_TO_STRING - DECIDED 2026-10-03, florin: "OK,
 * go the codesys way but document it!".
 *
 * matiec formats both with one function and "%.10g" (iec_std_lib.h,
 * __real_to_string), on the REAL widened to an LREAL first. A REAL holds
 * about 7 significant digits, so the last three are the binary storage
 * error: 0.1 reads '0.1000000015', 50.1 reads '50.09999847'. And an LREAL
 * holds 15, so 10 cut real digits off: 0.123456789012 read '0.123456789'.
 *
 * CODESYS rounds the mantissa to 6 decimal places - 7 significant digits
 * - so a REAL reads the way it was written: '0.1', '50.1'. Each type here
 * prints the digits it really holds: 7 for a REAL, as CODESYS does, and
 * 15 for an LREAL, as Omron does - its manual gives exactly 7 and 15.
 * CODESYS documents its 7 for LREAL_TO_STRING too; here an LREAL keeps
 * its 15 (florin, 2026-10-04: "agree"; spec/standard-functions.md §3).
 *
 * The notation stays C's %g, as matiec's is: plain digits, an exponent
 * only below 1e-4 or from 1e7 (REAL) / 1e15 (LREAL) up - 1.677722e+07.
 * CODESYS documents its digits, not its notation, and its runtimes do not
 * agree on one (spec/standard-functions.md). */
static inline STRING wasmplc_real_to_string(EN_ENO_PARAMS REAL op)
{
    STRING res;
    TEST_EN(STRING)
    res = __INIT_STRING;
    res.len = iec_lib_snprintf((char *)res.body, STR_MAX_LEN, "%.7g", (LREAL)op);
    if (res.len > STR_MAX_LEN) res.len = STR_MAX_LEN;
    return res;
}

static inline STRING wasmplc_lreal_to_string(EN_ENO_PARAMS LREAL op)
{
    STRING res;
    TEST_EN(STRING)
    res = __INIT_STRING;
    res.len = iec_lib_snprintf((char *)res.body, STR_MAX_LEN, "%.15g", op);
    if (res.len > STR_MAX_LEN) res.len = STR_MAX_LEN;
    return res;
}

#define ___REAL_TO_STRING wasmplc_real_to_string
#define ___LREAL_TO_STRING wasmplc_lreal_to_string

/* `+ - * /` ON TIME, DATE, TOD AND DT - not an override: matiec's own
 * functions, under the name its own code generator writes.
 *
 * For `t + T#10ms` iec2c prints `_____time_add(...)`: its ST printer
 * (generate_c_base.cc, print_binary_function) puts "___" in front of the
 * name it is handed, and it is handed "__time_add". The library defines
 * `__time_add` (iec_std_lib.h) and nothing defines the five-underscore
 * name, so every program doing arithmetic on a time failed to build -
 * "call to undeclared function '_____time_add'". Measured on matiec
 * 7949c0b (beremiz/matiec, 2026-05); an older matiec printed the name
 * bare. IL is not affected: its printer writes the name as given.
 * The behaviour is matiec's, unchanged (spec/standard-functions.md). */
#define _____time_add __time_add
#define _____time_sub __time_sub
#define _____time_mul __time_mul
#define _____time_div __time_div

#endif
