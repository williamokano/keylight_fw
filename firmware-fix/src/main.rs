//! Wi-Fi reconnect fix for the Elgato Key Light (board 53, firmware 1.0.3-222).
//!
//! Compiled to Thumb-2 (Cortex-M3), appended to the end of the image (at 0x30088000) by
//! `kl-patcher`, and called IN PLACE OF the instruction that disabled the reconnect timer
//! at 0x30000434 (the one-shot bug).
//!
//! It has no libc and no SDK linked: it calls the firmware's timer helpers by their
//! absolute addresses and reads the link state straight from the lwip netif. On Cortex-M,
//! bit 0 of a branch target selects Thumb mode, hence the `| 1`.
//!
//! Behavior: while the link is down it re-arms the timer (periodic retry, the fix); once
//! the interface has a DHCP IP it disables the timer (the original one-shot behavior, so it
//! never reconnects while healthy).
#![no_std]
#![no_main]

use core::panic::PanicInfo;

// ==== Firmware 1.0.3-222 addresses (verified in Ghidra) ====
/// FUN_30000346: memset(timer, 0, 0xC) -> clears and DISABLES the timer (original behavior).
const ADDR_DISABLE_TIMER: u32 = 0x3000_0346;
/// FUN_30000380: timer[0]=start; timer[1]=interval; timer[2]=1 (enable / re-arm).
const ADDR_ARM_TIMER: u32 = 0x3000_0380;
/// Millisecond clock used by the loop (thunk_EXT_FUN_10014d2c).
const ADDR_CLOCK_MS: u32 = 0x1001_4d2c;

/// Global that holds the active lwip netif pointer (`_DAT_300010ac`).
const NETIF_PTR_GLOBAL: u32 = 0x3000_10ac;
/// Offset of the IPv4 address inside the netif (FUN_3001394a returns `netif + 4`).
const NETIF_IP_OFFSET: u32 = 4;

/// Interval between reconnect attempts while down (ms).
const RETRY_MS: u32 = 5_000;

/// Marker so the patcher can confirm the real fix was appended (not a stale/empty stub).
#[used]
#[no_mangle]
#[link_section = ".text"]
static KLFX_MARKER: [u8; 4] = *b"KLFX";

#[inline(always)]
fn thumb(addr: u32) -> u32 {
    addr | 1
}

#[inline(always)]
unsafe fn read32(addr: u32) -> u32 {
    core::ptr::read_volatile(addr as *const u32)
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

/// True when the interface has a non-zero IPv4 address (associated + DHCP done).
/// Reading the netif directly avoids any SDK call ABI; null-guarded against early boot.
/// NOTE: the netif pointer global and the `+4` IP offset were recovered statically (Ghidra) and
/// validated only against a synthetic netif in emulation — not yet confirmed on real silicon.
#[inline(always)]
unsafe fn wifi_connected() -> bool {
    let netif = read32(NETIF_PTR_GLOBAL);
    if netif == 0 {
        return false;
    }
    read32(netif + NETIF_IP_OFFSET) != 0
}

/// Replaces the `FUN_30000346(timer)` call in HomeKitJobManager_Loop.
/// `r0` already holds the timer pointer (the firmware did `mov r0, r5` before the BL).
#[no_mangle]
pub extern "C" fn reconnect_followup(timer: u32) {
    unsafe {
        if timer == 0 {
            return; // defensive: never dereference a null timer
        }
        if wifi_connected() {
            // Healthy: keep the original one-shot behavior (stop retrying).
            call_void_u32(ADDR_DISABLE_TIMER, timer);
        } else {
            // Still down: re-arm so the loop tries again in RETRY_MS (the fix).
            let now = call_ret_u32(ADDR_CLOCK_MS);
            call_arm_timer(ADDR_ARM_TIMER, timer, now, RETRY_MS);
        }
    }
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    loop {}
}
