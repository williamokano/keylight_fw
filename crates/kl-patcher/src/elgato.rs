//! Elgato firmware container format and the specific target of this fix.

use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};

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
    #[allow(dead_code)] // read from the header; handy for diagnostics
    pub payload_offset: u16,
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
