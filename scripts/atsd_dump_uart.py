#!/usr/bin/env python3
"""Dump device memory over the UART AT console (no HTTP).

Write `ATSD=<addr>\r\n` to the Pico debugprobe serial port -> light prints
4 words (16 bytes) back on the same port. Self-paced: send a command, wait for
its address to land, then move on; retry misses in rounds.
"""
import argparse, os, re, struct, sys, threading, time

LINE = re.compile(rb"([0-9A-Fa-f]{8}):\s+([0-9A-Fa-f]{8})\s+([0-9A-Fa-f]{8})\s+([0-9A-Fa-f]{8})\s+([0-9A-Fa-f]{8})")
results = {}
lock = threading.Lock()
stop = False

def reader(fd):
    buf = b""
    while not stop:
        try:
            data = os.read(fd, 4096)
        except (BlockingIOError, OSError):
            time.sleep(0.0008); continue
        if not data:
            time.sleep(0.0008); continue
        buf += data
        for m in LINE.finditer(buf):
            a = int(m.group(1), 16)
            ws = tuple(int(m.group(i), 16) for i in range(2, 6))
            with lock:
                results[a] = ws
        nl = buf.rfind(b"\n")
        if nl >= 0:
            buf = buf[nl+1:]
        if len(buf) > 32768:
            buf = buf[-4096:]

def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--port", default="/dev/ttyACM1")
    ap.add_argument("--start", required=True)
    ap.add_argument("--len", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--settle", type=float, default=0.05)
    ap.add_argument("--delay", type=float, default=0.0,
                    help="if >0: fire-and-pace mode, fixed delay between sends, no per-cmd wait")
    ap.add_argument("--retries", type=int, default=8)
    args = ap.parse_args()

    start = int(args.start, 0); length = int(args.len, 0)
    addrs = list(range(start, start + length, 16))

    os.system(f"stty -F {args.port} 115200 raw -echo -crtscts")
    fd = os.open(args.port, os.O_RDWR | os.O_NONBLOCK)
    threading.Thread(target=reader, args=(fd,), daemon=True).start()

    t0 = time.time()
    for rnd in range(args.retries):
        missing = [a for a in addrs if a not in results]
        if not missing:
            break
        sys.stderr.write(f"round {rnd}: {len(missing)} missing of {len(addrs)}\n"); sys.stderr.flush()
        for a in missing:
            with lock:
                if a in results:
                    continue
            try:
                os.write(fd, f"ATSD={a:08X}\r\n".encode())
            except BlockingIOError:
                time.sleep(0.02)
                os.write(fd, f"ATSD={a:08X}\r\n".encode())
            if args.delay > 0 and rnd == 0:
                # fire-and-pace: don't wait per-command on the first pass
                time.sleep(args.delay)
            else:
                deadline = time.time() + args.settle
                while time.time() < deadline:
                    with lock:
                        if a in results:
                            break
                    time.sleep(0.0006)
    dt = time.time() - t0

    missing = [a for a in addrs if a not in results]
    with open(args.out, "wb") as f:
        for a in addrs:
            ws = results.get(a)
            f.write(b"\x00" * 16 if ws is None else b"".join(struct.pack("<I", w) for w in ws))

    global stop; stop = True
    got = len(addrs) - len(missing)
    rate = (got * 16) / dt if dt > 0 else 0
    sys.stderr.write(f"done: {got}/{len(addrs)} groups in {dt:.1f}s = {rate:.0f} B/s; "
                     f"missing {len(missing)}; wrote {args.out}\n")
    if missing[:8]:
        sys.stderr.write("first missing: " + " ".join(f"{m:08X}" for m in missing[:8]) + "\n")

if __name__ == "__main__":
    main()
