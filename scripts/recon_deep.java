// Decompile the reconnect-path functions (SDRAM @ 0x30000000), after aggressive analysis.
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

public class recon_deep extends GhidraScript {
    public void run() throws Exception {
        long[] addrs = {
            0x300002ecL, // HomeKitJobManager_ReconnectWiFi_Process (app one-shot)
            0x300003aeL, // HomeKitJobManager_Loop (arms the timer)
            0x3000034eL, // timer: fire?
            0x30000346L, // timer: disable
            0x30000380L, // timer: arm
            0x30000434L, // the decision call site (decompile its container)
            0x30001138L, // wifiadapter_disconnect_handler
            0x30001208L, // wifiadapter_connected_handler
            0x30001340L, // dxWiFi_ConnectWithSSID
            0x300132daL, // wifi_autoreconnect (SDK config setter)
            0x30069b74L, // near the RECONNECTION FAILURE pool ref (rtw give-up)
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
            println("\n===== FUNC @ 0x" + Long.toHexString(a) + " -> " + (fn!=null?fn.getName()+" @ "+fn.getEntryPoint():"(no function)") + " =====");
            if (fn == null) continue;
            DecompileResults res = dec.decompileFunction(fn, 120, mon);
            if (res != null && res.decompileCompleted()) println(res.getDecompiledFunction().getC());
            else println("   (decompile failed)");
        }
        println("\n=== DONE ===");
    }
}
