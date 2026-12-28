# 2048 on StepCore

Vendored, unmodified upstream sources:

- `vendor/2048.c` — https://raw.githubusercontent.com/mevdschee/2048.c/master/2048.c
  (sha256 `90f794c675a696aa10980dd120d1f0503ee4ed33a61fef92c7df8f443f5b18a8`)
- `vendor/LICENSE` — upstream license.

There are **no StepCore patches** (`vendor/2048.stepcore.patch` is not present);
the libc shim provides `time`, `rand`, `srand`, `usleep`, `signal`, `tcgetattr`,
`tcsetattr`, `getchar`, `puts`, `printf` including `%*s` dynamic width, so the
source builds verbatim.

Build: `tools/build-apps.sh` produces `dist/game2048.wasm` and
`dist/game2048.manifest.json`.

Personality: `posix`. Exports `memory`, `_start`, `sc_args_buf`; the only
import is `sc.sys`. `getchar()` reads via `SC_READ(fd=0)` (`EFF_STREAM_IN`),
`time()`/`gettimeofday()` use `SC_NOW_US`, `usleep()` uses `SC_SLEEP`,
`tcgetattr`/`tcsetattr` succeed, and `signal(SIGINT, ...)` is stored but not
delivered in the MVP. `rand()` defaults to `SC_RAND` until `srand()` seeds the
local LCG.
