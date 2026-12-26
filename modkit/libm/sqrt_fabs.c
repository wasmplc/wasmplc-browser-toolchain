/* sqrt and fabs - not musl's. WebAssembly has both as instructions
 * (f64.sqrt, f64.abs), and both are exact by the IEEE 754 standard the
 * instructions implement, so there is nothing for a software version to
 * add. asin, acos, log and pow call sqrt; asin, atan and pow call fabs. */
#include <math.h>

double sqrt(double x)
{
    return __builtin_sqrt(x);
}

double fabs(double x)
{
    return __builtin_fabs(x);
}

/* The same in single precision (f32.sqrt, f32.abs): asinf, acosf,
 * atanf, atan2f and powf call them. */
float sqrtf(float x)
{
    return __builtin_sqrtf(x);
}

float fabsf(float x)
{
    return __builtin_fabsf(x);
}
