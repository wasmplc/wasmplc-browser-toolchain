/* matiec_values.h - matiec's own values, to and from the ABI's.
 *
 * The ABI holds a duration, a date, a time of day and a date-and-time
 * as IEC 61131-3's own representation, a signed 64-bit integer of
 * nanoseconds (Ed.3 Table 10; wasmplc-core/spec/abi.md §6), and a STRING[n] as n + 1
 * bytes ended by a zero byte. matiec holds the first four as seconds
 * and nanoseconds (IEC_TIMESPEC) and a STRING as a length byte and 126
 * bytes (IEC_STRING). The retain and aux bridges copy each value across
 * through these, in both directions (matiec_retain.rs, matiec_aux.rs);
 * nothing else in a module knows the two differ.
 */
#ifndef WASMPLC_MATIEC_VALUES_H
#define WASMPLC_MATIEC_VALUES_H

#include <stdint.h>
#include "iec_types.h"

#define WASMPLC_NS_PER_S INT64_C(1000000000)

/* 64 bits of nanoseconds reach 292 years either way; matiec's seconds
 * reach further, and are clamped there. */
static inline int64_t wasmplc_ns_of(IEC_TIMESPEC t) {
    const int64_t max_s = INT64_MAX / WASMPLC_NS_PER_S;
    if (t.tv_sec >= max_s) return INT64_MAX;
    if (t.tv_sec <= -max_s) return INT64_MIN;
    return t.tv_sec * WASMPLC_NS_PER_S + t.tv_nsec;
}

/* Seconds and nanoseconds of one sign, as matiec normalises them
 * (iec_std_lib.h, __normalize_timespec): C's division, toward zero. */
static inline IEC_TIMESPEC wasmplc_timespec_of(int64_t ns) {
    IEC_TIMESPEC t;
    t.tv_sec = ns / WASMPLC_NS_PER_S;
    t.tv_nsec = (int32_t)(ns % WASMPLC_NS_PER_S);
    return t;
}

/* `dst` is STR_MAX_LEN + 1 bytes: the characters, then zeros to its
 * end, so the bytes after the text never hold an older value's. A zero
 * byte inside the string ends it as seen from outside. */
static inline void wasmplc_string_out(char *dst, const IEC_STRING *s) {
    uint32_t n = s->len > STR_MAX_LEN ? STR_MAX_LEN : (uint32_t)s->len;
    uint32_t i;
    for (i = 0; i < n; i++) dst[i] = (char)s->body[i];
    for (; i <= STR_MAX_LEN; i++) dst[i] = 0;
}

static inline void wasmplc_string_in(IEC_STRING *s, const char *src) {
    uint32_t n = 0;
    while (n < STR_MAX_LEN && src[n] != 0) {
        s->body[n] = (uint8_t)src[n];
        n++;
    }
    s->len = (__strlen_t)n;
}

#endif /* WASMPLC_MATIEC_VALUES_H */
