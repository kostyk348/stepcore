#!/usr/bin/env python3
"""Build an animated GIF from a directory of PNG frames written by
`stepcore run ... --gfx --shot-every DIR` (or `--shot` snapshots).

Zero third-party dependencies: PNG frames are decoded with zlib (urn encode
uses stored deflate blocks, but any zlib stream works), and GIF89a is written
by a small LZW encoder. Palette: adaptive when the frames use <= 256 colours,
otherwise a 6x7x6 RGB cube + 40 grays.

Usage:
  python tools/make_gif.py FRAMES_DIR OUT.gif [--fps 20] [--scale 1]
                            [--from N] [--to N] [--step N] [--no-loop]
"""
import argparse
import glob
import os
import struct
import sys
import zlib


def read_png(path):
    data = open(path, "rb").read()
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        raise ValueError("not a PNG: %s" % path)
    pos = 8
    idat = b""
    w = h = bd = ct = None
    while pos < len(data):
        ln, typ = struct.unpack(">I4s", data[pos:pos + 8])
        chunk = data[pos + 8:pos + 8 + ln]
        pos += 12 + ln
        if typ == b"IHDR":
            w, h, bd, ct, _comp, _filt, inter = struct.unpack(">IIBBBBB", chunk)
            if bd != 8 or inter != 0:
                raise ValueError("unsupported PNG (bit depth %d, interlace %d)" % (bd, inter))
        elif typ == b"IDAT":
            idat += chunk
        elif typ == b"IEND":
            break
    ch = {0: 1, 2: 3, 4: 2, 6: 4}.get(ct)
    if ch is None:
        raise ValueError("unsupported PNG colour type %d" % ct)
    raw = zlib.decompress(idat)
    stride = w * ch
    out = bytearray(w * h * 3)
    prev = bytearray(stride)
    p = 0
    for y in range(h):
        ft = raw[p]
        p += 1
        line = bytearray(raw[p:p + stride])
        p += stride
        if ft == 1:  # Sub
            for i in range(ch, stride):
                line[i] = (line[i] + line[i - ch]) & 0xFF
        elif ft == 2:  # Up
            for i in range(stride):
                line[i] = (line[i] + prev[i]) & 0xFF
        elif ft == 3:  # Average
            for i in range(stride):
                a = line[i - ch] if i >= ch else 0
                line[i] = (line[i] + ((a + prev[i]) >> 1)) & 0xFF
        elif ft == 4:  # Paeth
            for i in range(stride):
                a = line[i - ch] if i >= ch else 0
                b = prev[i]
                c = prev[i - ch] if i >= ch else 0
                pa = abs(b - c)
                pb = abs(a - c)
                pc = abs(a + b - 2 * c)
                pr = a if (pa <= pb and pa <= pc) else (b if pb <= pc else c)
                line[i] = (line[i] + pr) & 0xFF
        elif ft != 0:
            raise ValueError("bad PNG filter %d" % ft)
        prev = line
        o = y * w * 3
        if ch == 1:
            for x in range(w):
                v = line[x]
                out[o + 3 * x] = v
                out[o + 3 * x + 1] = v
                out[o + 3 * x + 2] = v
        elif ch == 4:
            for x in range(w):
                out[o + 3 * x:o + 3 * x + 3] = line[4 * x:4 * x + 3]
        else:
            out[o:o + stride] = line
    return w, h, out


def quantize_672(r, g, b):
    def q(v, n):
        return (v * n) // 256
    return (q(r, 6) * 7 + q(g, 7)) * 6 + q(b, 6)


def build_palette(frames, ncolors=256):
    """Collect exact colours if the frames fit in ncolors, else 6x7x6 cube + grays."""
    used = set()
    for _w, _h, rgb in frames:
        for i in range(0, len(rgb), 3):
            used.add((rgb[i], rgb[i + 1], rgb[i + 2]))
            if len(used) > ncolors * 4:
                break
        if len(used) > ncolors * 4:
            break
    if len(used) <= ncolors:
        pal = sorted(used)
        idx = {c: i for i, c in enumerate(pal)}
        while len(pal) < ncolors:
            pal.append((0, 0, 0))
        pal = pal[:ncolors]
        return pal, ("exact", idx)

    cube = []
    for r in range(6):
        for g in range(7):
            for b in range(6):
                cube.append((r * 255 // 5, g * 255 // 6, b * 255 // 5))
    for i in range(40):
        v = i * 255 // 39
        cube.append((v, v, v))
    cube += [(0, 0, 0)] * (ncolors - len(cube))
    return cube[:ncolors], ("cube", None)


def to_indices(rgb, palette_info):
    kind, idx = palette_info
    out = bytearray(len(rgb) // 3)
    if kind == "exact":
        for i in range(len(out)):
            out[i] = idx[(rgb[3 * i], rgb[3 * i + 1], rgb[3 * i + 2])]
    else:
        for i in range(len(out)):
            out[i] = quantize_672(rgb[3 * i], rgb[3 * i + 1], rgb[3 * i + 2])
    return out


def lzw_encode(indices, min_code_size=8):
    clear = 1 << min_code_size
    end = clear + 1
    out = bytearray()
    bitbuf = 0
    nbits = 0

    def emit(code, size):
        nonlocal bitbuf, nbits
        bitbuf |= code << nbits
        nbits += size
        while nbits >= 8:
            out.append(bitbuf & 0xFF)
            bitbuf >>= 8
            nbits -= 8

    table = {}
    next_code = end + 1
    code_size = min_code_size + 1
    emit(clear, code_size)
    if not indices:
        emit(end, code_size)
    else:
        prefix = indices[0]
        for b in indices[1:]:
            key = (prefix << 8) | b
            c = table.get(key)
            if c is not None:
                prefix = c
                continue
            emit(prefix, code_size)
            if next_code < 4096:
                table[key] = next_code
                next_code += 1
                if next_code > (1 << code_size) and code_size < 12:
                    code_size += 1
            else:
                emit(clear, code_size)
                table.clear()
                next_code = end + 1
                code_size = min_code_size + 1
            prefix = b
        emit(prefix, code_size)
        emit(end, code_size)
    if nbits:
        out.append(bitbuf & 0xFF)
    return bytes(out)


def write_gif(path, frames_idx, w, h, palette, delay_cs, loop=True):
    pal_bytes = bytearray()
    for r, g, b in palette:
        pal_bytes += bytes((r, g, b))
    buf = bytearray()
    buf += b"GIF89a"
    buf += struct.pack("<HHBBB", w, h, 0xF7, 0, 0)  # GCT of 256 entries
    buf += pal_bytes
    if loop:
        buf += b"\x21\xFF\x0BNETSCAPE2.0\x03\x01\x00\x00\x00"
    for idx in frames_idx:
        buf += b"\x21\xF9\x04\x00" + struct.pack("<H", delay_cs) + b"\x00\x00"
        buf += b"\x2C" + struct.pack("<HHHHB", 0, 0, w, h, 0)
        lzw = lzw_encode(idx, 8)
        buf += bytes((8,))
        pos = 0
        while pos < len(lzw):
            chunk = lzw[pos:pos + 255]
            buf += bytes((len(chunk),)) + chunk
            pos += len(chunk)
        buf += b"\x00"
    buf += b"\x3B"
    open(path, "wb").write(buf)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("frames")
    ap.add_argument("out")
    ap.add_argument("--fps", type=int, default=20)
    ap.add_argument("--scale", type=int, default=1, help="integer downscale factor")
    ap.add_argument("--from", dest="start", type=int, default=1)
    ap.add_argument("--to", dest="end", type=int, default=10 ** 9)
    ap.add_argument("--step", type=int, default=1)
    ap.add_argument("--all", action="store_true", help="use every presented frame (default: dedupe)")
    ap.add_argument("--no-loop", action="store_true")
    args = ap.parse_args()

    files = sorted(glob.glob(os.path.join(args.frames, "*.png")))[args.start - 1:args.end:args.step]
    if not files:
        print("no frames in", args.frames, file=sys.stderr)
        return 2
    frames = []
    last = None
    for f in files:
        w, h, rgb = read_png(f)
        if args.scale > 1:
            nw, nh = w // args.scale, h // args.scale
            small = bytearray(nw * nh * 3)
            for y in range(nh):
                for x in range(nw):
                    so = ((y * args.scale) * w + x * args.scale) * 3
                    small[(y * nw + x) * 3:(y * nw + x) * 3 + 3] = rgb[so:so + 3]
            w, h, rgb = nw, nh, bytes(small)
        if not args.all and rgb == last:
            continue
        last = rgb
        frames.append((w, h, rgb))
    palette, pinfo = build_palette(frames)
    idx_frames = [to_indices(rgb, pinfo) for _w, _h, rgb in frames]
    delay = max(2, round(100 / args.fps))
    write_gif(args.out, idx_frames, frames[0][0], frames[0][1], palette, delay, loop=not args.no_loop)
    print("gif: %s  %d frames  %dx%d  %.1f KiB" % (
        args.out, len(frames), frames[0][0], frames[0][1], os.path.getsize(args.out) / 1024.0))
    return 0


if __name__ == "__main__":
    sys.exit(main())
