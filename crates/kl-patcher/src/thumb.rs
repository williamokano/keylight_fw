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
