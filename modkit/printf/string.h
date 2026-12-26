/* string.h - what musl's vfprintf.c and vsnprintf.c call. memcpy and
 * memset are the compiler's (wasm32 bulk-memory instructions); strnlen
 * and strerror are in stdio_glue.c. */
#ifndef WASMPLC_STRING_H
#define WASMPLC_STRING_H

#include <stddef.h>

#define memcpy __builtin_memcpy
#define memset __builtin_memset

size_t strnlen(const char *, size_t);
char *strerror(int);

#endif
