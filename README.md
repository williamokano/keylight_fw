# keylight-fw — fixing the Elgato Key Light Wi-Fi reconnect

The Elgato Key Light (MK.1) drops off the network and **does not reconnect on its own** —
it only comes back after a power cycle. Reverse engineering found a real **one-shot reconnect
weakness** in the app layer (after a single attempt the firmware disables its own timer). Note:
forced disconnects on hardware all self-recover, yet the bug still recurs on an **ordinary
WPA2-AES 2.4 GHz network** (no PMF/band-steering) — so there is **no network-side setting that
avoids it**, and the field trigger is some intermittent event the forced tests don't reproduce.
Root cause is still open; the firmware patch addresses the one-shot weakness but is not proven
to be the field fix — see `docs/CASE-STUDY.md`.
This repository contains:

- `firmware-fix/` — the **fix**, written in Rust (`no_std`, Thumb-2), which re-arms the
  timer while the link is down.
- `crates/kl-patcher/` — detects the exact image, applies the fix and fixes the header.
- `crates/kl-tool/` — talks to the light over the network: compatibility, backup, bypass, flash.
- `validate/` — proves the fix logic by **emulation** (Unicorn), without touching the light.
- `emulator/` — **re-hosts the real firmware machine code** to reproduce the bug and validate
  the fix before flashing; see [`docs/CASE-STUDY.md`](docs/CASE-STUDY.md).

> **We do not distribute Elgato firmware.** It is public (it ships in the Control Center
> installer) but it is not ours. You supply your own `Firmware_Key_Light.bin`. The
> `.gitignore` keeps any `.bin` out of the repository.

## ⚠️ Warning

This modifies a device's firmware. The **signature bypass** and **flashing** steps are
**experimental and untested** on RTL8195A hardware — they default to *dry-run*. A wrong
address can leave the light unable to boot; recovery is via a **SOIC-8 clip** on the flash chip
(SWD on the J6 header is unresponsive on this unit). Do this only on your own light, and read
`docs/RECOVERY.md` before flashing anything.

## Disclaimer

This is an **independent, non-commercial case study** in reverse engineering and firmware repair,
published for educational purposes. It is **not affiliated with, authorized, endorsed, or sponsored
by Corsair Gaming, Inc. or Elgato.** "Elgato", "Key Light", "Corsair" and all related names, logos
and trademarks are the property of their respective owners and are used here only for identification
and interoperability.

The work here was carried out by the author on their **own, legally-owned** unit — a **discontinued**
product with a bug that is critical for the author's own use — with full knowledge of the risks,
including that modifying firmware can permanently damage the device.

Everything is provided **"AS IS", without warranty of any kind, and with no guarantees** — not of
correctness, safety, fitness for any purpose, nor that it will work on (or avoid damaging) your
device. The signature bypass and flashing are **experimental and, at the time of writing, untested
on hardware**. **Use entirely at your own risk.** You alone are responsible for what you do to your
own hardware; the author accepts no liability for any damage, data loss, or other consequence. If
you are not prepared to potentially brick your device, do not proceed.

## Target

| | |
|---|---|
| Product | Elgato Key Light MK.1 (board type **53**) |
| Firmware | **1.0.3-222** (exact; the fix is per-build) |
| SoC | Realtek **RTL8195A** (Ameba1), Cortex-M3, Thumb-2 |
| Payload SHA-256 | `f681b4…3ff62` (validated by the patcher) |

## How the fix works

In `HomeKitJobManager_Loop`, after every reconnect attempt, the firmware calls
`FUN_30000346(timer)` — which is `memset(timer,0,0xC)`, **disabling** the timer (one-shot).
We redirect that call (`bl` at `0x30000434`) to our code, which decides:

```rust
if wifi_connected() { disable(timer); }            // original: it recovered
else { arm_timer(timer, now(), 5000); }            // fix: try again in 5s
```

Two patcher strategies:

- **`nop-disable`** — replaces `bl disable` with `nop; nop`. No new code, no image
  extension. Self-healing, but may reconnect even when healthy (no link check).
  Deterministic output (fixed checksum).
- **`detour`** — appends the Rust stub at the end of the image (at `0x30088000`) and
  redirects the call to it. This is the complete, production fix: the stub reads the link
  state straight from the lwip netif (`*(*0x300010ac + 4)`, the IPv4 address — non-zero once
  associated and DHCP-done), re-arms while down, and disables once connected. The patcher
  checks the stub carries the `KLFX` marker so a stale/empty stub can't be shipped.
  (The netif offset/semantics were recovered statically in Ghidra and validated only against a
  synthetic netif in emulation — not yet confirmed on real silicon.)

## Dependencies

Install once:

```bash
# Rust + bare-metal target + LLVM tools (objcopy)
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --component llvm-tools-preview
rustup target add thumbv7m-none-eabi

# Python for the emulation validator
pip install -r validate/requirements.txt -r emulator/requirements.txt   # unicorn, capstone
```

Crates used: **clap** (CLI), **sha2** (hashing), **anyhow** (errors), **serde/serde_json**
(parsing the light's JSON). The firmware stub is `no_std`, dependency-free.

## Usage

Full step-by-step (fresh terminal, with the Control Center question answered): [`docs/RUNBOOK.md`](docs/RUNBOOK.md).

Long-running steps show a progress bar when run in a terminal (`build.sh` and
`emulator/run_case_study.sh` show per-step bars; `kl-tool dump` shows a live bar with ETA).

```bash
# full pipeline (build, patch, verify, validate by emulation)
./build.sh /path/to/Firmware_Key_Light.bin

# or step by step:
cargo run -p kl-patcher -- inspect  Firmware_Key_Light.bin
cargo run -p kl-patcher -- patch    Firmware_Key_Light.bin -o out/patched.bin --strategy detour --stub firmware-fix/stub.bin
cargo run -p kl-patcher -- verify   Firmware_Key_Light.bin out/patched.bin
cargo run -p kl-patcher -- signature Firmware_Key_Light.bin   # Ed25519 check vs Elgato's slot-2 key
python3 validate/emulate.py firmware-fix/target/thumbv7m-none-eabi/release/kl-firmware-fix-validate.bin

# recover ~140 function names from the firmware's own trace strings
python3 scripts/recover_symbols.py --firmware Firmware_Key_Light.bin --json scripts/symbols.json

# reproduce the bug & validate the fix on the REAL machine code (no hardware)
./emulator/run_case_study.sh firmware/Firmware_Key_Light.bin

# talk to the light
# control the light (no pairing): status / on / off / brightness / temperature / identify
cargo run -p kl-tool -- status     --host 192.168.178.51
cargo run -p kl-tool -- on          --host 192.168.178.51
cargo run -p kl-tool -- brightness  --host 192.168.178.51 42    # 0–100
cargo run -p kl-tool -- temperature --host 192.168.178.51 250   # 143–344 mired

cargo run -p kl-tool -- probe  --host 192.168.178.51     # is it compatible?
cargo run -p kl-tool -- backup --host 192.168.178.51     # save info/settings (not a FW dump)
cargo run -p kl-tool -- selftest --host 192.168.178.51   # every endpoint still works? (regression)
cargo run -p kl-tool -- disconnect --host 192.168.178.51 # force a Wi-Fi drop, watch recovery (dry-run)
cargo run -p kl-tool -- watch      --host 192.168.178.51 # log up/down while you toggle the AP (hardware bug test)
cargo run -p kl-tool -- provision  --host 192.168.178.51 --ssid IoT --pass '...' # switch Wi-Fi network (dry-run)
cargo run -p kl-tool -- bypass --host 192.168.178.51     # dry-run of the signature bypass
cargo run -p kl-tool -- dump   --host 192.168.178.51 --start 0x30000000 --len 4096 --out dump.bin  # ATSD backup (dry-run)
```

## Run `watch` in Docker (on an always-on host)

Watching for a drop-that-doesn't-recover takes days, so it belongs on a NAS/home server,
not your desktop. The image is a ~15 MB static musl binary (amd64 + arm64), published to GHCR
by [`.github/workflows/docker.yml`](.github/workflows/docker.yml):

```bash
docker pull ghcr.io/williamokano/kl-tool:latest
docker run -d --name kl-watch --network host --restart unless-stopped \
  -e PUID=1001 -e PGID=100 \
  ghcr.io/williamokano/kl-tool:latest kl-tool watch --host 192.168.178.51 --minutes 0
docker logs -f kl-watch     # DOWN/UP transitions + an hourly heartbeat
```

Or use [`docker-compose.yml`](docker-compose.yml) (`docker compose up -d`). `--minutes 0`
means watch forever. Any subcommand works (`kl-tool probe`, `kl-tool selftest`, …). Keep a
DHCP reservation so the light's IP stays put.

**NAS permissions.** The container chowns its mounted data dirs (`/logs`, `/data`) to
`PUID:PGID` and then drops to that user (default `1000:1000`), the LinuxServer.io way — set
them to your NAS user (`id`) so a mounted `tee`'d log or a `backup`/`dump` output is owned by
you. It works even when Portainer/Docker auto-creates the bind mount as `root`, so no manual
`chown` is needed. `docker run --user 1001:100` works too (it skips the chown). Because the
command runs after the privilege drop, pass the whole command including `kl-tool`.

## Flashing the light

The patched image is **not validly signed** (we don't have Elgato's private key). For the
light to accept it you must **neutralize the verifier** — over HTTP, via `POST /elgato/uart`
(the `ATSE` AT command = memory write). Details, risks and recovery are in
[`docs/FLASHING.md`](docs/FLASHING.md). How we found all of this is in
[`docs/REVERSING.md`](docs/REVERSING.md); the component breakdown is in
[`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md). An illustrated lesson lives in
[`docs/lesson/index.html`](docs/lesson/index.html). UART capture and the memory dump (Pi Pico)
are in [`docs/HARDWARE.md`](docs/HARDWARE.md) (SWD on J6 turned out unresponsive on this unit).

## Status

| piece | status |
|---|---|
| detect + patch + verify | ✅ works, tested against the real firmware image (file-level, not on the device) |
| the fix (detour + link-state gate) | ✅ complete — reads the lwip netif IP, no placeholder |
| emulation validation | ✅ proves both branches against the real stub |
| reproduce bug + validate fix on real code | ✅ `emulator/` re-hosts the real firmware |
| `probe` against the light | ✅ tested on the real light |
| signature bypass + flashing | ⚠️ experimental, dry-run (untested on HW) |

MIT licensed (covers only our code, not the Elgato firmware).
