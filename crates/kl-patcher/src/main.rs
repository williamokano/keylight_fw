//! kl-patcher — detect the Key Light image and apply the reconnect fix.
//!
//! We do NOT distribute Elgato firmware. You supply your own `Firmware_Key_Light.bin`
//! (extracted from the official Control Center installer). The patcher only acts on the
//! exact 1.0.3-222 build (board 53), validated by SHA-256.

mod elgato;
mod thumb;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use elgato::{inspect, sha256_hex, verify_signature, Target, HEADER_SIZE};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "kl-patcher",
    version,
    about = "Patcher for the Elgato Key Light reconnect fix"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Inspect a .bin and report whether it is the compatible target.
    Inspect { bin: PathBuf },
    /// Apply the fix and write the patched image.
    Patch {
        bin: PathBuf,
        #[arg(short, long)]
        out: PathBuf,
        #[arg(long, value_enum, default_value_t = Strategy::NopDisable)]
        strategy: Strategy,
        /// Raw stub bytes (firmware-fix/stub.bin), required for `detour`.
        #[arg(long)]
        stub: Option<PathBuf>,
        /// Proceed even if the .bin is not the exact target (NOT recommended).
        #[arg(long)]
        force: bool,
    },
    /// Check that the patched image differs from the original only where it should.
    Verify { original: PathBuf, patched: PathBuf },
    /// Verify the Ed25519 signature of a .bin against Elgato's public slot-2 key.
    Signature { bin: PathBuf },
}

#[derive(Copy, Clone, ValueEnum)]
enum Strategy {
    /// Replace `bl disable` with two NOPs. No new code, no image extension.
    /// Self-healing, but may reconnect even when healthy (see README).
    NopDisable,
    /// Extend the image with our stub and redirect the call to it.
    Detour,
}

fn main() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::Inspect { bin } => cmd_inspect(&bin),
        Cmd::Patch {
            bin,
            out,
            strategy,
            stub,
            force,
        } => cmd_patch(&bin, &out, strategy, stub.as_deref(), force),
        Cmd::Verify { original, patched } => cmd_verify(&original, &patched),
        Cmd::Signature { bin } => cmd_signature(&bin),
    }
}

fn cmd_signature(path: &std::path::Path) -> Result<()> {
    let bin = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let s = verify_signature(&bin)?;
    println!("file               {}", path.display());
    println!("signature slot     {}", s.signature_id);
    match s.valid {
        Some(true) => {
            println!("[OK] signature VALID (Elgato slot-2 key). Genuine, unmodified image.")
        }
        Some(false) => {
            println!("[x] signature INVALID. The image is modified or not signed by Elgato");
            println!("    (a patched image is expected to be invalid — we lack the private key).");
        }
        None => println!(
            "[?] no public key for slot {} — cannot check.",
            s.signature_id
        ),
    }
    Ok(())
}

fn cmd_inspect(path: &std::path::Path) -> Result<()> {
    let bin = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let c = inspect(&bin)?;
    let h = &c.header;
    println!("file               {}", path.display());
    println!("size               {} bytes", bin.len());
    println!(
        "magic              0x{:04x} {}",
        h.magic,
        yesno(c.is_elgato)
    );
    println!("board type         {} {}", h.board, yesno(c.is_board53));
    println!("version            {}", h.version_string());
    println!("payload_size       {}", h.payload_size);
    let full_match = if c.full_sha256 == Target::FULL_SHA256 {
        " (matches reference build)"
    } else {
        ""
    };
    println!("sha256 (full)      {}{}", c.full_sha256, full_match);
    println!("sha256 (payload)   {}", c.payload_sha256);
    if let Ok(s) = verify_signature(&bin) {
        let v = match s.valid {
            Some(true) => "VALID (Elgato slot-2 key)",
            Some(false) => "INVALID (modified or unsigned)",
            None => "unknown slot (no key)",
        };
        println!("signature          slot {} — {}", s.signature_id, v);
    }
    println!();
    if c.is_exact_target {
        println!("[OK] EXACT TARGET: Elgato Key Light 1.0.3-222. Compatible with the fix.");
    } else if c.is_board53 && c.is_elgato {
        println!("[!] It is a Key Light (board 53), but NOT build 1.0.3-222.");
        println!("    The fix is build-specific (per-build addresses). Do not patch.");
    } else {
        println!(
            "[x] Not the target. (Elgato? {}  board53? {})",
            yesno(c.is_elgato),
            yesno(c.is_board53)
        );
    }
    Ok(())
}

/// Pure byte transform: produce the patched image from `bin`. No file I/O, no identity checks
/// (callers do `inspect`/`--force`/KLFX/site-orig checks) — so the byte math that decides where the
/// stub lands (hence its runtime address) can be unit-tested for exactness.
fn patch_bytes(bin: &[u8], strategy: Strategy, stub: Option<&[u8]>) -> Result<Vec<u8>> {
    let site = HEADER_SIZE + Target::PATCH_SITE_PAYLOAD_OFF;
    bin.get(site..site + 4)
        .context("file too short at the patch site")?;
    let mut out = bin.to_vec();
    match strategy {
        Strategy::NopDisable => {
            out[site..site + 2].copy_from_slice(&thumb::NOP16);
            out[site + 2..site + 4].copy_from_slice(&thumb::NOP16);
        }
        Strategy::Detour => {
            let stub = stub.context("stub bytes are required for the detour strategy")?;
            if stub.is_empty() {
                bail!("empty stub");
            }
            // where the stub must sit (payload offset) so it lands at STUB_BASE
            let stub_payload_off =
                Target::SDRAM_PAYLOAD_OFF + (Target::STUB_BASE - Target::SDRAM_BASE) as usize;
            let stub_full_off = HEADER_SIZE + stub_payload_off;
            if out.len() > stub_full_off {
                bail!("image larger than the reserved stub offset — unexpected layout");
            }
            out.resize(stub_full_off, 0x00); // pad up to the stub offset
            out.extend_from_slice(stub);
            let bl = thumb::encode_bl(Target::PATCH_SITE_ADDR, Target::STUB_BASE)?;
            out[site..site + 4].copy_from_slice(&bl);
            let new_payload_size = (out.len() - HEADER_SIZE) as u32;
            out[54..58].copy_from_slice(&new_payload_size.to_le_bytes());
        }
    }
    Ok(out)
}

/// Maximal runs of differing bytes within the common length, as `(start, end)` half-open ranges.
fn diff_ranges(a: &[u8], b: &[u8]) -> Vec<(usize, usize)> {
    let common = a.len().min(b.len());
    let mut ranges = Vec::new();
    let mut i = 0;
    while i < common {
        if a[i] != b[i] {
            let start = i;
            while i < common && a[i] != b[i] {
                i += 1;
            }
            ranges.push((start, i));
        } else {
            i += 1;
        }
    }
    ranges
}

fn cmd_patch(
    path: &std::path::Path,
    out: &std::path::Path,
    strategy: Strategy,
    stub: Option<&std::path::Path>,
    force: bool,
) -> Result<()> {
    let bin = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let c = inspect(&bin)?;
    if !c.is_exact_target && !force {
        bail!("refused: not the target build 1.0.3-222. Run `inspect`, or pass --force to insist.");
    }

    // check the original bytes at the patch site
    let site = HEADER_SIZE + Target::PATCH_SITE_PAYLOAD_OFF;
    let orig = bin
        .get(site..site + 4)
        .context("file too short at the patch site")?;
    if orig != Target::PATCH_SITE_ORIG && !force {
        bail!(
            "bytes at the patch site are not the expected BL ({:02x?}); aborting",
            orig
        );
    }

    // Load the stub for the detour strategy (with the KLFX sanity-marker check).
    let stub_bytes = match strategy {
        Strategy::Detour => {
            let stub_path = stub.context("--stub is required for the detour strategy")?;
            let b = std::fs::read(stub_path)
                .with_context(|| format!("reading stub {}", stub_path.display()))?;
            if b.is_empty() {
                bail!("empty stub");
            }
            if !b.windows(4).any(|w| w == b"KLFX") && !force {
                bail!(
                    "stub is missing the KLFX marker — rebuild it with \
                     `cd firmware-fix && cargo build --release` and objcopy to stub.bin"
                );
            }
            Some(b)
        }
        Strategy::NopDisable => None,
    };

    let out_bin = patch_bytes(&bin, strategy, stub_bytes.as_deref())?;

    let report = match strategy {
        Strategy::NopDisable => {
            // The output must match the known-good checksum exactly; a mismatch means the input
            // or a constant drifted. Refuse (not just warn) unless --force.
            let got = sha256_hex(&out_bin);
            let matches = got == Target::EXPECTED_NOP_DISABLE_SHA256;
            if !matches && !force {
                bail!(
                    "nop-disable output checksum {got} does not match the expected {} — refusing \
                     (regression or wrong input). Pass --force to override.",
                    Target::EXPECTED_NOP_DISABLE_SHA256
                );
            }
            let gate = if matches {
                "[OK] matches the expected checksum"
            } else {
                "[!] does NOT match the expected checksum (forced)"
            };
            format!(
                "nop-disable strategy: 4 bytes at 0x{site:x} (bl disable) -> nop; nop.\n\
                 The reconnect timer is no longer disabled after the first attempt.\n\
                 output checksum: {gate}\n\
                 WARNING: with no link check, it may reconnect periodically even when connected."
            )
        }
        Strategy::Detour => {
            let new_payload_size = (out_bin.len() - HEADER_SIZE) as u32;
            format!(
                "detour strategy: {}-byte stub appended (stub addr 0x{:08x}).\n\
                 BL at 0x{:08x} redirected to the stub. payload_size updated to {}.",
                stub_bytes.as_deref().map_or(0, <[u8]>::len),
                Target::STUB_BASE,
                Target::PATCH_SITE_ADDR,
                new_payload_size
            )
        }
    };

    std::fs::write(out, &out_bin).with_context(|| format!("writing {}", out.display()))?;
    println!("{report}\n");
    println!("output             {}", out.display());
    println!("sha256 (patched)   {}", sha256_hex(&out_bin));
    println!();
    println!("IMPORTANT: the Ed25519 signature is now INVALID (we don't have the private key).");
    println!("The normal OTA will reject it. Flashing needs the HTTP bypass (see kl-tool / docs).");
    Ok(())
}

fn cmd_verify(orig_p: &std::path::Path, patched_p: &std::path::Path) -> Result<()> {
    let orig = std::fs::read(orig_p)?;
    let patched = std::fs::read(patched_p)?;
    let site = HEADER_SIZE + Target::PATCH_SITE_PAYLOAD_OFF;

    let ranges = diff_ranges(&orig, &patched);
    println!("original size      {}", orig.len());
    println!("patched size       {}", patched.len());
    println!(
        "bytes appended     {}",
        patched.len().saturating_sub(orig.len())
    );
    // A change is expected only inside the patch-site word (site..site+4) or the header
    // payload_size field (54..58). Anything else means the patch touched bytes it should not have.
    let is_expected = |a: usize, b: usize| (a >= site && b <= site + 4) || (a >= 54 && b <= 58);
    println!("changed ranges (within the common length):");
    let mut unexpected = Vec::new();
    for &(a, b) in &ranges {
        let tag = if a == site && b == site + 4 {
            "  <- PATCH SITE (bl)"
        } else if a == 54 && b <= 58 {
            "  <- payload_size in the header"
        } else {
            "  <- UNEXPECTED"
        };
        println!("  0x{a:06x}..0x{b:06x} ({} B){tag}", b - a);
        if !is_expected(a, b) {
            unexpected.push((a, b));
        }
    }

    // decode what ended up at the patch site
    let mut wrong_target = false;
    if patched.len() >= site + 4 {
        let bytes = [
            patched[site],
            patched[site + 1],
            patched[site + 2],
            patched[site + 3],
        ];
        if bytes
            == [
                thumb::NOP16[0],
                thumb::NOP16[1],
                thumb::NOP16[0],
                thumb::NOP16[1],
            ]
        {
            println!("patch site         nop; nop (nop-disable strategy)");
        } else {
            let tgt = thumb::decode_bl(bytes, Target::PATCH_SITE_ADDR);
            println!("patch site         bl 0x{tgt:08x} (detour strategy)");
            if tgt != Target::STUB_BASE {
                println!("  [!] target != STUB_BASE (0x{:08x})", Target::STUB_BASE);
                wrong_target = true;
            }
        }
    }
    println!("sha256 (patched)   {}", sha256_hex(&patched));

    // Enforce the invariant rather than merely printing it.
    if !unexpected.is_empty() {
        bail!(
            "verify FAILED: {} unexpected changed range(s) outside the patch site / payload_size: \
             {unexpected:x?}",
            unexpected.len()
        );
    }
    if wrong_target {
        bail!(
            "verify FAILED: the patch-site BL does not target STUB_BASE (0x{:08x})",
            Target::STUB_BASE
        );
    }
    println!("[OK] only the intended bytes changed.");
    Ok(())
}

fn yesno(b: bool) -> &'static str {
    if b {
        "[OK]"
    } else {
        "[x]"
    }
}

#[cfg(test)]
mod patch_tests {
    use super::*;

    fn site() -> usize {
        HEADER_SIZE + Target::PATCH_SITE_PAYLOAD_OFF
    }
    fn stub_full_off() -> usize {
        HEADER_SIZE + Target::SDRAM_PAYLOAD_OFF + (Target::STUB_BASE - Target::SDRAM_BASE) as usize
    }
    /// Minimal synthetic image: zeros, with the real original BL bytes at the patch site and a
    /// nonzero payload_size field (so a later payload_size rewrite is detectable in all 4 bytes).
    fn synthetic(len: usize) -> Vec<u8> {
        let mut v = vec![0u8; len];
        let s = site();
        v[s..s + 4].copy_from_slice(&Target::PATCH_SITE_ORIG);
        v[54..58].copy_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF]);
        v
    }

    #[test]
    fn diff_ranges_basic() {
        assert_eq!(diff_ranges(b"abcd", b"abcd"), Vec::<(usize, usize)>::new());
        assert_eq!(diff_ranges(b"abcd", b"aXcd"), vec![(1, 2)]);
        assert_eq!(diff_ranges(b"abcd", b"aXYd"), vec![(1, 3)]);
        assert_eq!(diff_ranges(b"ab", b"abcd"), Vec::<(usize, usize)>::new());
    }

    #[test]
    fn nop_disable_changes_only_the_site() {
        let s = site();
        let bin = synthetic(s + 4);
        let out = patch_bytes(&bin, Strategy::NopDisable, None).unwrap();
        assert_eq!(out.len(), bin.len(), "nop-disable must not resize");
        assert_eq!(diff_ranges(&bin, &out), vec![(s, s + 4)]);
        assert_eq!(&out[s..s + 2], &thumb::NOP16);
        assert_eq!(&out[s + 2..s + 4], &thumb::NOP16);
    }

    #[test]
    fn detour_changes_only_site_and_payload_size_and_appends() {
        let s = site();
        let full = stub_full_off();
        let bin = synthetic(s + 4);
        let stub = b"KLFX-stub-bytes-0123".to_vec();
        let out = patch_bytes(&bin, Strategy::Detour, Some(&stub)).unwrap();

        assert_eq!(out.len(), full + stub.len());
        // within the common length, exactly payload_size (54..58) then the BL site
        assert_eq!(diff_ranges(&bin, &out), vec![(54, 58), (s, s + 4)]);
        // the redirected BL targets STUB_BASE exactly
        let bytes = [out[s], out[s + 1], out[s + 2], out[s + 3]];
        assert_eq!(
            thumb::decode_bl(bytes, Target::PATCH_SITE_ADDR),
            Target::STUB_BASE
        );
        // padding between the original end and the stub offset is zero
        assert!(out[bin.len()..full].iter().all(|&b| b == 0));
        // the stub is appended verbatim
        assert_eq!(&out[full..], &stub[..]);
        // payload_size header field equals the new payload length
        let ps = u32::from_le_bytes([out[54], out[55], out[56], out[57]]);
        assert_eq!(ps as usize, out.len() - HEADER_SIZE);
    }

    #[test]
    fn detour_rejects_oversized_image() {
        let too_big = vec![0u8; stub_full_off() + 1];
        assert!(patch_bytes(&too_big, Strategy::Detour, Some(b"KLFX")).is_err());
    }

    #[test]
    fn patch_bytes_rejects_short_image() {
        assert!(patch_bytes(&[0u8; 10], Strategy::NopDisable, None).is_err());
    }
}
