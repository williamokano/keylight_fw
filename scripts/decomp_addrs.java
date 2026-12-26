// Decompila uma lista explicita de enderecos (apos aggressive analysis).
import ghidra.app.script.GhidraScript;
import ghidra.app.decompiler.DecompInterface;
import ghidra.app.decompiler.DecompileResults;
import ghidra.app.plugin.core.analysis.AutoAnalysisManager;
import ghidra.app.cmd.function.CreateFunctionCmd;
import ghidra.framework.options.Options;
import ghidra.program.model.address.Address;
import ghidra.program.model.listing.Function;
import ghidra.program.model.listing.FunctionManager;
import ghidra.util.task.ConsoleTaskMonitor;

public class decomp_addrs extends GhidraScript {
    public void run() throws Exception {
        long[] addrs = {
            0x30000380L, // re-arma timer reconnect (handler job 0x1b, campo==4)
            0x3000037eL, // re-arma timer reboot (handler job 1, campo==4)
            0x300000beL, // post de job (type,field,data)
            0x3000062eL, // le campo do job
            0x30000064L  // handler de disconnect/evento?
        };
        ConsoleTaskMonitor mon = new ConsoleTaskMonitor();
        Options opt = currentProgram.getOptions("Analyzers");
        try { opt.setBoolean("ARM Aggressive Instruction Finder", true); } catch (Exception e) {}
        AutoAnalysisManager mgr = AutoAnalysisManager.getAnalysisManager(currentProgram);
        mgr.reAnalyzeAll(null); mgr.startAnalysis(mon);

        FunctionManager fm = currentProgram.getFunctionManager();
        DecompInterface dec = new DecompInterface();
        dec.openProgram(currentProgram);
        for (long a : addrs) {
            Address ad = toAddr(a);
            Function fn = fm.getFunctionContaining(ad);
            if (fn == null) { new CreateFunctionCmd(ad).applyTo(currentProgram, mon); fn = fm.getFunctionAt(ad); }
            println("\n----- FUNC @ 0x" + Long.toHexString(a) + " -> " + (fn!=null?fn.getName()+" @ "+fn.getEntryPoint():"(sem funcao)") + " -----");
            if (fn == null) continue;
            DecompileResults res = dec.decompileFunction(fn, 120, mon);
            if (res != null && res.decompileCompleted()) println(res.getDecompiledFunction().getC());
            else println("   (falha)");
        }
        println("\n=== FIM ADDRS ===");
    }
}
