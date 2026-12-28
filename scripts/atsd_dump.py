#!/usr/bin/env python3
"""Dump device memory over ATSD (HTTP command channel) + UART return channel.

Each `POST /elgato/uart` body `ATSD=<addr>` makes the firmware print 4 words
(16 bytes) to LOGUART as:  "ADDR:    w0    w1    w2    w3"
We read those off the Pico debugprobe serial port and assemble a binary.

No pyserial needed: the port is opened as a raw file after stty configures it.
"""
import argparse, os, re, struct, sys, threading, time, urllib.request

LINE = re.compile(rb"([0-9A-Fa-f]{8}):\s+([0-9A-Fa-f]{8})\s+([0-9A-Fa-f]{8})\s+([0-9A-Fa-f]{8})\s+([0-9A-Fa-f]{8})")

results = {}          # addr -> (w0,w1,w2,w3)
results_lock = threading.Lock()
stop = False

def reader(fd):
    buf = b""
    while not stop:
        try:
            data = os.read(fd, 4096)
        except BlockingIOError:
            time.sleep(0.005); continue
        except OSError:
            break
        if not data:
            time.sleep(0.005); continue
        buf += data
        # keep buffer bounded
        if len(buf) > 65536:
            buf = buf[-8192:]
        for m in LINE.finditer(buf):
            a = int(m.group(1), 16)
            ws = tuple(int(m.group(i), 16) for i in range(2, 6))
            with results_lock:
                results[a] = ws
        # trim to last partial line
        nl = buf.rfind(b"\n")
        if nl >= 0:
            buf = buf[nl+1:]

def post(url, addr, timeout):
    body = f"ATSD={addr:08X}".encode()
    req = urllib.request.Request(url, data=body, method="POST")
    try:
        urllib.request.urlopen(req, timeout=timeout).read()
        return True
    except Exception:
        return False

def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--ip", required=True, help="light IP, e.g. 192.168.1.50")
    ap.add_argument("--port", default="/dev/ttyACM1")
    ap.add_argument("--start", required=True)
    ap.add_argument("--len", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--settle", type=float, default=0.12, help="per-request wait for response")
    ap.add_argument("--retries", type=int, default=6)
    args = ap.parse_args()

    start = int(args.start, 0); length = int(args.len, 0)
    end = start + length
    url = f"http://{args.ip}:9123/elgato/uart"

    os.system(f"stty -F {args.port} 115200 raw -echo -crtscts")
    fd = os.open(args.port, os.O_RDONLY | os.O_NONBLOCK)
    t = threading.Thread(target=reader, args=(fd,), daemon=True); t.start()

    addrs = list(range(start, end, 16))
    t0 = time.time()
    for rnd in range(args.retries):
        missing = [a for a in addrs if a not in results]
        if not missing:
            break
        sys.stderr.write(f"round {rnd}: {len(missing)} missing of {len(addrs)}\n"); sys.stderr.flush()
        for a in missing:
            with results_lock:
                if a in results:
                    continue
            post(url, a, timeout=5)
            # wait briefly for this addr (or any) to land
            deadline = time.time() + args.settle
            while time.time() < deadline:
                with results_lock:
                    if a in results:
                        break
                time.sleep(0.004)
    dt = time.time() - t0

    missing = [a for a in addrs if a not in results]
    # assemble
    with open(args.out, "wb") as f:
        for a in addrs:
            with results_lock:
                ws = results.get(a)
            if ws is None:
                f.write(b"\x00" * 16)
            else:
                for w in ws:
                    f.write(struct.pack("<I", w))
    global stop; stop = True
    got = len(addrs) - len(missing)
    rate = (got * 16) / dt if dt > 0 else 0
    sys.stderr.write(f"done: {got}/{len(addrs)} groups in {dt:.1f}s = {rate:.0f} B/s; "
                     f"missing {len(missing)}; wrote {args.out}\n")
    if missing[:8]:
        sys.stderr.write("first missing: " + " ".join(f"{m:08X}" for m in missing[:8]) + "\n")

if __name__ == "__main__":
    main()
