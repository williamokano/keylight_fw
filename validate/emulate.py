#!/usr/bin/env python3
"""Validate the reconnect fix by emulation (Unicorn), without touching the light.

Loads the real `reconnect_followup` stub at 0x30088000, fakes the firmware timer helpers,
and sets up the lwip netif global to emulate both link states:

  - link DOWN (no netif / zero IP) -> the stub must call ARM_TIMER (re-arm: the fix)
  - link UP   (netif with a DHCP IP) -> the stub must call DISABLE (original one-shot)

Usage:
  python3 validate/emulate.py firmware-fix/stub.bin
"""
import sys
from unicorn import *
from unicorn.arm_const import *

STUB_BASE = 0x30088000
ADDR_DISABLE = 0x30000346
ADDR_ARM = 0x30000380
ADDR_CLOCK = 0x10014D2C
NETIF_GLOBAL = 0x300010AC   # holds the netif pointer
FAKE_NETIF = 0x30050000     # a plausible netif object
FAKE_TIMER = 0x30060000     # the timer pointer passed in r0
STACK = 0x20010000
RET_MAGIC = 0xF0F0F0F0


def run(stub: bytes, connected: bool):
    uc = Uc(UC_ARCH_ARM, UC_MODE_THUMB)
    uc.mem_map(0x30000000, 0x200000)  # firmware funcs, stub, netif global, fake netif
    uc.mem_map(0x10000000, 0x100000)  # clock
    uc.mem_map(0x20000000, 0x100000)  # stack
    uc.mem_write(STUB_BASE, stub)

    # firmware timer helpers: a bare "bx lr" at each entry, recorded by the hook
    for a in (ADDR_DISABLE, ADDR_ARM, ADDR_CLOCK):
        uc.mem_write(a & ~1, b"\x70\x47")  # bx lr (Thumb)

    # set up the link state the stub reads straight from memory
    if connected:
        uc.mem_write(NETIF_GLOBAL, FAKE_NETIF.to_bytes(4, "little"))
        uc.mem_write(FAKE_NETIF + 4, (0x0102030A).to_bytes(4, "little"))  # non-zero IP
    else:
        uc.mem_write(NETIF_GLOBAL, (0).to_bytes(4, "little"))  # no netif -> down

    calls = []
    names = {ADDR_DISABLE | 1: "DISABLE", ADDR_ARM | 1: "ARM_TIMER", ADDR_CLOCK | 1: "CLOCK"}

    def hook_code(uc, address, size, _):
        a = address | 1
        if a in names:
            calls.append(names[a])
            if a == ADDR_CLOCK | 1:
                uc.reg_write(UC_ARM_REG_R0, 0x1000)  # fake clock

    uc.hook_add(UC_HOOK_CODE, hook_code)

    uc.reg_write(UC_ARM_REG_SP, STACK)
    uc.reg_write(UC_ARM_REG_LR, RET_MAGIC)
    uc.reg_write(UC_ARM_REG_R0, FAKE_TIMER)
    try:
        uc.emu_start(STUB_BASE | 1, RET_MAGIC & ~1, timeout=0, count=200)
    except UcError:
        pass  # reaching RET_MAGIC raises a fetch error — expected
    return calls


def main():
    path = sys.argv[1] if len(sys.argv) > 1 else "firmware-fix/stub.bin"
    stub = open(path, "rb").read()
    print(f"stub: {path} ({len(stub)} bytes)\n")

    if b"KLFX" not in stub:
        print("[x] stub is missing the KLFX marker — not the real fix.")
        sys.exit(1)

    down = run(stub, connected=False)
    up = run(stub, connected=True)
    print("link DOWN -> called:", down)
    print("link UP   -> called:", up)
    print()

    ok_down = "ARM_TIMER" in down and "DISABLE" not in down
    ok_up = "DISABLE" in up and "ARM_TIMER" not in up
    if ok_down and ok_up:
        print("[OK] VALIDATED: re-arms when down; disables when connected. The fix is correct.")
        sys.exit(0)
    print("[x] FAILED: unexpected behavior.")
    print("    expected DOWN=ARM_TIMER, UP=DISABLE")
    sys.exit(1)


if __name__ == "__main__":
    main()
