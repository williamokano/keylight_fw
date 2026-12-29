# AGENTS.md

Guidance for agents and humans working in this repository.

## What this is

A toolkit that fixes a one-shot Wi-Fi reconnect bug in the Elgato Key Light MK.1
(RTL8195A, firmware 1.0.3-222) by patching the firmware image. It includes a Rust
`no_std` stub (the fix), a host patcher, a network tool, and an emulation validator.
See `README.md` and `docs/ARCHITECTURE.md`.

## Hard rules

- **Never commit the Elgato firmware.** `firmware/*.bin` and `*.bin` are git-ignored on
  purpose. The firmware is public but not ours to redistribute. Tools operate on a
  user-supplied `.bin`.
- **Keep the flashing safety defaults.** `bypass`/`flash` are **dry-run unless `--yes`**, and the
  real OTA write additionally requires **`--i-have-recovery`** — the operator explicitly asserting a
  flash-recovery path (e.g. a SOIC-8 clip) is in hand and knowingly accepting the brick risk. Don't
  weaken these defaults (don't make a write fire without both flags, don't drop the dry-run default).
  The write path fails closed on every step (non-2xx, unconfirmed completion, unconfirmed reboot).
- **Addresses are per-build.** Every constant tied to `1.0.3-222` (patch site, stub base,
  verifier, memory map) is wrong for any other build. Changing the target build means
  redoing the RE; do not "guess-adjust" addresses.
- Do not fabricate results. The signature bypass and flashing are untested on hardware;
  keep them labeled EXPERIMENTAL.

## Layout

```
firmware-fix/        no_std Thumb-2 stub (the fix); builds for thumbv7m-none-eabi
crates/kl-patcher/   host CLI: inspect / patch / verify
crates/kl-tool/      host CLI: probe / backup / bypass / flash
validate/            Unicorn emulation that proves the fix logic
emulator/            re-hosts the real firmware code (reproduce bug, validate fix)
scripts/             Ghidra headless scripts used for the RE
docs/                ARCHITECTURE, FLASHING, REVERSING, and the lesson (docs/lesson)
firmware/            your own Firmware_Key_Light.bin (git-ignored)
```

## Build & test

```bash
cargo build                     # host workspace (kl-patcher, kl-tool)
cargo test -p kl-patcher        # Thumb BL encode/decode round-trip
cargo fmt --all --check         # formatting gate (CI enforces this)
cargo clippy --all-targets -- -D warnings

# firmware stub (separate target, outside the workspace)
cd firmware-fix && cargo build --release
cd firmware-fix && cargo build --release --features validate   # emulation variant

# end-to-end (needs your firmware .bin)
./build.sh firmware/Firmware_Key_Light.bin
```

The `.bin`-dependent steps (inspect/patch/verify on real firmware) cannot run in CI because
the firmware is not in the repo. CI compiles everything, runs the unit tests, builds the
stub for `thumbv7m-none-eabi`, and runs the emulation validator (which needs no firmware).

## RE environment

- Ghidra **12.1.4**, headless, language **`ARM:LE:32:Cortex`** (Thumb) — loading as plain
  ARM yields no literal-pool xrefs. `GHIDRA_INSTALL_DIR` must point at the install.
- `keystone` (assembler), `capstone` (disassembler), `unicorn` (emulation) via pip.
- Scripts in `scripts/` run via `analyzeHeadless ... -postScript`.

## Conventions

- Rust 2021, formatted with `cargo fmt`. All code and docs are in English.
- Keep new per-build facts in `crates/kl-patcher/src/elgato.rs::Target` and
  `docs/ARCHITECTURE.md` (the invariants table), not scattered.
- Prefer small, verifiable changes; the patcher's `verify` subcommand should always confirm
  that only the intended bytes changed.

## Open work

- ~~Confirm the `POST /elgato/uart` body format on RTL8195A and the semantics of `ATSC`.~~
  Done: body is raw `NAME=args`; `ATSE=<addr>,<value>`, `ATSC` clears the OTA signature
  marker; the endpoint never returns AT output over HTTP (always `200`, empty body). See
  `docs/REVERSING.md` §7.
- ~~Hardware UART access + memory dump.~~ Done: Pico `debugprobe` on J8 (pinout, baud, no-solder
  wiring in `docs/HARDWARE.md`); `ATSD` reads memory to the physical UART; `scripts/atsd_dump_uart.py`
  dumps over the console (~930 B/s). **Boot ROM is readable** at `0x10100000` and dumpable without SWD.
- Disassemble the SDK finite reconnect-count loop (`RECONNECTION FAILURE`) in the **app image**
  (rtw driver) — reached via dispatch/string tables, so no direct xrefs; the ROM dump confirms it
  is **not** in the boot ROM (ROM = boot + RF/PHY/HAL only). See `docs/REVERSING.md` §8.
- Find a flash read path (bootloader + config): not XIP-mapped at `0x98000000` at runtime → J7 `FW DOWNLOAD` or SWD.
- Confirm how the SDRAM region is loaded at boot (that appended bytes map at `0x30088000`).
- Bench-validate the bypass + OTA on real hardware before removing the flash guard.
