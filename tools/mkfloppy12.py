# -*- coding: utf-8 -*-
"""Build a 1.44 MB FAT12 floppy image containing files with 8.3 names.
Zero dependencies. Used to feed a running Win98 VM via QEMU `change floppy0`.

    python tools/mkfloppy12.py out.img FILE[:NAME.EXT] ...
"""
import struct
import sys

SECTOR = 512


def fat12_image(files):
    bps, spc, rsvd, nfat = 512, 1, 1, 2
    rootent, totsec, media, spf, spt, heads = 224, 2880, 0xF0, 9, 18, 2
    root_sectors = rootent * 32 // SECTOR
    data_start = (rsvd + nfat * spf + root_sectors) * SECTOR
    clusters = (totsec - rsvd - nfat * spf - root_sectors) // spc
    assert clusters < 4085, "too big for FAT12"

    img = bytearray(totsec * SECTOR)
    bs = bytearray(SECTOR)
    bs[0:3] = b"\xeb\x3c\x90"
    bs[3:11] = b"MSWIN4.1"
    struct.pack_into("<HBHBHHBHHHI", bs, 11, bps, spc, rsvd, nfat, rootent,
                     totsec, media, spf, spt, heads, 0)
    struct.pack_into("<BBBI", bs, 36, 0x00, 0, 0x29, 0x12345678)
    bs[43:54] = b"STEPCORE   "
    bs[54:62] = b"FAT12   "
    bs[510:512] = b"\x55\xaa"
    img[0:SECTOR] = bs

    fat = [0] * (clusters + 2)
    fat[0] = 0xFF0 | media
    fat[1] = 0xFFF
    next_cluster = 2
    root = bytearray()
    for path, name in files:
        data = open(path, "rb").read()
        nclus = (len(data) + bps - 1) // bps or 1
        first = next_cluster
        assert next_cluster + nclus < clusters + 2, "floppy full"
        for i in range(nclus):
            c = next_cluster + i
            fat[c] = 0xFFF if i == nclus - 1 else c + 1
            off = data_start + (c - 2) * bps
            img[off:off + bps] = data[i * bps:(i + 1) * bps].ljust(bps, b"\0")
        next_cluster += nclus
        base, _, ext = name.upper().partition(".")
        entry = bytearray(32)
        entry[0:8] = base.encode("ascii").ljust(8, b" ")[:8]
        entry[8:11] = ext.encode("ascii").ljust(3, b" ")[:3]
        entry[11] = 0x20
        struct.pack_into("<HHH", entry, 14, 0, 0x0021, 0x0021)
        struct.pack_into("<H", entry, 20, 0)
        struct.pack_into("<HH", entry, 22, 0, 0x0021)
        struct.pack_into("<H", entry, 26, first)
        struct.pack_into("<I", entry, 28, len(data))
        root += entry
    # FAT12 packed 12-bit entries
    raw = bytearray((clusters + 2) * 3 // 2 + 1)
    for c in range(clusters + 2):
        v = fat[c]
        off = c * 3 // 2
        if c % 2 == 0:
            raw[off] = v & 0xFF
            raw[off + 1] = (raw[off + 1] & 0xF0) | ((v >> 8) & 0x0F)
        else:
            raw[off] = (raw[off] & 0x0F) | ((v << 4) & 0xF0)
            raw[off + 1] = (v >> 4) & 0xFF
    for i in range(nfat):
        off = (rsvd + i * spf) * SECTOR
        img[off:off + spf * SECTOR] = raw[:spf * SECTOR].ljust(spf * SECTOR, b"\0")
    root_off = (rsvd + nfat * spf) * SECTOR
    img[root_off:root_off + len(root)] = root
    return img


def main():
    if len(sys.argv) < 3:
        sys.stderr.write(__doc__)
        sys.exit(2)
    out = sys.argv[1]
    files = []
    for spec in sys.argv[2:]:
        path, _, name = spec.partition(":")
        if not name:
            import os
            name = os.path.basename(path).replace("-", "")[:8]
        files.append((path, name))
    img = fat12_image(files)
    open(out, "wb").write(img)
    print("wrote %s: %d bytes, %d files" % (out, len(img), len(files)))


if __name__ == "__main__":
    main()
