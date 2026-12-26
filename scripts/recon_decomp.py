# Ghidra headless postScript (Jython) — Cortex-M / Thumb
# Encontra as strings de reconexao pelos enderecos planos (0x10006000 + file_offset),
# segue xrefs ate as funcoes e decompila. Confirma se o modo Thumb funcionou.
from ghidra.app.decompiler import DecompInterface
from ghidra.util.task import ConsoleTaskMonitor
from ghidra.program.model.address import AddressSet

BASE = 0x10006000
# (nome, file_offset) das strings-alvo
TARGETS = [
    ("auto reconnect Count",      0x3620A),
    ("wifi_autoreconnect",        0x36240),
    ("RECONNECTION FAILURE",      0x633F0),
    ("HomeKit_ReconnectWiFi",     0x234F4),
    ("trying_to_connect_retry",   0x25E44),
    ("Reconnect WiFi after 15s",  0x23521),
    ("no beacon long time(sec0)", 0x031A6),
]

fm = currentProgram.getFunctionManager()
af = currentProgram.getAddressFactory()
ref = currentProgram.getReferenceManager()
mon = ConsoleTaskMonitor()

def A(x):
    return af.getDefaultAddressSpace().getAddress(x)

dec = DecompInterface()
dec.openProgram(currentProgram)

print("=== RECON: total de funcoes = %d ===" % fm.getFunctionCount())

seen_funcs = {}
for name, off in TARGETS:
    addr = A(BASE + off)
    refs = ref.getReferencesTo(addr)
    froms = []
    for r in refs:
        froms.append(r.getFromAddress())
    print("\n### STRING '%s' @ %s  -> %d xref(s)" % (name, addr, len(froms)))
    for fa in froms[:8]:
        fn = fm.getFunctionContaining(fa)
        if fn is None:
            print("   xref de %s (sem funcao)" % fa)
        else:
            ent = fn.getEntryPoint()
            print("   xref de %s  em funcao %s @ %s" % (fa, fn.getName(), ent))
            seen_funcs.setdefault(ent.toString(), fn)

print("\n=== DECOMPILACAO das funcoes que referenciam as strings de reconexao ===")
for ent, fn in seen_funcs.items():
    print("\n----- FUNC %s @ %s -----" % (fn.getName(), ent))
    res = dec.decompileFunction(fn, 90, mon)
    if res is not None and res.decompileCompleted():
        print(res.getDecompiledFunction().getC())
    else:
        print("   (falha na decompilacao: %s)" % (res.getErrorMessage() if res else "null"))
print("\n=== FIM RECON ===")
