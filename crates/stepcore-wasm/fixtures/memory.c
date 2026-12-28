/* Loads/stores of all widths, memory.size, memory.grow. Built with
   --initial-memory=131072 --max-memory=262144 (2 pages min, 4 pages max). */
static unsigned char buf[1024];

__attribute__((export_name("st_ld"))) int st_ld(int off, int v) {
  *(int *)(buf + off) = v;
  return *(int *)(buf + off);
}
__attribute__((export_name("ld8s"))) int ld8s(int off) { return *(signed char *)(buf + off); }
__attribute__((export_name("ld8u"))) int ld8u(int off) { return *(unsigned char *)(buf + off); }
__attribute__((export_name("ld16s"))) int ld16s(int off) { return *(short *)(buf + off); }
__attribute__((export_name("ld16u"))) int ld16u(int off) { return *(unsigned short *)(buf + off); }
__attribute__((export_name("st8"))) void st8(int off, int v) { *(signed char *)(buf + off) = (signed char)v; }
__attribute__((export_name("st16"))) void st16(int off, int v) { *(short *)(buf + off) = (short)v; }
__attribute__((export_name("ld64"))) long long ld64(int off) { return *(long long *)(buf + off); }
__attribute__((export_name("st64"))) void st64(int off, long long v) { *(long long *)(buf + off) = v; }
__attribute__((export_name("st64_32"))) void st64_32(int off, long long v) { *(int *)(buf + off) = (int)v; }
__attribute__((export_name("mem_grow"))) int mem_grow(int pages) {
  return __builtin_wasm_memory_grow(0, (unsigned)pages);
}
__attribute__((export_name("mem_size"))) int mem_size(void) {
  return __builtin_wasm_memory_size(0);
}
__attribute__((export_name("sum_bytes"))) int sum_bytes(int off, int n) {
  unsigned char *p = buf + off;
  int s = 0;
  for (int i = 0; i < n; i++) s += p[i];
  return s;
}
__attribute__((export_name("load_abs"))) int load_abs(int addr) {
  return *(volatile int *)(long)addr;
}
__attribute__((export_name("store_abs"))) void store_abs(int addr, int v) {
  *(volatile int *)(long)addr = v;
}
