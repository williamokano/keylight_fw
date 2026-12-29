# Status & notes

Living checklist. For the full picture see `README.md` and `docs/`.

## Done
- [x] Locate & identify the firmware (board 53, 1.0.3-222, RTKWin, RTL8195A / Cortex-M3).
- [x] Recover the memory map: SRAM `0x10006000` (Section 0) + SDRAM `0x30000000` (app).
- [x] Root-cause the bug: one-shot reconnect timer in `HomeKitJobManager_Loop`
      (`FUN_300003ae`); `FUN_30000346` disables it; only a disconnect event re-arms.
- [x] **Complete fix**: Rust stub (`firmware-fix/`) reads the lwip netif IP
      (`*(*0x300010ac + 4)`), re-arms while down, disables when connected. No placeholder.
- [x] Patcher: inspect / patch (nop-disable, detour, with KLFX marker check) / verify.
- [x] Network tool: `probe` (tested on the real light), backup, bypass/flash (dry-run).
- [x] Emulation validator (Unicorn) proving both branches against the real stub.
- [x] **Re-hosting harness** (`emulator/`): runs the real firmware timer code, reproduces the
      one-shot bug on the original image and validates the fix on the patched image.
- [x] `kl-tool dump` (ATSD over HTTP) — EXPERIMENTAL; confirmed on HW that /elgato/uart has no
      HTTP return channel (reads come back empty), so memory read-back needs UART/SWD.
- [x] `kl-tool provision` (switch Wi-Fi via the setup-page AES scheme) — PROVEN on hardware
      (HTTP 200, reboot, rejoined on the new SSID). PUT works in-place (no setup/AP mode).
- [x] `kl-tool watch` (reachability transitions) for the AP-toggle hardware bug test; runs
      forever with `--minutes 0`, UTC-stamped + hourly heartbeat.
- [x] `kl-tool selftest` (regression probe of all endpoints) + `kl-tool disconnect` (ATWD
      force-disconnect, real-hardware fix validator). docs/RUNBOOK.md added.
- [x] Signature verifier `FUN_3004a1b0` + HTTP bypass path (`/elgato/uart` + `ATSE`).
      ATSE syntax corrected to `ATSE=<addr>,<value>` (comma), Mini-proven.
- [x] **Symbol recovery** (`scripts/recover_symbols.py` + `scripts/symbols.json`): 142
      functions named from the firmware's own trace strings (incl. `wifi_autoreconnect`,
      `reconnect_timer`, `ElgatoHTTPD`, `IntFirmwareSignatureVerify`).
- [x] **Offline signature check** (`kl-patcher signature`): Ed25519 over
      `SHA-512(header[0:64] ‖ payload)`, Elgato slot-2 key. Original VALID, patched INVALID.
- [x] Confirmed `/elgato/uart` behaviour live: body is raw `NAME=args`; always `HTTP 200`
      with an empty body (AT output only on the physical UART); `GET`→404; `Origin`→403.
- [x] Docs (ARCHITECTURE, FLASHING, REVERSING, HARDWARE) + illustrated lesson (docs/lesson).
- [x] CI (GitHub Actions): fmt, clippy, test, build, stub build, emulation.
- [x] **Docker image on GHCR** (`ghcr.io/williamokano/kl-tool`, amd64+arm64) to run `watch`
      on an always-on host; compose file included.

## Open (hardware-only; needs the bench + UART recovery)
- [ ] Phase-2 full-system re-host (virtual light reachable by curl): needs the Realtek ROM
      (SWD/chip-off dump) + peripheral models + lwip↔TAP (Renode / HALucinator-style).
- [ ] Confirm the SDRAM region is loaded at boot (appended bytes map at `0x30088000`).
- [ ] Bench-validate the bypass + OTA before removing the flash guard.
- [ ] Capture the field bug on the UART over days (the "never reconnects" trigger is still
      not reproduced; see SUMMARY.md and docs/CASE-STUDY.md).

## Software follow-ups (done 2026-12-27)
- [x] `kl-tool` light control: `status`/`on`/`off`/`brightness`/`temperature`/`identify`
      (partial `PUT /elgato/lights`); tested live, state restored.
- [x] Examined the SDK auto-reconnect path (docs/REVERSING.md §8): `wifi_autoreconnect` is a
      registration shim; `RECONNECTION FAILURE` is in the SDK's disconnect-reason logging; the
      finite retry-count loop has no ref in the image → it lives in the **boot ROM**, so the
      app-vs-driver question needs the ROM (SWD), not more static work.
- [x] Probed for an HTTP read channel (docs/REVERSING.md §9): accessory-info is built field by
      field (no redirectable format pointer) → none found, matching the Mini's Path 2.
- [x] Bumped CI actions off the deprecated Node 20 runtime.

## Correction (2026-12-27)
- There is **no working network-side mitigation**: the light runs on an ordinary WPA2-AES
  2.4 GHz network (Nabucodonosor, no PMF/band-steering) and the bug happens there. Earlier
  "dedicated SSID removes the triggering class" claims were wrong and have been corrected
  across README/docs/SUMMARY; see `tasks/lessons.md`.

## Invariants (per-build — see docs/ARCHITECTURE.md)
patch site `0x30000434` (payload `0x22F94`, `ff f7 87 ff`) · stub base `0x30088000` ·
netif global `0x300010ac` (IPv4 at `+4`) · verifier `0x3004a1b0` (entry `f0 b5 1f 46`) ·
payload SHA-256 `f681b4…3ff62`.
