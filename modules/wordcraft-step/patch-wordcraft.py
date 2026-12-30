# -*- coding: utf-8 -*-
"""Minimal wasm32/no-JS edits to the pinned storytold/wordcraft checkout.

A StepCore module imports nothing (there is no JS host), while WordCraft's web
build uses a couple of browser APIs on wasm32:

1. crates/layout/src/pass.rs `now_ms()` -> js_sys::Date::now(). It only feeds
   perf logging; a StepCore module gets a fixed 0.0 (deterministic).
   crates/layout/Cargo.toml: the wasm32-only `js-sys` dependency is removed.
2. crates/wordcraft-stepcore: our module crate (copied by the build script),
   including local definitions of the four wasm-bindgen placeholder symbols the
   remaining JS-using crates would otherwise import.

Idempotent: safe to run on an already patched checkout.
"""
import io
import sys

REF = sys.argv[1]


def edit(path, pairs):
    p = REF + "/" + path
    s = io.open(p, encoding="utf-8", newline="").read().replace("\r\n", "\n")
    changed = False
    for old, new in pairs:
        if old in s:
            s = s.replace(old, new)
            changed = True
    io.open(p, "w", encoding="utf-8", newline="\n").write(s)
    print(("patched " if changed else "already ok ") + path)


edit(
    "crates/layout/src/pass.rs",
    [
        (
            "        let ms = js_sys::Date::now();\n        if ms.is_finite() { ms } else { 0.0 }\n",
            "        0.0\n",
        ),
    ],
)

edit(
    "crates/layout/Cargo.toml",
    [
        (
            "[target.'cfg(all(target_arch = \"wasm32\", target_os = \"unknown\"))'.dependencies]\n"
            "# The browser clock (`SystemTime::now()`/`Instant::now()` panic on wasm32-unknown-unknown).\n"
            "js-sys = \"0.3\"\n",
            "",
        ),
    ],
)

# 3. getrandom -> deterministic local shims (no wasm-bindgen in the graph).
PATCH_LINES = (
    'getrandom-03-shim = { package = "getrandom", version = "0.3.4", path = "crates/wordcraft-stepcore/shims/getrandom-0.3" }\n'
    'getrandom-04-shim = { package = "getrandom", version = "0.4.3", path = "crates/wordcraft-stepcore/shims/getrandom-0.4" }\n'
)
p = REF + "/Cargo.toml"
s = io.open(p, encoding="utf-8", newline="").read().replace("\r\n", "\n")
if "getrandom-03-shim" not in s:
    anchor = "[patch.crates-io]\n"
    assert anchor in s, "wordcraft root Cargo.toml: no [patch.crates-io] table"
    s = s.replace(anchor, anchor + PATCH_LINES, 1)
    io.open(p, "w", encoding="utf-8", newline="\n").write(s)
    print("patched Cargo.toml (getrandom shims)")
else:
    print("already ok Cargo.toml")
