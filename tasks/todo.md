# Key Light — investigação de queda de Wi-Fi

## Hardware / firmware (confirmado)
- Luz: Elgato Key Light (MK.1), **board type 53**, firmware **1.0.3-222**, serial BW30L1B06111.
- IP atual 192.168.178.51 (`elgato-key-light-2cdf.local`), API HTTP porta 9123. Só 2,4 GHz.
- SoC: **Realtek Ameba1 (RTL8195A)** — build path `...shsrtkmfiameba1corsair...`, HAL `rtl8195a`.
- Firmware: formato Elgato + payload **RTKWin** (Realtek antigo), ARM Thumb-2, não comprimido/cifrado.
  SHA256 payload: ver scratchpad/kl_payload.bin.

## Hipótese principal (forte, baseada em strings)
A reconexão usa o **auto-reconnect do SDK Realtek** com contador finito:
- `auto reconnect ... Count = %d`, `RECONNECTION FAILURE`, `wifi_autoreconnect`,
  `RTL8195A[Driver]: no beacon for a long time, disconnect or roaming`,
  `trying to connect to network... retry cont= %d`.
- Camada Elgato: `HomeKitJobManager_ReconnectWiFi_Process`, `HOMEKIT_JOB_COMMAND_RECONNECT_WIFI failed, try again`,
  `[%s] Reconnect WiFi after 15 seconds`, caminhos de REBOOT por software.
- Combina com o sintoma: cai (ZTE provoca), esgota as tentativas e **não volta até reiniciar**.

## Tarefas
- [x] Localizar e baixar o firmware oficial (via instalador Control Center 1.9.2.905)
- [x] Identificar SoC/SDK e formato do container
- [x] Mapear strings de Wi-Fi/reconexão (evidência da hipótese)
- [x] Instalar Ghidra 12.1.4 em ~/tools e ligar ao provider REA (env no ~/.claude.json)
- [ ] **Reiniciar sessão** p/ REA enxergar o Ghidra (Ghidra 12.1.4 já detectado pelo doctor)
- [ ] Desempacotar RTKWin e carregar no Ghidra com mapa de memória correto (load 0x10006000)
- [ ] Decompilar `wifi_autoreconnect` / `HomeKitJobManager_ReconnectWiFi_Process` e achar o retry-count / caminho do "RECONNECTION FAILURE"
- [ ] Decidir rota de correção (ver abaixo) e validar

## Rotas de "firmware em Rust" (a decidir com o usuário)
1. **Patch no firmware stock** (reconnect infinito / reboot-on-failure) + re-assinar via bypass UART
   (POST /elgato/uart, poke de memória). Risco: endereços são por-build; erro pode brickar (recupera via UART).
2. **key-right (micthiesen)**: trocar o controlador Realtek por **ESP32-C3** e rodar firmware **Rust** aberto
   (reusa PCA9635/LEDs/fonte). Rota "Rust" limpa, mas exige mod de hardware/solda.
3. **Reconstrução em Rust como modelo/análise** da máquina de reconexão (documentação, não-flashável),
   para raciocinar sobre o bug e propor o patch mínimo.

## Workaround imediato (rede) — reduz as quedas
SSID dedicado 2,4 GHz, WPA2-AES, PMF off, sem band steering; group-rekey longo/desligado;
20 MHz canal fixo (1/6/11); ou Fritz!Box como AP cabeado só para a luz.

## Mapa de memória (progresso)
- Seção 0 (RTKWin): file 0x00000..0x22B60 → **load 0x10006000**, size 0x22B40, entry 0x10006069 (Thumb). [SRAM] ✓
- Região XIP (file ≥ 0x22B60, ~556 KB): contém TODAS as funções de reconexão
  (wifi_autoreconnect @file 0x36240, RECONNECTION FAILURE @0x633F0, HomeKitJobManager_ReconnectWiFi_Process @0x234F4,
   "trying to connect... retry cont" @0x25E44, "Reconnect WiFi after 15 seconds" @0x23521).
  `no beacon for a long time` (driver) está na Seção 0 (@0x31A6).
- **Base XIP = EM ABERTO**: não é mapa plano em 0x98000000/0x0E000000/0x08000000/0x10000000; consenso de ponteiros não deu base limpa.
  → Resolver no Ghidra via: reset vector/VTOR da Seção 0 + rotina de cópia/mapeamento flash no startup (essa está corretamente endereçada em 0x10006000).

## Ferramentas (prontas)
- Ghidra 12.1.4 em ~/tools/ghidra_12.1.4_PUBLIC. `doctor` confirma: available=true, decompiler nativo OK, Java 21 OK.
- GHIDRA_INSTALL_DIR gravado no env do server `rea` (~/.claude.json, backup ~/.claude.json.bak-rea-ghidra-*) e no ~/.bashrc.
- **PENDÊNCIA: reiniciar o Claude Code** — o server REA desta sessão subiu antes e ainda vê a var como não-setada (confirmado por open_binary → not_configured).
- Firmware durável em firmware/Firmware_Key_Light.bin e firmware/kl_payload.bin.
- Python: cryptography 51.0.1 + capstone 5.0.7 instalados (p/ tools do schlarpc).

## DESCOBERTAS NO GHIDRA (Cortex/Thumb, headless)
Mapa de memória real (recuperado por correlação de ponteiros):
- Seção 0: file 0x0..0x22B60 → **SRAM 0x10006000** (startup + parte do driver WLAN).
- Resto: file 0x22B60..fim → **SDRAM 0x30000000** (aplicação Elgato + HomeKit + parte do SDK).
  (extraído em firmware/kl_sdram_0x30000000.bin). Há também ponteiros p/ flash XIP 0x98000000 e ROM 0x1010xxxx.
- REA carrega em modo ARM e não suporta Cortex-M → usei analyzeHeadless com ARM:LE:32:Cortex (Thumb). Scripts em scripts/.
- Nota: strings do SDK (`auto reconnect ... Count`, `RECONNECTION FAILURE`) NÃO têm ponteiro absoluto na imagem
  → o loop de auto-reconnect do RTL8195A roda da **ROM do chip** (não está no .bin); o firmware só o configura.

Lógica de reconexão (camada app, SDRAM):
- FUN_300003ae = **HomeKitJobManager_Loop**: laço ~1s. Dois timers periódicos:
  (A) FUN_3000034e → "It's time to reconnect" → FUN_300002ec → re-arma FUN_30000346.
  (B) FUN_3000038c → "It's time to REBOOT" → FUN_30010f92 (reboot SW / watchdog).
- FUN_300002ec = **ReconnectWiFi_Process**: lê creds (FUN_300101e8); se SSID válido(<32) tenta FUN_30001434;
  sucesso → log "Reconnect WiFi after 15 sec", espera 15s, reporta job 0x1b=OK; falha → reporta 0x1b=FALHA.
- PERGUNTA ABERTA (rodando): o que ARMA os timers A e B? Se o "reconnect" só arma via callback de
  disconnect do driver, e o ZTE derruba de um jeito que não dispara esse callback, a luz não re-tenta
  nem reinicia → combina com "só volta no power-cycle".

## CAUSA-RAIZ (confirmada por decompilação)
Timer = struct {t[0]=inicio, t[1]=intervalo, t[2]=habilitado}.
- Checagem (FUN_3000034e reconnect / FUN_3000038c reboot): fire = t[2]==1 && (agora - t[0]) > t[1].
- Após disparar, o laço chama FUN_30000346/FUN_30000370 = memset(t,0,0xC) => DESABILITA (one-shot).
- Armar (FUN_30000380 reconnect / FUN_3000037e reboot): set t[0]=now,t[1]=intervalo,t[2]=1.
- O laço só re-arma reconnect ao receber job 0x1b com campo +2 (datalen)==4 (vem do EVENTO de disconnect).
- FUN_300002ec posta o resultado como FUN_300000be(0x1b, result, 0, 0) => datalen=0 => +2!=4 => NÃO re-arma.
=> 1 evento de disconnect = no máx. 1 tentativa de reconexão. Se falhar, nada re-tenta na app;
   o auto-reconnect do SDK (ROM) tem contador finito e também desiste. Fica offline até power-cycle.
   Casa com ZTE (derruba/rejeita 1ª tentativa em band-steer/rekey) vs Fritz!Box (1ª tentativa pega).

## Correções possíveis
1. Rede (sem tocar firmware): SSID 2,4GHz dedicado WPA2-AES, PMF off, sem band-steering, group-rekey longo/off; ou Fritz!Box como AP cabeado.
2. Watchdog externo: script que monitora a luz (HTTP :9123/ping) e, ao cair, aciona uma smart-plug p/ reiniciar.
3. Patch no firmware: tornar o timer de reconexão periódico (re-armar on-fail) OU habilitar o watchdog de reboot incondicional; re-assinar via bypass UART (/elgato/uart). Risco: endereços por-build, brick (recupera por UART).
4. Rust (key-right): trocar o Realtek por ESP32-C3 com firmware Rust aberto.

## PONTO DO PATCH (assembly real)
No HomeKitJobManager_Loop (FUN_300003ae), bloco do timer de reconexao:
  3000040c  bl 0x3000034e      ; fire = reconnect_timer_fired?
  30000410  cmp r0,#1 / bne    ; se nao, pula
  3000042e  bl 0x300002ec      ; UMA tentativa de reconexao
  30000432  mov r0,r5
  30000434  bl 0x30000346      ; <<< BUG: memset(timer,0,0xC) => desabilita (one-shot)
Bytes do BL em 0x30000434 = file offset 0x22F94 = ff f7 87 ff  (decodifica BL 0x30000346; keystone bate).
- Patch A (cru): foff 0x22F94: ff f7 87 ff -> 00 bf 00 bf (nop;nop). Vira retry periodico, MAS reconecta
  mesmo saudavel (timer nunca desarma) -> efeito colateral ruim em regime estavel.
- Patch correto: detour (code cave) que re-arma SO se ainda desconectado. NAO ha run de 0xFF >=64B na
  regiao SDRAM -> cave exige ESTENDER a imagem (ajustar tamanho no header + re-assinar/bypass).
- Toolchain confirmada: keystone (thumb) monta/round-trip bate com o firmware; Ghidra 12.1.4 decompila.
