# Flash, restore & recovery — the actual method (EXPERIMENTAL)

> Untested end-to-end on hardware. Brick risk. Only on your own light. Read this whole file
> before flashing anything.

This is how we flash the custom firmware **and** get back to the original. The headline: for the
normal case **no clip and no SWD are needed** — it's all over the network (OTA). SWD is only the
safety net for the unlikely "it won't boot" case.

## Key fact that shapes everything
The RTL8195A (Ameba1) is programmed over **CMSIS-DAP (SWD) / JTAG, not UART.** The official
RTL8195AM user manual documents only CMSIS-DAP / J-Link programming; the UART is **debug/log
only** (`UART_LOG 38400`). We confirmed it on the device: the console `reboot uartburn` just
**reboots normally** (it is not an Ameba1 feature), and the `J7 "FW DOWNLOAD"` header is **not** a
uartburn data path. So **ignore uartburn here** — recovery, if ever needed, is **SWD**.

## Tier 1 — Flash and restore over the network (no hardware)
This is the normal path; see `docs/FLASHING.md` for the exact commands.

- **Flash the custom image:** `ATSE=3004A1B0,47702000` (bypass the verifier — executes over HTTP
  *or* the UART console; it's a RAM write) → OTA `prepare`/`data`/`execute` with the patched `.bin`
  (`kl-tool flash`). The patched image fails the Ed25519 check, which is why the bypass is needed;
  it passes the header-field check and keeps the `RTKWin` magic, so it boots (no secure boot — see
  below; no content checksum — the signature is the only integrity gate).
- **Restore the original:** OTA `prepare`/`data`/`execute` with `firmware/Firmware_Key_Light.bin`.
  The original is **correctly signed**, so it passes validation with **no bypass**. Clean rollback.

Both require the light to **boot and be reachable on the network**. Since restoring the original
always validates, the only way to lose network access is if the *custom* image fails to boot.

**Before you flash, confirm the one thing that could stop a custom image from booting:** run the
console command **`efuse_get`** and check there is no secure-boot bit set. Evidence says Ameba1
has no ROM-enforced secure boot (it's a newer-generation feature), but confirm it — if it *were*
set, unsigned code would not run and you'd need the key.

## The original is never overwritten — OTA is dual-slot
Confirmed by decompiling `dxOTA_Init`/`dxOTA_WriteWithVerify`/`dxOTA_SetBootAddress`: there are
**two app slots** (one at `~0xb000`, one at `0xfb000`), selected by an 8-byte **`81958711`** marker
in the slot header (same scheme as the Key Light Mini). An OTA **writes the new image to the
*inactive* slot** and, on `execute`, writes `81958711` to that slot's header (`+8`) and sets the old
slot's marker to **`01958711`** (`8→0`). So after flashing the patch, **the original image is still
intact in the other slot** — "won't boot" is a *marker* problem, not a lost image.

Recovery is therefore about restoring the boot marker, in order of effort:

1. **Auto-revert (maybe free):** the `01958711`/`81958711` pair looks like an active/fallback marker
   scheme; the bootloader may fall back to the `01958711` slot when the `81958711` one fails to
   boot — i.e. a **power-cycle could recover on its own**. Plausible from the scheme, but confirming
   it needs the bootloader `Image1` (in flash, not dumped). Try a couple of power-cycles first.
2. **Restore the marker via SWD (one sector):** rewrite the original slot's header so its marker is
   `81958711` again (exactly what `dxOTA_SetBootAddress` does). That's a **single 4 KB sector**, not
   the whole 4 MB image — far more tractable via SWD than a full re-flash, and the image is already
   present. See Tier 2.

## Tier 2 — SWD recovery (no clip)
If power-cycling doesn't auto-revert and HTTP is gone, use SWD via the Pico (CMSIS-DAP) on the
**J6 DEBUG** header — to restore the boot marker (small) or, worst case, re-write a full image.

1. **Wire SWD (J6):** Pico `GP2`→`SWCLK`, `GP3`↔`SWDIO`, `GND`↔`GND`. The J6 pinout isn't mapped
   yet — find `GND` by continuity, identify SWCLK/SWDIO by probing (or a DK-9169 JTAG pinout).
2. **`rtl8195a.cfg`** (generic Cortex-M; also in `docs/HARDWARE.md`):
   ```
   source [find interface/cmsis-dap.cfg]
   transport select swd
   adapter speed 1000
   swd newdap chip cpu -irlen 4
   dap create chip.dap -chain-position chip.cpu
   target create chip.cpu cortex_m -dap chip.dap
   ```
3. **Read / diagnose (confirmed in the wild):** `reset halt`; `mdw 0x98000000 4` (must be non-zero);
   `dump_image flash_backup.bin 0x98000000 0x400000`. OpenOCD identifies the target as
   `rtl8195a.cpu` and dumps the flash XIP region — this is the proven part.
4. **Write / restore:** OpenOCD has **no stock RTL8195A flash driver**, so you write by **calling
   the device's own flash routine through the debugger**: halt, set `r0..r2` to
   (dest, src-in-RAM, len), set `pc` to the ROM/SDK flash-program routine (**`RtlFlashProgram`** —
   a developer hit it as a GDB breakpoint; the ROM holds the erase/program code, `Erase Flash
   Start/End`, `Initial Spi Flash Controller`), resume to a breakpoint, repeat. Advanced, but
   no-clip. (Alternatively, write a small OpenOCD flash-loader that drives the SPIC from a RAM
   working area.)

## Tier 3 — SOIC-8 clip (ultimate fallback)
If SWD write can't be made to work, a SOIC-8 clip on the `MX25L3233F` + the Pico (serprog/flashrom)
reads and writes the flash chip directly, bypassing the SoC entirely. Needs ordering a clip.

## Recommended order (safe testing)
1. `efuse_get` → confirm no secure boot. *(no hardware; console)*
2. **Optional but wise:** wire SWD (J6) and **dump a full-flash backup** (`0x98000000`, 4 MB) — this
   is read-only/zero-risk and gives you both the bootloader/config *and* a restore image + a
   diagnosis path if the custom image misbehaves.
3. **Flash the custom image over OTA** (Tier 1) and test.
4. **If bad but still reachable:** OTA the original back (Tier 1). **If unreachable:** SWD-restore
   the backup from step 2 (Tier 2), or clip (Tier 3).

Net: flashing and the normal restore are **network-only**; the SWD backup is cheap insurance; the
clip is a last resort you almost certainly won't need.
