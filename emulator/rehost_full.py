#!/usr/bin/env python3
"""Whole-memory re-host of the Key Light, using the REAL on-device dumps.

Where `emulator/rehost.py` maps only the SDRAM image and stubs the libc/clock
primitives, this loads the live memory dumps at their true addresses:

    ROM   @ 0x10100000   (the chip's mask ROM: boot + HAL + RF/PHY)
    SRAM  @ 0x10006000   (Image2)
    SDRAM @ 0x30000000   (Image3, the app)

so calls into ROM/SRAM primitives execute the *actual* firmware code (e.g. the
real `memset` runs in the reconnect disable path). The only thing modeled is the
hardware millisecond clock (a genuine peripheral); peripheral MMIO space is backed
by RAM so stray register accesses don't fault.

The dumps are device-specific and NOT in the repo (they contain the Wi-Fi PSK, MAC,
and Realtek's ROM). Produce your own with a Pico as described in docs/HARDWARE.md
(`scripts/atsd_dump_uart.py`), then point --dumps-dir at them. The SDRAM image for
the original/patched comparison comes from the .bin files (rehost.py-compatible).

Usage:
  python3 emulator/rehost_full.py                       # validate the fix (all 3 cases)
  python3 emulator/rehost_full.py --dumps-dir ~/keylight-dumps
"""
import argparse
import os
import sys

from unicorn import *
from unicorn.arm_const import *

# memory regions
SRAM_BASE, SRAM_SZ = 0x10000000, 0x80000
ROM_BASE, ROM_SZ = 0x10100000, 0x60000
SDRAM_BASE, SDRAM_SZ = 0x30000000, 0x200000
STACK_BASE, STACK_SZ = 0x20000000, 0x100000
PERIPH_BASE, PERIPH_SZ = 0x40000000, 0x100000
SCRATCH, SCRATCH_SZ = 0x31000000, 0x10000  # our test structs, outside the image

# firmware 1.0.3-222 addresses
SDRAM_FILE_OFF = 0x22BE0  # 0x80 header + 0x22B60 SDRAM offset within a full .bin
FN_CHECK = 0x3000034E     # reconnect timer: fire?
FN_DISABLE = 0x30000346   # reconnect timer: disable (memset) -- the one-shot bug
FN_ARM = 0x30000380       # reconnect timer: arm
BL_SITE = 0x30000434      # the decision call site (disable on orig, followup stub on patched)
STUB_BASE = 0x30088000    # appended fix stub (patched image)
NETIF_GLOBAL = 0x300010AC
CLOCK = 0x10014D2C        # hardware ms-clock (modeled); real memset @0x1000C764 runs unstubbed

FAKE_NETIF = SCRATCH + 0x1000
TIMER = SCRATCH + 0x2000
STACK_TOP = STACK_BASE + 0x80000
RET_MAGIC = 0xF0F0F0F0
INTERVAL = 5000


def decode_bl(b, pc):
    hw1 = b[0] | (b[1] << 8)
    hw2 = b[2] | (b[3] << 8)
    s = (hw1 >> 10) & 1
    imm10 = hw1 & 0x3FF
    j1 = (hw2 >> 13) & 1
    j2 = (hw2 >> 11) & 1
    imm11 = hw2 & 0x7FF
    i1 = 1 - (j1 ^ s)
    i2 = 1 - (j2 ^ s)
    off = (s << 24) | (i1 << 23) | (i2 << 22) | (imm10 << 12) | (imm11 << 1)
    if off & (1 << 24):
        off -= (1 << 25)
    return (pc + 4 + off) & 0xFFFFFFFF


class Light:
    def __init__(self, dumps_dir, sdram_image=None):
        self.clock = 0
        uc = Uc(UC_ARCH_ARM, UC_MODE_THUMB)
        for base, sz in [
            (0x00000000, ROM_SZ),  # ROM is aliased at 0 on real hardware (vector table)
            (SRAM_BASE, SRAM_SZ), (ROM_BASE, ROM_SZ), (SDRAM_BASE, SDRAM_SZ),
            (STACK_BASE, STACK_SZ), (PERIPH_BASE, PERIPH_SZ), (SCRATCH, SCRATCH_SZ),
        ]:
            uc.mem_map(base, sz)
        rom = open(os.path.join(dumps_dir, "rom.bin"), "rb").read()
        sram = open(os.path.join(dumps_dir, "sram.bin"), "rb").read()
        if sdram_image:
            sdram = open(sdram_image, "rb").read()[SDRAM_FILE_OFF:]
        else:
            sdram = open(os.path.join(dumps_dir, "sdram.bin"), "rb").read()
        assert len(rom) <= ROM_SZ, f"rom.bin ({len(rom)}) exceeds ROM region ({ROM_SZ})"
        assert len(sram) <= SRAM_SZ - 0x6000, f"sram.bin ({len(sram)}) exceeds SRAM region"
        assert len(sdram) <= SDRAM_SZ, f"sdram image ({len(sdram)}) exceeds SDRAM region ({SDRAM_SZ})"
        uc.mem_write(ROM_BASE, rom)
        uc.mem_write(0x00000000, rom)  # ROM alias at 0
        uc.mem_write(SRAM_BASE + 0x6000, sram)
        uc.mem_write(SDRAM_BASE, sdram)
        uc.hook_add(UC_HOOK_CODE, self._hook)
        self.uc = uc

    def _hook(self, uc, address, size, _):
        if (address | 1) == (CLOCK | 1):  # model the hw ms-clock, then return
            uc.reg_write(UC_ARM_REG_R0, self.clock)
            uc.reg_write(UC_ARM_REG_PC, uc.reg_read(UC_ARM_REG_LR))

    def call(self, addr, a0=0, a1=0, a2=0):
        uc = self.uc
        uc.reg_write(UC_ARM_REG_SP, STACK_TOP)
        uc.reg_write(UC_ARM_REG_LR, RET_MAGIC)
        uc.reg_write(UC_ARM_REG_R0, a0)
        uc.reg_write(UC_ARM_REG_R1, a1)
        uc.reg_write(UC_ARM_REG_R2, a2)
        try:
            uc.emu_start(addr | 1, RET_MAGIC & ~1, timeout=0, count=20000)
        except UcError:
            return None
        return uc.reg_read(UC_ARM_REG_R0)

    def set_connected(self, connected):
        if connected:
            self.uc.mem_write(NETIF_GLOBAL, FAKE_NETIF.to_bytes(4, "little"))
            self.uc.mem_write(FAKE_NETIF + 4, (0x0102030A).to_bytes(4, "little"))
        else:
            self.uc.mem_write(NETIF_GLOBAL, (0).to_bytes(4, "little"))

    def fired(self):
        return self.call(FN_CHECK, TIMER) == 1

    def bl_target(self):
        return decode_bl(self.uc.mem_read(BL_SITE, 4), BL_SITE)


def run(dumps_dir, sdram_image, scenario, label):
    light = Light(dumps_dir, sdram_image)
    target = light.bl_target()
    kind = ("ORIGINAL (bl->disable)" if target == FN_DISABLE
            else "PATCHED (bl->followup)" if target == STUB_BASE
            else f"0x{target:08x}")
    light.clock = 1000
    light.call(FN_ARM, TIMER, light.clock, INTERVAL)
    light.clock = 7000
    light.fired()  # timer fires -> one reconnect attempt
    light.set_connected(scenario == "reconnected")
    light.call(target, TIMER)  # the REAL decision path (real memset on the disable branch)
    light.clock = 20000
    alive = light.fired()
    print(f"{label:28} {kind:26} link {'UP  ' if scenario=='reconnected' else 'DOWN'} "
          f"-> timer alive? {alive}")
    return target, alive


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--dumps-dir", default=os.path.expanduser("~/keylight-dumps"),
                    help="dir with rom.bin, sram.bin, sdram.bin (see docs/HARDWARE.md)")
    ap.add_argument("--orig", default="firmware/Firmware_Key_Light.bin")
    ap.add_argument("--patched", default="out/keylight-patched.bin")
    args = ap.parse_args()

    for f in ("rom.bin", "sram.bin", "sdram.bin"):
        if not os.path.exists(os.path.join(args.dumps_dir, f)):
            sys.exit(f"missing {f} in {args.dumps_dir} — dump your device first (docs/HARDWARE.md)")
    for img in (args.orig, args.patched):
        if not os.path.exists(img):
            sys.exit(f"missing image {img} — build it first (see build.sh)")

    probe = Light(args.dumps_dir)
    sig = bytes(probe.uc.mem_read(0x10006004, 4))
    print(f"real ROM+SRAM+SDRAM loaded; SRAM@0x10006004={sig!r} (expect b'RTKW')\n")

    to, oa = run(args.dumps_dir, args.orig, "disconnect", "original + still down")
    tp, pa = run(args.dumps_dir, args.patched, "disconnect", "patched + still down")
    tr, ra = run(args.dumps_dir, args.patched, "reconnected", "patched + reconnected")

    ok = (to == FN_DISABLE and not oa) and (tp == STUB_BASE and pa) and (tr == STUB_BASE and not ra)
    print()
    if ok:
        print("[FIX VALIDATED] one-shot bug reproduced on the original, fixed on the patched image,")
        print("                with the real ROM/SRAM primitives executing (no libc stubs).")
        return 0
    print("[UNEXPECTED]", (to, oa), (tp, pa), (tr, ra))
    return 1


if __name__ == "__main__":
    sys.exit(main())
