/* Function-pointer table dispatch via call_indirect. */
static int f0(int x) { return x + 1; }
static int f1(int x) { return x * 2; }
static int f2(int x) { return x - 3; }
static int f3(int x) { return x ^ 0x55; }
static int g0(int a, int b) { return a * 10 + b; }
static int g1(int a, int b) { return a - b; }

static int (*const table[6])(int) = {f0, f1, f2, f3, 0, 0};
static int (*const table2[2])(int, int) = {0, 0};
static int (*const table3[2])(int, int) = {g0, g1};

__attribute__((export_name("call_fn"))) int call_fn(int idx, int x) {
  if (idx < 0 || idx >= 4) return -1;
  return table[idx](x);
}
__attribute__((export_name("call_bin"))) int call_bin(int idx, int a, int b) {
  if (idx < 0 || idx >= 2) return -1;
  return table3[idx](a, b);
}
__attribute__((export_name("call_null"))) int call_null(int x) {
  int (*volatile fp)(int) = 0;
  return fp(x);
}
