/* math.h - what the musl files in this directory need from <math.h>, for
 * a program module built with no C library (README.md here).
 *
 * Seen ONLY by those files: wasmplc-build hands this directory to their
 * compiles alone, so matiec's code and MicroPython's never meet it -
 * MicroPython keeps wasi-libc's full <math.h> in a module with Python
 * tasks. Everything here is a compiler builtin or a prototype of a
 * function this directory defines. */
#ifndef WASMPLC_LIBM_MATH_H
#define WASMPLC_LIBM_MATH_H

#include <float.h>

/* wasm32 evaluates in the declared type (FLT_EVAL_METHOD == 0), which is
 * what musl's libm.h checks for. libm.h typedefs these too; C11 allows
 * the same typedef twice. */
typedef float float_t;
typedef double double_t;

/* float, as the C standard has them - and only where <float.h> did not
 * already define them (a C23 one does). */
#ifndef NAN
#define NAN __builtin_nanf("")
#endif
#ifndef INFINITY
#define INFINITY __builtin_inff()
#endif
#define HUGE_VAL __builtin_huge_val()
/* pi/2, as musl's <math.h> has it: sinf and cosf reduce by it. */
#define M_PI_2 1.57079632679489661923

#define isnan(x) __builtin_isnan(x)
#define isinf(x) __builtin_isinf(x)
#define isfinite(x) __builtin_isfinite(x)
#define signbit(x) __builtin_signbit(x)

double acos(double);
double asin(double);
double atan(double);
double cos(double);
double exp(double);
double fabs(double);
double floor(double);
double fmod(double, double);
double frexp(double, int *);
double log(double);
double log10(double);
double pow(double, double);
double scalbn(double, int);
double sin(double);
/* A REAL's functions in single precision, for iecf's C under
 * IECF_REAL_FLOAT_MATH (wasmplc-build; README.md here). */
float acosf(float);
float asinf(float);
float atanf(float);
float atan2f(float, float);
float cosf(float);
float expf(float);
float floorf(float);
float fabsf(float);
float logf(float);
float log10f(float);
float powf(float, float);
float scalbnf(float, int);
float sinf(float);
float sqrtf(float);
float tanf(float);
double sqrt(double);
double tan(double);

#endif
