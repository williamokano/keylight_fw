#!/usr/bin/env bash
# Reproduce the bug and validate the fix in emulation, using the REAL firmware machine code.
# Needs your Firmware_Key_Light.bin (1.0.3-222) in firmware/.
set -euo pipefail
cd "$(dirname "$0")/.."
. scripts/progress.sh
FW="${1:-firmware/Firmware_Key_Light.bin}"
PATCHED="out/keylight-patched.bin"

[ -f "$PATCHED" ] || ./build.sh "$FW" >/dev/null

step_begin 3
step 1 "ORIGINAL firmware, link stays down -> reproduce the one-shot bug"
python3 emulator/rehost.py --image "$FW" --scenario disconnect
step 2 "PATCHED firmware, link stays down -> the timer keeps retrying"
python3 emulator/rehost.py --image "$PATCHED" --scenario disconnect
step 3 "PATCHED firmware, link comes back -> no reconnect storm"
python3 emulator/rehost.py --image "$PATCHED" --scenario reconnected
step_done
