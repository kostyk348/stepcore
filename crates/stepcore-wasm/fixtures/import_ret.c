/* Imported function resolved by the host with HostAction::Return. */
__attribute__((import_module("sc"), import_name("sys"))) int sys(int kind, int ptr, int len);

__attribute__((export_name("run"))) int run(int a) {
  return sys(1, a, 2) + 5;
}
__attribute__((export_name("sum_two"))) int sum_two(int a, int b) {
  return sys(1, a, b) + sys(2, b, a);
}
