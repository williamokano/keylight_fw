# Changelog

All notable changes to this project are documented here.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and the project aims to follow [Semantic Versioning](https://semver.org/).

Releases are cut by pushing a `vX.Y.Z` tag. The GitHub Release notes are taken
verbatim from the matching section below, so write each entry for a human reader:
describe the feature and why it matters — not the merge commits.

## [Unreleased]

## [0.2.1] - 2026-12-30

### Fixed
- Release workflow: build both Apple targets (`x86_64-apple-darwin` and
  `aarch64-apple-darwin`) on a single macOS runner (`max-parallel: 1`), so a
  release no longer needs two macOS runners at once. In 0.2.0 the second macOS job
  timed out ("job was not acquired by Runner of type hosted") and the
  `aarch64-apple-darwin` binary was missing from the release.

## [0.2.0] - 2026-12-30

### Added
- **Hardware access + on-device memory dump, no soldering.** A Raspberry Pi Pico
  running `debugprobe` reads the Key Light's LOGUART (J8) and drives its AT
  console. The `ATSD` command dumps memory to the UART, so `scripts/atsd_dump_uart.py`
  (console, ~930 B/s) and `scripts/atsd_dump.py` (HTTP command channel) can pull
  arbitrary regions — **including the on-die boot ROM** (`0x10100000`, ~320 KB),
  which the firmware image does not contain and which was previously reachable only
  over SWD. Full wiring, pinout (J8: RX/TX/GND), dual baud (38400 boot / 115200
  app), the solderless connection method, and the confirmed live memory map are
  documented in `docs/HARDWARE.md`; findings in `docs/REVERSING.md` §7–8. Dumps and
  UART logs contain device secrets (SSID/PSK, MAC) and are kept out of the repo.
- Whole-memory emulation (`emulator/rehost_full.py`), no-clip flash recovery
  procedure (`docs/RECOVERY.md`), and the decompiled OTA validation chain + the
  ROM-vs-firmware split (`docs/FLASHING.md`): the reconnect root cause is confirmed
  in decompiled C, and the fix is validated running the real ROM/SRAM primitives.
- `kl-tool` light control (no HomeKit pairing): `status`, `on`, `off`,
  `brightness <0–100>`, `temperature <143–344 mired>`, `identify`. Setters send a
  partial `PUT /elgato/lights` the firmware merges, and print the new state
  (temperature also shown in approximate Kelvin).
- Docker `HEALTHCHECK`: the container is reported unhealthy when a mounted log
  dir (`LOG_PATH`, default `/logs`) is not writable by the user the tool runs as
  — so a misconfigured volume surfaces instead of silently losing logs. It does
  **not** probe the light: the light going offline is what we are here to observe,
  not a container fault. With no log dir mounted the container is healthy.

### Changed
- **Symbol recovery is now a Rust subcommand**, `kl-patcher symbols`, replacing
  `scripts/recover_symbols.py` (removed). A strangler-fig / differential rewrite
  that reuses the crate's Thumb decoders: the Python oracle was retired only after
  the Rust output was proven **byte-identical** on the real firmware (142 resolved,
  40 ambiguous). `scripts/diff_symbols.sh` asserts that byte-identity against the
  committed golden `scripts/symbols.json` (and, optionally, a checked-out copy of
  the original Python). The emulation validators and dump scripts stay in Python.
- Docker image is now NAS-friendly, the LinuxServer.io way: the entrypoint, when
  started as root, **chowns the mounted data dirs** (`/logs`, `/data`, plus any in
  `$CHOWN_PATHS`) to `PUID:PGID` and then drops to that user (default `1000:1000`)
  to run the command. So a `tee`'d log or a `backup`/`dump` output lands owned by
  your own user, and it works even when Docker/Portainer auto-creates the bind
  mount as `root` — no manual `chown` on the host. A plain `--user 1001:100` is
  honoured too (it skips the chown, so that dir must already be writable). Because
  the command runs after the privilege drop, pass the whole command including the
  `kl-tool` binary (e.g. `kl-tool watch --minutes 0`).
- CI: bumped the GitHub Actions off the deprecated Node 20 runtime
  (`actions/checkout@v5`, `actions/cache@v6`, `docker/*` v4/v6/v7).

## [0.1.0] - 2026-12-27

First release of the Key Light reconnect-fix toolkit. It reverse-engineers the
Elgato Key Light (MK.1 — board 53, firmware 1.0.3-222, Realtek RTL8195A) and
gives you host tools to inspect it, talk to it over the network, and
(experimentally) repair the firmware that makes it drop off Wi-Fi.

### The fix
- A `no_std` Thumb-2 stub (`firmware-fix/`) that addresses the root cause: the
  app's reconnect timer is one-shot and disables itself after a single attempt,
  so the light never comes back until a power cycle. The stub re-arms the timer
  while the link is down and stands down once the lwip netif reports an IP — no
  placeholder addresses, the real netif is read at `*(*0x300010ac + 4)`.
- Proven in emulation: a Unicorn re-host runs the *real* firmware timer code,
  reproduces the one-shot bug on the stock image, and shows the patch recovering.

### `kl-patcher` — the firmware tool
- `inspect` — identify a `.bin`, confirm it is the exact supported build by
  SHA-256, and now also report Ed25519 signature validity.
- `patch` — apply the fix as `nop-disable` (no new code) or `detour` (append the
  stub and redirect the call), fixing up the Elgato header.
- `verify` — confirm a patched image differs from the original only where intended.
- `signature` — verify the Ed25519 signature offline against Elgato's public
  slot-2 key (`SHA-512(header[0:64] ‖ payload)`): genuine images read VALID,
  patched images read INVALID.

### `kl-tool` — the network tool (HTTP on port 9123, no pairing needed)
- `probe` — read model/board/firmware and assess fix compatibility.
- `backup` — save the light's info/settings/Wi-Fi state as JSON.
- `selftest` — regression-probe every endpoint; optional brightness round-trip.
- `watch` — log reachability transitions to catch a drop that never recovers;
  `--minutes 0` runs forever with a UTC timestamp and an hourly heartbeat, so it
  can live in a container on an always-on host.
- `disconnect` — force a Wi-Fi drop (`ATWD`) and watch whether the light recovers.
- `provision` — switch the light to another Wi-Fi network the way the setup page
  does (AES-128-CBC, key derived from accessory-info; the key derivation is verified by a
  unit test). A configured light may accept it in place or require setup/AP mode.
- `bypass` / `flash` — the experimental signature-bypass and OTA path, dry-run by
  default, with the flashing guard intact. The `bypass` command uses the
  hardware-proven `ATSE=<addr>,<value>` form.
- `dump` — document the `ATSD`-over-HTTP memory-read attempt (see below).

### Reverse engineering
- `scripts/recover_symbols.py` — recover function names from the firmware's own
  trace strings; names **142** functions on 1.0.3-222 (including
  `wifi_autoreconnect`, `reconnect_timer`, `ElgatoHTTPD`, the HTTP/OTA/pairing
  handlers and `IntFirmwareSignatureVerify`). The map is committed as
  `scripts/symbols.json`.
- Confirmed live that `POST /elgato/uart` always answers `HTTP 200` with an empty
  body — AT output goes to the physical UART only, so there is **no memory
  read-back channel over HTTP** (`GET` → 404, an `Origin` header → 403). The body
  format is raw `NAME=args`.
- Full write-ups in `docs/` (ARCHITECTURE, REVERSING, FLASHING, HARDWARE,
  CASE-STUDY) and an illustrated lesson.

### Packaging & CI
- Multi-arch Docker image (amd64 + arm64) published to
  `ghcr.io/williamokano/kl-tool` — a ~15 MB static binary, ideal for running
  `watch` on a NAS or home server (`docker-compose.yml` included).
- GitHub Actions: fmt, clippy, tests, workspace build, the `thumbv7m` stub build,
  and the emulation validator.

[Unreleased]: https://github.com/williamokano/keylight_fw/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/williamokano/keylight_fw/releases/tag/v0.1.0
