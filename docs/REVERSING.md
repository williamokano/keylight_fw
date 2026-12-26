# How we got here (the reverse engineering)

A record of the path, for anyone who wants to reproduce it or extend it to another build.

## 1. Obtain and identify the firmware

- Elgato doesn't distribute firmware standalone; each `.bin` ships inside the Control
  Center installer (Windows). We downloaded `Elgato.ControlCenter_*.msi` and extracted it
  with `7z`.
- `Firmware_Key_Light.bin`: 128-byte Elgato header (magic `0x00CE`, board 53,
  version 1.0.3-222, `payload_size` 698773, Ed25519 signature) + an **RTKWin** payload
  (older Realtek format), ARM Thumb-2, uncompressed.

## 2. Memory map (the step that stalled the most)

The image is not a flat map. We recovered the bases by **correlating pointers**: the offset
between the flat address in the file and the real address is constant per region; searching
for the base that makes hundreds of literal-pool pointers land on known strings gave:

| region | file (payload) | real address |
|---|---|---|
| Section 0 (SRAM: startup + driver) | `0x00000`–`0x22B60` | `0x10006000` |
| Elgato/HomeKit app (SDRAM) | `0x22B60`–end | `0x30000000` |

Crucial detail: Ghidra **must use the `ARM:LE:32:Cortex` language** (Thumb). Loaded as plain
ARM, no `LDR` literal-pool load becomes a reference and nothing has xrefs.

## 3. The reconnect bug

`HomeKitJobManager_Loop` (`FUN_300003ae`) has two timers `{start, interval, enabled}`:

- fire: `enabled && (now - start) > interval`
- after firing it calls `FUN_30000346` = `memset(t,0,0xC)` → **disable** (one-shot)
- re-arm is `FUN_30000380`: `t[0]=start; t[1]=interval; t[2]=1`

The reconnect timer is re-armed only by a **disconnect event** (job `0x1b` with
`datalen==4`). The attempt's own result (`FUN_300000be(0x1b, result, 0, 0)`, `datalen==0`)
does **not** re-arm. So: one drop → one attempt; if it fails, offline until a power cycle.
The Realtek SDK loop (in ROM) also has a finite retry count and gives up.

Patch site: `bl 0x30000346` at `0x30000434` (payload off `0x22F94`, bytes `ff f7 87 ff`).

Link-state signal for the fix: the app keeps the lwip netif pointer in the global
`_DAT_300010ac` (`0x300010ac`); the trivial accessor `FUN_3001394a(netif)` returns
`netif + 4`, i.e. the IPv4 address. `FUN_30000fbc` treats an all-zero IP as "AUTOIP"
(no DHCP). So `connected := *(u32*)0x300010ac != 0 && *(u32*)(netif+4) != 0`.

## 4. The signature verifier and the bypass

- `/elgato/uart` exists → HTTP→AT-console bridge.
- `ATSE=<addr>[<val>]` writes memory; `ATSD=<addr>` reads.
- The `firmware-update/data` handler (`FUN_3002830c`) calls the verifier
  **`FUN_3004a1b0` @ `0x3004a1b0`** (`0`=valid). Entry: `f0 b5 1f 46`.
- Bypass: poke `movs r0,#0; bx lr` (`0x47702000`) at the entry → always "valid".

## 5. Tools and artifacts

- **Ghidra 12.1.4** headless with `ARM:LE:32:Cortex` + the "Aggressive Instruction Finder";
  scripts in `scripts/` (`recon_decomp.java`, `decomp_addrs.java`, `dump_asm.java`).
- **keystone** (assembler) to build/round-trip Thumb bytes; **capstone**/**unicorn** to
  disassemble and emulate.
- Pointer-consensus base recovery technique: see the project history.

## RE to-do

- Exact `POST /elgato/uart` body format and what `ATSC` does (for the flashing path).
- How the SDRAM region (`0x30000000`) is loaded at boot (to confirm that bytes appended to
  the image are actually mapped at `0x30088000` at runtime).
