# Hardware access — UART capture and SWD dump (Pi Pico)

Two physical connections to the Key Light's board:

- **UART (LOGUART)** — the serial console. Read-only is enough to watch what the firmware
  prints, including the moment it gets stuck. 3 wires. **This is the high-value one** for
  diagnosing the intermittent bug.
- **SWD** — the ARM debug port. Lets you dump the ROM/flash and gives a direct recovery path.
  2 wires + ground.

A **Raspberry Pi Pico running `debugprobe`** does **both at once** (a USB CDC serial for the
UART, plus a CMSIS-DAP SWD probe) — one cheap board covers everything. Any USB-TTL (CH340/
CP2102) also works for UART alone.

> All signals are **3.3 V**. Never put 5 V on these pins. Find GND first (continuity to the
> metal shield / a known ground), and connect GND before anything else.

## Part 1 — UART capture (do this first)

The RTL8195A LOGUART prints boot messages and the Realtek driver logs (`RTL8195A[Driver]: ...`),
and it's where the AT console output appears. Default is **38400 8N1** (if the text is garbage,
try 115200).

### Find the pads
Open the light. Look for 3–4 labeled pads/vias near the module (often `TX`/`RX`/`GND`, or
unlabeled test points). To identify them without labels:
1. **GND**: continuity (multimeter) to the shield or a known ground.
2. **TX (board→you)**: power the light and probe candidate pads; the one that emits readable
   38400 text at boot is TX. Connect that to the probe's **RX**.
3. **RX (you→board)**: the remaining data pad; connect to the probe's **TX** (optional — you
   only need TX+GND to *listen*; add RX if you want to type AT commands on the console).

### Wire it
- Pi Pico `debugprobe` UART: Pico **GP5 (UART1 RX)** ← board **TX**; Pico **GP4 (UART1 TX)** →
  board **RX** (optional); **GND** ↔ **GND**. The Pico shows up as a second USB serial
  (`/dev/ttyACM1` typically).
- USB-TTL: adapter **RX** ← board **TX**, adapter **TX** → board **RX** (optional), GND ↔ GND.

### Capture long-term (the bug takes days)
```bash
pip install pyserial
python3 scripts/uart-capture.py --port /dev/ttyACM0 --baud 38400 --out uart.log
# in parallel, log reachability with timestamps:
cargo run -p kl-tool -- watch --host 192.168.178.51 --minutes 100000 2>&1 | ts >> watch.log
```
Leave both running for days. When `watch.log` shows a `DOWN` that never recovers, open
`uart.log` at that timestamp.

### What the logs tell you (triage)
| what you see at the failure | meaning |
|---|---|
| `RTL8195A[Driver]: sta recv deauth reason code(N)` / `disassoc reason code(N)` | the AP kicked it — **note N** (15/16 = 4-way/group-key handshake timeout; PMF-related reasons are the prime suspects) |
| `no beacon for a long time, disconnect or roaming` | lost the AP (beacon loss) |
| `auto reconnect ... Count = N` climbing, then `RECONNECTION FAILURE` | the SDK auto-reconnect **gave up** → the app one-shot then decides (our patch would matter here) |
| `It's time to reconnect` / `Reconnect WiFi after 15 seconds` repeating | the app layer is still trying |
| **silence** after a point (no more logs) | the WLAN task **hung** → a driver/ROM wedge (our app patch would NOT help; needs a different fix) |

That last row is the key question: **does it log "RECONNECTION FAILURE" (logic give-up) or go
silent (hang)?** The answer decides whether the firmware patch is even the right fix.

## Part 2 — SWD dump with a Pi Pico

### Flash the Pico as a probe
Download the official **`debugprobe`** UF2 (Raspberry Pi "Debug Probe" firmware), hold BOOTSEL,
copy the UF2 to the `RPI-RP2` drive. It now provides CMSIS-DAP (SWD) + a USB UART.

### Wire SWD
- Pico **GP2** → board **SWCLK**
- Pico **GP3** ↔ board **SWDIO**
- **GND** ↔ **GND**
- (power the light from its own supply; share grounds)

Find SWCLK/SWDIO the same way as the UART pads (labels or probing). `ATSJ=off` in the firmware
confirms the debug port is software-controllable, so it's normally available.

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
In another terminal (`telnet localhost 4444`), dump the regions (sizes are generous; trim later):
```
halt
dump_image sram.bin   0x10000000 0x80000     ; 512 KB SRAM
dump_image sdram.bin  0x30000000 0x200000    ; app region (what we analyzed)
dump_image flash.bin  0x98000000 0x200000    ; XIP flash (bootloader + images + config)
# ROM: Ameba1 boot ROM — try a read and widen if it responds:
mdw 0x00000000 4
dump_image rom.bin    0x00000000 0x40000
```
> Exact ROM base/size aren't documented for this part — read a word first (`mdw`) and only
> dump ranges that respond. The pieces we couldn't resolve statically (the SDK auto-reconnect
> loop behind `RECONNECTION FAILURE`) live in one of these regions; dump broadly, then search
> the dump for those strings and disassemble around their code references.

### Recovery (the brick safety net)
With SWD you can re-flash the factory image if anything goes wrong, so this is also your
insurance before any OTA flashing. Keep `firmware/Firmware_Key_Light.bin` (known SHA-256) as
the reference image.

## Why this matters for the diagnosis

Forced disconnects (AP off/on, wrong password) all **self-recover** on this firmware, yet the
field bug still happens on an ordinary WPA2-AES 2.4 GHz network — so it is a rarer, intermittent
condition with no network-side workaround. The UART capture is how we finally *see* it: whether
the firmware prints `RECONNECTION FAILURE` (a logic give-up our patch addresses) or goes silent
(a driver hang that needs a different fix). The SWD dump is how we read the ROM code that makes
that decision. Neither is required to use the light day-to-day — they're for nailing the root
cause.
