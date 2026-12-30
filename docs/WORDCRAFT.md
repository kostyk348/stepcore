# WordCraft on StepCore

The real **WordCraft** engine — [storytold/wordcraft](https://github.com/storytold/wordcraft)
v0.22.0 (`wordcraft-docx` → `wordcraft-layout` → `wordcraft-render` → `vello_cpu`) — runs as a
StepCore **step-core module**: one 21 MB `wasm32` file with **zero imports**, driven by
`step(state, input) -> effects`, drawing its page through gfx2d. No browser, no JavaScript, no
DOM, no wasm-bindgen.

![WordCraft page 1 rendered by stepcore run](shots/wordcraft.png)

| page 1 (`n`/`p` paging) | page 2 |
|---|---|
| ![page 1](shots/wordcraft.png) | ![page 2](shots/wordcraft-p2.png) |

## Run it

The sandbox directory must contain `doc.docx` (the document the module asks for over
`EFF_FS_READ`). `tools/mkdocx.py` builds the two-page sample `docs/samples/wordcraft-demo.docx`.

```sh
mkdir -p sb && cp docs/samples/wordcraft-demo.docx sb/doc.docx
printf 'tick 16\ntick 16\ntick 16\ntick 16\ntick 16\ntick 16\ntick 16\ntick 16\n' > ticks.script

# headless: page as PNG
stepcore run dist/wordcraft.wasm --gfx --gfx-size 1024x768 \
    --script ticks.script --sandbox sb --shot page.png --json

# live window (stepcore-window), keys: n/→ next page, p/← previous, q/ESC quit
stepcore-window dist/wordcraft.wasm --sandbox sb --size 1024x768
```

Keys are ordinary `IN_KEY` frames: a script line `key n` after a few ticks switches the page —
the module re-renders and uploads the new page (see `nav.script` in the numbers below).

## What is inside the module

`modules/wordcraft-step/` (crate `wordcraft-stepcore`) is the only code written for this: it
depends by path on WordCraft's own crates (`../docx`, `../doc`, `../layout`, `../render`) and
adds the StepCore ABI surface:

```
exports: sc_in_buf, sc_state_buf, step, memory      imports: (none)
memory:  min 130 pages (8.3 MB)   max 8192 pages (512 MB)
size:    21,311,188 bytes
```

State machine (state ≤ 18 bytes; doc bytes and page pixels live in module memory):

1. `BOOT` → `EFF_GFX_SIZE(req 1)`.
2. `IN_IO_OK(w, h)` (viewport) → `EFF_FS_READ("doc.docx", off, 60000)` in 60 KB chunks until a
   short/empty reply.
3. Document complete → `wordcraft_docx::read(&bytes)` → `wordcraft_layout::layout(...)` →
   `wordcraft_render::render_page(doc, page, scale, &RenderOptions::default())`.
   `scale` fits the page into the viewport minus a 12 px margin, capped at 1.2 MP.
4. The page raster is sent as horizontal **texture tiles** — each `EFF_GFX_CREATE_TEXTURE`
   payload (`w·rows·4`) ≤ 800 KB so the tile + header + LOG stay inside `STEP_EFF_CAP`
   (1 MiB per effects stream) — one tile per step: `IN_IO_OK` of tile *i* triggers tile *i+1*.
5. After the last tile: `EFF_GFX_FRAME[CLEAR, SPRITE(tile₀..tileₙ), PRESENT]` + `LOG`.
6. `IN_KEY`: `n`/→ next page, `p`/← previous page (re-layout + re-render), `q`/ESC → `EFF_EXIT 0`.
   Any render error is logged and the module stays up instead of faulting.

Measured (`stepcore 0.6.0`, interpreter, this machine):

| run | steps | time | page | tiles | frames |
|---|---|---|---|---|---|
| `--gfx-size 640x480`, `00-control.docx` (their corpus) | 12 | 1.74 s | 353×456 (scale 0.58) | 1 | 1 |
| `--gfx-size 1024x768`, `wordcraft-demo.docx` | 17 | 1.63 s | 527×744 (scale 0.88) | 2 | 1 |
| paging `n`, `p` (`1024x768`) | 35 | — | 527×744 | 2 | 3 (page 1 → 2 → 1) |

The first frame of the old calibration document (`crates/validate/corpus/calibration/00-control.docx`
in their repo — tracked changes, a comment, a header and a 1-inch picture) rendered too: tracked
insertions in their pink markup colour, the header in light grey, the picture as a green square.

## Upstream patches (minimal, reproducible)

A StepCore module imports **nothing** — there is no JS host to bind to. WordCraft's web build
uses a few browser APIs on `wasm32`; `modules/wordcraft-step/patch-wordcraft.py` removes them
from a pinned `v0.22.0` checkout (idempotent, applied by the build script):

| upstream spot | why it is JS on wasm32 | patch |
|---|---|---|
| `crates/layout/src/pass.rs` `now_ms()` + the wasm32-only `js-sys` dep in `crates/layout/Cargo.toml` | `js_sys::Date::now()` for perf logging | returns `0.0` on wasm32 (deterministic), dependency dropped |
| `getrandom` 0.3.4 (via `craft-offcrypto`) and 0.4.3 (via `zip`) with the `wasm_js` feature | getrandom's wasm backend is wasm-bindgen | `[patch.crates-io]` → `modules/wordcraft-step/shims/getrandom-0.3|0.4`: same API (`fill`, `u32`, `u64`, `Error: std::error::Error`), fixed-seed splitmix64 — deterministic, and only ever used by code that *writes* encrypted zips |

With those gone the wasm-bindgen/js-sys crates are out of the graph and `wasm-ld` emits zero
imports; the build target uses `-C target-cpu=mvp` (no reference-types/multivalue/simd) and
`-C link-arg=--max-memory=536870912`. `rustc` also leaves no wasm feature section beyond MVP,
so the StepCore interpreter/transpiler accepts the module as is.

Nothing else in WordCraft is modified: docx parsing, shaping (harfrust), layout, `vello_cpu`
rasterisation and the bundled OFL fonts (`assets/fonts` via `include_bytes!`) are their
v0.22.0 code.

## Build

```sh
tools/build-wordcraft-step.sh        # -> dist/wordcraft.wasm + dist/wordcraft.manifest.json
```

Needs `rustup target add wasm32-unknown-unknown` and network (crates.io + their `craft-libs`
git dependency). The script clones `storytold/wordcraft` (shallow, tag `v0.22.0`) into
`../_refs/wordcraft`, copies `modules/wordcraft-step` to `crates/wordcraft-stepcore`, runs
`patch-wordcraft.py`, and builds with `CARGO_TARGET_DIR=<ref>/target-ss`. First build compiles
their 884-package graph for wasm (~25–45 min here); rebuilding only the module (with the
release profile's thin LTO) takes ~5 min.

Manifest: `profiles: ["core", "gfx2d"]`, `budget.mem_bytes = 512 MiB` (module memory max),
`step_us = 7.2 s` (the render step is the heavy one).

## Limits / next

- Document name is fixed (`doc.docx` in the sandbox); FS is chunked reads only, no writes.
- One page at a time is uploaded (≤ 16 tiles, ≤ 1.2 MP); paging re-renders from the parsed doc.
- No editing UI yet: WordCraft's UI is egui, which is what `GFX_MESH` (gfx2d v1.1, ADR 0005)
  was added for — the `IN_POINTER` promotion and the egui adapter are the next milestone.
- Windows 98: the 32-bit C host (`hosts/win98/`) needs the bigger memory window (this module
  starts with 130 pages = 8.3 MB and grows to 512 MB; the host's static image is 64 MB today).

Provenance: WordCraft v0.22.0 (MIT OR Apache-2.0, https://github.com/storytold/wordcraft),
used unmodified except the two patches above; `dist/wordcraft.wasm` is the built module.
