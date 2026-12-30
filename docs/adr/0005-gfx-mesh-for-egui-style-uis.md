# ADR 0005 — GFX_MESH: textured triangles in gfx2d (egui-style UIs as effects)

Status: accepted, gfx2d v1.1. Wire + codec + Rust renderer + Windows 98 C host
implemented; the `egui`/WordCraft adapter comes next (issue #7).

## Context

WordCraft (ArtCraft, `storytold/wordcraft`) is a Rust word processor whose UI is
egui: every frame egui tessellates its widgets into **meshes** — triangle lists
with per-vertex colour and a texture (the font atlas, 8-bit RGBA). egui also
uploads textures (`TexturesDelta`) and consumes pointer/keyboard events.

StepCore's gfx2d (ABI §10) had only CLEAR / RECT / SPRITE / TEXT / PRESENT — no
way to draw a triangle. A browser backend (eframe + wgpu/WebGL + DOM, 896
wasm-bindgen imports) is exactly what StepCore is meant to replace, not to
emulate (ADR-like note in issue #7: the 133 MB web wasm needs a full browser,
not a thin host).

## Decision

Add one generic op to gfx2d: **`GFX_MESH = 6`** — a textured triangle list with
a clip rectangle. It is not egui-specific: any tessellating UI or vector
renderer can emit it. The frame stays a pure data effect (`EFF_GFX_FRAME`), so
it is traced, replayable and deterministic like everything else.

Payload (little-endian):

```
tex:u32                    0 = solid vertex colour; else a texture handle
clip:(x:i32, y:i32, w:i32, h:i32)   clip rectangle in pixels (w/h <= 0 = empty)
vcount:u32                 multiple of 3, 3..=13104
verts: vcount * 20 bytes   x:i32, y:i32, u:i32, v:i32, color:u32
```

- `x,y` — 24.8 fixed pixels (`0x100` = 1 px); clamped to ±2^24 on load.
- `u,v` — 24.8 fixed **texels** (`0x100` = one texel), clamped like x/y.
- `color` — RGBA8 `R | G<<8 | B<<16 | A<<24`.
- command `flags & 1` = **`MESH_FLAG_PREMUL`**: vertex colour *and* texture are
  premultiplied alpha (epaint `Color32`/egui textures); colour =
  `texel * vertex / 255` per channel; blend `dst = src + dst*(255-a)/255`.
  Without the flag colours are straight alpha and source-over is used like
  `blend_px`.
- `MESH_MAX_VERTS = 13104` keeps one command inside `FRAME_CAP` (262144 B).
  Bigger meshes are split into several `GFX_MESH` commands and/or several
  `EFF_GFX_FRAME` effects without `PRESENT`; only the last carries `PRESENT`.

Rasterisation (identical in `crates/stepcore-gfx/src/mesh.rs` and
`hosts/win98/sc98_host.c`): integer-only on i64 —

1. winding fixed so area > 0 (swap v1/v2), zero-area triangles skipped;
2. pixel centre `(px*256 + 128, py*256 + 128)`;
3. barycentric weights `w*65536 / area` (i64 division truncation);
4. **top-left rule** `A.y > B.y || (A.y == B.y && A.x > B.x)` — each shared edge
   is painted exactly once (no double-blend seams, no holes);
5. vertex colour `(c0*bw0 + c1*bw1 + c2*bw2 + 32768) >> 16`;
6. texture: bilinear, 8-bit weights, clamp-to-edge, texel centre at +0.5;
7. blend as above; framebuffer alpha becomes 255.

No floats anywhere — that is why the Rust renderer and the 32-bit C host can
share pixels bit-for-bit (verified by unit tests on the Rust side now; a C
parity check rides on the conformance suite next).

Limits: texture handles are still `MAX_TEX_DIM = 1024`; egui is created with
`max_texture_side = 1024` by the adapter. Unknown texture handle is a renderer
error on the Rust side (the C host skips the command).

## Input (next, same ADR umbrella)

`IN_POINTER` (kind 5, currently reserved) is defined in ABI §2 as
`event:u8, x:i32, y:i32, buttons:u16`. For an egui adapter we will promote it:
event 1 = move, 2 = button down, 3 = button up, 4 = wheel (x = delta y in
1/60 px lines, y = delta x). Keys stay `IN_KEY` (Unicode + `KEY_*` codes),
text via `IN_TEXT`; time from `IN_TICK` (now_ms). Screen size: the module asks
`EFF_GFX_SIZE` (reply `IN_IO_OK` w,h) and feeds `RawInput.screen_rect`.

## Adapter outline (egui → effects)

`crates/stepcore-egui` (new, later): a `Backend` that owns `egui::Context`:

1. translate input frames → `egui::RawInput`;
2. `let out = ctx.run(raw_input, &mut app);`
3. `TexturesDelta` → `EFF_GFX_CREATE_TEXTURE` (handle = egui TextureId id+1,
   RGBA8 premul) / `EFF_GFX_DESTROY_TEXTURE`;
4. `ctx.tessellate(out.shapes, pixels_per_point)` → per `ClippedPrimitive`:
   `encode_mesh(tex, clip, MESH_FLAG_PREMUL, verts)`; meshes larger than
   `MESH_MAX_VERTS` split by index ranges;
5. one `EFF_GFX_FRAME` per up-to-`FRAME_CAP` batch, last one + `PRESENT`;
6. `platform_output` (clipboard, cursor icon, IME) — later: LOG / new effects.

WordCraft's `wordcraft-engine`/`layout`/`render` do not change; its `ui-egui`
crate sits on the `craft` facade (egui 0.37 fork) — the adapter only needs the
egui API, so a thinner `wordcraft-stepcore` binary can drive the same engine
with our backend.
