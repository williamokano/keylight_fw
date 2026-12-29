# Emulation & whole-firmware RE (with the on-device dumps)

Once the boot ROM, SRAM and SDRAM were dumped off the real device (see `docs/HARDWARE.md`),
two things became possible that the firmware image alone did not allow: a **whole-memory
re-host** and a **cross-region reverse-engineering** pass that includes the ROM.

The dumps are device-specific and **not in the repo** (they hold the Wi-Fi PSK, MAC and
Realtek's ROM). Produce your own with `scripts/atsd_dump_uart.py` and keep them outside the
tree (e.g. `~/keylight-dumps/{rom,sram,sdram}.bin`).

## Whole-memory re-host — `emulator/rehost_full.py`

`emulator/rehost.py` maps only the SDRAM image and stubs the libc/clock primitives.
`emulator/rehost_full.py` instead loads the live dumps at their true addresses:

| Region | Address |
|---|---|
| ROM (+ alias at `0`) | `0x10100000` / `0x00000000` |
| SRAM (`Image2`) | `0x10006000` |
| SDRAM (`Image3`) | `0x30000000` |

so calls into ROM/SRAM primitives execute the **real** firmware code (e.g. the real `memset`
runs in the reconnect disable path). Only the hardware ms-clock is modeled; peripheral MMIO is
backed by RAM. It reproduces the one-shot bug on the original image and validates the fix on the
patched image:

```
original  + still down   -> timer DEAD   (the one-shot bug)
patched   + still down   -> timer ALIVE  (re-arms, keeps retrying)   <- the fix
patched   + reconnected  -> timer DEAD   (no reconnect storm when healthy)
```

```bash
python3 emulator/rehost_full.py --dumps-dir ~/keylight-dumps
```

## Root cause — confirmed in decompiled C

Ghidra (headless, `ARM:LE:32:Cortex`) decompiled the reconnect path. The bug is one call site in
`HomeKitJobManager_Loop` (`FUN_300003ae`, which contains the patch site `0x30000434`):

```c
iVar2 = FUN_3000034e(puVar1);     // did the reconnect timer fire?
if (iVar2 == 1) {
    ...log "It's time to reconnect"...
    FUN_300002ec();               // run ONE reconnect attempt
    FUN_30000346(puVar1);         // UNCONDITIONALLY DISABLE the timer   <- the bug
}
```

The attempt (`FUN_300002ec`) posts its result as `FUN_300000be(0x1b, result, 0, 0)` — job `0x1b`
with **datalen 0** — while the loop only re-arms the timer on job `0x1b` with **datalen 4** (a
real disconnect event). So: disconnect → arm → fires once → one attempt → timer disabled → the
result never re-arms → offline until power cycle. The fix re-arms the timer when still
disconnected (the appended `reconnect_followup` stub replacing the disable call).

## Reverse-engineering status

Reproducible with the committed Ghidra scripts + `scripts/symbols.json`. Two figures, two methods:
`scripts/recover_symbols.py` recovers **142** names purely from the firmware's own trace strings;
the broader RE pass (`recon_deep.java` + `export_re` + `symbols.json`) names **272** in the SDRAM
app region. The table below uses the latter.

| Region | Functions | Named | How |
|---|---|---|---|
| SDRAM app (`0x30000000`) | ~4456 | 272 | `recon_deep.java` / `export_re` + symbols.json |
| Boot ROM (`0x10100000`) | ~335 | — | seeded via the aggressive finder; names need a Realtek ROM symbol map |
| SRAM (`0x10006000`) | partial | — | loaded for emulation; fuller analysis TODO |

Scripts (run with `analyzeHeadless ... -processor ARM:LE:32:Cortex`):
- `scripts/addblocks.java` — preScript: add the ROM + SRAM blocks from the dumps before analysis.
- `scripts/recon_deep.java` — decompile the reconnect-path functions.
- `scripts/decomp_addrs.java`, `scripts/recon_decomp.java` — the earlier per-address / per-string decompile helpers.

Full human-quality naming of the whole firmware + ROM is an ongoing, iterative effort; this is
the automated foundation.

## What emulation does and does not certify (before any hardware flash)

Emulation certifies the **fix**, not the **delivery**. It gives high confidence that:
- the patch logic is correct (re-arm when down, no storm when up),
- it doesn't break the reconnect function (runs with the real ROM/SRAM primitives),
- only the intended bytes changed (`kl-patcher verify`).

It **cannot** rule out a bad hardware outcome, because it does not model:
1. **Boot-time signature check** — the emulator runs the app directly; it does not run the
   bootloader, so it cannot tell whether the bootloader will accept the unsigned patched image at
   boot. *This is the real brick risk.*
2. **Full-system behaviour** — the re-host runs the reconnect functions in isolation (modeled
   clock, fake netif), not the whole RTOS / live Wi-Fi driver / HomeKit stack.
3. **The OTA write path** itself (bypass + flash), which is untested.

A bad flash is only *permanent* if it can't be re-flashed. An app OTA never touches the
bootloader — so with a **proven recovery net** a bad flash is recoverable. (Note: `uartburn` is not
an Ameba1 feature and SWD on J6 is unresponsive on this unit — the recovery net is a **SOIC-8 clip**
on the flash chip; see `docs/RECOVERY.md`.) The responsible pre-flash checklist:

1. ✅ exact root cause  2. ✅ fix validated in emulation  3. ✅ patch byte-integrity
4. ❌ **recovery net proven** (dump + re-flash the golden image with a SOIC-8 clip) — do this first
5. ❓ bootloader accepts the unsigned image at boot (read it, or test with recovery ready)
6. ❌ first boot watched over UART
