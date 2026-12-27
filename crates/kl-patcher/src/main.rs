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

    let mut out_bin = bin.clone();
    let report = match strategy {
        Strategy::NopDisable => {
            out_bin[site..site + 2].copy_from_slice(&thumb::NOP16);
            out_bin[site + 2..site + 4].copy_from_slice(&thumb::NOP16);
            let got = sha256_hex(&out_bin);
            let gate = if got == Target::EXPECTED_NOP_DISABLE_SHA256 {
                "[OK] matches the expected checksum"
            } else {
                "[!] does NOT match the expected checksum (regression?)"
            };
            format!(
                "nop-disable strategy: 4 bytes at 0x{site:x} (bl disable) -> nop; nop.\n\
                 The reconnect timer is no longer disabled after the first attempt.\n\
                 output checksum: {gate}\n\
                 WARNING: with no link check, it may reconnect periodically even when connected."
            )
        }
        Strategy::Detour => {
            let stub_path = stub.context("--stub is required for the detour strategy")?;
            let stub_bytes = std::fs::read(stub_path)
                .with_context(|| format!("reading stub {}", stub_path.display()))?;
            if stub_bytes.is_empty() {
                bail!("empty stub");
            }
            if !stub_bytes.windows(4).any(|w| w == b"KLFX") && !force {
                bail!(
                    "stub is missing the KLFX marker — rebuild it with \
                     `cd firmware-fix && cargo build --release` and objcopy to stub.bin"
                );
            }
            // where the stub must sit (payload offset) so it lands at STUB_BASE
            let stub_payload_off =
                Target::SDRAM_PAYLOAD_OFF + (Target::STUB_BASE - Target::SDRAM_BASE) as usize;
            let stub_full_off = HEADER_SIZE + stub_payload_off;
            // extend: pad up to the stub offset, then the stub
            if out_bin.len() > stub_full_off {
                bail!("image larger than the reserved stub offset — unexpected layout");
            }
            out_bin.resize(stub_full_off, 0x00);
            out_bin.extend_from_slice(&stub_bytes);
            // redirect the call to the stub
            let bl = thumb::encode_bl(Target::PATCH_SITE_ADDR, Target::STUB_BASE)?;
            out_bin[site..site + 4].copy_from_slice(&bl);
            // fix payload_size in the header
            let new_payload_size = (out_bin.len() - HEADER_SIZE) as u32;
            out_bin[54..58].copy_from_slice(&new_payload_size.to_le_bytes());
            format!(
                "detour strategy: {}-byte stub appended at 0x{stub_full_off:x} (addr 0x{:08x}).\n\
                 BL at 0x{:08x} redirected to the stub. payload_size updated to {}.",
                stub_bytes.len(),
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

    // byte-by-byte differences within the common length
    let common = orig.len().min(patched.len());
    let mut diff_ranges: Vec<(usize, usize)> = vec![];
    let mut i = 0;
    while i < common {
        if orig[i] != patched[i] {
            let start = i;
            while i < common && orig[i] != patched[i] {
                i += 1;
            }
            diff_ranges.push((start, i));
        } else {
            i += 1;
        }
    }
    println!("original size      {}", orig.len());
    println!("patched size       {}", patched.len());
    println!(
        "bytes appended     {}",
        patched.len().saturating_sub(orig.len())
    );
    println!("changed ranges (within the common length):");
    for (a, b) in &diff_ranges {
        let tag = if *a == site && *b == site + 4 {
            "  <- PATCH SITE (bl)"
        } else if *a == 54 && *b <= 58 {
            "  <- payload_size in the header"
        } else {
            ""
        };
        println!("  0x{a:06x}..0x{b:06x} ({} B){tag}", b - a);
    }

    // decode what ended up at the patch site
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
            }
        }
    }
    println!("sha256 (patched)   {}", sha256_hex(&patched));
    Ok(())
}

fn yesno(b: bool) -> &'static str {
    if b {
        "[OK]"
    } else {
        "[x]"
    }
}
