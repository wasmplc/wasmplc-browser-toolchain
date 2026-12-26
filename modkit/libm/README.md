# libm - the math under SQRT, SIN, ..., EXPT

matiec's standard functions (`SQRT`, `SIN`, `COS`, `TAN`, `ASIN`, `ACOS`,
`ATAN`, `EXP`, `LN`, `LOG`, `EXPT`, `STRING_TO_REAL`, and the rounding in
`REAL_TO_INT`) call `iec_lib_sqrt`, `iec_lib_sin`, ... and matiec defines
none of them: since its August 2025 change "CodeGen: PLC only calls
Runtime, not libC directly" (matiec `7810b244`), generated code calls the
runtime instead of `<math.h>`, and the runtime is expected to pass each
call on to the C library. Beremiz's own runtimes do exactly that, one line
per function (beremiz `f28549b9`, December 2025).

A WasmPLC program module has no C library - it is built `-nostdlib` for
wasm32 - so until 2026-10-03 every one of those functions failed the build
at the link step ("undefined symbol: iec_lib_sqrt"). `matiec_glue.c` now
holds the one-line wrappers, as Beremiz has them, and this directory holds
the functions they call. The toolchain (`wasmplc-build`) compiles it into every module without
Python tasks (a module with Python tasks links wasi-libc, which has all of
it) and gives these files alone the `math.h` here. The linker keeps only
what a program calls: one using no math is the same code as before.

## Where each file comes from

From **musl 1.1.16** (MIT licence, below), by way of MicroPython's
`lib/libm_dbl`, which curated this subset for builds with no C library.
Each was compared with musl's own repository
(`git.musl-libc.org/cgit/musl/plain/src/math/<file>?h=v1.1.16`) on
2026-10-03:

| files | against musl 1.1.16 |
| --- | --- |
| `sin.c` `cos.c` `tan.c` `__sin.c` `__cos.c` `__tan.c` `__rem_pio2.c` `__rem_pio2_large.c` `atan.c` `exp.c` `log.c` `pow.c` `fmod.c` `floor.c` `frexp.c` | identical (`frexp.c` is for `../printf/`) |
| `asin.c` `acos.c` | brackets added around `ix-0x3ff00000` - the same meaning, without a compiler warning |
| `scalbn.c` | MicroPython's: musl's later fix against double rounding for very small results |
| `log10.c` | fetched from musl 1.1.16 directly. MicroPython's is `log(x)/ln 10`, which is not exact: musl's gives `log10(1000) = 3` |
| `libm.h` | MicroPython's extract of musl's internal `src/internal/libm.h` |

Ours: `math.h` (only what these files use: builtins and prototypes) and
`sqrt_fabs.c` - WebAssembly has `f64.sqrt` and `f64.abs` as instructions,
exact by IEEE 754, so musl's software versions are not taken.

## A REAL's functions, in single precision (2026-11-26)

iecf's C works a REAL's SIN, EXP, ... out in single precision when
`IECF_REAL_FLOAT_MATH` is defined, which `wasmplc-build` does for every iecf
module (iecf's `docs/c-output.md` §1, `../IECF.md`): `sinf`, `cosf`,
`tanf`, `asinf`, `acosf`, `atanf`, `atan2f`, `expf`, `logf`, `log10f`,
`powf` and `sqrtf`. On an ESP32-S3 - float instructions, none for a
double - a REAL benchmark (iecf's `tools/bench/realsf.st`) runs 333 ms
a scan in double and 47.8 ms with these. They are also prototyped in
`math.h` here, which iecf's C sees.

| files | from |
| --- | --- |
| `asinf.c` `atanf.c` `atan2f.c` `expf.c` `logf.c` `log10f.c` `powf.c` `scalbnf.c` `floorf.c` | musl 1.1.16 (`git.musl-libc.org/cgit/musl/plain/src/math/<file>?h=v1.1.16`), identical |
| `acosf.c` | musl 1.1.16, `acosf(-1)` and `acosf(1)` computed as `(hx >> 31) * pi` rather than chosen: LLVM's Xtensa backend made the choice of two constants a table in `.rodata`, a relocation in the text an XIP artifact cannot have. The same values |
| `sf_sin.c` `sf_cos.c` `sf_tan.c` `kf_sin.c` `kf_cos.c` `kf_tan.c` `ef_rem_pio2.c` `kf_rem_pio2.c` `fdlibm.h` | newlib-nano-2 by way of MicroPython's `lib/libm` (06bcfd5b7): `fdlibm.h` gains newlib's `__int32_t`, `__uint32_t`, `__uint8_t`, which newlib's C library gives and none here does; `kf_tan.c` includes `fdlibm.h`, as its siblings do, not MicroPython's `libm.h` |
| `sqrtf`, `fabsf` | ours, in `sqrt_fabs.c`: `f32.sqrt`, `f32.abs` |
| `GET_FLOAT_WORD`, `SET_FLOAT_WORD` in `libm.h` | musl 1.1.16 `src/internal/libm.h` |

**Why newlib's sine, cosine and tangent, and musl's for the rest.**
musl's `sinf`, `cosf` and `tanf` work their polynomial out in double
(`__sindf(double)`), for accuracy; on a target without double
instructions that is a routine per operation - the benchmark ran 95.8
ms with them, 47.8 with newlib's, which work in float. Against the
correctly rounded value over a million arguments in [-1000, 1000]
(compiled natively, 2026-11-26), both are within one unit in the last
place; musl's are that one unit off for 278 sines in a million, newlib's
for 91,548. The others are musl's throughout: their arithmetic is in
float already (and MicroPython's `log10f` is `logf(x) / ln 10`, which is
not exact - musl's `log10f(1000)` is 3).

`asinf` takes a square root in double for accuracy (musl's, `sqrt`),
which `f64.common` gives the ESP32-S3.

Checked by the toolchain's `tests/iecf_module.rs::test_a_reals_functions_are_single_precision_and_answer_right`:
each on the real scan engine, within one unit in the last place of
CPython's value rounded to a REAL, and the exact cases exact.

newlib-nano's files carry Sun Microsystems' notice and the note of
their conversion to float by Cygnus Support in their own headers, which
is kept; MicroPython's own lines in them are under its MIT licence.

Checked by the toolchain's `tests/pipeline.rs::test_math_functions_build_and_answer_right`:
each function on the real scan engine, within one unit in the last place
of CPython's `math`, and the exact cases exact.

## musl's licence

Copyright © 2005-2014 Rich Felker, et al.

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

The files derived from FreeBSD's msun carry Sun Microsystems' notice in
their own headers, which is kept.
