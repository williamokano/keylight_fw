# Status & notes

Living checklist. For the full picture see `README.md` and `docs/`.

## Done
- [x] Locate & identify the firmware (board 53, 1.0.3-222, RTKWin, RTL8195A / Cortex-M3).
- [x] Recover the memory map: SRAM `0x10006000` (Section 0) + SDRAM `0x30000000` (app).
- [x] Root-cause the bug: one-shot reconnect timer in `HomeKitJobManager_Loop`
      (`FUN_300003ae`); `FUN_30000346` disables it; only a disconnect event re-arms.
- [x] Write the fix stub in Rust (`firmware-fix/`, thumbv7m, no_std).
- [x] Patcher: inspect / patch (nop-disable, detour) / verify — tested on the real `.bin`.
- [x] Network tool: `probe` (tested on the real light), backup, bypass/flash (dry-run).
- [x] Emulation validator (Unicorn) proving both branches of the fix logic.
- [x] Find the signature verifier `FUN_3004a1b0` and the HTTP bypass path (`/elgato/uart` + `ATSE`).
- [x] Docs (ARCHITECTURE, FLASHING, REVERSING) + illustrated lesson (docs/lesson).
- [x] CI (GitHub Actions): fmt, clippy, test, build, stub build, emulation.

## Open
- [ ] Locate the link-status function for `ADDR_WIFI_IS_CONNECTED` (makes the detour the
      full correct fix; until then the stub is a safe passthrough).
- [ ] Confirm the `POST /elgato/uart` body format on RTL8195A and what `ATSC` does.
- [ ] Confirm how the SDRAM region is loaded at boot (that appended bytes map at `0x30088000`).
- [ ] Bench-validate the bypass + OTA with UART recovery before removing the flash guard.

## Invariants (per-build — see docs/ARCHITECTURE.md)
patch site `0x30000434` (payload `0x22F94`, `ff f7 87 ff`) · stub base `0x30088000` ·
verifier `0x3004a1b0` (entry `f0 b5 1f 46`) · payload SHA-256 `f681b4…3ff62`.
