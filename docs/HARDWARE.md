# Hardware access — UART capture + memory dump (Raspberry Pi Pico)

This is the **confirmed, working** process for getting serial logs out of an Elgato Key Light
MK.1 and dumping its memory — **including the on-die boot ROM** — using nothing but a
Raspberry Pi Pico and jumper wires. No soldering, no SWD required for the memory dump.

Verified on a real unit (2026-12-28): board `DK-9169 V1.0`, Realtek **RTL8711AM** module
(RTL8195A family, Cortex-M3), flash **MXIC MX25L3233F** (4 MB SOIC-8), firmware `1.0.3.222`.

> **All signals are 3.3 V. Never put 5 V on these pins.** Find GND first (continuity to a known
> ground), connect GND before anything else, and never share the 3.3 V / 5 V power pins between
> boards — only GND and signal.

## Board headers

Three headers are relevant (silkscreen labels, right-side up):

| Header | What it is | Use |
|---|---|---|
| **J8** (`UART`) | LOGUART console | logs + the `ATSD` memory dump (this doc) |
| **J7** (`FW DOWNLOAD`) | ROM UART download mode | flash read/write (alternative route) |
| **J6 / DEBUG** (2×5) | SWD/JTAG | **unresponsive on this unit** (Part 4); recovery is via a SOIC-8 clip (`docs/RECOVERY.md`) |

They are **through-holes**, not pads. You do not need to solder — a male jumper pin wedged
against the plated wall of the hole and taped down makes a good enough contact (see below).

## Part 0 — Flash the Pico as a debug probe

One Pico covers both the UART and (optionally) SWD.

1. Download the official **`debugprobe`** UF2. For an **original Pico (RP2040)** use
   `debugprobe_on_pico.uf2` (we used v2.3.1); for a Pico 2 use `debugprobe_on_pico2.uf2`;
   for the standalone Debug Probe hardware use `debugprobe.uf2`.
2. Hold **BOOTSEL**, plug in USB, release → it mounts as `RPI-RP2`.
3. Copy the UF2 onto that drive. It reboots and now enumerates as:
   - `2e8a:000c` CMSIS-DAP (SWD), **and**
   - a USB CDC serial port, typically **`/dev/ttyACM1`** (the UART bridge).

> A charge-only USB cable is the #1 failure here — the Pico draws power but never enumerates
> and no `RPI-RP2` drive appears. Use a known data cable; BOOTSEL mode mounting `RPI-RP2` is
> the definitive proof the cable+board work.

Confirm the serial path with a loopback (jumper Pico **GP4↔GP5**, then):
```bash
stty -F /dev/ttyACM1 115200 raw -echo -crtscts
( timeout 3 cat /dev/ttyACM1 & ); printf 'LOOPBACK-OK\r\n' > /dev/ttyACM1
```
Seeing `LOOPBACK-OK` come back proves the probe, USB bridge, baud and wiring are all good.
Remove the GP4↔GP5 jumper afterwards.

## Part 1 — Wire the UART (J8)

### Pinout (confirmed)

J8, left→right as the `UART`/`J8` silkscreen reads right-side up. The **square pad is pin 1
(leftmost)**:

| J8 hole | Signal |
|---|---|
| left (square) | **RX** (board input) |
| middle | **TX** (board output) |
| right | **GND** |

Identify on *your* unit before trusting the table:
- **GND**: multimeter continuity (beep) from the **`–` DC-input pad** (next to J2) to a J8 hole.
- **TX**: of the remaining two, the one that emits readable text at boot (see baud below). If
  your first guess is silent, swap to the other hole — listening is receive-only, nothing to
  damage.

### Wiring to the Pico

| Wire | Pico pin | J8 hole | Needed for |
|---|---|---|---|
| GND (black) | pin 8 (GND) | right (GND) | everything |
| RX in (yellow) | pin 7 (**GP5**) | middle (**TX**) | logs + reading dump output |
| TX out (green) | pin 6 (**GP4**) | left/square (**RX**) | sending `ATSD` on the console (fast dump) |

For **passive log capture** you only need GND + the yellow (TX→GP5) wire. Add the green
(GP4→RX) wire to drive the console directly (Part 3, fast path).

### Solderless connection (no iron needed)

Insert each male jumper pin and **push it toward one side of the hole** so it bites the plated
wall, then **tape it down at that angle** (Kapton ideal; any tape works) so the sideways
pressure is maintained. A pin sitting loose/straight in the hole will *not* make contact — this
was the cause of every "0 bytes captured" during bring-up. Give each wire a gentle tug test.

### Baud rates (there are two)

| Stage | Baud | What prints |
|---|---|---|
| Boot ROM + bootloader | **38400** | `<RTL8195A> ROM Version: 0.3`, Image1/Image2 load |
| Application (after `===== Enter Image 2 =====`) | **115200** | `[SYSDBG]...`, `RTL8195A[Driver]:`, HTTP server, Wi-Fi |

The app switches LOGUART to 115200, so a capture fixed at 38400 turns to garbage right after
`Enter Image 2`. **Capture runtime/Wi-Fi behaviour at 115200.** The reconnect bug is a hang
(the light does *not* reboot), so it is observed at 115200.

## Part 2 — Passive log capture (watch for the bug)

```bash
stty -F /dev/ttyACM1 115200 raw -echo -crtscts
cat /dev/ttyACM1 >> uart.log          # plain cat is the most reliable logger
# in parallel, log reachability with timestamps:
cargo run -p kl-tool -- watch --host <light-ip> --minutes 0 2>&1 | ts >> watch.log
```
Leave both running. When `watch.log` shows a `DOWN` that never recovers, read `uart.log` at that
timestamp. (A fancy `cat | tr | awk` timestamping pipeline was found to buffer and silently drop
the log — prefer plain `cat`, add timestamps with `ts` or post-process.)

### What the logs tell you (triage)
| what you see at the failure | meaning |
|---|---|
| `RTL8195A[Driver]: sta recv deauth reason code(N)` / `disassoc reason code(N)` | the AP kicked it — **note N** |
| `no beacon for a long time, disconnect or roaming` | lost the AP (beacon loss) |
| `auto reconnect ... Count = N` climbing, then `RECONNECTION FAILURE` | the SDK auto-reconnect **gave up** → app logic decides (our patch would matter here) |
| `It's time to reconnect` / `Reconnect WiFi after 15 seconds` repeating | the app layer is still trying |
| **silence** after a point (no more logs) | the WLAN task **hung** → a driver/ROM wedge (needs a different fix) |

## Part 3 — Memory dump over the AT console (no SWD)

The firmware exposes an AT command **`ATSD=<hex-addr>`** ("system dump register") that reads
memory and prints **four 32-bit words (16 bytes)** starting at that address:

```
[ATSD]: _AT_SYSTEM_DUMP_REGISTER_
10006000:    10006069    574B5452    FF006E69    00010100
```
The printed words are the little-endian memory values (`574B5452` = `"RTKW"`, the RTKWin
signature). `ATSE=<addr>,<val>` is the matching write.

### Two command channels

- **HTTP** — `POST /elgato/uart` with body `ATSD=<hex>`. The firmware runs the command but
  returns `HTTP 200`, `Content-Length: 0`: **there is no return channel over HTTP.** The output
  only appears on the **physical UART** — so you still need the Pico wired to J8 to read it.
  Works with just TX+GND wired. ~**185 B/s** (a fresh TCP connection per request is the limit).
- **UART console** (RX wired, Part 1 green wire) — write `ATSD=<hex>\r\n` straight to
  `/dev/ttyACM1`. No network needed at all. ~**930 B/s**, ~5× faster, and works fully offline.

The light has little/no console RX buffering, so it **cannot absorb a burst** — firing commands
faster than it replies overflows and drops them. The dumper is therefore self-paced
(send one, wait for its reply, next) with retry rounds for any misses.

### The dumper

```bash
# UART console (fast, offline) — needs TX+RX+GND wired:
python3 scripts/atsd_dump_uart.py --start 0x10100000 --len 0x50000 --out rom.bin
# HTTP command channel (only TX+GND wired, light on the network):
python3 scripts/atsd_dump.py --ip <light-ip> --start 0x10100000 --len 0x50000 --out rom.bin
```
Both parse the `ADDR: w0 w1 w2 w3` lines, retry missing addresses, and assemble a binary. No
`pyserial` needed — the port is read as a raw file after `stty`.

### Memory map (confirmed live via `ATSD`)

| Region | Address | Size | Notes |
|---|---|---|---|
| **Boot ROM** | `0x10100000` (aliased at `0x00000000`) | ~320 KB (`…–0x10150000`) | Cortex-M vector table (SP `0x1FFFFFFC`); `ROM Version: 0.3`. **Only obtainable this way or via SWD.** |
| SRAM (Image2) | `0x10006000` | `0x22B40` (142 KB) | `RTKWin` sig at +4, `InfaStart @ 0x10006069` |
| SDRAM (Image3) | `0x30000000` | `0x87E31` (556 KB) | application code |
| Flash XIP | `0x98000000` | — | **reads as zero** — flash is not XIP-mapped here at runtime; use J7 FW-DOWNLOAD or SWD for flash |
| Signature verifier fn | `0x3004A1B0` | — | reads `0x461FB5F0` — matches the prediction in `docs/FLASHING.md` |

The boot ROM is the artifact not present in the firmware image. Its strings show it holds the
boot code + RF/PHY ODM driver + HAL only — **not** the Wi-Fi connection/reconnect logic (that is
in the app image). `ATSD` makes it dumpable with no SWD; it is needed for faithful re-hosting, but
the reconnect bug lives in the app image. See `docs/REVERSING.md` §8.

> `ATSD` reads go through the CPU; reading an unmapped address could fault/hang the MCU
> (recoverable by power-cycle). Probe a single word first (`ATSD=<addr>`) and only dump ranges
> that respond with sane data; stop where it turns to zeros.

## Part 4 — SWD dump + recovery (does NOT work on this unit)

> **SWD is closed on this light.** We tested J6 exhaustively — every signal hole, both polarities
> (SWCLK/SWDIO), with **OpenOCD** (CMSIS-DAP via a Pico debugprobe) **and** a **MicroPython bit-bang
> scanner**, during normal operation **and** across six power-cycle boot windows — and the DAP never
> attaches. The debug port is locked. The procedure below is kept as a generic RTL8195A reference
> (and for boards where SWD *is* open), but on this unit it is **non-functional**. For the full-flash
> dump and for recovery, use a **SOIC-8 clip** on the flash chip instead — see `docs/RECOVERY.md`
> Tier 2.

On boards where it works, SWD is the route for the **full 4 MB flash** (bootloader + images +
config, which `ATSD` can't reach via XIP) and for **re-flashing** if anything goes wrong.

### Wire SWD (DEBUG / J6)
- Pico **GP2** → board **SWCLK**
- Pico **GP3** ↔ board **SWDIO**
- **GND** ↔ **GND**

Identify SWCLK/SWDIO on the J6 header by probing (or docs). `ATSJ=off` in the firmware shows the
debug port is software-controllable — and on this unit it is evidently left **disabled**: the DAP
does not attach regardless (see the warning above).

### Dump with OpenOCD
RTL8195A is a Cortex-M3; there's no stock target file, so use a generic Cortex-M config:
```bash
sudo apt install openocd
cat > rtl8195a.cfg <<'EOF'
source [find interface/cmsis-dap.cfg]
transport select swd
adapter speed 1000
swd newdap chip cpu -irlen 4
dap create chip.dap -chain-position chip.cpu
target create chip.cpu cortex_m -dap chip.dap
EOF
openocd -f rtl8195a.cfg
```
Then (`telnet localhost 4444`):
```
halt
dump_image sram.bin   0x10006000 0x22b40
dump_image sdram.bin  0x30000000 0x87e31
dump_image rom.bin    0x10100000 0x50000
# flash via XIP base — confirm the base responds first with mdw:
mdw 0x98000000 4
dump_image flash.bin  0x98000000 0x400000
```

### Recovery (the brick safety net)
With SWD you can re-flash the factory image if anything goes wrong — insurance before any OTA
flashing. Keep `firmware/Firmware_Key_Light.bin` (known SHA-256) as the reference image.

## Handling the dumps (privacy)

Raw dumps and UART logs contain **device-specific secrets**: the Wi-Fi SSID and the stored
PSK/credentials, the AP BSSID, the device MAC and DeviceID. **Keep them out of the repo** — the
repo's `.gitignore` excludes `*.bin`; store dumps under a path outside the tree (e.g.
`~/keylight-dumps/`) and scrub any log excerpts before sharing.

## Why this matters for the diagnosis

Forced disconnects (AP off/on, wrong password) all **self-recover** on this firmware, yet the
field bug still happens on an ordinary WPA2-AES 2.4 GHz network — so it is a rarer, intermittent
condition with no network-side workaround. The UART capture is how we finally *see* it: whether
the firmware prints `RECONNECTION FAILURE` (a logic give-up the app patch addresses) or goes
silent (a driver/ROM hang that needs a different fix). The memory dump is how we read the code
that makes that decision — and with `ATSD` the boot ROM is now readable without SWD, which
unblocks the full re-hosting/emulation effort (`docs/CASE-STUDY.md`). Neither is required to use
the light day-to-day — they're for nailing the root cause.
