# Flashing & signature bypass (EXPERIMENTAL)

> Untested on RTL8195A hardware. Brick risk. Only on your own light, with a **proven**
> recovery path ready (see `docs/RECOVERY.md`). The tools default to *dry-run*: real flashing
> is guarded off.

## Why a bypass is (sometimes) needed

Elgato signs each image with **Ed25519** over `SHA-512(header[0:0x40] ‖ payload)`, using their
**private key**. We only have the public key (verifies, can't forge). Our patch edits the
payload (the `bl` at `0x30000434` + the appended stub), so the hash changes and the signature
no longer matches — `kl-patcher inspect` on the patched image reports **signature INVALID**
(the original reports VALID). We don't break the crypto — we **neutralize whoever consults it**,
*or* we use an install path that never consults it (see "Two ways to install").

## What the OTA actually validates (confirmed by decompilation)

The `PUT /elgato/firmware-update/data` handler (`FUN_3002830c`) runs, in order:

1. **Header-field check** — `FUN_30027996` (`IntFirmwareSignatureVerify`, logged as *"signature
   check (header only)"*): verifies `magic == 0xce`, **board `0x35` = 53**, the literal
   `"Elgato Firmware…"` string, and the version. **No key, no content hash** — just header
   fields, which the patcher preserves. On failure: *"Firmware update header invalid"*.
2. **`SHA-512(header[0:0x40] ‖ payload)`** — streamed as each OTA chunk arrives
   (`sha512 init/update/final` via SRAM thunks), while `dxOTA_WriteWithVerify` (`FUN_300424ea`)
   writes each chunk to flash (its "verify" is a flash write-back check, **not** an image checksum).
3. **Ed25519 verify** — `FUN_3004a1b0(digest, 0x40, slot2_pubkey, signature)`. `0` = valid.
   On failure: *"Firmware update signature verification failed"* (code 104).

`execute` (`FUN_30028508`) then calls `dxOTA_SetBootAddress` (`FUN_30042618`) to move the boot
marker to the new slot.

**There is no separate content checksum.** The *only* content-integrity gate is the Ed25519
signature. So nothing needs to be "recomputed" — either the signature is bypassed (OTA path) or
not consulted at all (uartburn path). The header fields must stay valid either way.

## Where the validation lives — and why that matters

| Check | Code location | Mutable? |
|---|---|---|
| OTA header check + Ed25519 (`FUN_30027996`, `FUN_3004a1b0`) | **firmware** — SDRAM `Image3` (`0x30…`), SHA-512 primitives in SRAM `Image2` (`0x100…`) | **yes** (RAM, loaded from flash) → **patchable at runtime** |
| Boot: validate `Image1` | **mask ROM** (`0x1010…`) | no (silicon) — but we don't modify `Image1` |
| Boot: validate `Image2` (`Img2 Sign: RTKWin`) | **bootloader `Image1`** (in flash; not dumped) | a **magic/marker** check, not the Ed25519 |

The OTA signature check is entirely in **writable firmware we dumped** — that is exactly why
the RAM bypass works. At **boot** there is no Ed25519 check: the ROM validates `Image1`, and
`Image1` gates `Image2` by the `RTKWin` magic (intact in a patched image). Secure boot /
flash-encryption are eFuse-controlled and appear **absent on this chip generation** — confirm
non-destructively with the console `efuse_get` command before flashing.

## The verifier & the bypass poke

`FUN_3004a1b0` @ `0x3004a1b0` returns `0` when valid. First instruction (original):
`push {r4,r5,r6,r7,lr}` = bytes `f0 b5 1f 46` (LE word `0x461fb5f0` — confirmed live via `ATSD`).

Make it **always return 0**:
```
movs r0, #0   ; 2000
bx   lr       ; 4770
```
→ bytes `00 20 70 47` = LE word `0x47702000`.

## The poke channel: `POST /elgato/uart` (confirmed on hardware)

Body is raw text `NAME=args`, split at the first `=`. Output appears **only on the physical
UART** (HTTP always returns `200`, empty body — see `docs/HARDWARE.md` / `docs/REVERSING.md` §7).

| command | effect |
|---|---|
| `ATSD=<hex-addr>` | **read** memory — prints **4 words (16 bytes)** to LOGUART |
| `ATSE=<hex-addr>,<hex-value>` | **write** 32 bits (comma, two parts) ← the poke |
| `ATSC` | `_AT_SYSTEM_CLEAR_OTA_SIGNATURE_` (clears the OTA signature marker) |
| `ATSR` | `_AT_SYSTEM_RECOVER_OTA_SIGNATURE_` |

## Two ways to install the patched image

| | **OTA** (HTTP firmware-update) | **uartburn** (raw flash write) |
|---|---|---|
| Ed25519 checked? | yes (runs `FUN_3004a1b0`) | **no** — writes flash directly, never runs the app handler |
| Signature bypass needed? | **yes** (`ATSE` the verifier, one-time, volatile) | **no** |
| Image format | `kl-patcher`'s OTA app image (Image2+Image3) | a **full-flash** image = dumped flash with Image2/Image3 replaced by the patched app |
| Also the recovery writer? | no | **yes** (see `docs/RECOVERY.md`) |

Both require: no secure-boot eFuse (confirm `efuse_get`) and the `RTKWin` magic intact (the
patcher preserves it). The uartburn path needs no bypass but more image prep; the OTA path takes
the patched `.bin` directly but needs the one-time RAM bypass.

## Procedure — OTA path (bench, dry-run by default)

1. Confirm compatibility: `kl-tool probe --host <ip>` (and `backup` what the API exposes).
2. **Read** the verifier word so you can restore it:
   `POST /elgato/uart` body `ATSD=3004A1B0` → should read `461FB5F0` (on the UART).
3. **Poke** the bypass: `POST /elgato/uart` body `ATSE=3004A1B0,47702000`.
4. **Flash** over OTA: `prepare` → `data` (in blocks) → `execute`.
5. The poke is **volatile** (SDRAM reloads from flash on boot), so the OTA must happen in the
   same session; after a successful flash + reboot the patched image runs on its own.

`kl-tool bypass`/`flash` do steps 2–4 (dry-run by default).

## Rollback / recovery

**Flashing the original back always passes validation** (it is correctly signed) — or via
uartburn just write the untouched full-flash **dump** back. Prove the recovery path
**non-destructively first** (enter uartburn → dump + verify → identity write-back) per
`docs/RECOVERY.md` before any risky write. The ROM download mode is immutable silicon, so a bad
flash is recoverable, not fatal — provided recovery was proven first.

## Honest uncertainties (remaining)

- **Boot-time `Image2`→`Image3` load path** is in the bootloader (`Image1`, in flash, not yet
  dumped). All evidence says it's a magic/marker check (no content checksum), but the flash dump
  would confirm it directly.
- **Cache coherence**: a reboot/stall between the poke and the OTA may be needed if the write
  path touches cached regions.
- **The bypass + OTA remain untested on hardware.** Do not remove the flash guards until the
  bypass and recovery are validated on the bench.
