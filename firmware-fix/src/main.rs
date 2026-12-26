//! Wi-Fi reconnect fix for the Elgato Key Light (board 53, firmware 1.0.3-222).
//!
//! This code is compiled to Thumb-2 (Cortex-M3), appended to the end of the image
//! (at 0x30088000) by `kl-patcher`, and called IN PLACE OF the instruction that
//! disabled the reconnect timer at 0x30000434 (the one-shot bug).
//!
//! It has no libc and no SDK linked: it calls the firmware functions by their absolute
//! addresses, found by reverse engineering. On Cortex-M, bit 0 of the branch target
//! selects Thumb mode, hence the `| 1`.
#![no_std]
#![no_main]

use core::panic::PanicInfo;

// ==== Firmware 1.0.3-222 addresses (verified in Ghidra) ====
/// FUN_30000346: memset(timer, 0, 0xC) -> zeroes and DISABLES the timer (original behavior).
const ADDR_DISABLE_TIMER: u32 = 0x3000_0346;
/// FUN_30000380: timer[0]=start; timer[1]=interval; timer[2]=1 (enable / re-arm).
const ADDR_ARM_TIMER: u32 = 0x3000_0380;
/// Millisecond clock used by the loop (thunk_EXT_FUN_10014d2c).
const ADDR_CLOCK_MS: u32 = 0x1001_4d2c;

/// Link-status function ("is wifi connected?"). NOT YET LOCATED in the RE.
/// While it is 0, `kl-patcher` REFUSES to produce a production image with the
/// `detour` strategy — so we never ship a patch that reconnects when idle.
/// Fill with the address of wifi_is_connected_to_ap (or an equivalent global flag).
#[cfg(not(feature = "validate"))]
const ADDR_WIFI_IS_CONNECTED: u32 = 0x0000_0000;
/// Validation variant: a sentinel address the emulator hooks.
#[cfg(feature = "validate")]
const ADDR_WIFI_IS_CONNECTED: u32 = 0x3009_9000;

/// Interval between reconnect attempts (ms). 3s is a reasonable compromise.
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

/// Replaces the `FUN_30000346(timer)` call in HomeKitJobManager_Loop.
/// `r0` already holds the timer pointer (the firmware did `mov r0, r5` before the BL).
///
/// Correct logic: re-arm the timer while still disconnected (periodic retry), and only
/// disable it once the link is back (original behavior, avoids reconnecting when healthy).
#[no_mangle]
pub extern "C" fn reconnect_followup(timer: u32) {
    unsafe {
        // If we can't check the link (address not filled in), fall back to the ORIGINAL
        // behavior (disable) — never to an endless retry.
        if ADDR_WIFI_IS_CONNECTED != 0 && call_ret_u32(ADDR_WIFI_IS_CONNECTED) != 0 {
            call_void_u32(ADDR_DISABLE_TIMER, timer);
        } else if ADDR_WIFI_IS_CONNECTED != 0 {
            let now = call_ret_u32(ADDR_CLOCK_MS);
            call_arm_timer(ADDR_ARM_TIMER, timer, now, RETRY_MS);
        } else {
            // Safe fallback while the link-status RE is not done.
            call_void_u32(ADDR_DISABLE_TIMER, timer);
        }
    }
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    loop {}
}
