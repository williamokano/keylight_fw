# Gravação & bypass de assinatura (EXPERIMENTAL)

> Não testado em hardware RTL8195A. Risco de brick. Só na sua própria luz, com UART de
> recuperação em mãos. As ferramentas saem em *dry-run*: a gravação real está travada.

## Por que precisa de bypass

A Elgato assina cada imagem com **Ed25519** sobre o `SHA-512(cabeçalho+payload)`, usando a
**chave privada** dela. Nós só temos a chave pública (verifica, não forja). Como editamos os
bytes, a assinatura fica inválida e o OTA normal rejeita com *"Firmware update signature
verification failed"*.

Não quebramos a criptografia — **neutralizamos quem a consulta**.

## O verificador

Na RE, o handler de `PUT /elgato/firmware-update/data` (`FUN_3002830c`) chama:

```
iVar9 = FUN_3004a1b0(digest_sha512, 0x40, chave_publica, assinatura);
if (iVar9 == 0) { aceita }  else { "signature verification failed" }
```

Ou seja **`FUN_3004a1b0` @ `0x3004a1b0`** é o verificador, e retorna `0` quando válido.
Primeira instrução (original): `push {r4,r5,r6,r7,lr}` = bytes `f0 b5 1f 46` (palavra LE `0x461fb5f0`).

Fazendo-o **retornar 0 sempre**, qualquer imagem é aceita:

```
movs r0, #0   ; 2000
bx   lr       ; 4770
```
→ bytes `00 20 70 47` = palavra LE `0x47702000`.

## O canal do poke: `POST /elgato/uart`

O firmware expõe `/elgato/uart`, que injeta comandos AT no console interno da Realtek. Os
comandos relevantes (confirmados nas strings do firmware):

| comando | efeito |
|---|---|
| `ATSD=<addr>` | **lê** 32 bits de memória (dump register) |
| `ATSE=<addr>[<valor>]` | **escreve** 32 bits em memória (edit register) ← o poke |
| `ATSC` | `_AT_SYSTEM_CLEAR_OTA_SIGNATURE_` (mexe na assinatura do slot — investigar) |
| `ATSR` | `_AT_SYSTEM_RECOVER_OTA_SIGNATURE_` |

Como o código da app roda da **SDRAM (gravável)** em `0x30000000`, dá para reescrever a
entrada do verificador em tempo de execução.

## Procedimento (quando for testar em bancada)

1. **Backup do que dá pela rede** e confirmação de compatibilidade:
   ```
   kl-tool probe  --host <ip>
   kl-tool backup --host <ip>
   ```
   (Não há dump do firmware pela rede; a imagem 1.0.3-222 você já tem do instalador.)
2. **Ler** a palavra atual, para poder restaurar:
   `POST /elgato/uart` body `ATSD=3004A1B0` → deve bater com `0x461fb5f0`.
3. **Poke** do bypass:
   `POST /elgato/uart` body `ATSE=3004A1B0[47702000]`.
4. **Gravar** o OTA com a imagem patchada: `prepare` → `data` (em blocos) → `execute`.
5. **Restaurar** o verificador depois (opcional): `ATSE=3004A1B0[461FB5F0]`, ou reboot
   (a SDRAM é recarregada da flash no boot, então o poke é volátil — some ao reiniciar,
   o que é bom para segurança e ruim se você precisar dele após um reboot intermediário).

`kl-tool bypass`/`flash` fazem os passos 2–4 (dry-run por padrão).

## Incertezas (honestas)

- **Formato do corpo do `/elgato/uart`**: o wire-format exato (texto cru? JSON? framing?)
  não foi confirmado no RTL8195A; o `kl-tool` envia o AT como corpo e você ajusta pela
  resposta.
- **Coerência de cache**: escrever código na SDRAM e executá-lo pode exigir flush de I-cache;
  pode ser necessário um reboot/stall entre poke e OTA.
- **Volatilidade**: o poke vive só até o próximo boot. O OTA tem que ocorrer na mesma sessão.
- **`ATSC`** pode ser um caminho ainda mais simples (limpar a verificação do slot) — vale
  decompilar o handler antes de usar a abordagem do poke.

## Recuperação (brick)

A placa tem UART de depuração (LOGUART). Com um adaptador USB-serial 3V3, você acessa o
bootloader da Realtek e regrava a imagem de fábrica. Identifique TX/RX/GND na PCB antes de
qualquer gravação. Este repositório ainda **não** automatiza a recuperação por UART.
