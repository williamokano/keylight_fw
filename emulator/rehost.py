#!/usr/bin/env python3
"""Function-level re-hosting of the Key Light reconnect state machine (Unicorn).

Runs the REAL firmware machine code for the reconnect timer — `FUN_3000034e` (fire check),
`FUN_30000346` (disable), `FUN_30000380` (arm) — plus, on a patched image, our appended
`reconnect_followup` stub. Only the libc/clock primitives are stubbed on the host
(`memset` and the ms clock), so no Realtek ROM is needed.

It reproduces the bug on the original image and validates the fix on the patched image,
by driving the exact lifecycle the HomeKitJobManager loop drives:

  arm (disconnect event) -> clock advances -> timer fires -> run the decision at 0x30000434
  -> clock advances -> is the timer still alive?

  original  + still disconnected -> timer DEAD after one attempt      (THE BUG)
  patched   + still disconnected -> timer re-armed, will retry         (THE FIX)
  patched   + reconnected        -> timer disabled, no reconnect storm (correct)

Usage:
  python3 emulator/rehost.py --image firmware/Firmware_Key_Light.bin     --scenario disconnect
  python3 emulator/rehost.py --image out/keylight-patched.bin            --scenario disconnect
  python3 emulator/rehost.py --image out/keylight-patched.bin            --scenario reconnected
"""
import argparse
import sys
from unicorn import *
from unicorn.arm_const import *

# --- firmware 1.0.3-222 addresses ---
SDRAM_BASE = 0x30000000
SDRAM_FILE_OFF = 0x22BE0        # 0x80 header + 0x22B60 SDRAM offset within the full .bin
FN_CHECK = 0x3000034E           # FUN_3000034e: fire?  (enabled && now-start > interval)
FN_DISABLE = 0x30000346         # FUN_30000346: memset(timer,0,0xC) -> disable
FN_ARM = 0x30000380             # FUN_30000380: start/interval/enabled := ...
BL_SITE = 0x30000434            # the patched call site
STUB_BASE = 0x30088000          # our appended stub (patched image only)
NETIF_GLOBAL = 0x300010AC       # holds the lwip netif pointer
FAKE_NETIF = 0x30050000
TIMER = 0x30060000              # scratch timer struct {start, interval, enabled}

# host-stubbed primitives (SRAM region, not in our SDRAM image)
MEMSET = 0x1000C764             # thunk_EXT_FUN_1000c764
CLOCK = 0x10014D2C              # thunk_EXT_FUN_10014d2c

SRAM_BASE = 0x10000000
STACK = 0x20010000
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
    def __init__(self, sdram: bytes):
        self.clock = 0
        uc = Uc(UC_ARCH_ARM, UC_MODE_THUMB)
        uc.mem_map(SDRAM_BASE, 0x200000)
        uc.mem_map(SRAM_BASE, 0x20000)
        uc.mem_map(0x20000000, 0x100000)
        uc.mem_write(SDRAM_BASE, sdram)
        # planted returns for the host-stubbed primitives
        uc.mem_write(MEMSET, b"\x70\x47")   # bx lr
        uc.mem_write(CLOCK, b"\x70\x47")
        uc.hook_add(UC_HOOK_CODE, self._hook)
        self.uc = uc

    def _hook(self, uc, address, size, _):
        pc = address | 1
        if pc == MEMSET | 1:
            dst = uc.reg_read(UC_ARM_REG_R0)
            val = uc.reg_read(UC_ARM_REG_R1) & 0xFF
            n = uc.reg_read(UC_ARM_REG_R2)
            uc.mem_write(dst, bytes([val]) * n)
        elif pc == CLOCK | 1:
            uc.reg_write(UC_ARM_REG_R0, self.clock)

    def call(self, addr, a0=0, a1=0, a2=0):
        uc = self.uc
        uc.reg_write(UC_ARM_REG_SP, STACK)
        uc.reg_write(UC_ARM_REG_LR, RET_MAGIC)
        uc.reg_write(UC_ARM_REG_R0, a0)
        uc.reg_write(UC_ARM_REG_R1, a1)
        uc.reg_write(UC_ARM_REG_R2, a2)
        try:
            uc.emu_start(addr | 1, RET_MAGIC & ~1, timeout=0, count=2000)
        except UcError:
            pass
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


def run(image_path, scenario):
    full = open(image_path, "rb").read()
    sdram = full[SDRAM_FILE_OFF:]
    light = Light(sdram)

    target = light.bl_target()
    if target == FN_DISABLE:
        kind = "ORIGINAL (bl -> disable)"
    elif target == STUB_BASE:
        kind = "PATCHED  (bl -> reconnect_followup @ stub)"
    else:
        kind = f"UNKNOWN  (bl -> 0x{target:08x})"
    print(f"image   : {image_path}")
    print(f"call @0x30000434 -> 0x{target:08x}   [{kind}]")
    print(f"scenario: {scenario}\n")

    # 1) a disconnect event arms the reconnect timer
    light.clock = 1000
    light.call(FN_ARM, TIMER, light.clock, INTERVAL)
    print(f"t={light.clock:>6}  disconnect event -> arm(timer, start={light.clock}, interval={INTERVAL})")
    print(f"t={light.clock:>6}  fired? {light.fired()}   (not yet; just armed)")

    # 2) time passes -> the timer fires; the loop runs one reconnect attempt (we skip the
    #    actual join) and then reaches the decision instruction at 0x30000434
    light.clock = 7000
    print(f"t={light.clock:>6}  fired? {light.fired()}   (<- timer FIRES: one reconnect attempt)")

    connected = scenario == "reconnected"
    light.set_connected(connected)
    light.call(target, TIMER)  # run the REAL decision: disable (orig) or followup (patched)
    print(f"t={light.clock:>6}  decision ran with link {'UP' if connected else 'DOWN'}")

    # 3) more time passes: is the timer still alive (will it retry)?
    light.clock = 20000
    alive = light.fired()
    print(f"t={light.clock:>6}  fired again? {alive}\n")

    # verdict
    ok = True
    if "ORIGINAL" in kind:
        if not alive:
            print("[REPRODUCED] one-shot bug: after a single failed attempt the timer is")
            print("             disabled and never fires again — offline until power-cycle.")
        else:
            print("[?] original image did not show the one-shot behavior"); ok = False
    else:  # patched
        if scenario == "disconnect":
            if alive:
                print("[FIX OK] still disconnected -> timer re-armed, the loop will retry.")
            else:
                print("[FIX FAIL] timer died while still disconnected"); ok = False
        else:
            if not alive:
                print("[FIX OK] reconnected -> timer disabled, no reconnect storm when healthy.")
            else:
                print("[FIX FAIL] timer kept firing after reconnect (would storm)"); ok = False
    return ok


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--image", required=True)
    ap.add_argument("--scenario", choices=["disconnect", "reconnected"], default="disconnect")
    args = ap.parse_args()
    sys.exit(0 if run(args.image, args.scenario) else 1)


if __name__ == "__main__":
    main()
