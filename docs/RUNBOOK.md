# Runbook — build, simulate, validate

Step-by-step to run everything, from a fresh terminal. Two halves: the **offline**
pipeline (needs only the firmware file) and the **on-device** tools (need the light).

## 0. Prerequisites

Rust is auto-configured by `rust-toolchain.toml` (the `thumbv7m-none-eabi` target and
`llvm-tools` are fetched on first `cargo` run). You still need:

```bash
pip install --user unicorn      # emulation (validate/ and emulator/)
sudo apt install -y p7zip-full  # extract the firmware from the installer
```

## 1. Get your firmware (not in the repo)

We do not redistribute Elgato firmware. Pull it from the official Control Center installer:

```bash
mkdir -p firmware
curl -L -o /tmp/cc.msi \
  https://edge.elgato.com/egc/windows/eccw/1.9.2/Elgato.ControlCenter_1.9.2.905_x64.msi
7z x -o/tmp/cc /tmp/cc.msi >/dev/null
cp /tmp/cc/Firmware_Key_Light.bin firmware/

cargo run -p kl-patcher -- inspect firmware/Firmware_Key_Light.bin
# expect: [OK] EXACT TARGET: Elgato Key Light 1.0.3-222
```

## 2. Build the patched image (offline)

```bash
./build.sh firmware/Firmware_Key_Light.bin
```
Shows a 5-step progress bar and writes `out/keylight-patched.bin`.

## 3. Reproduce the bug and validate the fix in emulation (offline)

```bash
./emulator/run_case_study.sh firmware/Firmware_Key_Light.bin
```
Runs the REAL firmware timer code (Unicorn), stubbing only `memset`/`clock`:

- ORIGINAL + link down → `[REPRODUCED]` the one-shot bug.
- PATCHED + link down → `[FIX OK]` the timer re-arms (keeps retrying).
- PATCHED + reconnected → `[FIX OK]` the timer disables (no storm).

No hardware needed. This is the pre-flash confidence.

## 4. Talk to the light (on-device, read-only)

```bash
cargo run -p kl-tool -- probe    --host <light-ip>   # is it board 53 / 1.0.3-222?
cargo run -p kl-tool -- selftest --host <light-ip>   # every endpoint still works?
cargo run -p kl-tool -- backup   --host <light-ip>   # save accessory-info/lights/settings JSON
```

`selftest` is the regression probe — run it before and after flashing to confirm the update
was a success. Add `--write` for a brightness PUT round-trip (set, read back, restore) and
`--identify` to blink the light.

## 5. Dump memory (on-device, EXPERIMENTAL)

```bash
cargo run -p kl-tool -- dump --host <light-ip> --start 0x30000000 --len 4096 --out dump.bin        # dry-run
cargo run -p kl-tool -- dump --host <light-ip> --start 0x30000000 --len 4096 --out dump.bin --yes  # live
```

> **Known limitation (confirmed on hardware):** `/elgato/uart` injects the AT command into
> the device's console but does **not** return the console output over HTTP, so `ATSD`
> read-back comes back empty and the dump is all zeros. Reading memory needs the **physical
> UART** (where the console output appears) or **SWD/JTAG**. Side-effect commands that need
> no return value — `ATSE` (poke/bypass) and `ATWD` (disconnect) — still work over HTTP.

## 6. Hardware validation: force a disconnect (on-device)

```bash
cargo run -p kl-tool -- disconnect --host <light-ip>          # dry-run (plan)
cargo run -p kl-tool -- disconnect --host <light-ip> --yes    # send ATWD and watch recovery
```

Sends `ATWD` (`_AT_WLAN_DISC_NET_`) and watches whether/when the light drops and comes back.
Use it as the real-hardware validator:

- **Before the patch:** a clean `ATWD` usually recovers (the first reconnect attempt
  succeeds). To reproduce the actual stuck state, make the AP unavailable for a few seconds
  right after the drop so the first attempt fails — the unpatched light stays offline.
- **After the patch:** the same failing scenario should now recover on its own (the timer
  keeps retrying), proving the fix on the device.

`ATWD` only disconnects Wi-Fi; a power cycle is a safe reset. It never changes credentials.

## 6b. Switch Wi-Fi network (on-device, EXPERIMENTAL)

Reimplements the setup page: derives the AES-128 key from accessory-info, encrypts the
credentials and `PUT /elgato/wifi-info`. Usually only accepted in setup/AP mode; on success
the light reboots and joins the new SSID (possibly a new IP — re-find it via mDNS).

```bash
cargo run -p kl-tool -- provision --host <light-ip> --ssid IoT --pass '<pass>' --security 2        # dry-run
cargo run -p kl-tool -- provision --host <light-ip> --ssid IoT --pass '<pass>' --security 2 --yes  # send
```

## 7. Flashing (on-device, EXPERIMENTAL — see docs/FLASHING.md)

The patched image is unsigned, so flashing needs the HTTP signature bypass
(`kl-tool bypass`, `ATSE` poke of the verifier) before the OTA. This path is untested on
RTL8195A and guarded off by default. Have a USB-serial UART recovery ready first.

## Notes

- Offline steps (2–3) don't touch the light. On-device steps (4–7) need `--host`.
- Long steps show a progress bar when run in a terminal.
- A full virtual light visible in Elgato Control Center needs the full-system re-host
  (phase 2: ROM dump + peripheral models + mDNS/HTTP over a host TAP) or a protocol mock.
