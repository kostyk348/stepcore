# -*- coding: utf-8 -*-
"""Build a small FAT16 disk image (raw) holding a few files, with 8.3 names.

Used to hand files to the Windows 98 VM as a plain IDE disk (D:) instead of
QEMU's vvfat, which Windows 9x is not happy with. Zero dependencies.

    python tools/mkfat16.py out.img SIZE_MB  FILE[:NAME.EXT] [FILE[:NAME.EXT] ...]
"""
import struct
import sys

SECTOR = 512


def fat16_image(total_mb, files):
    total_sectors = total_mb * 2048
    # 2 KiB clusters: a 16 MB volume must stay above 4085 clusters, otherwise
    # Windows classifies it as FAT12 by cluster count.
    spc = 4
    root_entries = 512
    root_sectors = root_entries * 32 // SECTOR
    spf = 1
    while True:
        data_sectors = total_sectors - 1 - 2 * spf - root_sectors
        clusters = data_sectors // spc
        need = ((clusters + 2) * 2 + SECTOR - 1) // SECTOR
        if need <= spf:
            break
        spf = need
    assert clusters + 2 < 65525, "too many clusters for FAT16"
    assert len(files) <= root_entries

    img = bytearray(total_sectors * SECTOR)
    # Boot sector
    bs = bytearray(SECTOR)
    bs[0:3] = b"\xeb\x3c\x90"
    bs[3:11] = b"MSWIN4.1"
    struct.pack_into("<HBHBHHBHHHI", bs, 11,
                     SECTOR, spc, 1, 2, root_entries, 0,
                     0xF8, spf, 63, 255, 0)
    struct.pack_into("<I", bs, 32, total_sectors)   # total_sectors_32
    struct.pack_into("<BBBI", bs, 36, 0x80, 0, 0x29, 0x12345678)
    bs[43:54] = b"STEPCORE   "
    bs[54:62] = b"FAT16   "
    bs[510:512] = b"\x55\xaa"
    img[0:SECTOR] = bs

    fat = [0] * (clusters + 2)
    fat[0] = 0xFFF8
    fat[1] = 0xFFFF
    next_cluster = 2
    data_start = (1 + 2 * spf + root_sectors) * SECTOR
    root = bytearray()
    for path, name in files:
        data = open(path, "rb").read()
        nclus = (len(data) + spc * SECTOR - 1) // (spc * SECTOR) or 1
        first = next_cluster
        for i in range(nclus):
            c = next_cluster + i
            fat[c] = 0xFFFF if i == nclus - 1 else c + 1
            off = data_start + (c - 2) * spc * SECTOR
            img[off:off + spc * SECTOR] = data[i * spc * SECTOR:(i + 1) * spc * SECTOR].ljust(spc * SECTOR, b"\0")
        next_cluster += nclus
        assert next_cluster < clusters + 2, "image too small for the files"
        base, _, ext = name.upper().partition(".")
        entry = bytearray(32)
        entry[0:8] = base.encode("ascii").ljust(8, b" ")[:8]
        entry[8:11] = ext.encode("ascii").ljust(3, b" ")[:3]
        entry[11] = 0x20  # archive
        entry[13] = 0  # creation time tenth
        struct.pack_into("<HHH", entry, 14, 0, 0x0021, 0x0021)  # crt time, crt date, access date
        struct.pack_into("<H", entry, 20, 0)  # first cluster hi
        struct.pack_into("<HH", entry, 22, 0, 0x0021)  # write time, write date
        struct.pack_into("<H", entry, 26, first)  # first cluster lo
        struct.pack_into("<I", entry, 28, len(data))
        root += entry
    for i in range(2):
        off = (1 + i * spf) * SECTOR
        for c in range(clusters + 2):
            struct.pack_into("<H", img, off + c * 2, fat[c])
    root_off = (1 + 2 * spf) * SECTOR
    img[root_off:root_off + len(root)] = root
    return img


def main():
    if len(sys.argv) < 4:
        sys.stderr.write(__doc__)
        sys.exit(2)
    out = sys.argv[1]
    mb = int(sys.argv[2])
    files = []
    for spec in sys.argv[3:]:
        path, _, name = spec.partition(":")
        if not name:
            import os
            name = os.path.basename(path).replace("-", "")[:8]
        files.append((path, name))
    img = fat16_image(mb, files)
    with open(out, "wb") as f:
        f.write(img)
    print("wrote %s: %d MB, %d files" % (out, mb, len(files)))


if __name__ == "__main__":
    main()
