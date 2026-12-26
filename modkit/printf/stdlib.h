/* stdlib.h - wctomb, for vfprintf.c's %lc and %ls (stdio_glue.c). */
#ifndef WASMPLC_STDLIB_H
#define WASMPLC_STDLIB_H

#include <stddef.h>

int wctomb(char *, wchar_t);

#endif
