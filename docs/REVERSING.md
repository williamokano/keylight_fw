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

## 6. Symbol recovery (`scripts/recover_symbols.py`)

The firmware traces with `TRACE("[%s: %s:%d:%s] …", __func__, …)`, so most functions carry
their own name as a C string and load its address in the function body — here almost always
with `addw rd, pc, #imm` (also `adr`, a literal-pool `ldr`, or a `movw`/`movt` pair). The
script finds every name-like string, finds the instruction that loads its address, attributes
it to the containing function (nearest preceding Thumb prologue), and names a function when
**exactly one** distinct name is loaded inside it. It needs no Ghidra; it splits the two code
regions (SRAM `0x10006000`, SDRAM `0x30000000`) straight from the `.bin`.

    python3 scripts/recover_symbols.py --firmware firmware/Firmware_Key_Light.bin \
        --json scripts/symbols.json

This recovers **142 functions** on 1.0.3-222, including `ElgatoHTTPD`, the HTTP/OTA/pairing
handlers, `IntFirmwareSignatureVerify`, and the Wi-Fi driver's `wifi_autoreconnect` /
`reconnect_timer`. A recovered name is a *label*, not a spec — read the function before
trusting it. Technique ported from schlarpc/elgato-key-light-mini-firmware-re
(`tools/ghidra_symbols.py`, MIT), which also documents our exact image as the older RTKWin
format on the RTL8195A.

## 7. `POST /elgato/uart` — body format and return channel (RESOLVED)

- **Body**: raw text `NAME=args`, split at the first `=`. The name is ≤4 chars (longer names
  in the SDK tables are unreachable over HTTP). Memory read/write are `ATSD=<hex-addr>` and
  `ATSE=<hex-addr>,<hex-value>` (comma, two parts). `ATSC` clears the OTA signature marker,
  `ATSR` restores it.
- **No return channel**: tested live on this device — every `POST /elgato/uart` answers
  `HTTP 200` with `Content-Length: 0`, including `ATSD` reads and the big `ATS?` dump. AT
  output goes to the physical UART only; it never comes back over HTTP. `GET` → 404, and a
  request with an `Origin` header → 403 (the cross-origin block is active).
- Signature verification is now checkable offline: `kl-patcher signature <bin>` (Ed25519 over
  `SHA-512(header[0:64] ‖ payload)`, Elgato's public slot-2 key).

## 8. SDK auto-reconnect path (software pass; partly ROM-gated)

Using the recovered names, the SDK side of reconnect was examined to narrow "app one-shot vs
driver wedge":

- `wifi_autoreconnect` (`0x300132da`) is a small **registration shim**: it stores its five
  arguments into a struct and calls into the SDK; it is not the retry loop.
- The `RECONNECTION FAILURE` string (`0x30040890`) is referenced once, at `0x300402ae`, inside
  the SDK's **disconnect-reason logging** (a run of near-identical blocks that each load a
  reason string and call the same log routine `0x30040354`) — it reports *why* the link went
  down, it is not itself the finite-count give-up.
- The `auto reconnect ... Count = %d` string (`0x300136aa`) has no PC-relative/pool reference
  in either loaded region, which is consistent with the counting loop living in the **Realtek
  boot ROM** (`0x1010xxxx`) that is not part of the firmware image.

So the software pass confirms the app-layer one-shot is real and names the SDK entry points,
but the SDK's "give up after N tries" logic appears to be in ROM — which we cannot read
without an SWD/chip-off dump. This reinforces that distinguishing the field trigger needs the
UART capture / ROM dump, not more static work on the app image.

## 9. HTTP read channel — probed, none found (matches the Mini)

An `ATSE` write + a response field that dereferences a *writable* pointer would give an
arbitrary read over HTTP. Checked the `/elgato/accessory-info` builder: the response is
assembled **field by field** (the key strings `productName`, `displayName`, `serialNumber`
are separate flash/rodata constants, not one `sprintf` template), so there is no single format
pointer to redirect, and the value strings are not exposed as live writable globals. Same
conclusion as the Mini's Path 2: no easy read channel. A real one would need deeper dataflow
RE for uncertain payoff.

## RE to-do

- How the SDRAM region (`0x30000000`) is loaded at boot (to confirm that bytes appended to
  the image are actually mapped at `0x30088000` at runtime).
- Read the Realtek boot ROM (SWD/chip-off) to see the SDK's finite reconnect-count loop — the
  one piece the static image can't show.
