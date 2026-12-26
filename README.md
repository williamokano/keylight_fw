# keylight-fw — corrigindo a reconexão Wi-Fi da Elgato Key Light

A Elgato Key Light (MK.1) cai da rede e **não reconecta sozinha** — só volta se você a
desliga e liga. A causa, confirmada por engenharia reversa, é um **timer de reconexão
one-shot**: depois de uma única tentativa, o firmware desabilita o próprio timer, e se
essa tentativa falhar nada mais re-tenta. Este repositório contém:

- `firmware-fix/` — a **correção**, escrita em Rust (`no_std`, Thumb-2), que re-arma o
  timer enquanto o link estiver caído.
- `crates/kl-patcher/` — detecta a imagem exata, aplica a correção e corrige o cabeçalho.
- `crates/kl-tool/` — fala com a luz pela rede: compatibilidade, backup, bypass e gravação.
- `validate/` — prova a lógica da correção por **emulação** (Unicorn), sem tocar na luz.

> **Não distribuímos o firmware da Elgato.** Ele é público (vem no instalador do Control
> Center), mas não é nosso. Você fornece o seu `Firmware_Key_Light.bin`. O `.gitignore`
> mantém qualquer `.bin` fora do repositório.

## ⚠️ Aviso

Isto modifica o firmware de um aparelho. As etapas de **bypass de assinatura** e
**gravação** são **experimentais e não testadas** em hardware RTL8195A — saem em *dry-run*
por padrão. Um endereço errado pode deixar a luz sem bootar; a recuperação é pelos **pinos
UART** da placa. Faça isto só na sua própria luz, e tenha um adaptador USB-serial em mãos
antes de gravar qualquer coisa.

## Alvo

| | |
|---|---|
| Produto | Elgato Key Light MK.1 (board type **53**) |
| Firmware | **1.0.3-222** (exato; a correção é por-build) |
| SoC | Realtek **RTL8195A** (Ameba1), Cortex-M3, Thumb-2 |
| SHA-256 do payload | `f681b4…3ff62` (validado pelo patcher) |

## Como funciona a correção

No `HomeKitJobManager_Loop` o firmware faz, após cada tentativa de reconexão,
`FUN_30000346(timer)` — que é `memset(timer,0,0xC)`, **desabilitando** o timer (one-shot).
Nós redirecionamos essa chamada (`bl` em `0x30000434`) para o nosso código, que decide:

```rust
if wifi_conectado() { disable(timer); }           // original: ok, parou de cair
else { arm_timer(timer, agora(), 3000); }          // correção: tenta de novo em 3s
```

Duas estratégias no patcher:

- **`nop-disable`** — troca o `bl desabilitar` por `nop; nop`. Não precisa de código novo
  nem estender a imagem. Self-healing, mas pode reconectar mesmo saudável (sem checagem de
  link). Saída determinística (checksum fixo).
- **`detour`** — anexa o stub Rust no fim da imagem (em `0x30088000`) e redireciona a
  chamada para ele. É o conserto "correto". Requer o endereço da função de status do link
  (`ADDR_WIFI_IS_CONNECTED` em `firmware-fix/src/main.rs`) — **ainda não localizado na RE**;
  enquanto for `0`, o stub compila como *passthrough* seguro (idêntico ao original).

## Dependências

Instale uma vez:

```bash
# Rust + alvo bare-metal + ferramentas LLVM (objcopy)
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --component llvm-tools-preview
rustup target add thumbv7m-none-eabi

# Python p/ o validador por emulação
pip install -r validate/requirements.txt   # unicorn, capstone
```

Crates usados: **clap** (CLI), **sha2** (hash), **anyhow** (erros), **serde/serde_json**
(parse do JSON da luz). O stub de firmware é `no_std`, sem dependências.

## Uso

```bash
# pipeline completo (compila, patcha, verifica, valida por emulação)
./build.sh /caminho/para/Firmware_Key_Light.bin

# ou passo a passo:
cargo run -p kl-patcher -- inspect  Firmware_Key_Light.bin
cargo run -p kl-patcher -- patch    Firmware_Key_Light.bin -o out/patched.bin --strategy detour --stub firmware-fix/stub.bin
cargo run -p kl-patcher -- verify   Firmware_Key_Light.bin out/patched.bin
python3 validate/emulate.py firmware-fix/target/thumbv7m-none-eabi/release/kl-firmware-fix-validate.bin

# falar com a luz
cargo run -p kl-tool -- probe  --host 192.168.178.51     # é compatível?
cargo run -p kl-tool -- backup --host 192.168.178.51     # salva info/settings (não é dump do FW)
cargo run -p kl-tool -- bypass --host 192.168.178.51     # dry-run do bypass de assinatura
```

## Gravar na luz

A imagem patchada **não é validamente assinada** (não temos a chave privada da Elgato). Para
a luz aceitá-la é preciso **neutralizar o verificador** — por HTTP, via `POST /elgato/uart`
(comando AT `ATSE` = escrita de memória). Detalhes, riscos e recuperação em
[`docs/FLASHING.md`](docs/FLASHING.md). Como se chegou a tudo isto está em
[`docs/REVERSING.md`](docs/REVERSING.md).

## Estado

| peça | estado |
|---|---|
| detecção + patch + verificação | ✅ funciona, testado no firmware real |
| validação por emulação | ✅ prova os dois ramos da lógica |
| `probe` na luz | ✅ testado na luz real |
| endereço de `wifi_is_connected` | ⏳ RE pendente (stub é passthrough até lá) |
| bypass de assinatura + gravação | ⚠️ experimental, dry-run (não testado em HW) |

Licença MIT (cobre só o nosso código, não o firmware da Elgato).
