/* ctype.h - isdigit, the one vfprintf.c uses (C locale). */
#ifndef WASMPLC_CTYPE_H
#define WASMPLC_CTYPE_H

#define isdigit(c) ((unsigned)(c) - '0' < 10)

#endif
