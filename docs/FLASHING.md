# Flashing & signature bypass (EXPERIMENTAL)

> Untested on RTL8195A hardware. Brick risk. Only on your own light, with UART recovery
> ready. The tools default to *dry-run*: real flashing is guarded off.

## Why a bypass is needed

Elgato signs each image with **Ed25519** over `SHA-512(header+payload)`, using their
**private key**. We only have the public key (verifies, doesn't forge). Since we edited the
bytes, the signature is invalid and the normal OTA rejects it with *"Firmware update
signature verification failed"*.

We don't break the crypto — we **neutralize whoever consults it**.

## The verifier

In the RE, the `PUT /elgato/firmware-update/data` handler (`FUN_3002830c`) calls:

```
iVar9 = FUN_3004a1b0(sha512_digest, 0x40, public_key, signature);
if (iVar9 == 0) { accept }  else { "signature verification failed" }
```

So **`FUN_3004a1b0` @ `0x3004a1b0`** is the verifier, returning `0` when valid.
First instruction (original): `push {r4,r5,r6,r7,lr}` = bytes `f0 b5 1f 46` (LE word `0x461fb5f0`).

Making it **always return 0** accepts any image:

```
movs r0, #0   ; 2000
bx   lr       ; 4770
```
→ bytes `00 20 70 47` = LE word `0x47702000`.

## The poke channel: `POST /elgato/uart`

The firmware exposes `/elgato/uart`, which injects AT commands into Realtek's internal
console. The relevant commands (confirmed in the firmware strings):

| command | effect |
|---|---|
| `ATSD=<addr>` | **read** 32 bits of memory (dump register) |
| `ATSE=<addr>[<value>]` | **write** 32 bits of memory (edit register) ← the poke |
| `ATSC` | `_AT_SYSTEM_CLEAR_OTA_SIGNATURE_` (touches the slot signature — investigate) |
| `ATSR` | `_AT_SYSTEM_RECOVER_OTA_SIGNATURE_` |

Because the app code runs from **SDRAM (writable)** at `0x30000000`, the verifier entry can
be rewritten at runtime.

## Procedure (when testing on the bench)

1. **Back up what the network exposes** and confirm compatibility:
   ```
   kl-tool probe  --host <ip>
   kl-tool backup --host <ip>
   ```
   (No firmware dump over the network; you already have the 1.0.3-222 image from the installer.)
2. **Read** the current word, so you can restore it:
   `POST /elgato/uart` body `ATSD=3004A1B0` → should match `0x461fb5f0`.
3. **Poke** the bypass:
   `POST /elgato/uart` body `ATSE=3004A1B0[47702000]`.
4. **Flash** the patched image over OTA: `prepare` → `data` (in blocks) → `execute`.
5. **Restore** the verifier afterwards (optional): `ATSE=3004A1B0[461FB5F0]`, or reboot —
   SDRAM is reloaded from flash on boot, so the poke is volatile (gone after a restart,
   which is good for safety and bad if you need it after an intermediate reboot).

`kl-tool bypass`/`flash` do steps 2–4 (dry-run by default).

## Honest uncertainties

- **`/elgato/uart` body format**: the exact wire format (raw text? JSON? framing?) was not
  confirmed on RTL8195A; `kl-tool` sends the AT line as the body and you adjust from the
  response.
- **Cache coherence**: writing code into SDRAM and executing it may need an I-cache flush;
  a reboot/stall between poke and OTA may be required.
- **Volatility**: the poke lives only until the next boot. The OTA must happen in the same
  session.
- **`ATSC`** may be an even simpler lever (clear the slot's signature check) — worth
  decompiling that handler before relying on the poke.

## Recovery (brick)

The board has a debug UART (LOGUART). With a 3V3 USB-serial adapter you reach the Realtek
bootloader and re-flash the factory image. Identify TX/RX/GND on the PCB before any flash.
This repository does **not** yet automate UART recovery.
