# Provenance

## The idea

StepCore grows out of the owner's architecture map **«Архитектурная карта экосистемы:
бюджетируемая платформа step + эффекты», v0.1 (2026-12-28)** — a working document for an
AI-agent implementer describing a deterministic `step(state, input) -> (state', effects)`
platform with thin native hosts, capability policy, budgets, a Wasm module format and a
polyglot compatibility system (posix / sdl / win32 / android personalities).

The MVP here implements the first slice that the map itself prescribes (§13 stage 0) plus
the console part of stage 2 (§8, libc-shim and first rebuilds):

- ABI 1.0 wire formats, manifest, headless host, conformance suite, reference `hello-step`;
- a zero-dependency continuable Wasm interpreter;
- a C libc-shim and two real Linux programs rebuilt from source: **kilo** (antirez/kilo)
  and **2048** (mevdschee/2048.c).

## Ported applications (vendored, unmodified unless a patch file says otherwise)

| app | upstream | license | notes |
|---|---|---|---|
| kilo | https://github.com/antirez/kilo (`master/kilo.c`) | BSD-2-Clause (see `apps/kilo/vendor/LICENSE`) | text editor; POSIX personality, rebuilt from source with the libc-shim |
| game2048 | https://github.com/mevdschee/2048.c (`master/2048.c`) | MIT (see `apps/game2048/vendor/LICENSE`) | terminal 2048 game; POSIX personality, rebuilt from source |

`hello-step`, `breakout` (a playable Breakout game) and `mandel` (a Mandelbrot viewer
utility) are original, written for this repository against `docs/ABI.md §6` and §10 (gfx2d).

## Open decisions left with the owner (map §14)

fork implementation; custom shader language; dynamic linking; TLS stack vs proxy;
platform name / license model; in-app threads and their cost for determinism. None of them
was decided silently — see `docs/adr/0001-mvp-decisions.md`.
