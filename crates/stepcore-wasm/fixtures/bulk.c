/* Bulk memory: memcpy/memset lower to memory.copy / memory.fill. */
static char a[256];

__attribute__((export_name("do_copy"))) void do_copy(int dst, int src, int n) {
  __builtin_memcpy(a + dst, a + src, (unsigned)n);
}
__attribute__((export_name("do_fill"))) void do_fill(int dst, int c, int n) {
  __builtin_memset(a + dst, c, (unsigned)n);
}
__attribute__((export_name("get_a"))) int get_a(int i) { return a[i]; }
__attribute__((export_name("set_a"))) void set_a(int i, int v) { a[i] = (char)v; }
