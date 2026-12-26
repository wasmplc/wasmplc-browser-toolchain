/* limits.h - the compiler's own, plus NL_ARGMAX: the highest positional
 * argument (`%9$d`) vfprintf.c accepts. 9 is musl's value. */
#ifndef WASMPLC_LIMITS_H
#define WASMPLC_LIMITS_H

#include_next <limits.h>

#define NL_ARGMAX 9

#endif
