# Recovery & no-clip flash backup/restore (before any hardware flash)

**Goal:** prove — *non-destructively, before writing anything* — that we can dump the full flash
and write it back, so a bad firmware flash is recoverable. No SOIC-8 clip required; the clip is
only a last resort if *both* on-chip methods below fail on your unit.

> **Status: EXPERIMENTAL, not yet run on this unit.** Every destructive step is gated behind a
> non-destructive proof. Do not flash the patch until the recovery path is proven (see the gate).

## Why this is safe by construction
`FW DOWNLOAD`/uartburn runs from the **mask ROM**, which executes at power-on *before* the
bootloader is loaded from flash. A corrupted flash therefore cannot remove it. So if we confirm
we can enter it and read/write flash *once*, that capability remains after any bad flash. The
only unrecoverable case is uartburn being unreachable — which is exactly why entry is the first
gate, and why we refuse to flash if it fails.

## Prerequisites
- Pico `debugprobe` wired to the light (see `docs/HARDWARE.md`): J8 for UART; J6 (DEBUG) for SWD.
- Host tools: `openocd`, Python 3 + `pyserial`. (`ltchiptool` does **not** support Ameba1/RTL8195A
  — it targets AmebaZ/RTL8710B — so it is not used here.)
- The known-good reference: `firmware/Firmware_Key_Light.bin` (the *OTA app image*, not a full-flash
  image — see the note under "restore").

## Confidence summary
| Step | Method | Confidence |
|---|---|---|
| Dump flash | **SWD + OpenOCD** (`dump_image 0x98000000`) | **confirmed** on `rtl8195a.cpu` in the wild |
| Dump flash | uartburn + a UART flash tool | plausible; exact Ameba1 tool to be verified |
| Enter uartburn | ground LOGUART-Tx + reboot, or `reboot uartburn` | **confirmed** (ROM-level, works on a blank chip) |
| Restore flash | uartburn **write** | its purpose; exact tool to be verified |
| Restore flash | SWD write | possible but slow/limited (no stock flash driver) |

## Path A — SWD + OpenOCD (primary for the DUMP)
Confirmed in the wild: OpenOCD over the Pico's CMSIS-DAP identifies the target as `rtl8195a.cpu`
and can `dump_image` from the flash XIP base `0x98000000`.

1. **Wire SWD (J6 / DEBUG):** Pico `GP2`→`SWCLK`, `GP3`↔`SWDIO`, `GND`↔`GND`. The J6 pinout is not
   yet mapped on this board — find `GND` by continuity and identify SWCLK/SWDIO by probing (or a
   known DK-9169 pinout) before connecting.
2. **Config** (`rtl8195a.cfg`, already in `docs/HARDWARE.md`):
   ```
   source [find interface/cmsis-dap.cfg]
   transport select swd
   adapter speed 1000
   swd newdap chip cpu -irlen 4
   dap create chip.dap -chain-position chip.cpu
   target create chip.cpu cortex_m -dap chip.dap
   ```
3. **Dump (read-only — zero risk):**
   ```
   openocd -f rtl8195a.cfg
   # in: telnet localhost 4444
   reset halt
   mdw 0x98000000 4                 ; MUST show non-zero flash data, not 0x00000000.
   dump_image flash_backup.bin 0x98000000 0x400000   ; full 4 MB
   ```
   > If `mdw 0x98000000` reads zeros even right after `reset halt`, the XIP window is not mapped
   > at that point — stop and use Path B for the dump instead; do not proceed to any write.
4. Verify the dump (below) before trusting it.

## Path B — uartburn over UART (primary for the RESTORE)
This is the recovery writer. Restore needs a *full-flash* image written back, which SWD can't do
easily (no stock flash driver), so uartburn write is the real restore path.

1. **Enter download mode** (any one; all ROM-level):
   - Console command (easiest, if the shell accepts it): send `reboot uartburn` on J8.
   - Tie the **LOGUART Tx** pin to GND, power-cycle, then release.
   - Hardware: hold `UART_DOWNLOAD`, press/release `CHIP_EN`, release `UART_DOWNLOAD` (if buttons exist).
2. **Tool:** identify the RTL8195A/Ameba1-capable UART flash tool. **Not** `wuwbobo2021/rtltool`
   (that is RTL8762C) and **not** `ltchiptool` (AmebaZ). Candidates to verify: the classic
   RTL8710/RTL8195A `rtltool` (`rf`/`wf` subcommands), or Realtek's official **Ameba Image Tool**.
   Confirm it lists RTL8195A and supports **read-back**, and confirm the **download-mode baud**
   (uartburn often runs faster than the 115200 console) and **which header** carries it (likely
   LOGUART/J8; J7 may be the dedicated one).
3. **Commands (to verify with `-h` on the chosen tool — do NOT assume):**
   ```
   # dump (read-only):   <tool> -p /dev/ttyACM1 rf 0 0x400000 flash_backup.bin
   # restore (write):    <tool> -p /dev/ttyACM1 wf 0 flash_backup.bin
   ```

## Verify a dump before trusting it
```
python3 - <<'PY'
d=open("flash_backup.bin","rb").read()
if not d: raise SystemExit("empty dump — read failed, do NOT proceed")
print("size", len(d), "nonzero%", round(100*sum(1 for b in d if b)/len(d)))
print("head", d[:16].hex())
PY
```
A good 4 MB dump is mostly non-zero with recognizable structure (image headers, the RTKWin
signature, printable config strings). An all-zero or all-0xFF dump means the read did not work —
**do not proceed.**

## The go/no-go gate (run IN THIS ORDER, before flashing the patch)
1. **Enter uartburn** → proves the recovery mode is reachable. *(non-destructive)*
2. **Dump the full flash** (Path A or B) and verify it. *(read-only)* — this is also the
   bootloader + config dump we otherwise wanted a clip for.
3. **Write the identical dump back** via uartburn. *(net change = 0; if it fails mid-way, re-enter
   uartburn — immutable ROM — and retry the same backup.)* This proves the restore path.

**Only if 1-3 all pass** do we flash the patch (via the OTA bypass, `docs/FLASHING.md`). A bad
patch is then recoverable: re-enter uartburn, `wf` the backup.

**If any of 1-3 fails** → **stop. Flash nothing.** Try the other path's reader; if neither can
read *and* write flash, the SOIC-8 clip becomes required before any flashing is attempted.

## Note on the reference image
`firmware/Firmware_Key_Light.bin` is the **OTA app image** (app slot only), *not* a full-flash
image — it does not contain the bootloader or this device's config/calibration. So it is **not**
a valid uartburn restore image. The valid restore image is the **full-flash dump from step 2**.
That is why the dump must succeed *before* any risky write: it is the only correct backup.
