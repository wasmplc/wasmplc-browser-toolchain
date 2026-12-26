/* stdio_glue.c - the rest of what musl's vfprintf.c and vsnprintf.c call
 * (README.md). __towrite and __fwritex are musl's own (src/stdio/
 * __towrite.c and fwrite.c, v1.2.5), as they are; the others are the
 * smallest correct versions for a module with no C library. */
#include "stdio_impl.h"
#include <string.h>
#include <stdlib.h>

int __wasmplc_errno;

/* musl src/stdio/__towrite.c */
int __towrite(FILE *f)
{
	f->mode |= f->mode-1;
	if (f->flags & F_NOWR) {
		f->flags |= F_ERR;
		return EOF;
	}
	/* Clear read buffer (easier than summoning nasal demons) */
	f->rpos = f->rend = 0;

	/* Activate write through the buffer. */
	f->wpos = f->wbase = f->buf;
	f->wend = f->buf + f->buf_size;

	return 0;
}

/* musl src/stdio/fwrite.c */
size_t __fwritex(const unsigned char *restrict s, size_t l, FILE *restrict f)
{
	size_t i=0;

	if (!f->wend && __towrite(f)) return 0;

	if (l > f->wend - f->wpos) return f->write(f, s, l);

	if (f->lbf >= 0) {
		/* Match /^(.*\n|)/ */
		for (i=l; i && s[i-1] != '\n'; i--);
		if (i) {
			size_t n = f->write(f, s, i);
			if (n < i) return n;
			s += i;
			l -= i;
		}
	}

	memcpy(f->wpos, s, l);
	f->wpos += l;
	return l+i;
}

size_t strnlen(const char *s, size_t n)
{
	size_t i = 0;
	while (i < n && s[i]) i++;
	return i;
}

/* For %m, which no matiec format uses. */
char *strerror(int e)
{
	(void)e;
	return "error";
}

/* The C locale's: one byte for ASCII, and anything else is not
 * representable - vfprintf.c then fails the call, as musl does in the C
 * locale. No matiec format prints a wide character. */
int wctomb(char *s, wchar_t wc)
{
	if (!s) return 0;
	if ((unsigned)wc > 0x7f) return -1;
	*s = (char)wc;
	return 1;
}
