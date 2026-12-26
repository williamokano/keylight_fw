//! Correção da reconexão Wi-Fi da Elgato Key Light (board 53, firmware 1.0.3-222).
//!
//! Este código é compilado para Thumb-2 (Cortex-M3), anexado ao fim da imagem
//! (em 0x30088000) pelo `kl-patcher`, e chamado NO LUGAR da instrução que
//! desabilitava o timer de reconexão em 0x30000434 (o bug one-shot).
//!
//! Ele não tem libc nem o SDK linkado: chama as funções do firmware pelos
//! endereços absolutos descobertos por engenharia reversa. No Cortex-M, o bit 0
//! do endereço de destino seleciona o modo Thumb, por isso somamos `| 1`.
#![no_std]
#![no_main]

use core::panic::PanicInfo;

// ==== Endereços do firmware 1.0.3-222 (verificados no Ghidra) ====
/// FUN_30000346: memset(timer, 0, 0xC) -> zera e DESABILITA o timer (comportamento original).
const ADDR_DISABLE_TIMER: u32 = 0x3000_0346;
/// FUN_30000380: timer[0]=inicio; timer[1]=intervalo; timer[2]=1 (habilita/re-arma).
const ADDR_ARM_TIMER: u32 = 0x3000_0380;
/// Relógio em ms usado pelo loop (thunk_EXT_FUN_10014d2c).
const ADDR_CLOCK_MS: u32 = 0x1001_4d2c;

/// Função de status do link ("wifi conectado?"). AINDA NÃO LOCALIZADA na RE.
/// Enquanto for 0, o `kl-patcher` RECUSA gerar imagem de produção com a
/// estratégia `detour` — para nunca gerar um patch que reconecta à toa.
/// Preencher com o endereço de wifi_is_connected_to_ap (ou flag global equivalente).
#[cfg(not(feature = "validate"))]
const ADDR_WIFI_IS_CONNECTED: u32 = 0x0000_0000;
/// Variante de validação: endereço sentinela que o emulador engancha.
#[cfg(feature = "validate")]
const ADDR_WIFI_IS_CONNECTED: u32 = 0x3009_9000;

/// Intervalo entre tentativas de reconexão (ms). 3s é um compromisso razoável.
const RETRY_MS: u32 = 3_000;

#[inline(always)]
fn thumb(addr: u32) -> u32 {
    addr | 1
}

#[inline(always)]
unsafe fn call_void_u32(addr: u32, a: u32) {
    let f: extern "C" fn(u32) = core::mem::transmute(thumb(addr));
    f(a);
}
#[inline(always)]
unsafe fn call_ret_u32(addr: u32) -> u32 {
    let f: extern "C" fn() -> u32 = core::mem::transmute(thumb(addr));
    f()
}
#[inline(always)]
unsafe fn call_arm_timer(addr: u32, timer: u32, start: u32, interval: u32) {
    let f: extern "C" fn(u32, u32, u32) = core::mem::transmute(thumb(addr));
    f(timer, start, interval);
}

/// Substitui a chamada `FUN_30000346(timer)` no HomeKitJobManager_Loop.
/// `r0` já traz o ponteiro do timer (o firmware fez `mov r0, r5` antes do BL).
///
/// Lógica correta: re-armar o timer enquanto ainda desconectado (retry periódico),
/// e só desabilitar quando o link voltar (comportamento original, evita reconectar
/// quando saudável).
#[no_mangle]
pub extern "C" fn reconnect_followup(timer: u32) {
    unsafe {
        // Se não sabemos checar o link (endereço não preenchido), caímos no
        // comportamento ORIGINAL (desabilita) — nunca no retry infinito.
        if ADDR_WIFI_IS_CONNECTED != 0 && call_ret_u32(ADDR_WIFI_IS_CONNECTED) != 0 {
            call_void_u32(ADDR_DISABLE_TIMER, timer);
        } else if ADDR_WIFI_IS_CONNECTED != 0 {
            let now = call_ret_u32(ADDR_CLOCK_MS);
            call_arm_timer(ADDR_ARM_TIMER, timer, now, RETRY_MS);
        } else {
            // Fallback seguro enquanto a RE do status do link não está pronta.
            call_void_u32(ADDR_DISABLE_TIMER, timer);
        }
    }
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    loop {}
}
