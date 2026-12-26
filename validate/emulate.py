#!/usr/bin/env python3
"""Validate the reconnect fix LOGIC by emulation (Unicorn), without touching the light.

Loads the `reconnect_followup` stub (the `--features validate` variant) at 0x30088000 and
hooks the 4 firmware functions it calls. Exercises both scenarios:

  - link DOWN -> the stub must call ARM_TIMER (re-arm: the fix)
  - link UP   -> the stub must call DISABLE  (original behavior, no reconnect when healthy)

Usage:
  python3 validate/emulate.py firmware-fix/target/thumbv7m-none-eabi/release/kl-firmware-fix-validate.bin
"""
import sys
from unicorn import *
from unicorn.arm_const import *

STUB_BASE = 0x30088000
ADDR_DISABLE = 0x30000346
ADDR_ARM = 0x30000380
ADDR_CLOCK = 0x10014D2C
ADDR_CONN = 0x30099000  # sentinel used by the validate variant
STACK = 0x20010000      # fake stack top
RET_MAGIC = 0xF0F0F0F0  # impossible return address -> stops emulation


def run(stub: bytes, connected: int):
    uc = Uc(UC_ARCH_ARM, UC_MODE_THUMB)
    uc.mem_map(0x30000000, 0x200000)  # firmware funcs + our stub
    uc.mem_map(0x10000000, 0x100000)  # clock
    uc.mem_map(0x20000000, 0x100000)  # stack
    uc.mem_write(STUB_BASE, stub)

    calls = []
    # At each firmware function address we plant a "bx lr" (4770) plus a hook that
    # records the call and returns a value.
    for a in (ADDR_DISABLE, ADDR_ARM, ADDR_CLOCK, ADDR_CONN):
        uc.mem_write(a & ~1, b"\x70\x47")  # bx lr (Thumb)

    names = {
        ADDR_DISABLE | 1: "DISABLE",
        ADDR_ARM | 1: "ARM_TIMER",
        ADDR_CLOCK | 1: "CLOCK",
        ADDR_CONN | 1: "WIFI_IS_CONNECTED",
    }

    def hook_code(uc, address, size, _):
        a = address | 1
        if a in names:
            calls.append(names[a])
            if a == ADDR_CONN | 1:
                uc.reg_write(UC_ARM_REG_R0, connected)  # answer of "connected?"
            if a == ADDR_CLOCK | 1:
                uc.reg_write(UC_ARM_REG_R0, 0x1000)     # fake clock

    uc.hook_add(UC_HOOK_CODE, hook_code)

    uc.reg_write(UC_ARM_REG_SP, STACK)
    uc.reg_write(UC_ARM_REG_LR, RET_MAGIC)     # magic return
    uc.reg_write(UC_ARM_REG_R0, 0x30050000)    # fake timer*
    try:
        uc.emu_start(STUB_BASE | 1, RET_MAGIC & ~1, timeout=0, count=200)
    except UcError:
        pass  # reaching RET_MAGIC raises a fetch error — expected
    return calls


def main():
    path = sys.argv[1] if len(sys.argv) > 1 else \
        "firmware-fix/target/thumbv7m-none-eabi/release/kl-firmware-fix-validate.bin"
    stub = open(path, "rb").read()
    print(f"stub: {path} ({len(stub)} bytes)\n")

    down = run(stub, connected=0)
    up = run(stub, connected=1)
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
