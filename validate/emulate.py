#!/usr/bin/env python3
"""Valida a LÓGICA da correção de reconexão por emulação (Unicorn), sem tocar na luz.

Carrega o stub `reconnect_followup` (variante `--features validate`) em 0x30088000 e
engancha as 4 funções do firmware que ele chama. Exercita os dois cenários:

  - link CAÍDO    -> o stub deve chamar ARM_TIMER (re-armar: a correção)
  - link CONECTADO-> o stub deve chamar DISABLE  (comportamento original, sem reconectar à toa)

Uso:
  python3 validate/emulate.py firmware-fix/target/thumbv7m-none-eabi/release/kl-firmware-fix-validate.bin
"""
import sys
from unicorn import *
from unicorn.arm_const import *

STUB_BASE   = 0x30088000
ADDR_DISABLE = 0x30000346
ADDR_ARM     = 0x30000380
ADDR_CLOCK   = 0x10014d2c
ADDR_CONN    = 0x30099000     # sentinela da variante validate
STACK        = 0x20010000     # topo de pilha fictício
RET_MAGIC    = 0xF0F0F0F0     # endereço de retorno impossível -> para a emulação

def run(stub: bytes, connected: int):
    uc = Uc(UC_ARCH_ARM, UC_MODE_THUMB)
    # mapeia regiões: código do firmware (p/ os stubs de hook), stub, pilha, sentinela
    uc.mem_map(0x30000000, 0x200000)      # inclui firmware funcs + nosso stub
    uc.mem_map(0x10000000, 0x100000)      # clock
    uc.mem_map(0x20000000, 0x100000)      # pilha
    uc.mem_write(STUB_BASE, stub)

    calls = []
    # Em cada endereço de função do firmware, colocamos um "bx lr" (4770) e um hook
    # que registra a chamada e devolve um valor.
    def plant_ret(addr, retval=0):
        uc.mem_write(addr & ~1, b"\x70\x47")  # bx lr (Thumb)
    for a in (ADDR_DISABLE, ADDR_ARM, ADDR_CLOCK, ADDR_CONN):
        plant_ret(a)

    def hook_code(uc, address, size, _):
        a = address | 1
        if a in (ADDR_DISABLE | 1, ADDR_ARM | 1, ADDR_CLOCK | 1, ADDR_CONN | 1):
            name = {ADDR_DISABLE|1:"DISABLE", ADDR_ARM|1:"ARM_TIMER",
                    ADDR_CLOCK|1:"CLOCK", ADDR_CONN|1:"WIFI_IS_CONNECTED"}[a]
            r0 = uc.reg_read(UC_ARM_REG_R0)
            r1 = uc.reg_read(UC_ARM_REG_R1)
            r2 = uc.reg_read(UC_ARM_REG_R2)
            calls.append((name, r0, r1, r2))
            if a == ADDR_CONN | 1:
                uc.reg_write(UC_ARM_REG_R0, connected)   # resposta do "conectado?"
            if a == ADDR_CLOCK | 1:
                uc.reg_write(UC_ARM_REG_R0, 0x1000)       # relógio fictício
    uc.hook_add(UC_HOOK_CODE, hook_code)

    uc.reg_write(UC_ARM_REG_SP, STACK)
    uc.reg_write(UC_ARM_REG_LR, RET_MAGIC)     # retorno "mágico"
    uc.reg_write(UC_ARM_REG_R0, 0x30050000)    # timer* fictício
    try:
        uc.emu_start(STUB_BASE | 1, RET_MAGIC & ~1, timeout=0, count=200)
    except UcError:
        pass  # chegar ao RET_MAGIC gera erro de fetch — esperado
    return [c[0] for c in calls]

def main():
    path = sys.argv[1] if len(sys.argv) > 1 else \
        "firmware-fix/target/thumbv7m-none-eabi/release/kl-firmware-fix-validate.bin"
    stub = open(path, "rb").read()
    print(f"stub: {path} ({len(stub)} bytes)\n")

    down = run(stub, connected=0)
    up   = run(stub, connected=1)
    print("link CAÍDO     -> chamou:", down)
    print("link CONECTADO -> chamou:", up)
    print()

    ok_down = "ARM_TIMER" in down and "DISABLE" not in down
    ok_up   = "DISABLE" in up and "ARM_TIMER" not in up
    if ok_down and ok_up:
        print("✓ VALIDADO: re-arma quando caído; desabilita quando conectado. A correção está correta.")
        sys.exit(0)
    print("✗ FALHOU: comportamento inesperado.")
    print("  esperado CAÍDO=ARM_TIMER, CONECTADO=DISABLE")
    sys.exit(1)

if __name__ == "__main__":
    main()
