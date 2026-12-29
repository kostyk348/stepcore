/* StepCore libc-shim: minimal <math.h>.
 *
 * The console shim has no libm (no float math library is linked into guest
 * modules).  This header exists so portable C sources that include <math.h>
 * but do not call transcendental functions build unchanged; the few helpers
 * declared here are trivially available and used by some programs. */
#ifndef _SC_MATH_H
#define _SC_MATH_H

double fabs(double x);
float fabsf(float x);
double floor(double x);
double ceil(double x);
double sqrt(double x);

#define M_PI 3.14159265358979323846

#endif /* _SC_MATH_H */
