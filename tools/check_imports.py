#!/usr/bin/env python3
"""PE import-table checker for SABSE release artifacts (offline, stdlib only).

Audit MF4: do not grep bytes for "VCRUNTIME140" (a false positive is possible and a renamed/forwarded
import would be missed). Parse the PE import directory and check the actual DLL names.

Usage: python tools/check_imports.py <file.dll> [--expect-static-crt] [--forbid DLL[,DLL...]]
Exit 0 = OK, 1 = policy violation, 2 = parse error.
"""
import struct
import sys

BAD_CRT = ("VCRUNTIME140", "MSVCP140", "api-ms-win-crt", "ucrtbase.dll")


def u16(b, o):
    return struct.unpack_from("<H", b, o)[0]


def u32(b, o):
    return struct.unpack_from("<I", b, o)[0]


def parse_imports(data):
    if len(data) < 0x40 or data[:2] != b"MZ":
        raise ValueError("not a PE file (no MZ)")
    e = u32(data, 0x3C)
    if data[e : e + 4] != b"PE\x00\x00":
        raise ValueError("missing PE signature")
    coff = e + 4
    machine = u16(data, coff)
    nsec = u16(data, coff + 2)
    opt_size = u16(data, coff + 16)
    opt = coff + 20
    magic = u16(data, opt)
    if magic not in (0x10B, 0x20B):
        raise ValueError(f"unknown optional header magic 0x{magic:04x}")
    # Data directories: PE32 at opt+96, PE32+ at opt+112. Import dir = index 1.
    dd = opt + (96 if magic == 0x10B else 112)
    import_rva = u32(data, dd + 8)
    import_size = u32(data, dd + 12)
    sections = []
    sec = opt + opt_size
    for i in range(nsec):
        o = sec + i * 40
        name = data[o : o + 8].rstrip(b"\x00").decode("latin-1", "replace")
        vsize = u32(data, o + 8)
        vaddr = u32(data, o + 12)
        rawsize = u32(data, o + 16)
        rawptr = u32(data, o + 20)
        sections.append((name, vaddr, vsize, rawsize, rawptr))

    def rva_to_off(rva):
        for (_name, vaddr, vsize, rawsize, rawptr) in sections:
            span = max(vsize, rawsize)
            if vaddr <= rva < vaddr + span:
                delta = rva - vaddr
                if delta >= rawsize:
                    raise ValueError(f"RVA 0x{rva:x} in zero-filled section")
                return rawptr + delta
        raise ValueError(f"RVA 0x{rva:x} not in any section")

    if import_rva == 0:
        return machine, []
    off = rva_to_off(import_rva)
    dlls = []
    while True:
        if off + 20 > len(data):
            raise ValueError("import descriptor out of file")
        desc = data[off : off + 20]
        if desc == b"\x00" * 20:
            break
        name_rva = u32(desc, 12)
        if name_rva == 0:
            break
        no = rva_to_off(name_rva)
        end = data.find(b"\x00", no)
        if end < 0:
            raise ValueError("unterminated DLL name")
        dlls.append(data[no:end].decode("ascii", "replace"))
        off += 20
    return machine, dlls


def main(argv):
    if len(argv) < 2:
        print(__doc__)
        return 2
    path = argv[1]
    expect_static = "--expect-static-crt" in argv
    forbidden = list(BAD_CRT)
    for a in argv:
        if a.startswith("--forbid="):
            forbidden += [x for x in a.split("=", 1)[1].split(",") if x]
    with open(path, "rb") as f:
        data = f.read()
    try:
        machine, dlls = parse_imports(data)
    except ValueError as e:
        print(f"check_imports: PARSE ERROR {path}: {e}")
        return 2
    print(f"check_imports: {path} ({len(data)} bytes, machine 0x{machine:04x})")
    print(f"  imports: {', '.join(dlls) if dlls else '(none)'}")
    if machine != 0x014C:
        print(f"check_imports: FAIL machine 0x{machine:04x} is not i386")
        return 1
    low = [d.lower() for d in dlls]
    hits = [d for d in dlls if any(d.lower().startswith(b.lower().rstrip(".dll")) for b in forbidden)]
    if expect_static and hits:
        print(f"check_imports: FAIL dynamic CRT imports present: {hits}")
        return 1
    print("check_imports: PASS")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
