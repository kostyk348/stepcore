# ADR 0002 — gfx2d profile and desktop window host (0.2.0)

Status: accepted for the 0.2.0 slice. Implements map §7 "Графика: командный буфер"
for 2D (stage 1 of §13: desktop host + gfx2d + 2D demo game and utility).

## 1. Command buffer as data (`EFF_GFX_FRAME`)

- **Decision**: one synchronous effect per presented frame carries a counted list of
  commands (`docs/ABI.md §10.1`): `CLEAR`, `RECT`, `SPRITE`, `TEXT`, `PRESENT`.
  Textures are uploaded separately (`EFF_GFX_CREATE_TEXTURE`, async with a reply),
  destroyed synchronously, and the viewport size is queried (`EFF_GFX_SIZE`, async).
- **Why**: matches the map's "один эффект — весь кадр", keeps the trace/replay story
  intact (frame bytes are part of the recorded effects stream), and lets a headless
  host render the same frame deterministically to a PNG without any GPU.
- **Consequence**: no arbitrary shaders (map §14 open question stays open); materials are
  the four fixed ops. `gfx3d` (profile bit 2) remains unimplemented and reserved.

## 2. Integer-only software renderer (`stepcore-gfx`)

- **Decision**: `stepcore-gfx` is zero-dependency, integer-only (nearest sampling, tint
  multiply `(c*t+127)/255`, source-over blend `(s*sa+d*(255-sa)+127)/255`), with a built-in
  8x16 bitmap font (`assets/font.bin`, 95 ASCII glyphs) and a stored-deflate PNG
  encoder/decoder (deterministic bytes, no compression).
- **Why**: determinism across hosts (headless snapshot == window screenshot pixels) and no
  dependency in the runtime/renderer. PNG written by us is readable by every viewer and
  roundtrips through our own decoder for pixel assertions in tests/demo.
- **Consequence**: pixel-art look (no anti-aliased text, no subpixel scaling); a GPU
  backend for larger viewports is future work behind the same `GfxSink` trait.

## 3. `GfxSink` in the runtime, hosts own the pixels

- **Decision**: the runtime validates gfx payloads strictly (malformed frame/payload =
  `E-ABI` fault), enforces texture limits (handle != 0, 1..=1024 px, RGBA8, w*h*4 bytes;
  violation = `IN_IO_ERR(denied)`), and calls a `GfxSink`. Profile gating: a manifest that
  lists `gfx2d` in `profiles` fails at pump with `E-PROFILE` when no sink is attached
  (headless needs `--gfx`; desktop uses the window host); `optional_profiles: ["gfx2d"]`
  degrades (texture/size requests → `unsupported`, frames ignored).
- **Why**: runtime stays renderer-agnostic and dependency-free; replay can attach a sink
  to reproduce snapshots (`replay_with_gfx`) without touching files or a display.

## 4. Desktop host as a separate crate with external dependencies

- **Decision**: windowing lives in `crates/stepcore-window` (bin `stepcore-window`) with
  `winit 0.30` + `softbuffer 0.4` — the only crate with crates.io dependencies.
- **Why**: a window needs platform integration; the map allows a thin native host ("под
  каждую платформу пишется тонкий нативный хост"). Keeping it out of the workspace's
  dependency-free core means `cargo build -p stepcore-cli` still needs nothing beyond std.
- **Consequence**: 60 Hz virtual ticks (`IN_TICK dt=16`), keyboard → `IN_KEY` (printable
  chars + named keys), window close ends the process; no gamepad, no resize, no audio.

## 5. POSIX apps do not get gfx2d in this slice

- SDL-shim over the command buffer (map §8, stage 5) is not started: gfx2d is exposed to
  `step`-personality modules only. `crates/stepcore-rt` keeps the POSIX machine unchanged.
