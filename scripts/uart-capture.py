#!/usr/bin/env python3
"""Long-running UART logger with timestamps — for catching the intermittent reconnect bug.

The bug can take days, so run this against the light's LOGUART (through a USB-serial adapter
or a Pi Pico running `debugprobe`) and leave it. Every line is timestamped and flushed to the
log, so when the light finally gets stuck you can read exactly what it printed at that moment.

Pair it with:  cargo run -p kl-tool -- watch --host <ip> --minutes 100000 | ts >> watch.log
and correlate the two logs by timestamp.

Usage:
  pip install pyserial
  python3 scripts/uart-capture.py --port /dev/ttyACM0 --baud 38400 --out uart.log
  # if the text is garbage, try --baud 115200
"""
import argparse
import datetime
import sys

try:
    import serial  # pyserial
except ImportError:
    sys.exit("pip install pyserial")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--port", required=True, help="e.g. /dev/ttyACM1 (Pico debugprobe) or /dev/ttyUSB0")
    ap.add_argument("--baud", type=int, default=115200,
                    help="app LOGUART is 115200; boot ROM/bootloader is 38400 (see docs/HARDWARE.md)")
    ap.add_argument("--out", default="uart.log")
    args = ap.parse_args()

    ser = serial.Serial(args.port, args.baud, timeout=1)
    print(f"logging {args.port} @ {args.baud} -> {args.out}  (Ctrl-C to stop)")
    with open(args.out, "a", buffering=1) as f:
        f.write(f"\n==== capture start {datetime.datetime.now().isoformat()} "
                f"({args.port} @ {args.baud}) ====\n")
        buf = b""
        while True:
            try:
                data = ser.read(256)
            except KeyboardInterrupt:
                break
            if not data:
                continue
            buf += data
            while b"\n" in buf:
                line, buf = buf.split(b"\n", 1)
                ts = datetime.datetime.now().strftime("%Y-%m-%d %H:%M:%S.%f")[:-3]
                text = line.rstrip(b"\r").decode("utf-8", "replace")
                out = f"{ts}  {text}"
                print(out)
                f.write(out + "\n")


if __name__ == "__main__":
    main()
