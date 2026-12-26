// Ghidra headless postScript (Java) — Cortex-M / Thumb, SDRAM region @ 0x30000000
// 1) enable the Aggressive Instruction Finder and re-analyze (coverage on a raw blob)
// 2) for each target string, find the referencing func; if missing, scan the pool pointer
//    and create a function at the LDR site
// 3) decompile.
import ghidra.app.script.GhidraScript;
import ghidra.app.decompiler.DecompInterface;
import ghidra.app.decompiler.DecompileResults;
import ghidra.app.services.AnalysisPriority;
import ghidra.app.plugin.core.analysis.AutoAnalysisManager;
import ghidra.app.cmd.disassemble.ArmDisassembleCommand;
import ghidra.app.cmd.function.CreateFunctionCmd;
import ghidra.framework.options.Options;
import ghidra.program.model.address.Address;
import ghidra.program.model.address.AddressSet;
import ghidra.program.model.mem.Memory;
import ghidra.program.model.mem.MemoryBlock;
import ghidra.program.model.listing.Function;
import ghidra.program.model.listing.FunctionManager;
import ghidra.program.model.listing.Instruction;
import ghidra.program.model.symbol.Reference;
import ghidra.program.model.symbol.ReferenceIterator;
import ghidra.program.model.symbol.ReferenceManager;
import ghidra.util.task.ConsoleTaskMonitor;
import java.util.LinkedHashMap;

public class recon_decomp extends GhidraScript {
    public void run() throws Exception {
        long BASE = 0x30000000L;
        String[] names = {
            "sig_invalid","sig_verify_failed","IntFwSigVerify_tag",
            "AT_EDIT_REGISTER","AT_CLEAR_OTA_SIG","elgato_uart","fw_update_execute"
        };
        long[] offs = { 0x27084, 0x28B08, 0x27A38, 0x4E8B8, 0x4E900, 0xD814, 0xD77C };

        FunctionManager fm = currentProgram.getFunctionManager();
        ReferenceManager rm = currentProgram.getReferenceManager();
        Memory mem = currentProgram.getMemory();
        ConsoleTaskMonitor mon = new ConsoleTaskMonitor();

        // --- 1) cobertura: aggressive instruction finder + reanalise ---
        println("=== funcs antes = " + fm.getFunctionCount() + "; ligando Aggressive Instruction Finder ===");
        Options opt = currentProgram.getOptions("Analyzers");
        try { opt.setBoolean("ARM Aggressive Instruction Finder", true); } catch (Exception e) { println("opt: "+e); }
        AutoAnalysisManager mgr = AutoAnalysisManager.getAnalysisManager(currentProgram);
        mgr.reAnalyzeAll(null);
        mgr.startAnalysis(mon);
        println("=== funcs depois = " + fm.getFunctionCount() + " ===");

        DecompInterface dec = new DecompInterface();
        dec.openProgram(currentProgram);
        LinkedHashMap<String, Function> funcs = new LinkedHashMap<String, Function>();

        for (int i = 0; i < names.length; i++) {
            Address saddr = toAddr(BASE + offs[i]);
            // refs diretos
            int n = 0;
            ReferenceIterator it = rm.getReferencesTo(saddr);
            while (it.hasNext()) {
                Address fa = it.next().getFromAddress();
                Function fn = fm.getFunctionContaining(fa);
                n++;
                if (fn != null) funcs.put(fn.getEntryPoint().toString(), fn);
                else tryMakeFunc(fa, funcs);
            }
            // fallback: varrer o pool pointer (LE32 == saddr) no binario
            int viaPool = 0;
            if (n == 0) {
                byte[] pat = new byte[]{
                    (byte)(saddr.getOffset() & 0xff), (byte)((saddr.getOffset()>>8)&0xff),
                    (byte)((saddr.getOffset()>>16)&0xff), (byte)((saddr.getOffset()>>24)&0xff) };
                Address found = mem.findBytes(toAddr(BASE), pat, null, true, mon);
                while (found != null) {
                    viaPool++;
                    tryMakeFunc(found, funcs);  // cria func perto do pool
                    Address next = found.add(1);
                    found = mem.findBytes(next, pat, null, true, mon);
                    if (viaPool > 6) break;
                }
            }
            println("### '" + names[i] + "' @ " + saddr + " -> refs=" + n + " viaPool=" + viaPool);
        }

        println("\n=== DECOMPILACAO (" + funcs.size() + " funcoes) ===");
        for (java.util.Map.Entry<String, Function> e : funcs.entrySet()) {
            Function fn = e.getValue();
            println("\n----- FUNC " + fn.getName() + " @ " + fn.getEntryPoint() + " -----");
            DecompileResults res = dec.decompileFunction(fn, 120, mon);
            if (res != null && res.decompileCompleted()) println(res.getDecompiledFunction().getC());
            else println("   (falha: " + (res != null ? res.getErrorMessage() : "null") + ")");
        }
        println("\n=== FIM RECON ===");
    }

    // disassemble Thumb near the pool/ref and create a function covering the LDR
    void tryMakeFunc(Address poolOrRef, LinkedHashMap<String, Function> funcs) {
        FunctionManager fm = currentProgram.getFunctionManager();
        Function fn = fm.getFunctionContaining(poolOrRef);
        if (fn != null) { funcs.put(fn.getEntryPoint().toString(), fn); return; }
        ConsoleTaskMonitor mon = new ConsoleTaskMonitor();
        // look for a Thumb prologue (push {...,lr}: halfword 0xB5xx) up to 0x300 bytes back, 2-aligned
        for (long back = 0; back <= 0x300; back += 2) {
            try {
                Address cand = poolOrRef.subtract(back);
                int hw = (mem0(cand) & 0xff) | ((mem0(cand.add(1)) & 0xff) << 8);
                if ((hw & 0xff00) == 0xb500) { // push {..., lr}
                    AddressSet set = new AddressSet(cand, poolOrRef.add(3));
                    new ArmDisassembleCommand(set, null, true).applyTo(currentProgram, mon); // thumb
                    CreateFunctionCmd cf = new CreateFunctionCmd(cand);
                    cf.applyTo(currentProgram, mon);
                    Function nf = fm.getFunctionContaining(poolOrRef);
                    if (nf == null) nf = fm.getFunctionAt(cand);
                    if (nf != null) { funcs.put(nf.getEntryPoint().toString(), nf); return; }
                }
            } catch (Exception ex) { }
        }
    }

    int mem0(Address a) {
        try { return currentProgram.getMemory().getByte(a); } catch (Exception e) { return 0; }
    }
}
