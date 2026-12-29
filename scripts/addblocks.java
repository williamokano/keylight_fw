import ghidra.app.script.GhidraScript;
import ghidra.program.model.address.Address;
import ghidra.program.model.mem.Memory;
import ghidra.framework.options.Options;
import java.nio.file.*;
public class addblocks extends GhidraScript {
  void addblk(String name, long base, String path) throws Exception {
    byte[] data = Files.readAllBytes(Paths.get(path));
    Address a = toAddr(base);
    Memory mem = currentProgram.getMemory();
    if (mem.getBlock(a) == null) {
      mem.createInitializedBlock(name, a, data.length, (byte)0, monitor, false);
      mem.setBytes(a, data);
      println("added "+name+" @0x"+Long.toHexString(base)+" ("+data.length+"B)");
    }
  }
  public void run() throws Exception {
    // dumps dir: first script arg, else $KL_DUMPS, else ~/keylight-dumps
    String[] a = getScriptArgs();
    String base = a.length > 0 ? a[0]
        : System.getenv().getOrDefault("KL_DUMPS",
            System.getProperty("user.home") + "/keylight-dumps");
    addblk("ROM",  0x10100000L, base + "/rom.bin");
    addblk("SRAM", 0x10006000L, base + "/sram.bin");
    Options opt = currentProgram.getOptions("Analyzers");
    try { opt.setBoolean("ARM Aggressive Instruction Finder", true); } catch (Exception e) {}
    println("blocks added; aggressive finder ON");
  }
}
