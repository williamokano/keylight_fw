//! Elgato firmware container format and the specific target of this fix.

use anyhow::{bail, Context, Result};
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use sha2::{Digest, Sha256, Sha512};

pub const HEADER_SIZE: usize = 128;
pub const MAGIC: u16 = 0x00CE;

// ---- Header offsets (little-endian), relative to the start of the .bin ----
const OFF_MAGIC: usize = 0;
const OFF_BOARD: usize = 45;
const OFF_VER_MAJOR: usize = 46;
const OFF_VER_MINOR: usize = 48;
const OFF_VER_PATCH: usize = 50;
const OFF_BUILD: usize = 52;
const OFF_PAYLOAD_SIZE: usize = 54;
const OFF_PAYLOAD_OFFSET: usize = 58;
const OFF_SIG_ID: usize = 62;
const OFF_SIGNATURE: usize = 64; // 64 bytes of Ed25519 signature

/// Elgato's slot-2 production Ed25519 public key. This is a *public* verification
/// key (it cannot sign); it is embedded in every shipped image and verifies all
/// eight firmware files in Control Center, our 1.0.3-222 build included.
/// Value from schlarpc/elgato-key-light-mini-firmware-re (tools/elgato_fw.py, MIT).
pub const SLOT2_PUBKEY: [u8; 32] = [
    0xcc, 0xe1, 0x30, 0xfd, 0xef, 0xb4, 0xf2, 0xb3, 0x35, 0xba, 0xed, 0x0c, 0x8a, 0x54, 0x32, 0x32,
    0x88, 0xc3, 0x7a, 0xb5, 0x1f, 0x16, 0x22, 0xc8, 0xb3, 0x3c, 0xb7, 0x8e, 0x7c, 0x6b, 0x21, 0xe8,
];

/// This tool's target: Elgato Key Light (MK.1), board 53, firmware 1.0.3-222.
pub struct Target;
impl Target {
    pub const BOARD: u8 = 53;
    pub const VERSION: (u16, u16, u16, u16) = (1, 0, 3, 222); // major.minor.patch-build
    pub const PAYLOAD_SIZE: u32 = 698_773;
    /// SHA-256 of the payload (the bytes after the 128-byte header).
    pub const PAYLOAD_SHA256: &'static str =
        "f681b49d97b136ae63b350a27d93fe58c935e82bd8dd05a73044456c0de3ff62";
    /// SHA-256 of the whole .bin (Firmware_Key_Light.bin from Control Center 1.9.x).
    pub const FULL_SHA256: &'static str =
        "57f48194dbec6ee989db6536a6cc0008cde84180301f73d1e7cd4935e3eb6c83";
    /// Expected SHA-256 of the deterministic `nop-disable` output. Regression gate.
    pub const EXPECTED_NOP_DISABLE_SHA256: &'static str =
        "9fd989b0e8979033f405494268589abe755f901ccdb42b0ccb6becfd87ca9a84";

    // ---- Image geography (recovered by reverse engineering) ----
    /// The SDRAM (app) region starts at this offset inside the PAYLOAD and maps to 0x30000000.
    pub const SDRAM_PAYLOAD_OFF: usize = 0x22B60;
    pub const SDRAM_BASE: u32 = 0x3000_0000;
    /// Patch site: the `bl 0x30000346` (disable timer), at address 0x30000434.
    pub const PATCH_SITE_ADDR: u32 = 0x3000_0434;
    pub const PATCH_SITE_PAYLOAD_OFF: usize = 0x22F94;
    /// Original bytes at that site (BL 0x30000346).
    pub const PATCH_SITE_ORIG: [u8; 4] = [0xFF, 0xF7, 0x87, 0xFF];
    /// Where the appended stub is linked (see firmware-fix/link.x).
    pub const STUB_BASE: u32 = 0x3008_8000;
}

#[derive(Debug, Clone)]
pub struct Header {
    pub magic: u16,
    pub board: u8,
    pub version: (u16, u16, u16, u16),
    pub payload_size: u32,
    pub payload_offset: u16,
    pub signature_id: u16,
}

impl Header {
    pub fn parse(bin: &[u8]) -> Result<Header> {
        if bin.len() < HEADER_SIZE {
            bail!("file smaller than the {HEADER_SIZE}-byte header");
        }
        let u16a = |o: usize| u16::from_le_bytes([bin[o], bin[o + 1]]);
        let u32a = |o: usize| u32::from_le_bytes([bin[o], bin[o + 1], bin[o + 2], bin[o + 3]]);
        Ok(Header {
            magic: u16a(OFF_MAGIC),
            board: bin[OFF_BOARD],
            version: (
                u16a(OFF_VER_MAJOR),
                u16a(OFF_VER_MINOR),
                u16a(OFF_VER_PATCH),
                u16a(OFF_BUILD),
            ),
            payload_size: u32a(OFF_PAYLOAD_SIZE),
            payload_offset: u16a(OFF_PAYLOAD_OFFSET),
            signature_id: u16a(OFF_SIG_ID),
        })
    }

    pub fn version_string(&self) -> String {
        let (a, b, c, d) = self.version;
        format!("{a}.{b}.{c}-{d}")
    }
}

pub fn sha256_hex(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// The exact byte range the Ed25519 signature covers: header bytes 0..64 (the
/// fields before the signature) followed by the payload.
fn signed_bytes(bin: &[u8], h: &Header) -> Result<Vec<u8>> {
    let start = h.payload_offset as usize;
    let end = start + h.payload_size as usize;
    let payload = bin
        .get(start..end)
        .with_context(|| format!("payload range {start}..{end} is outside the file"))?;
    let mut msg = Vec::with_capacity(64 + payload.len());
    msg.extend_from_slice(&bin[0..64]);
    msg.extend_from_slice(payload);
    Ok(msg)
}

/// Outcome of checking the firmware's Ed25519 signature.
pub struct SigCheck {
    pub signature_id: u16,
    /// None when we hold no public key for this slot; Some(valid) otherwise.
    pub valid: Option<bool>,
}

/// Verify the Ed25519 signature: Ed25519_Verify(slot key, SHA-512(header[0:64] ‖
/// payload), signature). Only the slot-2 production key is known.
pub fn verify_signature(bin: &[u8]) -> Result<SigCheck> {
    let h = Header::parse(bin)?; // already rejects files smaller than HEADER_SIZE
    if h.signature_id != 2 {
        return Ok(SigCheck {
            signature_id: h.signature_id,
            valid: None,
        });
    }
    let mut sig = [0u8; 64];
    sig.copy_from_slice(&bin[OFF_SIGNATURE..OFF_SIGNATURE + 64]);
    let digest = Sha512::digest(signed_bytes(bin, &h)?);

    let vk = VerifyingKey::from_bytes(&SLOT2_PUBKEY).context("bad embedded public key")?;
    let valid = vk
        .verify(digest.as_slice(), &Signature::from_bytes(&sig))
        .is_ok();
    Ok(SigCheck {
        signature_id: h.signature_id,
        valid: Some(valid),
    })
}

/// Result of inspecting / validating compatibility.
pub struct Compat {
    pub header: Header,
    pub full_sha256: String,
    pub payload_sha256: String,
    pub is_elgato: bool,
    pub is_board53: bool,
    pub is_exact_target: bool,
}

pub fn inspect(bin: &[u8]) -> Result<Compat> {
    let header = Header::parse(bin).context("invalid header")?;
    let is_elgato = header.magic == MAGIC;
    let payload = bin
        .get(HEADER_SIZE..HEADER_SIZE + header.payload_size as usize)
        .unwrap_or(&bin[HEADER_SIZE.min(bin.len())..]);
    let full_sha256 = sha256_hex(bin);
    let payload_sha256 = sha256_hex(payload);
    let is_board53 = header.board == Target::BOARD;
    let is_exact_target = is_elgato
        && is_board53
        && header.version == Target::VERSION
        && header.payload_size == Target::PAYLOAD_SIZE
        && payload_sha256 == Target::PAYLOAD_SHA256;
    Ok(Compat {
        header,
        full_sha256,
        payload_sha256,
        is_elgato,
        is_board53,
        is_exact_target,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal, well-formed container: 128-byte header + `payload_len` payload.
    fn fake_image(signature_id: u16, payload_len: usize) -> Vec<u8> {
        let mut bin = vec![0u8; HEADER_SIZE + payload_len];
        bin[OFF_MAGIC..OFF_MAGIC + 2].copy_from_slice(&MAGIC.to_le_bytes());
        bin[OFF_PAYLOAD_SIZE..OFF_PAYLOAD_SIZE + 4]
            .copy_from_slice(&(payload_len as u32).to_le_bytes());
        bin[OFF_PAYLOAD_OFFSET..OFF_PAYLOAD_OFFSET + 2]
            .copy_from_slice(&(HEADER_SIZE as u16).to_le_bytes());
        bin[OFF_SIG_ID..OFF_SIG_ID + 2].copy_from_slice(&signature_id.to_le_bytes());
        bin
    }

    #[test]
    fn unknown_slot_is_uncheckable() {
        let s = verify_signature(&fake_image(3, 32)).unwrap();
        assert_eq!(s.signature_id, 3);
        assert_eq!(s.valid, None);
    }

    #[test]
    fn slot2_garbage_signature_is_invalid() {
        // A slot-2 header with an all-zero signature must not verify.
        let s = verify_signature(&fake_image(2, 32)).unwrap();
        assert_eq!(s.signature_id, 2);
        assert_eq!(s.valid, Some(false));
    }

    #[test]
    fn slot2_pubkey_is_a_valid_point() {
        // The embedded key must decode (a bad key would make every check error).
        assert!(VerifyingKey::from_bytes(&SLOT2_PUBKEY).is_ok());
    }

    #[test]
    fn parse_rejects_short_file() {
        assert!(Header::parse(&[0u8; HEADER_SIZE - 1]).is_err());
    }

    #[test]
    fn oversized_payload_size_errors_not_panics() {
        // A header claiming a payload larger than the file must error cleanly, not panic.
        let mut bin = fake_image(2, 32);
        bin[OFF_PAYLOAD_SIZE..OFF_PAYLOAD_SIZE + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(verify_signature(&bin).is_err());
    }
}
