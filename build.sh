#!/usr/bin/env bash
# Full pipeline: build the stub -> extract -> patch (detour) -> verify -> validate by emulation.
set -euo pipefail
cd "$(dirname "$0")"
. "$HOME/.cargo/env" 2>/dev/null || true
. scripts/progress.sh
OBJCOPY="$(find "$HOME/.rustup" -name llvm-objcopy 2>/dev/null | head -1)"
FW="${1:-firmware/Firmware_Key_Light.bin}"
OUTDIR=out; mkdir -p "$OUTDIR"
REL=firmware-fix/target/thumbv7m-none-eabi/release

step_begin 5

step 1 "building the stub (thumbv7m)"
( cd firmware-fix && cargo build --release )
"$OBJCOPY" -O binary "$REL/kl-firmware-fix" firmware-fix/stub.bin
echo "    stub.bin: $(wc -c < firmware-fix/stub.bin) bytes"

step 2 "building the host tools"
cargo build --release

step 3 "inspecting the firmware"
./target/release/kl-patcher inspect "$FW"

step 4 "applying the patch (detour) and verifying"
./target/release/kl-patcher patch "$FW" -o "$OUTDIR/keylight-patched.bin" --strategy detour --stub firmware-fix/stub.bin
./target/release/kl-patcher verify "$FW" "$OUTDIR/keylight-patched.bin"

step 5 "validating the fix by emulation (the real stub)"
python3 validate/emulate.py firmware-fix/stub.bin

step_done
echo "Patched image at $OUTDIR/keylight-patched.bin"
echo "(flashing needs the signature bypass — see docs/FLASHING.md)"
