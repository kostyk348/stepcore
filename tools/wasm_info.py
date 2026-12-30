# -*- coding: utf-8 -*-
"""List a wasm module's imports, exports, memory limits and target features.

Used by tests/conformance.sh to assert that dist/wordcraft.wasm has ZERO imports
(a StepCore step-core module binds to no host but the effects protocol).
Usage: python tools/wasm_info.py MODULE.wasm [...]
"""
import sys, struct

def leb(b, i):
    r = 0; s = 0
    while True:
        x = b[i]; i += 1
        r |= (x & 0x7F) << s
        if not x & 0x80: return r, i
        s += 7

def scan(path):
    b = open(path, 'rb').read()
    print('size', len(b), 'magic ok', b[:4] == b'\0asm', 'version', struct.unpack('<I', b[4:8])[0])
    i = 8
    n_imp = 0
    while i < len(b):
        sid = b[i]; i += 1
        sz, i = leb(b, i)
        end = i + sz
        if sid == 2:
            n, j = leb(b, i)
            for _ in range(n):
                ml, j = leb(b, j); mod = b[j:j+ml].decode(); j += ml
                fl, j = leb(b, j); nm = b[j:j+fl].decode(); j += fl
                k = b[j]; j += 1
                if k == 0:
                    _, j = leb(b, j)
                elif k == 1:
                    j += 1
                    f, j = leb(b, j); _, j = leb(b, j)
                    if f & 1: _, j = leb(b, j)
                elif k == 2:
                    f, j = leb(b, j); mn, j = leb(b, j); _, j = leb(b, j)
                    if f & 1: _, j = leb(b, j)
                elif k == 3:
                    j += 2
                print('  import', mod, nm)
                n_imp += 1
        elif sid == 5:
            n, j = leb(b, i)
            for _ in range(n):
                f, j = leb(b, j); mn, j = leb(b, j); mx = None
                if f & 1: mx, j = leb(b, j)
                print('  memory flags', f, 'min pages', mn, f'({mn*64}K)', 'max pages', mx, f'({(mx or 0)*64}K)')
        elif sid == 7:
            n, j = leb(b, i)
            ex = []
            for _ in range(n):
                fl, j = leb(b, j); nm = b[j:j+fl].decode(); j += fl
                k = b[j]; j += 1
                idx, j = leb(b, j)
                ex.append((nm, k, idx))
            for nm, k, idx in ex:
                if not nm.startswith('__'):
                    print('  export', nm, 'kind', k, 'idx', idx)
            print('  exports total', len(ex))
        elif sid == 0 and b'i' in b[i:end] and False:
            pass
        i = end
    print('imports total', n_imp)
    # feature section = custom "target_features"
    j = 8
    while j < len(b):
        sid = b[j]; j += 1
        sz, j = leb(b, j); end = j + sz
        if sid == 0:
            nl, k = leb(b, j); nm = b[k:k+nl].decode()
            if nm == 'target_features':
                k += nl
                n, k = leb(b, k)
                feats = []
                for _ in range(n):
                    pref = b[k]; k += 1
                    fl, k = leb(b, k); feats.append(chr(pref) + b[k:k+fl].decode()); k += fl
                print('features', feats)
        j = end

for p in sys.argv[1:]:
    scan(p)
