# -*- coding: utf-8 -*-
"""Compare a CLI PNG snapshot with the Win98 C host's 24-bit BMP dump, pixel by pixel."""
import struct, sys, zlib


def read_png_rgba(path):
    d = open(path, "rb").read()
    assert d[:8] == b"\x89PNG\r\n\x1a\n"
    pos = 8
    idat = b""
    w = h = None
    while pos < len(d):
        ln, typ = struct.unpack(">I4s", d[pos:pos + 8])
        chunk = d[pos + 8:pos + 8 + ln]
        if typ == b"IHDR":
            w, h, depth, ct, _, _, il = struct.unpack(">IIBBBBB", chunk)
            assert depth == 8 and ct in (2, 6) and il == 0, (depth, ct, il)
            bpp = 4 if ct == 6 else 3
        elif typ == b"IDAT":
            idat += chunk
        pos += 12 + ln
    raw = zlib.decompress(idat)
    stride = w * bpp
    out = bytearray()
    prev = bytearray(stride)
    p = 0
    for _ in range(h):
        f = raw[p]
        p += 1
        line = bytearray(raw[p:p + stride])
        p += stride
        if f == 1:
            for i in range(bpp, stride):
                line[i] = (line[i] + line[i - bpp]) & 255
        elif f == 2:
            for i in range(stride):
                line[i] = (line[i] + prev[i]) & 255
        elif f == 3:
            for i in range(stride):
                a = line[i - bpp] if i >= bpp else 0
                line[i] = (line[i] + ((a + prev[i]) >> 1)) & 255
        elif f == 4:
            for i in range(stride):
                a = line[i - bpp] if i >= bpp else 0
                b = prev[i]
                c = prev[i - bpp] if i >= bpp else 0
                pp = a + b - c
                pa, pb, pc = abs(pp - a), abs(pp - b), abs(pp - c)
                pr = a if (pa <= pb and pa <= pc) else (b if pb <= pc else c)
                line[i] = (line[i] + pr) & 255
        prev = line
        if bpp == 4:
            out += line
        else:
            for x in range(w):
                out += line[x * 3:x * 3 + 3] + b"\xff"
    return w, h, bytes(out)


def read_bmp_rgba(path):
    d = open(path, "rb").read()
    assert d[:2] == b"BM"
    off = struct.unpack("<I", d[10:14])[0]
    w, h = struct.unpack("<ii", d[18:26])
    bpp = struct.unpack("<H", d[28:30])[0]
    assert bpp == 24 and h > 0
    stride = (w * 3 + 3) & ~3
    out = bytearray()
    for y in range(h - 1, -1, -1):
        row = d[off + y * stride:off + y * stride + w * 3]
        for x in range(w):
            b, g, r = row[x * 3], row[x * 3 + 1], row[x * 3 + 2]
            out += bytes((r, g, b, 255))
    return w, h, bytes(out)


if __name__ == "__main__":
    png, bmp = sys.argv[1], sys.argv[2]
    w1, h1, a = read_png_rgba(png)
    w2, h2, b = read_bmp_rgba(bmp)
    if (w1, h1) != (w2, h2):
        print("SIZE MISMATCH", (w1, h1), (w2, h2))
        sys.exit(1)
    diff = 0
    first = None
    n = w1 * h1
    for i in range(n):
        pa = a[i * 4:i * 4 + 4]
        pb = b[i * 4:i * 4 + 4]
        if pa[:3] != pb[:3]:
            diff += 1
            if first is None:
                first = (i % w1, i // w1, tuple(pa[:3]), tuple(pb[:3]))
    print("size=%dx%d diff_pixels=%d of %d" % (w1, h1, diff, n))
    if first:
        print("first diff at x=%d y=%d png=%s bmp=%s" % first)
    # also report how many distinct colors are present in the bmp (non-blank check)
    colors = set()
    for i in range(0, n, 7):
        colors.add(b[i * 4:i * 4 + 3])
    print("bmp distinct colors (sampled):", len(colors))
    sys.exit(0 if diff == 0 else 1)
