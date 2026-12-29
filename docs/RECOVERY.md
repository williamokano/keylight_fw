# Flash, restore & recovery — the actual method (EXPERIMENTAL)

> Untested end-to-end on hardware. Brick risk. Only on your own light. Read this whole file
> before flashing anything.

This is how we flash the custom firmware **and** get back to the original. The headline: for the
normal case **no clip and no SWD are needed** — it's all over the network (OTA). For the unlikely
"it won't boot" case, a **SOIC-8 clip** on the flash chip is the safety net — **SWD on the J6
header turned out unresponsive on this unit** (see "SWD on J6" below), so it is not a recovery path
here.

## Key fact that shapes everything
The RTL8195A (Ameba1) is programmed over **CMSIS-DAP (SWD) / JTAG, not UART.** The official
RTL8195AM user manual documents only CMSIS-DAP / J-Link programming; the UART is **debug/log
only** (`UART_LOG 38400`). We confirmed it on the device: the console `reboot uartburn` just
**reboots normally** (it is not an Ameba1 feature), and the `J7 "FW DOWNLOAD"` header is **not** a
uartburn data path. So **ignore uartburn here** — recovery, if ever needed, is the **SOIC-8 clip**
on the flash chip (SWD on J6 is unresponsive on this unit — see below).

## Tier 1 — Flash and restore over the network (no hardware)
This is the normal path; see `docs/FLASHING.md` for the exact commands.

- **Flash the custom image:** `ATSE=3004A1B0,47702000` (bypass the verifier — executes over HTTP
  *or* the UART console; it's a RAM write) → OTA `prepare`/`data`/`execute` with the patched `.bin`
  (`kl-tool flash`). The patched image fails the Ed25519 check, which is why the bypass is needed;
  it passes the header-field check and keeps the `RTKWin` magic, so it **should** boot *if* Ameba1
  has no ROM-enforced secure boot (believed, not verified — see below). **Whether the bootloader
  accepts an unsigned Image2/Image3 at boot is the real brick risk and is untested** — watch the
  first boot on UART with recovery ready.
- **Restore the original:** OTA `prepare`/`data`/`execute` with `firmware/Firmware_Key_Light.bin`.
  The original is **correctly signed**, so it passes validation with **no bypass**. Clean rollback.

Both require the light to **boot and be reachable on the network**. Since restoring the original
always validates, the only way to lose network access is if the *custom* image fails to boot.

**The one thing that could stop a custom image from booting is a secure-boot eFuse.** Evidence says
Ameba1 has **no ROM-enforced secure boot** (it's a newer-generation feature). We could not read it
back directly: `efuse_get` is an internal symbol, **not** an app-console command (the console
answers `unknown command`), so we rely on that evidence plus the clip backup as the net. If secure
boot *were* set, unsigned code would not run and you'd need the key.

## The original should be preserved — OTA appears to be dual-slot (RE-inferred)
**Inferred from decompiling** `dxOTA_Init`/`dxOTA_WriteWithVerify`/`dxOTA_SetBootAddress` (not yet
exercised on hardware — no OTA has run on this unit): there appear to be **two app slots** (one at
`~0xb000`, one at `0xfb000`), selected by an 8-byte **`81958711`** marker in the slot header (the
same scheme the external Key Light Mini RE documents). An OTA seems to **write the new image to the
*inactive* slot** and, on `execute`, write `81958711` to that slot's header (`+8`) and set the old
slot's marker to **`01958711`** (`8→0`). **If that inference holds**, the original image stays intact
in the other slot and "won't boot" is a *marker* problem, not a lost image. Treat this as the
expected behavior, not a proven guarantee, until a bench OTA confirms it.

Recovery is therefore about restoring the boot marker, in order of effort:

1. **Auto-revert (maybe free):** the `01958711`/`81958711` pair looks like an active/fallback marker
   scheme; the bootloader may fall back to the `01958711` slot when the `81958711` one fails to
   boot — i.e. a **power-cycle could recover on its own**. Plausible from the scheme, but confirming
   it needs the bootloader `Image1` (in flash, not dumped). Try a couple of power-cycles first.
2. **Restore the marker via the clip (one sector):** rewrite the original slot's header so its
   marker is `81958711` again (exactly what `dxOTA_SetBootAddress` does). That's a **single 4 KB
   sector**, not the whole 4 MB image, and the original image is already present in the other slot —
   so you only fix the header. SWD would have been the no-clip way to do this, but it is unresponsive
   here (see below), so this is a clip operation. See Tier 2.

## SWD on J6 — unresponsive (not a recovery path on this unit)
SWD would, in principle, let you fix the marker or re-flash without a clip. **It does not work on
this light.** We tested J6 exhaustively — every accessible signal hole, both polarities (SWCLK and
SWDIO), with **OpenOCD** (CMSIS-DAP via a Pico debugprobe) **and** a **MicroPython bit-bang
scanner**, during normal operation **and** across six power-cycle boot windows — and got **no SWD
response** on any combination. The debug port is locked while the app runs, and the boot ROM didn't
answer either. (`J6-6` is the 3.3 V rail, `J6-5` is GND; the signal holes are present but the DAP
never attaches.) **Treat SWD as closed on this board.**

Generic RTL8195A SWD recovery — `reset halt`, `dump_image 0x98000000 0x400000`, and writing by
calling the ROM `RtlFlashProgram` through the debugger — is documented for *other* Ameba boards, but
it is moot here because the port won't attach.

## Tier 2 — SOIC-8 clip (the recovery net)
Because SWD is closed, the recovery path is a **SOIC-8 clip on the flash chip** (`MX25L3233F` —
3.3 V, 4 MB, 150mil SOP-8) driven by a **CH341A** (easy reads) or the **Pico as a serprog
programmer** (3.3 V-safe writes), via `flashrom`. This bypasses the SoC entirely.

1. **Dump first (the reads are the low-risk part):** clip on with the light **powered off**,
   `flashrom` read the full 4 MB. This dump is your backup and restore image. (Note: the clip path
   itself is **not yet exercised** — do this read first precisely to prove reachability and the body
   width before you rely on it for recovery.)
2. **Restore if the custom image won't boot:** write the stock dump back (full image), or just
   rewrite the slot-header sector to flip the boot marker to the original slot.
3. **Caveats:** confirm the chip is reachable (not under a shield you can't lift) and its body width
   (150mil assumed for `MX25L3233F`); in-circuit **reads** are reliable, in-circuit **writes** can be
   fought by the SoC on the shared SPI bus — and with no soldering iron there is no desolder
   fallback, so a clip restore is *very likely* but **not 100 % guaranteed**. See `docs/HARDWARE.md`.

## Recommended order (safe testing)
1. Accept the secure-boot evidence (no readable `efuse_get`; Ameba1 has no ROM-enforced secure boot).
2. **Dump a full-flash backup with the clip** (`flashrom` read, light powered off) — the read is the
   low-risk part, and gives you both the bootloader/config *and* a restore image. (Also proves the
   clip reaches the chip — the clip path isn't exercised yet.)
3. **Flash the custom image over OTA** (Tier 1) and test, watching the UART console.
4. **If bad but still reachable:** OTA the original back (Tier 1). **If unreachable:** power-cycle a
   couple of times (the marker may auto-revert); if still dead, **restore with the clip** (Tier 2) —
   write the backup from step 2, or flip the boot marker.

Net: flashing and the normal restore are **network-only**; the clip backup is cheap insurance and —
since SWD is closed — the **clip is the recovery net**, not a last resort.
