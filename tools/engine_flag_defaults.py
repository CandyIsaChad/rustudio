#!/usr/bin/env python3
"""Dumps the compiled-in default of every C++ fast variable of a Windows
Roblox executable (RobloxPlayerBeta.exe or RobloxStudioBeta.exe, x64 PE) as
JSON {"<prefixed name>": "<value>"}.

A port of MaximumADHD/Roblox-Studio-Mod-Manager ProjectSrc/Utility/
StudioFFlagDumper.cs (ScanCppFlags / DumpCppFlagDefaults, MIT), which reads
the flag table the engine keeps in .rdata. Each descriptor is 8-byte aligned:

    00 const char* name     (into .rdata)
    08 size_t      nameLen
    10 void*       variable (into .data; holds the default)
    18 uint32      scope    1 = F, 2 = DF, 4 = SF
    1C uint32      type     0/1 = Flag, 2 = Int, 3 = String, 4 = Log

A versioned flag has a second {name, nameLen, version} record; versions over
1 are appended to the name. Flag/Int/Log defaults are the variable's first
bool/int32/byte (zero in .bss); a String is an MSVC std::string whose bytes a
dynamic initializer copies from a .rdata literal of the stored length.

rustudio embeds the result as assets/engine-flag-defaults.json
(client_flags.rs `engine_variable`), from the Windows player of the build in
`version` (the CDN package RobloxApp.zip):

    python3 tools/engine_flag_defaults.py RobloxPlayerBeta.exe 0.748.0.7481526 version-2c6fd5e09aaf4cfa > assets/engine-flag-defaults.json
"""
import json
import struct
import sys

SCOPES = {1: "F", 2: "DF", 4: "SF"}
TYPES = {0: "Flag", 1: "Flag", 2: "Int", 3: "String", 4: "Log"}


def sections(b):
    pe = struct.unpack_from("<I", b, 0x3C)[0]
    assert b[pe:pe + 4] == b"PE\0\0", "not a PE file"
    count = struct.unpack_from("<H", b, pe + 6)[0]
    opt_size = struct.unpack_from("<H", b, pe + 20)[0]
    opt = pe + 24
    assert struct.unpack_from("<H", b, opt)[0] == 0x20B, "not PE32+"
    image_base = struct.unpack_from("<Q", b, opt + 24)[0]
    out = {}
    at = opt + opt_size
    for _ in range(count):
        name = b[at:at + 8].rstrip(b"\0").decode()
        vsize, va, rawsize, rawptr = struct.unpack_from("<IIII", b, at + 8)
        out.setdefault(name, (va, vsize, rawptr, rawsize))
        at += 40
    return image_base, out


def main(path, version, guid):
    b = open(path, "rb").read()
    base, secs = sections(b)
    text, rdata, data = secs[".text"], secs[".rdata"], secs[".data"]
    rd_start, rd_end = base + rdata[0], base + rdata[0] + rdata[1]
    d_start, d_end = base + data[0], base + data[0] + max(data[1], data[3])

    def rdata_off(va):
        return va - base - rdata[0] + rdata[2]

    def read_name(ptr, n):
        if not (rd_start <= ptr < rd_end) or n == 0 or n > 256:
            return None
        o = rdata_off(ptr)
        s = b[o:o + n]
        if b[o + n] != 0 or not all(c == 0x5F or 48 <= c <= 57 or 65 <= c <= 90 or 97 <= c <= 122 for c in s):
            return None
        return s.decode()

    flags, versions = {}, {}
    start = rdata[2]
    limit = start + (min(rdata[3], len(b) - start) & ~7) - 32
    for pos in range(start, limit + 1, 8):
        ptr = struct.unpack_from("<Q", b, pos)[0]
        if not (rd_start <= ptr < rd_end):
            continue
        n = struct.unpack_from("<Q", b, pos + 8)[0]
        if n == 0 or n > 256:
            continue
        third = struct.unpack_from("<Q", b, pos + 16)[0]
        if d_start <= third < d_end:
            scope, kind = struct.unpack_from("<II", b, pos + 24)
            if scope in SCOPES and kind in TYPES:
                name = read_name(ptr, n)
                if name:
                    flags[name] = (SCOPES[scope] + TYPES[kind] + name, kind, third)
        elif 0 < third < 0x10000:
            name = read_name(ptr, n)
            if name and third > versions.get(name, 0):
                versions[name] = third

    def data_off(va, length):
        if va < d_start:
            return -1
        rel = va - d_start
        if rel + length > data[3]:
            return -1
        return data[2] + rel

    out = {}
    strings = []
    for name, (full, kind, var) in flags.items():
        if versions.get(name, 0) > 1:
            full += str(versions[name])
        o = data_off(var, 8)
        if kind == 3:
            strings.append((full, var))
        elif kind == 2:
            out[full] = str(struct.unpack_from("<i", b, o)[0] if o >= 0 else 0)
        elif kind == 4:
            out[full] = str(b[o] if o >= 0 else 0)
        else:
            out[full] = "true" if o >= 0 and b[o] != 0 else "false"
    out.update(string_defaults(b, base, text, rdata, data_off, strings))
    # (an empty FString is what an unknown variable reads anyway)
    flags_out = {k: v for k, v in sorted(out.items()) if v != "" or "String" not in k}
    json.dump({"version": version, "guid": guid, "flags": flags_out}, sys.stdout, indent=0)
    print()


def string_defaults(b, base, text, rdata, data_off, strings):
    """The `dumpStringDefaults` half: inline (<= 15 bytes) values are read in
    place, longer ones from the .rdata literal of the stored length nearest a
    RIP-relative reference to the variable."""
    out = {}
    if not strings:
        return out
    VAR_SPAN, WINDOW = 40, 96
    strings.sort(key=lambda s: s[1])
    rvas = [var - base for _, var in strings]
    lo, hi = rvas[0], rvas[-1] + VAR_SPAN
    t_va, _, t_off, t_size = text
    t_len = min(t_size, len(b) - t_off)
    import bisect

    def rip(pos):
        return t_va + pos + 4 + struct.unpack_from("<i", b, t_off + pos)[0]

    xrefs = [[] for _ in strings]
    # (every 4-byte window of .text read as a disp32; the C# scanner does the same)
    import array
    for pos in range(0, t_len - 4):
        target = t_va + pos + 4 + int.from_bytes(b[t_off + pos:t_off + pos + 4], "little", signed=True)
        if target < lo or target >= hi:
            continue
        i = bisect.bisect_right(rvas, target) - 1
        if i < 0 or target - rvas[i] >= VAR_SPAN:
            continue
        xrefs[i].append((pos, target - rvas[i]))

    r_va, _, r_off, r_size = rdata

    def rdata_literal(rva, n):
        if rva < r_va or rva + n >= r_va + r_size:
            return None
        o = rva - r_va + r_off
        if b[o + n] != 0 or not all(32 <= c < 127 for c in b[o:o + n]):
            return None
        return b[o:o + n].decode()

    def crosses_padding(a, c):
        s, e = min(a, c), max(a, c)
        seg = b[t_off + s:t_off + e + 1]
        return b"\xcc\xcc" in seg

    for i, (full, var) in enumerate(strings):
        o = data_off(var, 32)
        if o < 0:
            continue
        n = struct.unpack_from("<Q", b, o + 16)[0]
        if n == 0:
            for pos, off in xrefs[i]:
                p = t_off + pos
                if off == 12 and pos >= 3 and b[p - 3:p] == b"\x48\xc7\x05":
                    imm = struct.unpack_from("<I", b, p + 4)[0]
                    if imm:
                        n = imm
                        break
        if n == 0:
            out[full] = ""
            continue
        if n > 4096:
            continue
        if n <= 15 and all(32 <= c < 127 for c in b[o:o + n]):
            out[full] = b[o:o + n].decode()
            continue
        best, best_d = None, 1 << 30
        for pos, _ in xrefs[i]:
            for q in range(max(0, pos - WINDOW), min(t_len - 4, pos + WINDOW)):
                d = abs(q - pos)
                if d >= best_d:
                    continue
                lit = rdata_literal(rip(q), n)
                if lit is None or crosses_padding(q, pos):
                    continue
                best, best_d = lit, d
        if best is not None:
            out[full] = best
    return out


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2], sys.argv[3])
