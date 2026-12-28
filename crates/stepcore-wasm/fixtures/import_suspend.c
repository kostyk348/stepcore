/* Imported function that suspends via HostAction::Suspend, resumed with a value. */
__attribute__((import_module("sc"), import_name("sys"))) int sys(int kind, int ptr, int len);

__attribute__((export_name("probe"))) int probe(int x) {
  int r = sys(2, x, 0);
  return r * 2 + 1;
}
__attribute__((export_name("twice"))) int twice(int x) {
  return sys(3, x, 0) + sys(4, x, 0);
}
__attribute__((export_name("loop_sys"))) int loop_sys(int n) {
  int s = 0;
  for (int i = 0; i < n; i++) s += sys(5, i, 0);
  return s;
}
