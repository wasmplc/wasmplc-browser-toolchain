/* stdio_impl.h - the part of musl's internal header (src/internal/
 * stdio_impl.h) that vfprintf.c and vsnprintf.c use: the FILE they write
 * through, its flags, and the two helpers stdio_glue.c defines. One
 * thread writes a FILE here and nothing locks, so FLOCK/FUNLOCK are
 * empty - musl's own vsnprintf passes .lock = -1, which means the same.
 * Field names and meanings are musl's; fields nothing here uses are left
 * out (README.md). */
#ifndef WASMPLC_STDIO_IMPL_H
#define WASMPLC_STDIO_IMPL_H

#include <stddef.h>
#include <stdarg.h>

#define EOF (-1)

#define FLOCK(f) ((void)0)
#define FUNLOCK(f) ((void)0)

#define F_NOWR 8
#define F_ERR 32

#define ferror(f) (!!((f)->flags & F_ERR))

typedef struct _IO_FILE FILE;

struct _IO_FILE {
	unsigned flags;
	unsigned char *rpos, *rend;
	unsigned char *wend, *wpos;
	unsigned char *wbase;
	size_t (*write)(FILE *, const unsigned char *, size_t);
	unsigned char *buf;
	size_t buf_size;
	int mode;
	volatile int lock;
	int lbf;
	void *cookie;
};

int __towrite(FILE *);
size_t __fwritex(const unsigned char *, size_t, FILE *);
int vfprintf(FILE *restrict, const char *restrict, va_list);
int vsnprintf(char *restrict, size_t, const char *restrict, va_list);

#endif
