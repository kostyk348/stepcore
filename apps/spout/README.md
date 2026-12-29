# Spout on StepCore

Vendored, unmodified upstream sources (`apps/spout/vendor/`):

- `spout.c`, `piece.c`, `piece.h`, `font.h`, `sintable.h` — from
  https://github.com/alekmaul/spout — **Spout**, an SDL 1.2 cave-flyer game by Kuni (2002);
- `license.txt` — upstream MIT license (see the file for the exact copyright line);
- `readme.txt` — upstream readme.

There are **no StepCore patches to the game sources**. Two build-time helpers make the
upstream code compile under a modern strict compiler / the shim:

- `apps/spout/compat.h` is force-included (`-include apps/spout/compat.h`) and only supplies
  prototypes the 2002 sources leave implicit (`pceAppInit`, `pceAppProc`, `pceAppExit`,
  `read`, `write`, `close`);
- `sdk/sdl-shim/SDL/SDL.h` provides the SDL 1.2 subset the game uses (video surface, flip,
  rect fill/blit, keyboard events, ticks/delay) — see below.

Build: `tools/build-apps.sh` produces `dist/spout.wasm` (40 KB) and `dist/spout.manifest.json`.

## How the SDL calls map onto StepCore

Personality: `posix`, profiles `["core", "gfx2d"]`, one import `sc.sys(kind, ptr, len)`.

| SDL 1.2 call | what the shim does | syscall gate / effect |
|---|---|---|
| `SDL_Init` | nothing to initialise | — |
| `SDL_SetVideoMode(320, 240, 16, flags)` | queries viewport (`SC_GFX_SIZE`), allocates a 16-bpp RGB565 surface + RGBA8 conversion buffer + previous-frame buffer in guest memory | kind 13 → `EFF_GFX_SIZE` |
| `SDL_Flip` | dirty check vs previous frame, RGB565→RGBA8, uploads texture handle 1, presents `CLEAR + SPRITE(tex 1 → viewport) + PRESENT` | kind 11 → `EFF_GFX_CREATE_TEXTURE`, kind 10 → `EFF_GFX_FRAME` |
| `SDL_FillRect`, `SDL_BlitSurface`, `SDL_MapRGB`, `SDL_Lock/UnlockSurface` | plain memory writes on the 16-bpp surface | — |
| `SDL_PollEvent` | `SC_POLL_IN` (non-blocking readiness) then `read(0)`; bytes → `SDL_KEYDOWN`; ESC `[ A/B/C/D` → arrows; EOF → `SDL_QUIT` | kind 14, `EFF_STREAM_IN` |
| `SDL_GetKeyState` | key-pressed table, cleared when the next event poll finds an empty queue | — |
| `SDL_GetTicks` / `SDL_Delay` | virtual clock: `SC_NOW_US`, `SC_SLEEP` (suspends the call; the runtime jumps the clock) | kind 5, kind 8 |
| `SDL_WM_SetCaption`, `SDL_ShowCursor`, `SDL_SetColors`, `SDL_EnableKeyRepeat`, `SDL_EnableUNICODE` | no-ops | — |
| audio, joystick, CD, threads, GL, mouse, 8-bpp palettes | not provided (not used by Spout) | — |

`SDL_Flip` presents only when pixels changed, so the frame count is the game's own dirty
updates (65 frames for the `enter, a, eof` script).

## Running it

```bash
# headless software renderer, snapshot, trace
printf 'key enter\nkey a\neof\n' > /tmp/spout.script
./target/release/stepcore run dist/spout.wasm --gfx --shot /tmp/spout.png \
    --script /tmp/spout.script --sandbox /tmp/sb-spout --trace /tmp/spout.sctrace

# deterministic replay: byte-identical effects and PNG
./target/release/stepcore replay dist/spout.wasm --trace /tmp/spout.sctrace --gfx --shot /tmp/spout-replay.png

# frame dump -> GIF (see docs/gifs/spout.gif)
./target/release/stepcore run dist/spout.wasm --gfx --shot-every /tmp/spout-frames \
    --script /tmp/spout.script --sandbox /tmp/sb-spout
python tools/make_gif.py /tmp/spout-frames docs/gifs/spout.gif --from 1 --to 56 --scale 2 --fps 12
```

Controls (upstream): `Return` starts, `a`/`b` thrust, arrows turn, `x` pause; the game quits on
EOF/quit event in headless runs. See `docs/shots/spout.png`, `docs/shots/spout-zoom.png`,
`docs/gifs/spout.gif`.
