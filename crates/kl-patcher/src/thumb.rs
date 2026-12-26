//! Codificação/decodificação das poucas instruções Thumb-2 que o patcher precisa.
//! Referência: ARMv7-M ARM, encoding T1 de BL e o NOP de 16 bits.

/// NOP Thumb de 16 bits (0xBF00) em little-endian.
pub const NOP16: [u8; 2] = [0x00, 0xBF];

/// Codifica `BL <target>` (T1, 32 bits) a partir do endereço da instrução.
/// `pc` é o endereço onde a instrução fica; `target` o destino (par).
/// Retorna os 4 bytes em little-endian (ordem de arquivo).
pub fn encode_bl(pc: u32, target: u32) -> anyhow::Result<[u8; 4]> {
    let off = (target as i64) - (pc as i64 + 4);
    if off % 2 != 0 {
        anyhow::bail!("alvo do BL não é par: 0x{target:08x}");
    }
    if !(-(1 << 24)..(1 << 24)).contains(&off) {
        anyhow::bail!("BL fora de alcance (±16 MiB): offset {off}");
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

/// Decodifica um `BL` T1 (4 bytes LE) para o endereço de destino.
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
        // O BL real no firmware: 0x30000434 -> 0x30000346, bytes ff f7 87 ff.
        let pc = 0x3000_0434;
        let target = 0x3000_0346;
        let bytes = encode_bl(pc, target).unwrap();
        assert_eq!(bytes, [0xff, 0xf7, 0x87, 0xff], "encode BL do firmware");
        assert_eq!(decode_bl(bytes, pc), target, "decode BL do firmware");
    }

    #[test]
    fn bl_to_stub() {
        // Redirecionar a chamada para o stub anexado em 0x30088000.
        let pc = 0x3000_0434;
        let target = 0x3008_8000;
        let bytes = encode_bl(pc, target).unwrap();
        assert_eq!(decode_bl(bytes, pc), target);
    }

    #[test]
    fn bl_odd_target_rejected() {
        assert!(encode_bl(0x3000_0434, 0x3008_8001).is_err());
    }
}
