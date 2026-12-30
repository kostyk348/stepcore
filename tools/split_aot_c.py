# -*- coding: utf-8 -*-
"""Split a giant stepcore wasm->C AOT file into gcc-friendly translation units.

The AOT generator emits one file: header, data segments, prototypes, call
tables (g_fns) and definition/description functions, then the runtime API
(sc_create, sc_exp_*). A 21 MB module is a 250 MB / 7.4 M line single TU,
which 32-bit cc1 cannot compile (out of memory). This splits it:

  wc_hdr.h        includes + types + helpers + `extern` data + non-static f_N prototypes
  wc_data.c       the data segments (g_data_*)
  wc_part0.c      tables (g_fns, ...) + the runtime API
  wc_fns_NN.c     ~CHUNK functions per file (`uint64_t f_N(...)` - external linkage)

Usage: python tools/split_aot_c.py BIG.aot.c OUTDIR [CHUNK]
"""
import os
import re
import sys

src_path = sys.argv[1]
outdir = sys.argv[2]
CHUNK = int(sys.argv[3]) if len(sys.argv) > 3 else 700
os.makedirs(outdir, exist_ok=True)

src = open(src_path, "rb").read()
A = src.index(b"static uint64_t f_0(rt_t* rt, const uint64_t* a);\n")
B = src.index(b"static const sc_fn_t g_fns[] = {", A)
D = src.index(b"static uint64_t f_0(rt_t* rt, const uint64_t* a) {\n", B)
E = src.index(b"\nstatic void sc_entry_sc_in_buf(rt_t* rt) {", D)

# data segments: everything between the helpers and the prototype block
data_re = re.compile(rb"^static const \w+ (\w+)\[\] = \{", re.M)
m = data_re.search(src, 0, A)
if not m:
    raise SystemExit("no data segments found")
data_start = m.start()
data_blk = src[data_start:A]
names = [mm.group(1).decode() for mm in data_re.finditer(data_blk)]
data_blk = data_blk.replace(b"static const ", b"const ", 1) if False else re.sub(
    rb"^static const (\w+) (\w+)\[\] = \{", rb"const \1 \2[] = {", data_blk, flags=re.M
)

hdr = bytearray()
hdr += src[:data_start]
hdr += b"\n/* data segments live in wc_data.c */\n"
for n in names:
    hdr += f"extern const uint8_t {n}[];\n".encode() if not n.endswith("len") else f"extern const uint32_t {n}[];\n".encode()
hdr += b"\n"
# call tables (g_fns, g_type_of_func, ...) live in wc_part0.c: declare them
# here as extern and drop their `static` there so every function TU sees them
tbl_re = re.compile(rb"^static const (\w+ \w+)\[\] = \{", re.M)
tables = re.sub(rb"^static const (\w+) (\w+)\[\] = \{", rb"const \1 \2[] = {", src[B:D], flags=re.M)
tbl_decls = [mm.group(1).decode() for mm in re.finditer(rb"^const (\w+ \w+)\[\] = \{", tables, re.M)]
for d in tbl_decls:
    hdr += f"extern const {d}[];\n".encode()
hdr += b"\n"
protos = src[A:B].replace(b"static uint64_t f_", b"uint64_t f_")
hdr += protos
open(os.path.join(outdir, "wc_hdr.h"), "wb").write(hdr)

open(os.path.join(outdir, "wc_data.c"), "wb").write(data_blk)

open(os.path.join(outdir, "wc_part0.c"), "wb").write(b'#include "wc_hdr.h"\n' + tables + src[E:])

defs = src[D:E]
marker = b"\nstatic uint64_t f_"
pos = 0
part = 0
while pos < len(defs):
    idx = pos
    for _ in range(CHUNK):
        k = defs.find(marker, idx)
        if k == -1:
            idx = len(defs)
            break
        idx = k + 1
    end = idx if idx < len(defs) else len(defs)
    body = defs[pos:end].replace(b"static uint64_t f_", b"uint64_t f_")
    if not body.endswith(b"\n"):
        body += b"\n"
    with open(os.path.join(outdir, f"wc_fns_{part:02d}.c"), "wb") as f:
        f.write(b'#include "wc_hdr.h"\n' + body)
    part += 1
    pos = end
print(f"split: {part} fn TUs, header {len(hdr)} B, data {len(data_blk)} B, "
      f"functions {len(defs)} B, data arrays {names}")
