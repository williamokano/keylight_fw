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
The Realtek SDK loop (in the app image's rtw driver — **not** the boot ROM; confirmed by the
ROM dump, §8) also has a finite retry count and gives up.

Patch site: `bl 0x30000346` at `0x30000434` (payload off `0x22F94`, bytes `ff f7 87 ff`).

Link-state signal for the fix: the app keeps the lwip netif pointer in the global
`_DAT_300010ac` (`0x300010ac`); the trivial accessor `FUN_3001394a(netif)` returns
`netif + 4`, i.e. the IPv4 address. `FUN_30000fbc` treats an all-zero IP as "AUTOIP"
(no DHCP). So `connected := *(u32*)0x300010ac != 0 && *(u32*)(netif+4) != 0`.

## 4. The OTA validation chain and the bypass

- `/elgato/uart` is an HTTP→AT-console bridge. `ATSD=<addr>` reads (prints 4 words to UART);
  `ATSE=<addr>,<value>` writes (comma, two parts).
- The `firmware-update/data` handler (`FUN_3002830c`) validates, in order (decompiled):
  1. **header fields** — `FUN_30027996` (magic `0xce`, board `0x35`=53, `"Elgato Firmware"`,
     version); no key, no hash. The *"signature check (header only)"* log line.
  2. **`SHA-512(header[0:0x40] ‖ payload)`**, streamed per chunk (`dxOTA_WriteWithVerify`
     `FUN_300424ea` writes each chunk — its "verify" is a flash write-back check, not a checksum).
  3. **Ed25519** — `FUN_3004a1b0(digest,0x40,slot2_pubkey,signature)` @ `0x3004a1b0` (`0`=valid).
     Entry `f0 b5 1f 46` (LE `0x461fb5f0`, confirmed live via `ATSD`).
- **No *additional* content checksum in the dumped OTA path** — the only content-integrity gate
  there is the Ed25519 signature. (The boot-time `Image1` check is in the undumped bootloader;
  believed a magic/marker check, so "no checksum anywhere" can't be fully proven from the dumps.)
- **It lives in writable firmware** (handler + Ed25519 in SDRAM `Image3`; SHA-512 primitives in
  SRAM `Image2`), *not* the ROM — which is why the runtime bypass works. Boot-time has no Ed25519:
  the ROM validates `Image1`, and `Image1` gates `Image2` by the `RTKWin` magic.
- Bypass: poke `movs r0,#0; bx lr` (`0x47702000`) at `0x3004a1b0` → always "valid". (There is no
  uartburn raw-flash path on Ameba1 — `reboot uartburn` just reboots; a direct flash write that
  skips this handler would need a SOIC-8 clip.) Full write-up: `docs/FLASHING.md`.

## 5. Tools and artifacts

- **Ghidra 12.1.4** headless with `ARM:LE:32:Cortex` + the "Aggressive Instruction Finder";
  scripts in `scripts/` (`recon_decomp.java`, `decomp_addrs.java`, `dump_asm.java`).
- **keystone** (assembler) to build/round-trip Thumb bytes; **capstone**/**unicorn** to
  disassemble and emulate.
- Pointer-consensus base recovery technique: see the project history.

## 6. Symbol recovery (`kl-patcher symbols`)

The firmware traces with `TRACE("[%s: %s:%d:%s] …", __func__, …)`, so most functions carry
their own name as a C string and load its address in the function body — here almost always
with `addw rd, pc, #imm` (also `adr`, a literal-pool `ldr`, or a `movw`/`movt` pair). The tool
finds every name-like string, finds the instruction that loads its address, attributes
it to the containing function (nearest preceding Thumb prologue), and names a function when
**exactly one** distinct name is loaded inside it. It needs no Ghidra; it splits the two code
regions (SRAM `0x10006000`, SDRAM `0x30000000`) straight from the `.bin`.

    cargo run -p kl-patcher -- symbols --firmware firmware/Firmware_Key_Light.bin \
        --json scripts/symbols.json

This was ported from the original `scripts/recover_symbols.py` (now removed). `scripts/diff_symbols.sh`
asserts the Rust output is byte-identical to the committed golden `scripts/symbols.json` on the real
firmware — and, if you pass a checked-out copy of the Python as a second argument, against that too
(strangler-fig / differential port).

This recovers **142 functions** on 1.0.3-222 from trace strings alone (the broader RE pass —
`recon_deep.java` + `symbols.json` — names 272; see `docs/EMULATION.md`), including `ElgatoHTTPD`,
the HTTP/OTA/pairing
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
- **No HTTP return channel — but the physical UART is one**: tested live — every
  `POST /elgato/uart` answers `HTTP 200` with `Content-Length: 0`. AT output goes to the
  **physical LOGUART only**. With a UART probe wired to J8 (see `docs/HARDWARE.md`) that output
  is readable, which turns `ATSD` into a working memory-read primitive (HTTP as command channel,
  UART as return channel — or, with RX also wired, the UART console as both). `GET` → 404, and a
  request with an `Origin` header → 403 (the cross-origin block is active).
- `ATSD=<addr>` prints **four 32-bit words (16 bytes)** per call:
  `ADDR:   w0   w1   w2   w3` after an `[ATSD]: _AT_SYSTEM_DUMP_REGISTER_` header. Words are the
  little-endian memory values. Verified: `ATSD=3004A1B0` → `0x461FB5F0` (the verifier entry,
  matching `docs/FLASHING.md`); `ATSD=10006004` → `574B5452` (`"RTKW"`).
- Signature verification is now checkable offline: `kl-patcher signature <bin>` (Ed25519 over
  `SHA-512(header[0:64] ‖ payload)`, Elgato's public slot-2 key).

## 8. Live memory map and the boot-ROM dump (via `ATSD`)

Confirmed by live `ATSD` reads (see `docs/HARDWARE.md` Part 3 and `scripts/atsd_dump_uart.py`):

| Region | Address | Size | Notes |
|---|---|---|---|
| **Boot ROM** | `0x10100000` (aliased at `0x00000000`) | ~320 KB (`…–0x10150000`) | Cortex-M vector table, SP `0x1FFFFFFC`; `ROM Version: 0.3`. Not present in the firmware image. |
| SRAM (Image2) | `0x10006000` | `0x22B40` | `RTKWin` sig at +4, `InfaStart @ 0x10006069` |
| SDRAM (Image3) | `0x30000000` | `0x87E31` | application code |
| Flash XIP | `0x98000000` | — | reads as zero (not XIP-mapped at runtime; use J7/SWD for flash) |

The boot ROM holds the **boot code + the RF/PHY "ODM" driver + the HAL** (`rom_odm_msg`,
`RTL8195A[HAL]` fault handlers, GPIO/UART/TIMR/SDR/CRYP) — the low-level radio/peripheral layer.
It has **zero** high-level Wi-Fi strings (no `reconnect`/`assoc`/`deauth`/`beacon`/`scan`/`wpa`),
so the **connection/reconnect state machine is NOT in the ROM** — it is in the app image's rtw
driver (SRAM/SDRAM). This *corrects* an earlier assumption: "no direct xref to the reconnect loop
in the image" was read as "it's in the ROM", but the loop is in the image, just reached via
dispatch/string tables (e.g. `wifi_autoreconnect`'s pointer in a table at `0x30013388`). Dumping
the ROM is still valuable — it is the primitives the app calls and is needed for faithful
re-hosting (`docs/CASE-STUDY.md`) — but it is not where the bug's decision lives.
Specific SDK-reconnect findings from the software pass (consistent with the correction above —
these are *indirection*, not evidence of ROM residence):

- `wifi_autoreconnect` (`0x300132da`) is a small **registration shim**: it stores its arguments
  into a struct and calls into the SDK; it is not the retry loop, and it is reached via a pointer
  table at `0x30013388`.
- `RECONNECTION FAILURE` (`0x30040890`) is referenced at `0x300402ae`, inside the SDK's
  **disconnect-reason logging** (near-identical blocks each loading a reason string and calling
  `0x30040354`) — it reports *why* the link dropped, not the finite-count give-up.
- `auto reconnect ... Count = %d` (`0x300136aa`) has **no** PC-relative/pool reference in either
  loaded region — the format strings are indexed from a table. That is the indirection that made
  the loop look absent and was misread as "in ROM"; the ROM dump (above) confirms it is not.

## 9. HTTP read channel — probed, none found (matches the Mini)

An `ATSE` write + a response field that dereferences a *writable* pointer would give an
arbitrary read over HTTP. Checked the `/elgato/accessory-info` builder: the response is
assembled **field by field** (the key strings `productName`, `displayName`, `serialNumber`
are separate flash/rodata constants, not one `sprintf` template), so there is no single format
pointer to redirect, and the value strings are not exposed as live writable globals. Same
conclusion as the Mini's Path 2: no easy read channel. A real one would need deeper dataflow
RE for uncertain payoff.

## RE to-do

- Disassemble the SDK auto-reconnect / finite-retry loop behind `RECONNECTION FAILURE` — the
  decision that determines whether the app patch is the right fix. **It lives in the app image**
  (rtw driver, SRAM/SDRAM), *not* the boot ROM: the ROM dump (§8) contains only boot + RF/PHY/HAL
  and zero reconnect strings. The loop is reached via dispatch/string tables — e.g.
  `wifi_autoreconnect`'s Thumb pointer sits in a table at `0x30013388`, and format strings like
  `"auto reconnect ... Count = %d"` are indexed from a string table, not loaded PC-relative. That
  indirection is why a naive "no direct xref in the image" search earlier looked like "it's in ROM".
  Following it needs a decompiler (Ghidra), not linear disassembly.
- Find a flash read path for the bootloader (`Image1`) and config/keys: flash is not XIP-mapped
  at `0x98000000` at runtime, so use J7 `FW DOWNLOAD` or SWD.
- How the SDRAM region (`0x30000000`) is loaded at boot (to confirm that bytes appended to
  the image are actually mapped at `0x30088000` at runtime).
