//! Recover function names from the firmware's own trace strings.
//!
//! The Elgato/Realtek code traces with a macro of the form
//!
//! ```text
//! TRACE("[%s: %s:%d:%s] ...", __func__, __FILE__, __LINE__, ...)
//! ```
//!
//! so most functions carry their own name as an ordinary C string and load its
//! address inside the function body. On the Key Light (board 53, RTKWin format)
//! the compiler loads those addresses mostly with `addw rd, pc, #imm` (PC-relative),
//! and sometimes with `adr`, a literal-pool `ldr`, or a `movw`/`movt` pair.
//!
//! This module finds every name-like string, finds the instruction that loads each
//! name's address, attributes it to the function that contains it (the nearest
//! preceding Thumb prologue), and names a function when exactly one distinct name
//! is loaded inside it. It is the Rust port of the former `scripts/recover_symbols.py`
//! (itself the Ghidra-free port of the idea in schlarpc/elgato-key-light-mini-firmware-re,
//! `tools/ghidra_symbols.py`, MIT). `scripts/diff_symbols.sh` checks its output for
//! parity against the committed golden `scripts/symbols.json` (and, optionally, a
//! checked-out copy of the original Python) on the real firmware.
//!
//! A recovered name is a label, not a specification: read the function before
//! trusting it (the Mini's `IntFirmwareSignatureVerify` only checks header fields).

use crate::elgato::{Target, HEADER_SIZE};
use crate::thumb;
use anyhow::{bail, Context, Result};
use std::collections::{BTreeMap, BTreeSet};

/// A name-like C string: a C identifier of 5..=64 chars followed by NUL (byte mode).
const IDENT_RE: &str = r"(?-u)[A-Za-z_][A-Za-z0-9_]{4,63}\x00";
/// A string that looks like a function name — a known prefix, or lower-snake_case.
const LOOKS_LIKE_FUNC_RE: &str = concat!(
    r"^(dx|Int|Get_|Set_|HTTP|App|Elgato|WAC|OTA|Firmware|Light|Battery|Keypad",
    r"|Timer|Task|Wifi|WiFi|BLE|Ble|HAP|Handle|Application|Simple|Home|Accessory",
    r"|Pair|Identify)[A-Za-z0-9_]*$",
    r"|^[a-z][a-z0-9]*_[A-Za-z0-9_]+$"
);

/// One or more loaded regions, addressed by virtual address.
pub struct Image {
    pub regions: Vec<(u32, Vec<u8>)>,
}

impl Image {
    // Addresses are taken as u64 so that address arithmetic in the scan (e.g.
    // `addr + d` in the MOVT lookahead) can never overflow or wrap: an address
    // past the end of every region simply matches nothing and returns `None`,
    // exactly as the Python oracle's arbitrary-precision ints did.
    fn region(&self, addr: u64) -> Option<(u32, &[u8])> {
        for (base, data) in &self.regions {
            if *base as u64 <= addr && addr < *base as u64 + data.len() as u64 {
                return Some((*base, data));
            }
        }
        None
    }

    fn u16(&self, addr: u64) -> Option<u16> {
        let (base, data) = self.region(addr)?;
        if addr + 2 > base as u64 + data.len() as u64 {
            return None;
        }
        let o = (addr - base as u64) as usize;
        Some(u16::from_le_bytes([data[o], data[o + 1]]))
    }

    fn u32(&self, addr: u64) -> Option<u32> {
        let (base, data) = self.region(addr)?;
        if addr + 4 > base as u64 + data.len() as u64 {
            return None;
        }
        let o = (addr - base as u64) as usize;
        Some(u32::from_le_bytes([
            data[o],
            data[o + 1],
            data[o + 2],
            data[o + 3],
        ]))
    }
}

/// Split `Firmware_Key_Light.bin` into its two code regions.
///
/// Layout: 128-byte Elgato header, then an RTKWin payload whose first 32 bytes
/// give section 0's size and load address (0x10006000). Section 0 is the SRAM SDK
/// region; everything after it is the SDRAM application at 0x30000000.
pub fn regions_from_firmware(data: &[u8]) -> Result<Vec<(u32, Vec<u8>)>> {
    let payload = data
        .get(HEADER_SIZE..)
        .context("file smaller than the 128-byte Elgato header")?;
    if payload.get(0x14..0x1A) != Some(b"RTKWin".as_slice()) {
        bail!("not an RTKWin image (unexpected payload magic)");
    }
    let size = u32::from_le_bytes(payload[0..4].try_into().unwrap()) as usize;
    let load = u32::from_le_bytes(payload[4..8].try_into().unwrap());
    let s0 = payload
        .get(0x20..0x20 + size)
        .with_context(|| format!("RTKWin section 0 (size {size}) runs past the file"))?
        .to_vec();
    let sdram = payload[0x20 + size..].to_vec();
    Ok(vec![(load, s0), (Target::SDRAM_BASE, sdram)])
}

fn find_names(regions: &[(u32, Vec<u8>)]) -> BTreeMap<u32, String> {
    let ident = regex::bytes::Regex::new(IDENT_RE).expect("valid IDENT regex");
    let looks = regex::Regex::new(LOOKS_LIKE_FUNC_RE).expect("valid name regex");
    let mut out = BTreeMap::new();
    for (base, data) in regions {
        for m in ident.find_iter(data) {
            // Strip the trailing NUL; every matched byte is an ASCII identifier char.
            let bytes = &data[m.start()..m.end() - 1];
            let s = String::from_utf8_lossy(bytes);
            if looks.is_match(&s) {
                out.insert(base + m.start() as u32, s.into_owned());
            }
        }
    }
    out
}

/// If the instruction at `addr` loads the address of a known name string, return
/// that name's virtual address. Handles addw/subw, adr, ldr-literal, movw/movt.
fn ref_target(img: &Image, addr: u32, names: &BTreeMap<u32, String>) -> Option<u32> {
    let a = addr as u64;
    let hw = img.u16(a)?;

    // ADR.W: addw/subw rd, pc, #imm12
    if hw == 0xF20F || hw == 0xF2AF {
        let hw2 = img.u16(a + 2)?;
        let tgt = thumb::adr_w_target(hw, hw2, addr)?;
        return names.contains_key(&tgt).then_some(tgt);
    }

    // ADR T1
    if (0xA000..=0xA7FF).contains(&hw) {
        let tgt = thumb::adr_t1_target(hw, addr).unwrap();
        return names.contains_key(&tgt).then_some(tgt);
    }

    // LDR literal T1: load a pool word, match its *value*.
    if (0x4800..=0x4FFF).contains(&hw) {
        let pool = thumb::ldr_lit_t1_pool(hw, addr).unwrap();
        let val = img.u32(pool as u64)?;
        return names.contains_key(&val).then_some(val);
    }

    // LDR.W literal T2
    if hw == 0xF8DF || hw == 0xF85F {
        let hw2 = img.u16(a + 2)?;
        let pool = thumb::ldr_lit_t2_pool(hw, hw2, addr).unwrap();
        let val = img.u32(pool as u64)?;
        return names.contains_key(&val).then_some(val);
    }

    // MOVW rd,#lo shortly followed by MOVT rd,#hi. The second-halfword read sits
    // *inside* the opcode guard, so correctness does not depend on this being the
    // last arm (mirrors the Python's `if (hw & 0xFBF0) == 0xF240:` block).
    if hw & 0xFBF0 == 0xF240 {
        let hw2 = img.u16(a + 2)?;
        let (rd, lo) = thumb::movw_parts(hw, hw2).expect("opcode guard guarantees MOVW");
        let mut d = 4u64;
        while d < 24 {
            if let Some(g) = img.u16(a + d) {
                if g & 0xFBF0 == 0xF2C0 {
                    if let Some(g2) = img.u16(a + d + 2) {
                        if (g2 >> 8) & 0xF == rd as u16 {
                            let (_, hi) = thumb::movt_parts(g, g2).expect("mask checked above");
                            let tgt = (hi << 16) | lo;
                            return names.contains_key(&tgt).then_some(tgt);
                        }
                    }
                }
            }
            d += 2;
        }
    }
    None
}

/// Nearest preceding Thumb prologue (`push {..,lr}` / `push.w {..,lr}`).
fn prologue_before(img: &Image, addr: u32, limit: u32) -> Option<u32> {
    let mut a = addr & !1;
    while addr - a <= limit {
        if let Some(hw) = img.u16(a as u64) {
            if hw & 0xFF00 == 0xB500 {
                return Some(a);
            }
            if hw == 0xE92D && (img.u16(a as u64 + 2).unwrap_or(0) & 0x4000) != 0 {
                return Some(a);
            }
        }
        if a < 2 {
            break;
        }
        a -= 2;
    }
    None
}

/// The recovered name map: functions named by a unique trace string, and the
/// ones where more than one name was found inside a single function.
pub struct Symbols {
    pub resolved: BTreeMap<u32, String>,
    pub ambiguous: BTreeMap<u32, Vec<String>>,
    pub candidate_names: usize,
    pub sites: usize,
}

/// Run the full recovery over the given regions.
pub fn recover(regions: Vec<(u32, Vec<u8>)>, limit: u32) -> Symbols {
    let img = Image { regions };
    let names = find_names(&img.regions);

    let mut func_names: BTreeMap<u32, BTreeSet<String>> = BTreeMap::new();
    let mut sites = 0usize;
    for (base, data) in &img.regions {
        let end = data.len().saturating_sub(1);
        let mut off = 0usize;
        while off < end {
            // Panic-free even if a caller passes a region near the top of the
            // address space; `cmd_symbols` also validates this up front.
            let Some(addr) = base.checked_add(off as u32) else {
                break;
            };
            if let Some(tgt) = ref_target(&img, addr, &names) {
                if let Some(entry) = prologue_before(&img, addr, limit) {
                    sites += 1;
                    func_names
                        .entry(entry)
                        .or_default()
                        .insert(names[&tgt].clone());
                }
            }
            off += 2;
        }
    }

    let mut resolved = BTreeMap::new();
    let mut ambiguous = BTreeMap::new();
    for (entry, set) in func_names {
        if set.len() == 1 {
            resolved.insert(entry, set.into_iter().next().unwrap());
        } else {
            ambiguous.insert(entry, set.into_iter().collect());
        }
    }

    Symbols {
        resolved,
        ambiguous,
        candidate_names: names.len(),
        sites,
    }
}

/// Emit a JSON string literal the way Python's `json.dumps` does for the escapes
/// that can occur here. The recovered names are ASCII identifiers (`IDENT_RE`
/// admits only `[A-Za-z0-9_]`), so in practice only the plain branch ever runs;
/// the quote/backslash/control escapes are here so the serializer still produces
/// *valid* JSON if it is ever reused for other data. Non-ASCII is passed through
/// as UTF-8 (valid JSON) rather than `\u`-escaped — unreachable for these names,
/// and the one spot where output would differ from `ensure_ascii=True` dumps.
fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Serialize to the exact byte layout of the Python tool's `json.dumps(indent=2)`
/// output (plus a trailing newline), so the committed `scripts/symbols.json` and a
/// byte-level diff against the oracle both stay meaningful.
pub fn to_json(sym: &Symbols) -> String {
    let mut s = String::new();
    s.push_str("{\n");

    s.push_str("  \"resolved\": ");
    if sym.resolved.is_empty() {
        s.push_str("{}");
    } else {
        s.push_str("{\n");
        let mut it = sym.resolved.iter().peekable();
        while let Some((e, name)) = it.next() {
            s.push_str(&format!(
                "    {}: {}",
                json_string(&format!("{e:#010x}")),
                json_string(name)
            ));
            s.push_str(if it.peek().is_some() { ",\n" } else { "\n" });
        }
        s.push_str("  }");
    }
    s.push_str(",\n");

    s.push_str("  \"ambiguous\": ");
    if sym.ambiguous.is_empty() {
        s.push_str("{}");
    } else {
        s.push_str("{\n");
        let mut it = sym.ambiguous.iter().peekable();
        while let Some((e, list)) = it.next() {
            s.push_str(&format!("    {}: [\n", json_string(&format!("{e:#010x}"))));
            let mut jt = list.iter().peekable();
            while let Some(name) = jt.next() {
                s.push_str(&format!("      {}", json_string(name)));
                s.push_str(if jt.peek().is_some() { ",\n" } else { "\n" });
            }
            s.push_str("    ]");
            s.push_str(if it.peek().is_some() { ",\n" } else { "\n" });
        }
        s.push_str("  }");
    }

    s.push_str("\n}\n");
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a tiny code region: a push{lr} prologue, then a `movw/movt` that
    /// loads the address of a name string placed later in the same region.
    fn region_with_name(base: u32, name: &str, name_at: u32) -> Vec<u8> {
        let mut data = vec![0u8; 0x200];
        // prologue at offset 0: push {lr}  (0xB500)
        data[0..2].copy_from_slice(&0xB500u16.to_le_bytes());
        // movw r0, #lo ; movt r0, #hi  at offset 4, loading `name_at`
        let lo = name_at & 0xFFFF;
        let hi = name_at >> 16;
        let (mw1, mw2) = encode_movw(0, lo as u16);
        let (mt1, mt2) = encode_movt(0, hi as u16);
        data[4..6].copy_from_slice(&mw1.to_le_bytes());
        data[6..8].copy_from_slice(&mw2.to_le_bytes());
        data[8..10].copy_from_slice(&mt1.to_le_bytes());
        data[10..12].copy_from_slice(&mt2.to_le_bytes());
        // the name string at (name_at - base), NUL-terminated
        let off = (name_at - base) as usize;
        data[off..off + name.len()].copy_from_slice(name.as_bytes());
        data[off + name.len()] = 0;
        data
    }

    fn encode_movw(rd: u8, imm: u16) -> (u16, u16) {
        let i = (imm >> 11) & 1;
        let imm4 = (imm >> 12) & 0xF;
        let imm3 = (imm >> 8) & 7;
        let imm8 = imm & 0xFF;
        let hw1 = 0xF240 | (i << 10) | imm4;
        let hw2 = (imm3 << 12) | ((rd as u16) << 8) | imm8;
        (hw1, hw2)
    }

    fn encode_movt(rd: u8, imm: u16) -> (u16, u16) {
        let (hw1, hw2) = encode_movw(rd, imm);
        (hw1 | 0x0080, hw2) // MOVW 0xF240 -> MOVT 0xF2C0
    }

    fn put(data: &mut [u8], off: usize, hw: u16) {
        data[off..off + 2].copy_from_slice(&hw.to_le_bytes());
    }
    fn put_u32(data: &mut [u8], off: usize, v: u32) {
        data[off..off + 4].copy_from_slice(&v.to_le_bytes());
    }
    fn put_name(data: &mut [u8], off: usize, name: &str) {
        data[off..off + name.len()].copy_from_slice(name.as_bytes());
        data[off + name.len()] = 0;
    }

    const B: u32 = 0x3000_0000; // a 4-byte-aligned region base used by the tests

    // Each test lays a `push {lr}` at offset 0, one address-load instruction at
    // offset 4, and (for the two forms below) a NUL-terminated name string, so the
    // *whole* `recover` pipeline runs for every load form — not just the pure
    // decoders in thumb.rs. With base `B` 4-aligned, `thumb_pc` at offset 4 is
    // `(B + 8) & !3 == B + 8`.

    #[test]
    fn ldr_literal_t1_resolves_end_to_end() {
        // ldr r0, [pc, #0x38] @ B+4 -> pool at B+0x40; pool word holds the name vaddr.
        let mut data = vec![0u8; 0x200];
        put(&mut data, 0, 0xB500); // push {lr}
        put(&mut data, 4, 0x480E); // ldr r0, [pc, #0x38]
        put_u32(&mut data, 0x40, B + 0x100); // pool word = &name
        put_name(&mut data, 0x100, "dxLdrT1_Target");
        let sym = recover(vec![(B, data)], 0x1000);
        assert_eq!(
            sym.resolved.get(&B).map(String::as_str),
            Some("dxLdrT1_Target")
        );
    }

    #[test]
    fn ldr_literal_t2_resolves_end_to_end() {
        // ldr.w r0, [pc, #0x3C] @ B+4 -> pool at B+0x44 (the add form, 0xF8DF).
        let mut data = vec![0u8; 0x200];
        put(&mut data, 0, 0xB500);
        put(&mut data, 4, 0xF8DF);
        put(&mut data, 6, 0x003C);
        put_u32(&mut data, 0x44, B + 0x100);
        put_name(&mut data, 0x100, "dxLdrT2_Target");
        let sym = recover(vec![(B, data)], 0x1000);
        assert_eq!(
            sym.resolved.get(&B).map(String::as_str),
            Some("dxLdrT2_Target")
        );
    }

    #[test]
    fn adr_w_resolves_end_to_end() {
        // addw r0, pc, #0x28 @ B+4 -> B+8+0x28 = B+0x30.
        let mut data = vec![0u8; 0x200];
        put(&mut data, 0, 0xB500);
        put(&mut data, 4, 0xF20F);
        put(&mut data, 6, 0x0028);
        put_name(&mut data, 0x30, "dxAdrW_Target");
        let sym = recover(vec![(B, data)], 0x1000);
        assert_eq!(
            sym.resolved.get(&B).map(String::as_str),
            Some("dxAdrW_Target")
        );
    }

    #[test]
    fn adr_t1_resolves_end_to_end() {
        // adr r0, #0x28 @ B+4 -> B+8+0x28 = B+0x30.
        let mut data = vec![0u8; 0x200];
        put(&mut data, 0, 0xB500);
        put(&mut data, 4, 0xA00A); // adr r0, #0x28  (imm8=0xA, *4)
        put_name(&mut data, 0x30, "dxAdrT1_Target");
        let sym = recover(vec![(B, data)], 0x1000);
        assert_eq!(
            sym.resolved.get(&B).map(String::as_str),
            Some("dxAdrT1_Target")
        );
    }

    #[test]
    fn push_w_with_lr_is_a_prologue_without_it_is_not() {
        // push.w {lr} = 0xE92D 0x4000 (bit 14 = LR in the register list).
        let mut data = vec![0u8; 0x200];
        put(&mut data, 0, 0xE92D);
        put(&mut data, 2, 0x4000);
        let (mw1, mw2) = encode_movw(0, (B + 0x100) as u16);
        let (mt1, mt2) = encode_movt(0, ((B + 0x100) >> 16) as u16);
        put(&mut data, 4, mw1);
        put(&mut data, 6, mw2);
        put(&mut data, 8, mt1);
        put(&mut data, 10, mt2);
        put_name(&mut data, 0x100, "dxPushW_Fn");
        let sym = recover(vec![(B, data.clone())], 0x1000);
        assert_eq!(sym.resolved.get(&B).map(String::as_str), Some("dxPushW_Fn"));

        // Same, but the push.w does NOT include LR (bit 14 clear) -> not a prologue.
        put(&mut data, 2, 0x0010); // push.w {r4}
        let sym = recover(vec![(B, data)], 0x1000);
        assert!(
            sym.resolved.is_empty(),
            "push.w without LR must not count as a prologue"
        );
    }

    #[test]
    fn snake_case_arm_matches() {
        // The lower-snake_case arm of LOOKS_LIKE_FUNC — catches names like the
        // headline `wifi_autoreconnect`, which no prefix arm would match.
        let sym = recover(
            vec![(B, region_with_name(B, "wifi_autoreconnect", B + 0x100))],
            0x1000,
        );
        assert_eq!(
            sym.resolved.get(&B).map(String::as_str),
            Some("wifi_autoreconnect")
        );
    }

    #[test]
    fn ident_lower_length_bound_is_five_chars() {
        // IDENT is `[A-Za-z_][A-Za-z0-9_]{4,63}` = 5..=64 chars. A 5-char name that
        // also passes the snake arm resolves; the 4-char one is below IDENT's floor.
        let five = recover(vec![(B, region_with_name(B, "a_bcd", B + 0x100))], 0x1000);
        assert_eq!(five.resolved.get(&B).map(String::as_str), Some("a_bcd"));
        let four = recover(vec![(B, region_with_name(B, "a_bc", B + 0x100))], 0x1000);
        assert!(
            four.resolved.is_empty(),
            "4-char identifier is below the IDENT floor"
        );
    }

    #[test]
    fn regions_from_firmware_splits_and_validates() {
        // 128-byte header, then RTKWin payload: size/load at [0..8], magic at
        // [0x14..0x1A], section 0 at [0x20..0x20+size], SDRAM after.
        let s0 = [0xAAu8, 0xBB, 0xCC, 0xDD];
        let mut data = vec![0u8; HEADER_SIZE];
        let mut payload = vec![0u8; 0x20];
        payload[0..4].copy_from_slice(&(s0.len() as u32).to_le_bytes());
        payload[4..8].copy_from_slice(&0x1000_6000u32.to_le_bytes());
        payload[0x14..0x1A].copy_from_slice(b"RTKWin");
        payload.extend_from_slice(&s0);
        payload.extend_from_slice(&[0x11, 0x22]); // SDRAM bytes
        data.extend_from_slice(&payload);

        let regions = regions_from_firmware(&data).unwrap();
        assert_eq!(regions.len(), 2);
        assert_eq!(regions[0], (0x1000_6000, s0.to_vec()));
        assert_eq!(regions[1], (Target::SDRAM_BASE, vec![0x11, 0x22]));

        // Error paths.
        assert!(regions_from_firmware(&[0u8; HEADER_SIZE - 1]).is_err()); // too short
        let mut bad = data.clone();
        bad[HEADER_SIZE + 0x14] = b'X'; // break the magic
        assert!(regions_from_firmware(&bad).is_err());
        let mut huge = data.clone();
        huge[HEADER_SIZE..HEADER_SIZE + 4].copy_from_slice(&u32::MAX.to_le_bytes()); // size overflows file
        assert!(
            regions_from_firmware(&huge).is_err(),
            "oversized section-0 size must error (Python silently truncated)"
        );
    }

    #[test]
    fn resolves_a_uniquely_named_function() {
        let base = 0x3000_0000;
        let name_at = base + 0x100;
        let region = region_with_name(base, "dxTask_Run", name_at);
        let sym = recover(vec![(base, region)], 0x1000);
        assert_eq!(
            sym.resolved.get(&base).map(String::as_str),
            Some("dxTask_Run")
        );
        assert!(sym.ambiguous.is_empty());
    }

    #[test]
    fn two_names_in_one_function_are_ambiguous() {
        // One prologue, two movw/movt loads of two different names.
        let base = 0x3000_0000;
        let mut data = vec![0u8; 0x200];
        data[0..2].copy_from_slice(&0xB500u16.to_le_bytes());
        for (slot, (name_at, _n)) in [(base + 0x100, "WiFiScan"), (base + 0x120, "dxWiFi_Connect")]
            .iter()
            .enumerate()
        {
            let o = 4 + slot * 8;
            let lo = name_at & 0xFFFF;
            let hi = name_at >> 16;
            let (mw1, mw2) = encode_movw(0, lo as u16);
            let (mt1, mt2) = encode_movt(0, hi as u16);
            data[o..o + 2].copy_from_slice(&mw1.to_le_bytes());
            data[o + 2..o + 4].copy_from_slice(&mw2.to_le_bytes());
            data[o + 4..o + 6].copy_from_slice(&mt1.to_le_bytes());
            data[o + 6..o + 8].copy_from_slice(&mt2.to_le_bytes());
        }
        for (name_at, n) in [(base + 0x100, "WiFiScan"), (base + 0x120, "dxWiFi_Connect")] {
            let off = (name_at - base) as usize;
            data[off..off + n.len()].copy_from_slice(n.as_bytes());
            data[off + n.len()] = 0;
        }
        let sym = recover(vec![(base, data)], 0x1000);
        assert!(sym.resolved.is_empty());
        // Both names sit in one function -> ambiguous, listed sorted ('W' < 'd').
        assert_eq!(
            sym.ambiguous.get(&base),
            Some(&vec!["WiFiScan".to_string(), "dxWiFi_Connect".to_string()])
        );
    }

    #[test]
    fn name_regex_filters_non_function_strings() {
        // "ZZTOP_banner" is a valid C identifier but matches neither arm of the
        // name filter, so it must not be collected as a name.
        let base = 0x3000_0000;
        let region = region_with_name(base, "ZZTOP_banner", base + 0x100);
        let sym = recover(vec![(base, region)], 0x1000);
        assert!(
            sym.resolved.is_empty(),
            "uppercase-prefixed junk must be filtered"
        );
    }

    #[test]
    fn json_shape_matches_python_dumps() {
        let mut resolved = BTreeMap::new();
        resolved.insert(0x3000_0000u32, "dxTask_Run".to_string());
        let mut ambiguous = BTreeMap::new();
        ambiguous.insert(
            0x3000_1340u32,
            vec!["WiFiScan".to_string(), "dxWiFi".to_string()],
        );
        let sym = Symbols {
            resolved,
            ambiguous,
            candidate_names: 2,
            sites: 2,
        };
        let expected = "{\n  \"resolved\": {\n    \"0x30000000\": \"dxTask_Run\"\n  },\n  \"ambiguous\": {\n    \"0x30001340\": [\n      \"WiFiScan\",\n      \"dxWiFi\"\n    ]\n  }\n}\n";
        assert_eq!(to_json(&sym), expected);
    }

    #[test]
    fn json_empty_maps_render_as_braces() {
        let sym = Symbols {
            resolved: BTreeMap::new(),
            ambiguous: BTreeMap::new(),
            candidate_names: 0,
            sites: 0,
        };
        assert_eq!(
            to_json(&sym),
            "{\n  \"resolved\": {},\n  \"ambiguous\": {}\n}\n"
        );
    }
}
