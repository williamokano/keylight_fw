// Find callers of a target function and decompile them, plus extra explicit addresses.
// Used to locate the wifi connect/disconnect handlers and the connection-state global.
import ghidra.app.script.GhidraScript;
import ghidra.app.decompiler.DecompInterface;
import ghidra.app.decompiler.DecompileResults;
import ghidra.app.plugin.core.analysis.AutoAnalysisManager;
import ghidra.framework.options.Options;
import ghidra.program.model.address.Address;
import ghidra.program.model.listing.Function;
import ghidra.program.model.listing.FunctionManager;
import ghidra.program.model.symbol.Reference;
import ghidra.program.model.symbol.ReferenceIterator;
import ghidra.program.model.symbol.ReferenceManager;
import ghidra.util.task.ConsoleTaskMonitor;
import java.util.LinkedHashMap;

public class find_callers extends GhidraScript {
    public void run() throws Exception {
        long[] callees = { 0x300000beL }; // job post: FUN_300000be(type, field, data, datalen)
        long[] extra = { 0x30000f5eL, 0x30000fbcL, 0x30001340L }; // link/IP status helpers

        ConsoleTaskMonitor mon = new ConsoleTaskMonitor();
        Options opt = currentProgram.getOptions("Analyzers");
        try { opt.setBoolean("ARM Aggressive Instruction Finder", true); } catch (Exception e) {}
        AutoAnalysisManager mgr = AutoAnalysisManager.getAnalysisManager(currentProgram);
        mgr.reAnalyzeAll(null); mgr.startAnalysis(mon);

        FunctionManager fm = currentProgram.getFunctionManager();
        ReferenceManager rm = currentProgram.getReferenceManager();
        DecompInterface dec = new DecompInterface();
        dec.openProgram(currentProgram);

        LinkedHashMap<String, Function> funcs = new LinkedHashMap<String, Function>();
        for (long c : callees) {
            ReferenceIterator it = rm.getReferencesTo(toAddr(c));
            while (it.hasNext()) {
                Reference r = it.next();
                Function fn = fm.getFunctionContaining(r.getFromAddress());
                if (fn != null) funcs.put(fn.getEntryPoint().toString(), fn);
            }
        }
        for (long a : extra) {
            Function fn = fm.getFunctionContaining(toAddr(a));
            if (fn != null) funcs.put(fn.getEntryPoint().toString(), fn);
        }

        println("=== callers of FUN_300000be + helpers: " + funcs.size() + " functions ===");
        for (java.util.Map.Entry<String, Function> e : funcs.entrySet()) {
            Function fn = e.getValue();
            println("\n----- FUNC " + fn.getName() + " @ " + fn.getEntryPoint() + " -----");
            DecompileResults res = dec.decompileFunction(fn, 120, mon);
            if (res != null && res.decompileCompleted()) println(res.getDecompiledFunction().getC());
            else println("   (decompile failed)");
        }
        println("\n=== END ===");
    }
}
