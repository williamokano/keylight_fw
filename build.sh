#!/usr/bin/env bash
# Full pipeline: build the stub -> extract -> patch (detour) -> verify -> validate by emulation.
set -euo pipefail
cd "$(dirname "$0")"
. "$HOME/.cargo/env" 2>/dev/null || true
OBJCOPY="$(find "$HOME/.rustup" -name llvm-objcopy 2>/dev/null | head -1)"
FW="${1:-firmware/Firmware_Key_Light.bin}"
OUTDIR=out; mkdir -p "$OUTDIR"
REL=firmware-fix/target/thumbv7m-none-eabi/release

echo "==> [1/5] building the stub (thumbv7m)"
( cd firmware-fix && cargo build --release )
"$OBJCOPY" -O binary "$REL/kl-firmware-fix" firmware-fix/stub.bin
echo "    stub.bin: $(wc -c < firmware-fix/stub.bin) bytes"

echo "==> [2/5] building the host tools"
cargo build --release

echo "==> [3/5] inspecting the firmware"
./target/release/kl-patcher inspect "$FW"

echo "==> [4/5] applying the patch (detour) and verifying"
./target/release/kl-patcher patch "$FW" -o "$OUTDIR/keylight-patched.bin" --strategy detour --stub firmware-fix/stub.bin
./target/release/kl-patcher verify "$FW" "$OUTDIR/keylight-patched.bin"

echo "==> [5/5] validating the fix LOGIC by emulation"
( cd firmware-fix && cargo build --release --features validate )
"$OBJCOPY" -O binary "$REL/kl-firmware-fix" "$REL/kl-firmware-fix-validate.bin"
python3 validate/emulate.py "$REL/kl-firmware-fix-validate.bin"

echo "==> OK. Patched image at $OUTDIR/keylight-patched.bin"
echo "    (flashing needs the signature bypass — see docs/FLASHING.md)"
