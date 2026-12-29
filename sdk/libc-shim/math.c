/* StepCore libc-shim: minimal <math.h> implementations (no libm linked).
 * Only the trivial helpers; transcendental functions belong to a future
 * deterministic libm slice. */
#include <math.h>

double fabs(double x) { return x < 0 ? -x : x; }
float fabsf(float x) { return x < 0 ? -x : x; }

double floor(double x) {
    long long i = (long long)x;
    if ((double)i > x) i--;
    return (double)i;
}

double ceil(double x) {
    long long i = (long long)x;
    if ((double)i < x) i++;
    return (double)i;
}

double sqrt(double x) {
    if (x < 0) return 0.0 / 0.0;
    return __builtin_sqrt(x);
}
