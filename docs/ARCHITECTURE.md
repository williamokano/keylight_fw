# Architecture & technical notes

End-to-end view of what happens here: from the official `.bin` to the fixed light.

```
Firmware_Key_Light.bin ──inspect──► is it build 1.0.3-222? (SHA-256)
        │                                   │ yes
        ▼                                   ▼
  firmware-fix/ (Rust no_std) ──objcopy──► stub.bin ──┐
                                                       ▼
                                   kl-patcher patch (detour)
                                   • extend the image (pad + stub @ 0x30088000)
                                   • redirect the BL at 0x30000434 to the stub
                                   • fix payload_size in the header
                                                       │
                                                       ▼
                                          out/keylight-patched.bin
                                (Ed25519 signature now invalid)
                                        │                      │
                 validate/emulate.py ◄──┘                      ▼
                 (Unicorn: proves the logic)      kl-tool bypass + flash (HTTP)
                                                  • ATSE poke on the verifier
                                                  • OTA prepare/data/execute
```

## The bug (technical summary)

`HomeKitJobManager_Loop` (`FUN_300003ae`, SDRAM `0x30000000`) has a reconnect timer
described by `struct { u32 start; u32 interval; u32 enabled }`:

- **fire** (`FUN_3000034e`): `enabled==1 && (now - start) > interval`.
- after firing, the loop calls `FUN_30000346(timer)` = `memset(timer,0,0xC)` → clears the
  `enabled` field → **one-shot**.
- re-arm (`FUN_30000380`): `start=now; interval=iv; enabled=1`, done **only** when a job
  `0x1b` with `datalen==4` arrives (from the disconnect event).

The attempt's own result (`FUN_300000be(0x1b, result, 0, 0)`, `datalen==0`) does **not**
re-arm. So one drop schedules at most one attempt; if it fails, the light stays offline
until a power cycle.

## The fix

We change the target of the `bl` at `0x30000434` (which called `FUN_30000346`, disable) to
our `reconnect_followup`, appended at `0x30088000`. It reads the link state directly from the
lwip netif — `netif = *(u32*)0x300010ac; connected = netif != 0 && *(u32*)(netif + 4) != 0`
(the IPv4 address, non-zero once associated and DHCP-done) — then re-arms the timer while
down and disables it once connected. Because the site is already a *call*, there is no cave
and no jump-back: only the `BL` target changes (4 bytes) and the image grows by ~72 bytes.

## Components

### `firmware-fix/` — the stub (Rust `no_std`, Thumb-2)
- `src/main.rs`: `reconnect_followup(timer)`. Calls firmware functions by absolute address
  (`| 1` for the Thumb bit). No libc/SDK linked.
- `link.x`: places `.text` at `0x30088000`.
- `.cargo/config.toml`: target `thumbv7m-none-eabi`.
- carries a `KLFX` marker so the patcher can confirm the real fix was appended.
- extraction: `llvm-objcopy -O binary` → `stub.bin`.

### `crates/kl-patcher/` — the patcher (host)
- `elgato.rs`: 128-byte header parse, `Target` (board 53, 1.0.3-222, offsets, SHA-256),
  `inspect()`.
- `thumb.rs`: `encode_bl`/`decode_bl` (T1) and `NOP16`, with round-trip tests against the
  real firmware bytes.
- `main.rs`: subcommands `inspect`, `patch` (`nop-disable`|`detour`), `verify`.
- geography fixed by RE: SDRAM at `0x30000000` starts at payload offset `0x22B60`; patch
  site at `0x22F94` (addr `0x30000434`); stub at `0x30088000`.

### `crates/kl-tool/` — network (host)
- `http.rs`: minimal HTTP over TCP (the light serves plain HTTP on :9123; handles keep-alive
  by reading to EOF/timeout and honoring `Content-Length`).
- `main.rs`: `probe` (reads `/elgato/accessory-info`, decides compatibility), `backup`,
  `bypass` (poke the verifier — dry-run), `flash` (OTA — dry-run/guarded).

### `validate/` — emulation
- `emulate.py`: Unicorn loads the real stub, fakes the timer helpers and sets up the netif
  global for both link states, checking both branches (down → `ARM_TIMER`; up → `DISABLE`).

### `scripts/` — RE (Ghidra headless)
- `recon_decomp.java`, `decomp_addrs.java`, `dump_asm.java`: used with `ARM:LE:32:Cortex` +
  the Aggressive Instruction Finder. See `docs/REVERSING.md`.

## Invariants (don't break without redoing the RE)

| constant | value | where |
|---|---|---|
| board type | 53 | `elgato.rs` / `kl-tool` |
| target build | 1.0.3-222 | same |
| payload SHA-256 | `f681b4…3ff62` | `elgato.rs` |
| SDRAM base | `0x30000000` (offset `0x22B60`) | `elgato.rs` |
| patch site | `0x30000434` (payload `0x22F94`), bytes `ff f7 87 ff` | `elgato.rs` |
| stub base | `0x30088000` | `link.x` + `elgato.rs` |
| netif pointer global | `0x300010ac` (IPv4 at `+4`) | `firmware-fix/src/main.rs` |
| verifier | `FUN_3004a1b0` @ `0x3004a1b0`, entry `f0 b5 1f 46` | `kl-tool` / `docs/FLASHING.md` |

These addresses are **per-build**. For another firmware version, redo the RE.

## Open items

- ~~`POST /elgato/uart` body format on RTL8195A and the semantics of `ATSC`~~ — **resolved**: body
  is raw `NAME=args`; `ATSE=<addr>,<value>` writes, `ATSC` clears the OTA signature marker. See
  `docs/REVERSING.md` §7.
- Confirm SDRAM region loading at boot (that appended bytes map at `0x30088000`) on real HW.
- Validate the OTA wire framing (`?offset=N`, 202/200) on hardware — currently RE-inferred.
