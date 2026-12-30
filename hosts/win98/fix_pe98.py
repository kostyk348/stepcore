# -*- coding: utf-8 -*-
"""Patch a 32-bit PE so Windows 98 SE (version 4.10) will load it.

zig/LLVM stamp the optional header with MajorOperatingSystemVersion=6,
MajorSubsystemVersion=6 ("expects a newer version of Windows" on Win9x).
Set both to 4.0 in place. Usage: python hosts/win98/fix_pe98.py file.exe
"""
import struct
import sys

path = sys.argv[1]
d = bytearray(open(path, "rb").read())
assert d[0:2] == b"MZ"
pe = struct.unpack_from("<I", d, 0x3C)[0]
assert d[pe:pe + 4] == b"PE\0\0"
opt = pe + 24
magic = struct.unpack_from("<H", d, opt)[0]
assert magic == 0x10B, "PE32 only (magic %#x)" % magic
before = (struct.unpack_from("<HH", d, opt + 40), struct.unpack_from("<HH", d, opt + 48))
struct.pack_into("<HH", d, opt + 40, 4, 0)  # OS version
struct.pack_into("<HH", d, opt + 48, 4, 0)  # subsystem version
open(path, "wb").write(d)
print("fix_pe98: %s OS/Subsys %s -> (4,0)/(4,0)" % (path, before))
