/* Mutable and immutable globals with constant initializers. */
int counter = 5;
long long wide = 1234567890123LL;
const int limit = 42;
float fconst = 1.5f;
double dconst = -2.25;

__attribute__((export_name("bump"))) int bump(int d) {
  counter += d;
  return counter;
}
__attribute__((export_name("get_counter"))) int get_counter(void) { return counter; }
__attribute__((export_name("set_counter"))) void set_counter(int v) { counter = v; }
__attribute__((export_name("get_wide"))) long long get_wide(void) { return wide + limit; }
__attribute__((export_name("set_wide"))) void set_wide(long long v) { wide = v; }
__attribute__((export_name("get_fconst"))) float get_fconst(void) { return fconst; }
__attribute__((export_name("get_dconst"))) double get_dconst(void) { return dconst; }
