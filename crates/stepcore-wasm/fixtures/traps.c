/* Trap sources. */
__attribute__((export_name("do_trap"))) int do_trap(int x) {
  if (x) __builtin_trap();
  return 7;
}
__attribute__((export_name("div_s"))) int div_s(int a, int b) { return a / b; }
__attribute__((export_name("rem_s"))) int rem_s(int a, int b) { return a % b; }
__attribute__((export_name("div_u"))) int div_u(int a, int b) { return (int)((unsigned)a / (unsigned)b); }
__attribute__((export_name("load_abs"))) int load_abs(int addr) {
  return *(volatile int *)(long)addr;
}
__attribute__((export_name("rec"))) int rec(int n) {
  if (n <= 0) return 0;
  return rec(n - 1) + 1;
}
__attribute__((export_name("trunc_big"))) int trunc_big(double x) { return (int)x; }
