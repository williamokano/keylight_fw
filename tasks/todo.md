# Tasks — port Mini-RE techniques

## 1. Symbol recovery (trace-string → function names)
- [ ] Tool that maps the firmware's own `[%s: ...]` trace-name strings to the
      functions that load them (ghidra_symbols.py technique), Capstone-based,
      on the SDRAM app region @ 0x30000000.
- [ ] Emit a names map (JSON + table); commit tool + output.
- [ ] Verify a few known names land on sensible functions.

## 2. Fix ATSE syntax in `bypass`
- [ ] Change `ATSE=ADDR[VALUE]` → `ATSE=ADDR,VALUE` (comma, two parts), per
      the Mini's hardware-proven syntax. Same for the ATSD confirm line if needed.
- [ ] Note the remaining uncertainty (still unverified on our HW) in code/docs.

## 3. Real Ed25519 signature verification
- [ ] Add signature verification against the public slot-2 key
      (SHA-512 over header[0:64] ‖ payload, Ed25519 verify of bytes[64:128]).
- [ ] Wire into kl-patcher (new subcommand or extend verify).
- [ ] Prove: original verifies VALID, patched verifies INVALID.

## Review

- **#1 Symbol recovery** — `scripts/recover_symbols.py` + committed `scripts/symbols.json`.
  Reads the two code regions straight from the `.bin` (`--firmware`); handles `addw`/`subw`,
  `adr`, pool `ldr`, and `movw`/`movt`. Recovers **142** functions on 1.0.3-222, incl.
  `wifi_autoreconnect`, `reconnect_timer`, `ElgatoHTTPD`, the HTTP/OTA/pairing handlers.
- **#2 ATSE syntax** — `bypass` now sends `ATSE=<addr>,<value>` (comma, Mini-proven) and the
  messaging reflects that `/elgato/uart` always returns an empty body (write can't be
  confirmed over HTTP). Still unverified on our hardware; noted in code.
- **#3 Signature verification** — `kl-patcher signature <bin>` + a line in `inspect`.
  Ed25519 over `SHA-512(header[0:64] ‖ payload)` with Elgato's public slot-2 key. Proven:
  original VALID, patched INVALID. 3 CI-safe unit tests added.
- Gates: `cargo fmt --check`, `clippy -D warnings`, `cargo test --workspace` (7 tests) pass.
- Docs: README usage, `docs/REVERSING.md` §6–7, and the resolved AGENTS open-work item.
