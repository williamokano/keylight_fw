# Runbook — build, simulate, validate, flash

Step-by-step to run everything, from a fresh terminal. Three parts: the **offline** pipeline
(needs only the firmware file), the **on-device** tools (need the light), and the **flashing**
path (with brick-minimization guarantees).

## 0. Prerequisites

Rust is auto-configured by `rust-toolchain.toml` (the `thumbv7m-none-eabi` target and
`llvm-tools` are fetched on first `cargo` run). You still need:

```bash
pip install --user unicorn      # emulation (validate/ and emulator/)
sudo apt install -y p7zip-full  # extract the firmware from the installer
```

## 1. Get your firmware (not in the repo)

```bash
mkdir -p firmware
curl -L -o /tmp/cc.msi \
  https://edge.elgato.com/egc/windows/eccw/1.9.2/Elgato.ControlCenter_1.9.2.905_x64.msi
7z x -o/tmp/cc /tmp/cc.msi >/dev/null
cp /tmp/cc/Firmware_Key_Light.bin firmware/
cargo run -p kl-patcher -- inspect firmware/Firmware_Key_Light.bin   # expect EXACT TARGET 1.0.3-222
```

## 2. Build the patched image (offline)

```bash
./build.sh firmware/Firmware_Key_Light.bin     # writes out/keylight-patched.bin
```

## 3. Reproduce the bug & validate the fix in emulation (offline)

```bash
./emulator/run_case_study.sh firmware/Firmware_Key_Light.bin
```
Runs the REAL firmware timer code (Unicorn): ORIGINAL+down → `[REPRODUCED]`;
PATCHED+down → `[FIX OK]`; PATCHED+reconnected → `[FIX OK]`. No hardware needed.

## 4. Talk to the light (on-device, safe)

```bash
cargo run -p kl-tool -- probe    --host <ip>   # board 53 / 1.0.3-222?
cargo run -p kl-tool -- selftest --host <ip>   # every endpoint still works?
cargo run -p kl-tool -- backup   --host <ip>   # save accessory-info/lights/settings JSON
```
Run `selftest` before and after flashing to confirm the update was a success.

> **Reading memory is not possible over HTTP.** `/elgato/uart` injects AT commands into the
> console but does not return their output over HTTP, so an `ATSD` read comes back empty. A
> real memory/flash dump needs the **physical UART** (where the console output appears) or
> **SWD/JTAG**. (The `kl-tool dump` command exists but only documents this limitation.)

## 5. Switch Wi-Fi network (on-device)

Reimplements the setup page: derives the AES-128 key from accessory-info (this derivation is
**verified** against the setup-page JS by a unit test), encrypts the credentials and
`PUT /elgato/wifi-info`.

```bash
cargo run -p kl-tool -- provision --host <ip> --ssid IoT --pass '<pass>' --security 2         # dry-run
cargo run -p kl-tool -- provision --host <ip> --ssid IoT --pass '<pass>' --security 2 --yes   # send
```
The key derivation is proven; whether a **configured** light accepts `wifi-info` **in place** or
only in **setup/AP mode** can depend on device state — the tool handles a `404` by telling you to
factory-reset to setup mode. On success the light reboots and joins the new SSID (keep a DHCP
reservation by MAC so the IP stays stable). The password is only a runtime argument; it never
touches the repo.

## 6. Hardware validation of the bug (no firmware change — zero brick risk)

The emulator already proves the bug in the real code. To see it on the device, make the AP
disappear while the light is trying to reconnect, so its single attempt fails:

In one terminal, watch the light:
```bash
cargo run -p kl-tool -- watch --host <ip> --minutes 10
```
Then, on your router, **turn the light's AP/SSID off for ~2 minutes, then back on.**

- **Reality check (measured):** a clean AP outage — even 6 minutes — **self-recovers** on
  this firmware (the SDK auto-reconnect keeps trying). So a simple toggle does NOT reproduce
  the bug; the real "never reconnects" case is an intermittent, router-specific failure.
- **Long-term validator instead:** leave `watch` running for days to catch a real
  drop-that-doesn't-recover before the patch; after flashing, the same event should recover.
- **Patched firmware (after flashing):** the same test ends `UP` → the fix is validated on
  hardware.

Optional: `kl-tool disconnect --host <ip> --yes` sends `ATWD` to drop the link on demand
(a clean drop usually recovers; combine with the AP-off window to force the failing case).
This also confirms `/elgato/uart` executes commands on your unit.

## 7. Flash the patched firmware (the risky step) — with safeguards

Do this only after: (a) the bug is reproduced on hardware (step 6), (b) the fix is validated
in emulation (step 3), and (c) you have a **SOIC-8 clip** (flash-recovery) in hand for the
`--i-have-recovery` gate — SWD on J6 is unresponsive on this unit, so UART is not a recovery path.

Why the brick risk *should* be low here (the first point is RE-inferred, not yet proven on hardware
— hence the `--i-have-recovery` clip requirement):

- **A/B slots, verify-before-switch (inferred).** The OTA *appears* to write the new image into the
  *inactive* slot and only switch the boot slot after it validates, which would leave the running
  firmware untouched on a failed/rejected upload. This is inferred from decompilation and the
  external Mini RE — **expected, not confirmed**. The separate open question is whether the
  bootloader accepts an *unsigned* image at boot at all.
- **The bypass is RAM-only.** Neutralizing the signature verifier (`ATSE` poke) lives in RAM
  and is gone on the next boot. It changes nothing on flash.
- **The patch is minimal and emulation-validated** — a 4-byte call redirect plus a ~72-byte
  appended function, proven to behave correctly.
- **You keep the factory image.** `firmware/Firmware_Key_Light.bin` (known SHA-256) is the
  exact recovery image; a SOIC-8 clip on the flash chip can re-flash it if anything goes wrong
  (SWD on J6 is unresponsive on this unit, so it is not the recovery path).

Pre-flight checks:
```bash
cargo run -p kl-patcher -- verify firmware/Firmware_Key_Light.bin out/keylight-patched.bin
cargo run -p kl-tool    -- selftest --host <ip>          # baseline, all endpoints OK
cargo run -p kl-tool    -- backup   --host <ip>          # save settings
# connect the J8 UART console to WATCH the boot (exact pinout in docs/HARDWARE.md).
# (UART is eyes-on only; recovery if it bricks is the SOIC-8 clip — not the UART.)
```

Then (same session, because the bypass is volatile):
```bash
cargo run -p kl-tool -- bypass --host <ip> --yes         # poke the verifier to accept the image
cargo run -p kl-tool -- flash  --host <ip> --image out/keylight-patched.bin --yes --i-have-recovery
```

> The OTA `flash` (prepare → chunked `data?offset=N` → execute) is now **implemented**, but
> gated behind `--i-have-recovery`: `--yes` alone refuses before any network I/O. Pass
> `--i-have-recovery` only once a flash-recovery path (SOIC-8 clip) is in hand, because the
> debug port is locked and a bad flash can't be undone over the network. The wire protocol is
> reverse-engineered from the firmware's HTTP strings and is **pending on-device validation**;
> a malformed/incomplete upload is *expected* to fail safe (the device is inferred to validate
> header→SHA-512→Ed25519→dual-slot and reject it rather than boot it) — expected, not proven.

After flashing:
```bash
cargo run -p kl-tool -- selftest --host <ip>             # confirm all endpoints still work
# repeat step 6: the light should now self-recover after the AP toggle
```

## Remaining steps to finish everything

1. **[you] Reproduce the bug on hardware** (step 6) on the current firmware. Record the result.
2. **[done] Validate the fix in emulation** (step 3) — re-run to attach the output to the writeup.
3. **[done] UART console** located (J8, Pico debugprobe) — see `docs/HARDWARE.md`. Note: UART is
   log/console only on Ameba1; it is **not** a flash-write recovery path.
4. **[done] OTA flasher implemented** (`prepare` → chunked `data?offset=N` → `execute`), gated
   behind `--i-have-recovery`. Protocol RE'd from HTTP strings; **pending on-device validation**.
5. **[build+test] Confirm the `ATSE` bypass executes** on your unit (the `disconnect`/`watch`
   test already shows whether `/elgato/uart` runs commands). The `ATSE` write+read-back was
   confirmed live on the bench.
6. **[you] Get a flash-recovery path (SOIC-8 clip).** SWD is locked (confirmed: no response on
   J6 across tools, normal run and boot window), so the clip is the recovery net. Then flash
   (step 7) with `--i-have-recovery`.
7. **[you] Re-validate on hardware** (step 6 again) — the fix should make it self-recover.

## Notes

- Offline steps (2–3) don't touch the light. On-device steps (4–7) need `--host`.
- Long steps show a progress bar when run in a terminal.
- A full virtual light visible in Elgato Control Center needs the full-system re-host
  (phase 2: ROM dump + peripheral models + mDNS/HTTP over a host TAP).
