# Kilo on StepCore

Vendored, unmodified upstream sources:

- `vendor/kilo.c` — https://raw.githubusercontent.com/antirez/kilo/master/kilo.c
  (sha256 `4a44dd0e41670a9e49ecccb338ee199334f0dd472fc7f86467569cf99c391abe`)
- `vendor/LICENSE` — upstream BSD-2-Clause license.

There are **no StepCore patches** (`vendor/kilo.stepcore.patch` is not present):
the libc shim implements the extra calls kilo uses (`getline`, `sscanf`,
`strerror`, `open`, `ftruncate`, `atexit`, `isatty`, `select`, `time`,
`write`), so the source builds verbatim.

Build: `tools/build-apps.sh` produces `dist/kilo.wasm` and
`dist/kilo.manifest.json`.

Personality: `posix`. Exports `memory`, `_start`, `sc_args_buf`; the only
import is `sc.sys`. The shim's fopen("r") uses `SC_FS_STAT` to detect missing
files (`errno = ENOENT`, which kilo expects) and `SC_TRUNCATE` (syscall 9,
added in ABI 1.0 §7) makes `fopen("w")` / `ftruncate` actually truncate the
host file before saving a shorter buffer. `SC_WRITE` for fd >= 3 uses the
extended 28-byte argument layout (`fd, buf, len, offset, path_ptr, path_len`)
so the runtime can emit `EFF_FS_WRITE` with the shim-owned path and offset.
Raw terminal mode is emulated: `tcgetattr` returns a zeroed struct,
`tcsetattr` succeeds, `ioctl(TIOCGWINSZ)` maps to `SC_TTY_SIZE`, and stdin reads
go through `SC_READ(fd=0)` -> `EFF_STREAM_IN`.
