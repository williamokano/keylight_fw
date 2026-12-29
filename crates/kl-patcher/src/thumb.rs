//! Encoding/decoding of the few Thumb-2 instructions the patcher needs.
//! Reference: ARMv7-M ARM, BL encoding T1 and the 16-bit NOP.

/// 16-bit Thumb NOP (0xBF00), little-endian (file order).
pub const NOP16: [u8; 2] = [0x00, 0xBF];

/// Encode `BL <target>` (T1, 32-bit) given the instruction address.
/// `pc` is the address the instruction sits at; `target` the (even) destination.
/// Returns the 4 bytes in little-endian (file order).
pub fn encode_bl(pc: u32, target: u32) -> anyhow::Result<[u8; 4]> {
    let off = (target as i64) - (pc as i64 + 4);
    if off % 2 != 0 {
        anyhow::bail!("BL target is not even: 0x{target:08x}");
    }
    if !(-(1 << 24)..(1 << 24)).contains(&off) {
        anyhow::bail!("BL out of range (±16 MiB): offset {off}");
    }
    let off = off as u32 & 0x01FF_FFFF; // 25 bits
    let s = (off >> 24) & 1;
    let i1 = (off >> 23) & 1;
    let i2 = (off >> 22) & 1;
    let imm10 = (off >> 12) & 0x3FF;
    let imm11 = (off >> 1) & 0x7FF;
    let j1 = (!i1 & 1) ^ s;
    let j2 = (!i2 & 1) ^ s;
    let hw1 = 0xF000 | (s << 10) | imm10;
    let hw2 = 0xD000 | (j1 << 13) | (j2 << 11) | imm11;
    Ok([
        (hw1 & 0xFF) as u8,
        (hw1 >> 8) as u8,
        (hw2 & 0xFF) as u8,
        (hw2 >> 8) as u8,
    ])
}

/// Decode a `BL` T1 (4 LE bytes) to its destination address.
pub fn decode_bl(bytes: [u8; 4], pc: u32) -> u32 {
    let hw1 = u16::from_le_bytes([bytes[0], bytes[1]]) as u32;
    let hw2 = u16::from_le_bytes([bytes[2], bytes[3]]) as u32;
    let s = (hw1 >> 10) & 1;
    let imm10 = hw1 & 0x3FF;
    let j1 = (hw2 >> 13) & 1;
    let j2 = (hw2 >> 11) & 1;
    let imm11 = hw2 & 0x7FF;
    let i1 = 1 - (j1 ^ s);
    let i2 = 1 - (j2 ^ s);
    let mut off = (s << 24) | (i1 << 23) | (i2 << 22) | (imm10 << 12) | (imm11 << 1);
    if off & (1 << 24) != 0 {
        off = off.wrapping_sub(1 << 25);
    }
    pc.wrapping_add(4).wrapping_add(off)
}

// ---------------------------------------------------------------------------
// Address-generating loads used by symbol recovery (see `symbols.rs`).
//
// Each decoder is a *pure* function of the instruction halfword(s) and the
// address the instruction sits at. The ones that read a literal pool return the
// pool word's *address* (the caller reads the word from the image), so that
// everything here stays memory-free and unit-testable with hand-encoded bytes.
// `addr` is the address of the first halfword; the Thumb PC reads as
// `(addr + 4) & ~3` for these forms.
// ---------------------------------------------------------------------------

#[inline]
fn thumb_pc(addr: u32) -> u32 {
    addr.wrapping_add(4) & !3
}

/// `ADR.W` — `addw rd, pc, #imm12` (hw1 `0xF20F`) or `subw rd, pc, #imm12`
/// (hw1 `0xF2AF`). Returns the referenced address, or `None` if `hw1` is not an
/// ADR.W or the second halfword is malformed (bit 15 set).
pub fn adr_w_target(hw1: u16, hw2: u16, addr: u32) -> Option<u32> {
    if hw1 != 0xF20F && hw1 != 0xF2AF {
        return None;
    }
    if hw2 & 0x8000 != 0 {
        return None;
    }
    let imm =
        (((hw1 as u32 >> 10) & 1) << 11) | (((hw2 as u32 >> 12) & 7) << 8) | (hw2 as u32 & 0xFF);
    let pc = thumb_pc(addr);
    Some(if hw1 == 0xF20F {
        pc.wrapping_add(imm)
    } else {
        pc.wrapping_sub(imm)
    })
}

/// `ADR` T1 — `adr rd, label` (`0xA000..=0xA7FF`), PC-relative `+imm8*4`.
pub fn adr_t1_target(hw: u16, addr: u32) -> Option<u32> {
    if !(0xA000..=0xA7FF).contains(&hw) {
        return None;
    }
    Some(thumb_pc(addr).wrapping_add((hw as u32 & 0xFF) * 4))
}

/// `LDR` literal T1 — `ldr rd, [pc, #imm8*4]` (`0x4800..=0x4FFF`). Returns the
/// *address of the pool word* to load (not its value).
pub fn ldr_lit_t1_pool(hw: u16, addr: u32) -> Option<u32> {
    if !(0x4800..=0x4FFF).contains(&hw) {
        return None;
    }
    Some(thumb_pc(addr).wrapping_add((hw as u32 & 0xFF) * 4))
}

/// `LDR.W` literal T2 — `ldr.w rd, [pc, #±imm12]` (hw1 `0xF8DF` add / `0xF85F`
/// sub). Returns the *address of the pool word* to load.
pub fn ldr_lit_t2_pool(hw1: u16, hw2: u16, addr: u32) -> Option<u32> {
    if hw1 != 0xF8DF && hw1 != 0xF85F {
        return None;
    }
    let imm = hw2 as u32 & 0x0FFF;
    let pc = thumb_pc(addr);
    Some(if hw1 == 0xF8DF {
        pc.wrapping_add(imm)
    } else {
        pc.wrapping_sub(imm)
    })
}

/// `MOVW rd, #imm16` (`0xF24x`/`0xF64x`). Returns `(rd, imm16)`.
pub fn movw_parts(hw1: u16, hw2: u16) -> Option<(u8, u32)> {
    if hw1 & 0xFBF0 != 0xF240 {
        return None;
    }
    let rd = ((hw2 >> 8) & 0xF) as u8;
    let imm = (((hw1 as u32 >> 10) & 1) << 11)
        | (((hw2 as u32 >> 12) & 7) << 8)
        | (hw2 as u32 & 0xFF)
        | ((hw1 as u32 & 0xF) << 12);
    Some((rd, imm))
}

/// `MOVT rd, #imm16` (`0xF2Cx`/`0xF6Cx`). Returns `(rd, imm16)` — the high half.
pub fn movt_parts(hw1: u16, hw2: u16) -> Option<(u8, u32)> {
    if hw1 & 0xFBF0 != 0xF2C0 {
        return None;
    }
    let rd = ((hw2 >> 8) & 0xF) as u8;
    let imm = (((hw1 as u32 >> 10) & 1) << 11)
        | (((hw2 as u32 >> 12) & 7) << 8)
        | (hw2 as u32 & 0xFF)
        | ((hw1 as u32 & 0xF) << 12);
    Some((rd, imm))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bl_roundtrip_firmware_site() {
        // The real BL in the firmware: 0x30000434 -> 0x30000346, bytes ff f7 87 ff.
        let pc = 0x3000_0434;
        let target = 0x3000_0346;
        let bytes = encode_bl(pc, target).unwrap();
        assert_eq!(bytes, [0xff, 0xf7, 0x87, 0xff], "encode firmware BL");
        assert_eq!(decode_bl(bytes, pc), target, "decode firmware BL");
    }

    #[test]
    fn bl_to_stub() {
        // Redirect the call to the stub appended at 0x30088000.
        let pc = 0x3000_0434;
        let target = 0x3008_8000;
        let bytes = encode_bl(pc, target).unwrap();
        assert_eq!(decode_bl(bytes, pc), target);
    }

    #[test]
    fn bl_odd_target_rejected() {
        assert!(encode_bl(0x3000_0434, 0x3008_8001).is_err());
    }

    #[test]
    fn bl_external_known_answers() {
        // Ground truth from keystone (KS_ARCH_ARM | KS_MODE_THUMB), independent of this encoder —
        // so a bug shared by encode AND decode (which the round-trip tests would miss) is caught.
        // Covers a large forward, a large backward, and both ±16 MiB boundary offsets.
        let vectors: [(u32, u32, [u8; 4]); 4] = [
            (0x3000_0000, 0x3040_0004, [0x00, 0xf0, 0x00, 0xf0]), // +4 MiB
            (0x3040_0000, 0x3000_0004, [0x00, 0xf4, 0x00, 0xf8]), // -4 MiB
            (0x0100_0000, 0x0200_0002, [0xff, 0xf3, 0xff, 0xd7]), // +((1<<24)-2), max
            (0x0200_0000, 0x0100_0004, [0x00, 0xf4, 0x00, 0xd0]), // -(1<<24), min
        ];
        for (pc, target, bytes) in vectors {
            assert_eq!(
                encode_bl(pc, target).unwrap(),
                bytes,
                "encode 0x{pc:08x}->0x{target:08x}"
            );
            assert_eq!(decode_bl(bytes, pc), target, "decode at pc=0x{pc:08x}");
        }
    }

    // Ground-truth encodings assembled with keystone (an independent assembler),
    // so the decoders are checked against it, not against themselves. Each vector
    // is annotated with the mnemonic + address it came from; regenerate with:
    //   from keystone import Ks, KS_ARCH_ARM, KS_MODE_THUMB
    //   Ks(KS_ARCH_ARM, KS_MODE_THUMB).asm("addw r0, pc, #0x10", 0x30000100)
    #[test]
    fn adr_w_add_and_sub() {
        // addw r0, pc, #0x10  @ 0x30000100  (bytes 0f f2 10 00)
        assert_eq!(adr_w_target(0xF20F, 0x0010, 0x3000_0100), Some(0x3000_0114));
        // subw r3, pc, #0x24  @ 0x30000200  (bytes af f2 24 03)
        assert_eq!(adr_w_target(0xF2AF, 0x0324, 0x3000_0200), Some(0x3000_01E0));
        assert_eq!(adr_w_target(0x4800, 0, 0x3000_0100), None); // not ADR.W
        assert_eq!(adr_w_target(0xF20F, 0x8000, 0x3000_0100), None); // bit15 set
    }

    #[test]
    fn adr_t1_and_ldr_literals() {
        // adr r0, #0x20          @ 0x30000100  (08 a0)
        assert_eq!(adr_t1_target(0xA008, 0x3000_0100), Some(0x3000_0124));
        // ldr r0, [pc, #0x40]    @ 0x30000100  (10 48)
        assert_eq!(ldr_lit_t1_pool(0x4810, 0x3000_0100), Some(0x3000_0144));
        // ldr.w r2, [pc, #0x100] @ 0x30000100  (df f8 00 21)
        assert_eq!(
            ldr_lit_t2_pool(0xF8DF, 0x2100, 0x3000_0100),
            Some(0x3000_0204)
        );
        assert_eq!(adr_t1_target(0x4800, 0x3000_0100), None);
        assert_eq!(ldr_lit_t1_pool(0xA000, 0x3000_0100), None);
    }

    #[test]
    fn movw_movt_compose_a_32bit_address() {
        // movw r1, #0x3456  (43 f2 56 41)  ;  movt r1, #0x3000  (c3 f2 00 01)
        let (rd_lo, lo) = movw_parts(0xF243, 0x4156).unwrap();
        let (rd_hi, hi) = movt_parts(0xF2C3, 0x0100).unwrap();
        assert_eq!((rd_lo, lo), (1, 0x3456));
        assert_eq!((rd_hi, hi), (1, 0x3000));
        assert_eq!((hi << 16) | lo, 0x3000_3456);
        assert_eq!(movw_parts(0xF2C3, 0x0100), None); // that's a MOVT, not MOVW
        assert_eq!(movt_parts(0xF243, 0x4156), None); // that's a MOVW, not MOVT
    }

    #[test]
    fn bl_range_boundaries() {
        let pc = 0x0100_0000u32;
        // largest even forward offset that fits: (1<<24)-2
        assert!(encode_bl(pc, pc.wrapping_add(4).wrapping_add((1 << 24) - 2)).is_ok());
        // one even step beyond -> out of range
        assert!(encode_bl(pc, pc.wrapping_add(4).wrapping_add(1 << 24)).is_err());
        // most-negative offset that fits: -(1<<24)
        let pc2 = 0x0200_0000u32;
        assert!(encode_bl(pc2, pc2.wrapping_add(4).wrapping_sub(1 << 24)).is_ok());
        assert!(encode_bl(pc2, pc2.wrapping_add(4).wrapping_sub((1 << 24) + 2)).is_err());
    }
}
