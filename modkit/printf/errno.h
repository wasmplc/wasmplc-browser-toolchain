/* errno.h - for musl's vfprintf.c, which sets errno when a format is
 * invalid or a result too long. Nothing reads it here: vsnprintf's
 * return value already says so (-1). */
#ifndef WASMPLC_ERRNO_H
#define WASMPLC_ERRNO_H

extern int __wasmplc_errno;
#define errno __wasmplc_errno

#define EINVAL 22
#define EOVERFLOW 75

#endif
