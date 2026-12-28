/* Arithmetic, loops, recursion, bit tricks, float/double ops. */
__attribute__((export_name("sum_to"))) int sum_to(int n) {
  volatile int lim = n;
  int s = 0;
  for (int i = 0; i <= lim; i++) s += i;
  return s;
}

__attribute__((export_name("fib"))) int fib(int n) {
  return n < 2 ? n : fib(n - 1) + fib(n - 2);
}

__attribute__((export_name("fact"))) long long fact(int n) {
  long long r = 1;
  for (int i = 2; i <= n; i++) r *= i;
  return r;
}

__attribute__((export_name("int_ops"))) int int_ops(int a, int b) {
  unsigned ua = (unsigned)a, ub = (unsigned)b | 1u;
  int r = (a + b) * 3 - (a - b);
  r ^= (int)(ua / ub) + (int)(ua % ub);
  r += a / (b | 1) + a % (b | 1);
  r += (a << (b & 7)) + (a >> 3) + (int)(ua >> 2);
  r += (int)((ua << 3) | (ua >> 29));
  r += (a & b) | (a ^ 0x0f0f);
  return r;
}

__attribute__((export_name("bitops"))) int bitops(int a) {
  unsigned u = (unsigned)a | 1u;
  return __builtin_clz(u) * 100 + __builtin_ctz(u) * 10 + __builtin_popcount((unsigned)a);
}

__attribute__((export_name("l_ops"))) long long l_ops(long long a, long long b) {
  long long r = a * b;
  r ^= (a / (b | 1)) + (a % (b | 1));
  r += (long long)((unsigned long long)a >> 3) + (a >> 5);
  r += (long long)__builtin_clzll((unsigned long long)a | 1ull);
  r += (long long)__builtin_popcountll((unsigned long long)a);
  r += (long long)((unsigned long long)a / ((unsigned long long)b | 1ull));
  r += (long long)((unsigned long long)a % ((unsigned long long)b | 1ull));
  r += (a << 7) ^ (a >> 11);
  return r;
}

__attribute__((export_name("l_cmp"))) int l_cmp(long long a, long long b) {
  return (a < b) + (a <= b) * 2 + ((unsigned long long)a > (unsigned long long)b) * 4 +
         ((unsigned long long)a >= (unsigned long long)b) * 8 + (a == b) * 16 + (a != b) * 32;
}

__attribute__((export_name("i_cmp"))) int i_cmp(int a, int b) {
  return (a < b) + (a <= b) * 2 + ((unsigned)a > (unsigned)b) * 4 +
         ((unsigned)a >= (unsigned)b) * 8 + (a == b) * 16 + (a != b) * 32;
}

__attribute__((export_name("f_ops"))) float f_ops(float a, float b) {
  float r = a * b + a / (b + 100.0f);
  r += a - b;
  r = __builtin_floorf(r) + __builtin_ceilf(r * 0.5f) + __builtin_truncf(r * 0.25f) +
      __builtin_fabsf(-r);
  r += __builtin_copysignf(a, b);
  return r;
}

__attribute__((export_name("f_sqrt"))) float f_sqrt(float a, float b) {
  return __builtin_sqrtf(a) + (a < b ? a : b) + (a > b ? a : b);
}

__attribute__((export_name("d_ops"))) double d_ops(double a, double b) {
  double r = a * b - a / (b + 100.0);
  r += __builtin_sqrt(__builtin_fabs(r));
  r += __builtin_floor(r) + __builtin_ceil(r) + __builtin_trunc(r);
  r += __builtin_copysign(a, b);
  return r;
}

__attribute__((export_name("d_nearest"))) double d_nearest(double x) {
  return __builtin_nearbyint(x);
}

__attribute__((export_name("f_nearest"))) float f_nearest(float x) {
  return __builtin_nearbyintf(x);
}

__attribute__((export_name("d_conv"))) int d_conv(double x) { return (int)x; }
__attribute__((export_name("d_conv_u"))) int d_conv_u(double x) { return (int)(unsigned)x; }
__attribute__((export_name("l_conv"))) long long l_conv(double x) { return (long long)x; }
__attribute__((export_name("d_from_l"))) double d_from_l(long long x) { return (double)x; }
__attribute__((export_name("f_from_l"))) float f_from_l(long long x) { return (float)x; }
__attribute__((export_name("d_from_ul"))) double d_from_ul(unsigned long long x) { return (double)x; }
__attribute__((export_name("f_to_d"))) double f_to_d(float x) { return (double)x; }
__attribute__((export_name("d_to_f"))) float d_to_f(double x) { return (float)x; }
__attribute__((export_name("reinterpret"))) int reinterpret(float x) {
  union { float f; int i; } u = {x};
  return u.i;
}
__attribute__((export_name("from_bits"))) float from_bits(int x) {
  union { int i; float f; } u = {x};
  return u.f;
}
__attribute__((export_name("reinterpret64"))) long long reinterpret64(double x) {
  union { double d; long long i; } u = {x};
  return u.i;
}
__attribute__((export_name("f_cmp"))) int f_cmp(double a, double b) {
  return (a == b) + (a != b) * 2 + (a < b) * 4 + (a <= b) * 8 + (a > b) * 16 + (a >= b) * 32;
}
