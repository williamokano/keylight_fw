# Como chegamos aqui (a engenharia reversa)

Registro do caminho, para quem quiser refazer ou estender para outra build.

## 1. Obter e identificar o firmware

- A Elgato não distribui firmware solto; cada `.bin` vem dentro do instalador do Control
  Center (Windows). Baixamos `Elgato.ControlCenter_*.msi` e extraímos com `7z`.
- `Firmware_Key_Light.bin`: cabeçalho Elgato de 128 B (magic `0x00CE`, board 53,
  versão 1.0.3-222, `payload_size` 698773, assinatura Ed25519) + payload **RTKWin**
  (formato Realtek antigo), ARM Thumb-2, não comprimido.

## 2. Mapa de memória (o passo que mais travou)

A imagem não é um mapa plano. Recuperamos as bases **correlacionando ponteiros**: o
deslocamento entre o endereço plano no arquivo e o endereço real é constante por região;
procurando qual base faz centenas de ponteiros de literal-pool "caírem" em strings
conhecidas, achamos:

| região | arquivo (payload) | endereço real |
|---|---|---|
| Seção 0 (SRAM: startup + driver) | `0x00000`–`0x22B60` | `0x10006000` |
| App Elgato/HomeKit (SDRAM) | `0x22B60`–fim | `0x30000000` |

Detalhe crucial: o **REA/Ghidra precisa da língua `ARM:LE:32:Cortex`** (Thumb). Carregado
como ARM clássico, nenhum `LDR` de literal-pool vira referência e nada tem xref.

## 3. O bug da reconexão

`HomeKitJobManager_Loop` (`FUN_300003ae`) tem dois timers `{início, intervalo, habilitado}`:

- checagem: `habilitado && (agora - início) > intervalo`
- após disparar, chama `FUN_30000346` = `memset(t,0,0xC)` → **desabilita** (one-shot)
- re-armar é `FUN_30000380`: `t[0]=início; t[1]=intervalo; t[2]=1`

O timer de reconexão só é re-armado por um **evento de disconnect** (job `0x1b` com
`datalen==4`). O resultado da própria tentativa (`FUN_300000be(0x1b, result, 0, 0)`,
`datalen==0`) **não** re-arma. Logo: 1 queda → 1 tentativa; se falhar, fica offline até o
power-cycle. O loop do SDK Realtek (na ROM) também tem contador finito e desiste.

Local do patch: `bl 0x30000346` em `0x30000434` (payload off `0x22F94`, bytes `ff f7 87 ff`).

## 4. O verificador de assinatura e o bypass

- `/elgato/uart` existe → ponte HTTP→console AT.
- `ATSE=<addr>[<val>]` escreve memória; `ATSD=<addr>` lê.
- Handler de `firmware-update/data` (`FUN_3002830c`) chama o verificador
  **`FUN_3004a1b0` @ `0x3004a1b0`** (`0`=válido). Entrada: `f0 b5 1f 46`.
- Bypass: poke `movs r0,#0; bx lr` (`0x47702000`) na entrada → sempre "válido".

## 5. Ferramentas e artefatos

- **Ghidra 12.1.4** headless com `ARM:LE:32:Cortex` + "Aggressive Instruction Finder";
  scripts em `scripts/` (`recon_decomp.java`, `decomp_addrs.java`, `dump_asm.java`).
- **keystone** (montador) p/ fabricar/round-trip dos bytes Thumb; **capstone**/**unicorn**
  p/ desmontar e emular.
- Técnica de recuperação de base por consenso de ponteiros: ver histórico em `tasks/todo.md`.

## Pendências de RE

- **`wifi_is_connected_to_ap`** (ou flag global de status do link): necessário para o
  conserto `detour` correto. Procurar perto de `GET WIFI CONNECTING OPTION` /
  `dxWiFi_ConnectWithSSID`, ou a API padrão do SDK Ameba.
- Formato exato do corpo de `POST /elgato/uart` e o que `ATSC` faz.
- Como a região SDRAM (`0x30000000`) é carregada no boot (para confirmar que bytes
  anexados à imagem são de fato mapeados em `0x30088000` em runtime).
