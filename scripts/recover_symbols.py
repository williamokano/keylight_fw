#!/usr/bin/env python3
"""Recover function names from the firmware's own trace strings.

The Elgato/Realtek code traces with a macro of the form

    TRACE("[%s: %s:%d:%s] ...", __func__, __FILE__, __LINE__, ...)

so most functions carry their own name as an ordinary C string and load its
address inside the function body. On the Key Light (board 53, RTKWin format) the
compiler loads those addresses mostly with `addw rd, pc, #imm` (PC-relative),
and sometimes with `adr`, a literal-pool `ldr`, or a `movw`/`movt` pair.

This tool finds every name-like string, finds the instruction that loads each
name's address, attributes it to the function that contains it (the nearest
preceding Thumb prologue), and names a function when exactly one distinct name
is loaded inside it. It is the Ghidra-free port of the idea in
schlarpc/elgato-key-light-mini-firmware-re (tools/ghidra_symbols.py, MIT).

The two code regions of this firmware:

    SRAM  @ 0x10006000  = payload section 0 (Realtek SDK, Wi-Fi driver)
    SDRAM @ 0x30000000  = the Elgato application (HTTP, HomeKit, OTA)

    python3 scripts/recover_symbols.py \
        --firmware firmware/Firmware_Key_Light.bin --json scripts/symbols.json

A recovered name is a label, not a specification: read the function before
trusting it (the Mini's `IntFirmwareSignatureVerify` only checks header fields).
"""

from __future__ import annotations

import argparse
import json
import re
import struct
from pathlib import Path

LOOKS_LIKE_FUNC = re.compile(
    r"^(dx|Int|Get_|Set_|HTTP|App|Elgato|WAC|OTA|Firmware|Light|Battery|Keypad"
    r"|Timer|Task|Wifi|WiFi|BLE|Ble|HAP|Handle|Application|Simple|Home|Accessory"
    r"|Pair|Identify)[A-Za-z0-9_]*$"
    r"|^[a-z][a-z0-9]*_[A-Za-z0-9_]+$")
IDENT = re.compile(rb"[A-Za-z_][A-Za-z0-9_]{4,63}\x00")


class Image:
    """One or more loaded regions, addressed by virtual address."""

    def __init__(self, regions: list[tuple[int, bytes]]):
        self.regions = regions  # list of (base, data)

    def _region(self, addr: int):
        for base, data in self.regions:
            if base <= addr < base + len(data):
                return base, data
        return None

    def u16(self, addr: int):
        r = self._region(addr)
        if not r or addr + 2 > r[0] + len(r[1]):
            return None
        return struct.unpack_from("<H", r[1], addr - r[0])[0]

    def u32(self, addr: int):
        r = self._region(addr)
        if not r or addr + 4 > r[0] + len(r[1]):
            return None
        return struct.unpack_from("<I", r[1], addr - r[0])[0]


HEADER_SIZE = 128
SDRAM_BASE = 0x30000000  # the Elgato app region of the board-53 1.0.3-222 image


def regions_from_firmware(data: bytes) -> list[tuple[int, bytes]]:
    """Split Firmware_Key_Light.bin into its two code regions.

    Layout: 128-byte Elgato header, then an RTKWin payload whose first 32 bytes
    give section 0's size and load address (0x10006000). Section 0 is the SRAM
    SDK region; everything after it is the SDRAM application at 0x30000000.
    """
    payload = data[HEADER_SIZE:]
    if payload[0x14:0x1A] != b"RTKWin":
        raise SystemExit("not an RTKWin image (unexpected payload magic)")
    size, load = struct.unpack_from("<II", payload, 0)
    s0 = payload[0x20:0x20 + size]
    sdram = payload[0x20 + size:]
    return [(load, s0), (SDRAM_BASE, sdram)]


def find_names(image: Image) -> dict[int, str]:
    out = {}
    for base, data in image.regions:
        for m in IDENT.finditer(data):
            s = m.group()[:-1].decode("ascii", "ignore")
            if LOOKS_LIKE_FUNC.match(s):
                out[base + m.start()] = s
    return out


def ref_target(image: Image, addr: int, names: set[int]):
    """If an instruction at `addr` loads the address of a name string, return
    (name_vaddr, width_in_bytes). Handles addw/subw, adr, ldr-literal, movw/movt.
    """
    hw = image.u16(addr)
    if hw is None:
        return None

    # ADR.W:  addw rd, pc, #imm12  (0xF20F)  /  subw rd, pc, #imm12 (0xF2AF)
    if hw in (0xF20F, 0xF2AF):
        hw2 = image.u16(addr + 2)
        if hw2 is None or (hw2 & 0x8000):
            return None
        imm = ((hw >> 10 & 1) << 11) | ((hw2 >> 12 & 7) << 8) | (hw2 & 0xFF)
        pc = (addr + 4) & ~3
        tgt = pc + imm if hw == 0xF20F else pc - imm
        return (tgt, 4) if tgt in names else None

    # ADR T1:  adr rd, label  (0xA000..0xA7FF), pc-relative +imm8*4
    if 0xA000 <= hw <= 0xA7FF:
        tgt = ((addr + 4) & ~3) + (hw & 0xFF) * 4
        return (tgt, 2) if tgt in names else None

    # LDR literal T1 (0x4800..0x4FFF): load a pool word; match its *value*
    if 0x4800 <= hw <= 0x4FFF:
        pool = ((addr + 4) & ~3) + (hw & 0xFF) * 4
        val = image.u32(pool)
        return (val, 2) if val in names else None

    # LDR.W literal T2 (0xF8DF add / 0xF85F sub)
    if hw in (0xF8DF, 0xF85F):
        hw2 = image.u16(addr + 2)
        if hw2 is None:
            return None
        imm = hw2 & 0x0FFF
        pool = ((addr + 4) & ~3) + (imm if hw == 0xF8DF else -imm)
        val = image.u32(pool)
        return (val, 4) if val in names else None

    # MOVW rd,#lo (0xF24x/0xF64x) followed shortly by MOVT rd,#hi (0xF2Cx/0xF6Cx)
    if (hw & 0xFBF0) == 0xF240:
        hw2 = image.u16(addr + 2)
        if hw2 is None:
            return None
        rd = (hw2 >> 8) & 0xF
        lo = ((hw >> 10 & 1) << 11) | ((hw2 >> 12 & 7) << 8) | (hw2 & 0xFF) \
            | ((hw & 0xF) << 12)
        for d in range(4, 24, 2):
            g = image.u16(addr + d)
            if g is None or (g & 0xFBF0) != 0xF2C0:
                continue
            g2 = image.u16(addr + d + 2)
            if g2 is None or ((g2 >> 8) & 0xF) != rd:
                continue
            hi = ((g >> 10 & 1) << 11) | ((g2 >> 12 & 7) << 8) | (g2 & 0xFF) \
                | ((g & 0xF) << 12)
            tgt = (hi << 16) | lo
            return (tgt, addr + d + 4 - addr) if tgt in names else None
    return None


def prologue_before(image: Image, addr: int, limit: int):
    """Nearest preceding Thumb prologue (push {..,lr} / push.w {..,lr})."""
    a = addr & ~1
    while addr - a <= limit:
        hw = image.u16(a)
        if hw is not None:
            if (hw & 0xFF00) == 0xB500:
                return a
            if hw == 0xE92D and (image.u16(a + 2) or 0) & 0x4000:
                return a
        a -= 2
    return None


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--firmware", type=Path, metavar="FILE",
                    help="the whole Firmware_Key_Light.bin; both code regions are "
                         "derived from its header (RTKWin, board 53)")
    ap.add_argument("--region", action="append", default=[], metavar="FILE:BASE",
                    help="a code region explicitly, e.g. file.bin:0x30000000")
    ap.add_argument("--json", type=Path, help="write the name map here")
    ap.add_argument("--limit", type=lambda x: int(x, 0), default=0x1000,
                    help="max bytes to scan back for a prologue (default 0x1000)")
    args = ap.parse_args()

    regions = []
    if args.firmware:
        regions += regions_from_firmware(args.firmware.read_bytes())
    for spec in args.region:
        path, _, base = spec.rpartition(":")
        regions.append((int(base, 0), Path(path).read_bytes()))
    if not regions:
        ap.error("give --firmware or at least one --region")
    image = Image(regions)
    names = find_names(image)
    name_addrs = set(names)
    for base, data in regions:
        print(f"[+] region {base:#010x}..{base + len(data):#010x} "
              f"({len(data)} bytes)")
    print(f"[+] {len(names)} candidate name strings")

    func_names: dict[int, set[str]] = {}
    sites = 0
    for base, data in regions:
        for off in range(0, len(data) - 1, 2):
            addr = base + off
            r = ref_target(image, addr, name_addrs)
            if r is None:
                continue
            entry = prologue_before(image, addr, args.limit)
            if entry is None:
                continue
            sites += 1
            func_names.setdefault(entry, set()).add(names[r[0]])

    resolved = {e: next(iter(n)) for e, n in func_names.items() if len(n) == 1}
    ambiguous = {e: sorted(n) for e, n in func_names.items() if len(n) > 1}
    print(f"[+] {sites} name-loading sites")
    print(f"[+] {len(resolved)} functions named uniquely, "
          f"{len(ambiguous)} ambiguous")
    for e in sorted(resolved):
        print(f"    {e:#010x}  {resolved[e]}")
    if ambiguous:
        print("  -- ambiguous (multiple names in one function) --")
        for e in sorted(ambiguous):
            print(f"    {e:#010x}  {', '.join(ambiguous[e])}")

    if args.json:
        args.json.write_text(json.dumps({
            "resolved": {f"{e:#010x}": n for e, n in sorted(resolved.items())},
            "ambiguous": {f"{e:#010x}": n for e, n in sorted(ambiguous.items())},
        }, indent=2) + "\n")
        print(f"[+] wrote {args.json}")


if __name__ == "__main__":
    main()
