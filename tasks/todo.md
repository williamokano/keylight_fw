# Port `recover_symbols.py` → Rust (strangler / differential)

## Scope decision
- **Port:** `scripts/recover_symbols.py` only — pure, deterministic, synergizes with
  `kl-patcher/src/thumb.rs`. Delete the Python once Rust reaches byte-for-byte parity.
- **Keep in Python (not worth it):** `validate/emulate.py`, `emulator/rehost.py`,
  `emulator/rehost_full.py` — Unicorn-backed; the Rust `unicorn-engine` crate is a thin FFI
  over the same C lib, so porting buys no behavioral gain and inherits a native dep.
- **Defer:** `scripts/atsd_dump*.py`, `scripts/uart-capture.py` — hardware I/O, not
  differential-testable; `kl-tool` already covers the ground.

## Plan
- [ ] 1. Add pure Thumb decoders to `crates/kl-patcher/src/thumb.rs`:
      `adr_w`, `adr_t1`, `ldr_lit_t1`, `ldr_lit_t2`, `movw_movt` — each takes the halfword(s)
      and returns the loaded target. Unit tests with hand-encoded instructions (ground truth).
- [ ] 2. New module `crates/kl-patcher/src/symbols.rs` — the orchestration, as pure fns:
      - `regions_from_firmware(data) -> Vec<(u32, Vec<u8>)>` (RTKWin split, reuse elgato.rs facts)
      - `find_names(regions) -> BTreeMap<u32,String>` (IDENT + LOOKS_LIKE_FUNC, regexes verbatim)
      - `ref_target(image, addr, &names) -> Option<(u32, usize)>`
      - `prologue_before(image, addr, limit) -> Option<u32>`
      - `recover(regions, limit) -> Symbols { resolved, ambiguous }`
- [ ] 3. Wire `Cmd::Symbols { firmware, region, json, limit }` into `main.rs`; same stdout
      summary + JSON file shape as the Python (keys `resolved`/`ambiguous`, `{:#010x}` addrs,
      sorted, 2-space indent, trailing newline).
- [ ] 4. CI-runnable unit tests: synthetic Thumb blobs with known name-loads (no firmware
      needed) asserting exact recovered names. Covers each instruction form + ambiguous case.
- [ ] 5. Differential harness `scripts/diff_symbols.sh` (local-only, needs the real `.bin`):
      run Python + `cargo run -p kl-patcher -- symbols` on the same firmware, compare the
      **parsed** JSON (semantic equality — robust to serializer whitespace). Document in AGENTS.md.
- [ ] 6. Prove parity on `firmware/Firmware_Key_Light.bin` locally. Only then:
- [ ] 7. Delete `scripts/recover_symbols.py`; update references (AGENTS.md "Ghidra-free port",
      REVERSING.md, any `scripts/symbols.json` provenance note) to point at the Rust subcommand.
- [ ] 8. `cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`.

## Notes
- Parity check compares parsed structures, not raw bytes — formatting drift (serde_json vs
  Python `json.dumps`) must not cause false failures. If we want a *drop-in* file we can also
  match formatting, but semantic equality is the real contract.
- Regexes must be replicated exactly (`regex` crate); the `[a-z][a-z0-9]*_...` lower-snake arm
  and the prefix list are load-bearing for which strings count as names.

## Review (done)
- All 8 steps complete. `recover_symbols.py` ported to `kl-patcher symbols` (new
  `symbols.rs` + 6 Thumb decoders in `thumb.rs`), Python oracle deleted.
- **Parity proven byte-for-byte** on the real `Firmware_Key_Light.bin`:
  - Rust output == live Python output (diff empty)
  - Rust output == committed `scripts/symbols.json` (142 resolved, 40 ambiguous)
  - `scripts/diff_symbols.sh` passes against both the committed golden and a live oracle.
- Gates: `cargo fmt --all --check` OK; `cargo clippy --all-targets -- -D warnings` clean;
  `cargo test` = 23 + 6 passed (8 new tests: 3 Thumb decoder, 5 symbols incl. JSON shape).
- Added dep: `regex` (host-only; firmware stub untouched). JSON hand-written to byte-match
  `json.dumps(indent=2)` — no `serde_json` needed.
- Docs reconciled: README, REVERSING §6, EMULATION, CHANGELOG now point at the subcommand.
- Left in Python by design: the 3 Unicorn files (not worth the native-dep churn) and the
  serial/HTTP dump scripts (not differential-testable; `kl-tool` already covers them).

## PR review pass (4 agents) — applied
- code-reviewer: no ≥80-confidence bugs; port confirmed faithful.
- silent-failure-hunter: (1) u32 overflow on file-controlled load addr → fixed: `Image`
  now addresses in u64, scan uses `checked_add`, `cmd_symbols` bails on a region past the
  32-bit space; (2) MOVW arm fragility → fixed: 2nd-halfword read moved inside the opcode
  guard; (3) `json_string` control chars → fixed: full escaping + documented ASCII invariant;
  (4) `diff_symbols.sh` misreporting a missing oracle → fixed: guarded, exit 2.
- comment-analyzer: "byte-for-byte via the script" overclaim → fixed: the harness now
  *asserts* byte-identity (`cmp`) with a semantic classifier on failure; docs/comments reworded
  to credit the committed golden (and optional live Python). keystone provenance made
  reproducible; `to_json` ASCII precondition documented.
- pr-test-analyzer: added CI-runnable `recover`-level tests for every load form (LDR-lit
  T1/T2, ADR.W, ADR T1), the `push.w` prologue (+negative), `regions_from_firmware` (happy +
  3 error paths), the snake_case name arm, the IDENT 5-char floor, and `parse_u32_auto`.
- Gates after fixes: fmt/clippy clean; 33 + 6 tests pass; `diff_symbols.sh` byte-identical
  (142/40) against both the golden and a live Python oracle; overflow guard errors cleanly.

## Not done (out of scope / not worth it)
- Folding `atsd_dump*.py` / `uart-capture.py` into `kl-tool` — deferred; no parity safety.
- Porting the Unicorn validators — deliberately skipped.

