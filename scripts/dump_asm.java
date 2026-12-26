// Dump de assembly (endereco | bytes | mnemonico) + mapeamento p/ file offset no .bin original.
// file_offset_no_payload = (addr - 0x30000000) + 0x22B60
import ghidra.app.script.GhidraScript;
import ghidra.app.plugin.core.analysis.AutoAnalysisManager;
import ghidra.framework.options.Options;
import ghidra.program.model.address.Address;
import ghidra.program.model.listing.Function;
import ghidra.program.model.listing.FunctionManager;
import ghidra.program.model.listing.Instruction;
import ghidra.program.model.listing.InstructionIterator;
import ghidra.program.model.listing.Listing;
import ghidra.util.task.ConsoleTaskMonitor;

public class dump_asm extends GhidraScript {
    public void run() throws Exception {
        long[] addrs = { 0x3004a1b0L };
        ConsoleTaskMonitor mon = new ConsoleTaskMonitor();
        Options opt = currentProgram.getOptions("Analyzers");
        try { opt.setBoolean("ARM Aggressive Instruction Finder", true); } catch (Exception e) {}
        AutoAnalysisManager mgr = AutoAnalysisManager.getAnalysisManager(currentProgram);
        mgr.reAnalyzeAll(null); mgr.startAnalysis(mon);

        FunctionManager fm = currentProgram.getFunctionManager();
        Listing lst = currentProgram.getListing();
        for (long a : addrs) {
            Function fn = fm.getFunctionContaining(toAddr(a));
            if (fn == null) { println("sem funcao @ 0x"+Long.toHexString(a)); continue; }
            println("\n===== " + fn.getName() + " @ " + fn.getEntryPoint()
                    + "  (body " + fn.getBody().getMinAddress() + " .. " + fn.getBody().getMaxAddress() + ") =====");
            InstructionIterator it = lst.getInstructions(fn.getBody(), true);
            while (it.hasNext()) {
                Instruction ins = it.next();
                Address ad = ins.getAddress();
                byte[] b;
                try { b = ins.getBytes(); } catch (Exception e) { b = new byte[0]; }
                StringBuilder hb = new StringBuilder();
                for (byte x : b) hb.append(String.format("%02x", x & 0xff));
                long foff = (ad.getOffset() - 0x30000000L) + 0x22B60L;
                println(String.format("%s  foff=0x%06x  %-12s  %s", ad, foff, hb.toString(), ins.toString()));
            }
        }
        println("\n=== FIM ASM ===");
    }
}
