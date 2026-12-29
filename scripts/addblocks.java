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
    addblk("ROM",  0x10100000L, "/home/william/keylight-dumps/rom.bin");
    addblk("SRAM", 0x10006000L, "/home/william/keylight-dumps/sram.bin");
    Options opt = currentProgram.getOptions("Analyzers");
    try { opt.setBoolean("ARM Aggressive Instruction Finder", true); } catch (Exception e) {}
    println("blocks added; aggressive finder ON");
  }
}
