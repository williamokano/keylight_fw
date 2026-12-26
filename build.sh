#!/usr/bin/env bash
# Pipeline completo: compila o stub -> extrai -> patcha (detour) -> verifica -> valida por emulação.
set -euo pipefail
cd "$(dirname "$0")"
. "$HOME/.cargo/env" 2>/dev/null || true
OBJCOPY="$(find "$HOME/.rustup" -name llvm-objcopy 2>/dev/null | head -1)"
FW="${1:-firmware/Firmware_Key_Light.bin}"
OUTDIR=out; mkdir -p "$OUTDIR"
REL=firmware-fix/target/thumbv7m-none-eabi/release

echo "==> [1/5] compilando o stub (thumbv7m)"
( cd firmware-fix && cargo build --release )
"$OBJCOPY" -O binary "$REL/kl-firmware-fix" firmware-fix/stub.bin
echo "    stub.bin: $(wc -c < firmware-fix/stub.bin) bytes"

echo "==> [2/5] compilando as ferramentas de host"
cargo build --release

echo "==> [3/5] inspecionando o firmware"
./target/release/kl-patcher inspect "$FW"

echo "==> [4/5] aplicando o patch (detour) e verificando"
./target/release/kl-patcher patch "$FW" -o "$OUTDIR/keylight-patched.bin" --strategy detour --stub firmware-fix/stub.bin
./target/release/kl-patcher verify "$FW" "$OUTDIR/keylight-patched.bin"

echo "==> [5/5] validando a LÓGICA da correção por emulação"
( cd firmware-fix && cargo build --release --features validate )
"$OBJCOPY" -O binary "$REL/kl-firmware-fix" "$REL/kl-firmware-fix-validate.bin"
python3 validate/emulate.py "$REL/kl-firmware-fix-validate.bin"

echo "==> OK. Imagem patchada em $OUTDIR/keylight-patched.bin"
echo "    (gravar exige o bypass de assinatura — ver docs/FLASHING.md)"
