# printf - the formatting under matiec's *_TO_STRING

Every conversion to text in matiec's standard library formats through
`iec_lib_snprintf`: `"%lld"`, `"%llu"` and `"16#%llx"` for integers,
`"%.10g"` for a REAL, `"T#%dd%dh%dm%ds%gms"`, `"TOD#%2.2d:%2.2d:%09.6f"`
and their kin for TIME, DATE, TOD and DT (lib/C/iec_std_lib.h). matiec
leaves that function to the runtime, as it leaves the math (`../libm/`);
Beremiz's runtimes pass it to libc's `vsnprintf` (beremiz `f28549b9`).
`matiec_glue.c` does the same, and this directory is the `vsnprintf` for
a program module, which has no C library. Until 2026-10-03 every
`*_TO_STRING` failed the build at the link step ("undefined symbol:
iec_lib_snprintf").

The toolchain (`wasmplc-build`) compiles it into every module without Python tasks (one with
Python tasks links wasi-libc, which has its own) and gives these files
alone the headers here. The linker keeps only what a program calls; one
that converts nothing to text is the same code as before.

## Why musl's

It prints the exact decimal value of a double, correctly rounded - it
works in big integers rather than in floating point - so its `%.10g`
reads the same as glibc's, digit for digit. The small printfs written
for microcontrollers (eyalroz/printf, stb_sprintf) convert in floating
point and are documented as close rather than exact in the last digits.
It is also where `../libm/` comes from.

## Where each file comes from

From **musl 1.2.5** (`git.musl-libc.org/cgit/musl/plain/src/stdio/<file>?h=v1.2.5`,
fetched 2026-10-03, MIT licence below):

| file | against musl 1.2.5 |
| --- | --- |
| `vsnprintf.c` | identical |
| `vfprintf.c` | `long double` -> `double`, `LDBL_*` -> `DBL_*`, `frexpl` -> `frexp` (19 lines) |
| `stdio_glue.c` | `__towrite` (`src/stdio/__towrite.c`) and `__fwritex` (`src/stdio/fwrite.c`) as they are; ours: `strnlen`, `strerror`, `wctomb` (C locale), and the `errno` vfprintf sets |

**The one change, and why it is safe.** On wasm32 a `long double` is
128 bits wide, and arithmetic on it needs runtime helpers (`__multf3`,
`__addtf3`, ...) a module built without a C library does not have - it
fails to link. clang has no switch to narrow it for wasm32
(`-mlong-double-64` is refused). So `vfprintf.c` uses `double` where it
said `long double`. That is the configuration musl itself runs on every
target whose `long double` IS a double - 32-bit ARM among them - and the
code provides for it explicitly (`#if LDBL_MANT_DIG == 53`). The one
behaviour lost: `%Lf` reads a `double`, not a `long double`; no matiec
format uses `L`.

Ours, the headers: `stdio_impl.h` (musl's `FILE`, only the fields these
files use; no locking - one thread, and musl's own `vsnprintf` passes
`.lock = -1`), and `errno.h`, `ctype.h`, `string.h`, `stdlib.h`,
`wchar.h`, `inttypes.h`, `limits.h` - each only what the two musl files
include it for. `-Wno-shift-op-parentheses` for these files: musl's flag
macros shift by `'#'-' '` on purpose.

## How it is checked

The toolchain's `tests/printf.rs` compiles these files to wasm32 exactly as
`wasmplc-build` does, runs them under Node, and compares ~99,000 results with
glibc's `snprintf`, character for character and return value for return
value: every format matiec uses, doubles across the whole range
(random bit patterns, widened floats, ordinary magnitudes, the edge
values), 64- and 32-bit integers. They all agree.
`tests/pipeline.rs::test_number_to_text_builds_and_reads_right` runs
matiec's own conversions on the scan engine.

## musl's licence

Copyright © 2005-2020 Rich Felker, et al.

Permission is hereby granted, free of charge, to any person obtaining
a copy of this software and associated documentation files (the
"Software"), to deal in the Software without restriction, including
without limitation the rights to use, copy, modify, merge, publish,
distribute, sublicense, and/or sell copies of the Software, and to
permit persons to whom the Software is furnished to do so, subject to
the following conditions:

The above copyright notice and this permission notice shall be
included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.
IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY
CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT,
TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE
SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
