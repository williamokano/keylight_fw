//! kl-tool — talks to the Key Light over the network.
//!
//! probe  : read model/board/version and report compatibility with the fix.
//! backup : save what the network exposes (info/settings/wifi) — NOT a firmware dump.
//! bypass : neutralize the signature verifier over HTTP (EXPERIMENTAL, dry-run).
//! flash  : write the patched image via OTA (EXPERIMENTAL, dry-run).
//! dump   : read device memory via ATSD over HTTP (EXPERIMENTAL, slow safeguard backup).
//!
//! WARNING: bypass and flash are untested on RTL8195A hardware. Dry-run is the default.
//! Have the UART recovery wiring ready before using --yes.

mod http;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use serde::Deserialize;
use std::path::PathBuf;

/// Fix target.
const TARGET_BOARD: u64 = 53;
const TARGET_VERSION: &str = "1.0.3";
const TARGET_BUILD: u64 = 222;

/// Ed25519 verifier (FUN_3004a1b0) in firmware 1.0.3-222.
const VERIFIER_ADDR: u32 = 0x3004_a1b0;
/// Original word at the verifier entry: `push {...}` = f0 b5 1f 46 (LE).
const VERIFIER_ORIG_WORD: u32 = 0x461f_b5f0;
/// `movs r0,#0 ; bx lr` = 00 20 70 47 (LE) -> always returns 0 ("signature valid").
const VERIFIER_BYPASS_WORD: u32 = 0x4770_2000;

#[derive(Parser)]
#[command(name = "kl-tool", version, about = "Key Light network tool")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Read /elgato/accessory-info and assess compatibility.
    Probe {
        #[arg(long, default_value = "192.168.178.51")]
        host: String,
    },
    /// Save info/settings/wifi as JSON files (not a firmware backup).
    Backup {
        #[arg(long, default_value = "192.168.178.51")]
        host: String,
        #[arg(long, default_value = "backups")]
        out: PathBuf,
    },
    /// Neutralize the signature verifier (EXPERIMENTAL). Dry-run without --yes.
    Bypass {
        #[arg(long, default_value = "192.168.178.51")]
        host: String,
        /// Restore the original word instead of applying the bypass.
        #[arg(long)]
        restore: bool,
        /// Actually execute (without this, only prints what it would do).
        #[arg(long)]
        yes: bool,
    },
    /// Write the patched image via OTA (EXPERIMENTAL). Dry-run without --yes.
    Flash {
        #[arg(long, default_value = "192.168.178.51")]
        host: String,
        #[arg(long)]
        image: PathBuf,
        #[arg(long)]
        yes: bool,
    },
    /// Dump device memory over HTTP via `ATSD` (EXPERIMENTAL, slow: one word per request).
    /// Resumable: re-running appends from where the output file left off.
    Dump {
        #[arg(long, default_value = "192.168.178.51")]
        host: String,
        /// Start address, hex (e.g. 0x30000000 for SDRAM, 0x98000000 for flash).
        #[arg(long)]
        start: String,
        /// Number of bytes to read (rounded up to a multiple of 4).
        #[arg(long)]
        len: u64,
        #[arg(long)]
        out: PathBuf,
        /// Actually read from the device (without this, only prints the plan).
        #[arg(long)]
        yes: bool,
    },
}

fn parse_hex_u32(s: &str) -> Result<u32> {
    let t = s.trim().trim_start_matches("0x").trim_start_matches("0X");
    u32::from_str_radix(t, 16).with_context(|| format!("invalid hex: {s}"))
}

/// Best-effort: pull the last 8-hex-digit word out of an ATSD response.
fn parse_word(resp: &str) -> Option<u32> {
    let mut last = None;
    let bytes = resp.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_hexdigit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_hexdigit() {
                i += 1;
            }
            if i - start == 8 {
                last = u32::from_str_radix(&resp[start..i], 16).ok();
            }
        } else {
            i += 1;
        }
    }
    last
}

#[derive(Deserialize)]
struct AccessoryInfo {
    #[serde(rename = "productName")]
    product_name: Option<String>,
    #[serde(rename = "hardwareBoardType")]
    hardware_board_type: Option<u64>,
    #[serde(rename = "firmwareVersion")]
    firmware_version: Option<String>,
    #[serde(rename = "firmwareBuildNumber")]
    firmware_build_number: Option<u64>,
    #[serde(rename = "displayName")]
    display_name: Option<String>,
    #[serde(rename = "serialNumber")]
    serial_number: Option<String>,
}

fn main() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::Probe { host } => cmd_probe(&host),
        Cmd::Backup { host, out } => cmd_backup(&host, &out),
        Cmd::Bypass { host, restore, yes } => cmd_bypass(&host, restore, yes),
        Cmd::Flash { host, image, yes } => cmd_flash(&host, &image, yes),
        Cmd::Dump {
            host,
            start,
            len,
            out,
            yes,
        } => cmd_dump(&host, &start, len, &out, yes),
    }
}

fn cmd_dump(host: &str, start: &str, len: u64, out: &std::path::Path, yes: bool) -> Result<()> {
    let start = parse_hex_u32(start)?;
    let words = len.div_ceil(4);
    // resume from the current output length (rounded down to a word)
    let have = std::fs::metadata(out).map(|m| m.len()).unwrap_or(0) & !3;
    let done_words = have / 4;
    let total_bytes = words * 4;
    println!("=== MEMORY DUMP via ATSD (EXPERIMENTAL / untested on RTL8195A) ===");
    println!(
        "range              0x{start:08x} .. 0x{:08x}  ({total_bytes} bytes)",
        start as u64 + total_bytes
    );
    println!("output             {}", out.display());
    if done_words > 0 {
        println!("resume             {done_words} words already present, continuing");
    }
    println!(
        "cost               one HTTP request per 32-bit word (~{} requests)",
        words - done_words
    );
    println!();
    if !yes {
        println!("DRY-RUN. Nothing sent. Re-run with --yes to actually read from the device.");
        println!(
            "Tip: dump small per-device regions (config/efuse). A full image is faster over SWD."
        );
        return Ok(());
    }

    use std::io::Write;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(out)?;
    let mut parse_failures = 0u32;
    for w in done_words..words {
        let addr = start.wrapping_add((w * 4) as u32);
        let r = http::request(
            host,
            "POST",
            "/elgato/uart",
            Some(format!("ATSD={addr:08X}").as_bytes()),
        )?;
        let body = String::from_utf8_lossy(&r.body);
        match parse_word(&body) {
            Some(v) => f.write_all(&v.to_le_bytes())?,
            None => {
                parse_failures += 1;
                if parse_failures <= 3 {
                    eprintln!(
                        "could not parse word @0x{addr:08x}; raw response: {}",
                        body.trim()
                    );
                }
                f.write_all(&0u32.to_le_bytes())?; // keep alignment; mark as zero
            }
        }
        if (w - done_words) % 256 == 0 {
            print!("\r  0x{addr:08x}  ({}/{} words)", w + 1, words);
            std::io::stdout().flush().ok();
        }
    }
    println!("\ndone. wrote {}", out.display());
    if parse_failures > 0 {
        println!("WARNING: {parse_failures} words could not be parsed (written as 0).");
        println!("The /elgato/uart response format may differ — inspect a raw response and");
        println!("adjust parse_word() in kl-tool.");
    }
    Ok(())
}

fn fetch_info(host: &str) -> Result<AccessoryInfo> {
    let r = http::get(host, "/elgato/accessory-info")?;
    if r.status != 200 {
        bail!("accessory-info returned HTTP {}", r.status);
    }
    serde_json::from_slice(&r.body).context("invalid accessory-info JSON")
}

fn cmd_probe(host: &str) -> Result<()> {
    let info = fetch_info(host)?;
    let name = info.display_name.or(info.product_name).unwrap_or_default();
    let board = info.hardware_board_type.unwrap_or(0);
    let ver = info.firmware_version.unwrap_or_default();
    let build = info.firmware_build_number.unwrap_or(0);
    println!("host               {host}");
    println!("device             {name}");
    if let Some(sn) = info.serial_number {
        println!("serial             {sn}");
    }
    println!("board type         {board}");
    println!("firmware           {ver}-{build}");
    println!();
    let board_ok = board == TARGET_BOARD;
    let ver_ok = ver == TARGET_VERSION && build == TARGET_BUILD;
    if board_ok && ver_ok {
        println!(
            "[OK] COMPATIBLE: Key Light board 53 running 1.0.3-222. The fix matches this build."
        );
    } else if board_ok {
        println!("[!] It is board 53, but running {ver}-{build}, not 1.0.3-222.");
        println!("    The fix addresses are per-build. Do NOT flash the 222 image here:");
        println!("    either bring the light back to 222, or redo the RE for the current build.");
    } else {
        println!("[x] board {board} is not the target (expected 53). This tool is for the Key Light MK.1 only.");
    }
    Ok(())
}

fn cmd_backup(host: &str, out: &std::path::Path) -> Result<()> {
    std::fs::create_dir_all(out)?;
    for (path, file) in [
        ("/elgato/accessory-info", "accessory-info.json"),
        ("/elgato/lights", "lights.json"),
        ("/elgato/lights/settings", "settings.json"),
        ("/elgato/wifi-info", "wifi-info.json"),
    ] {
        match http::get(host, path) {
            Ok(r) if r.status == 200 => {
                let dst = out.join(file);
                std::fs::write(&dst, &r.body)?;
                println!("saved {}", dst.display());
            }
            Ok(r) => println!("skip {path}: HTTP {}", r.status),
            Err(e) => println!("skip {path}: {e}"),
        }
    }
    println!();
    println!("NOTE: the HTTP API is write-only (OTA); there is no firmware read over the network.");
    println!("A REAL backup of the running image needs a SPI/UART dump on the hardware.");
    println!("The factory 1.0.3-222 image you already have from the Control Center installer.");
    Ok(())
}

fn cmd_bypass(host: &str, restore: bool, yes: bool) -> Result<()> {
    let word = if restore {
        VERIFIER_ORIG_WORD
    } else {
        VERIFIER_BYPASS_WORD
    };
    let at = format!("ATSE={:08X}[{:08X}]", VERIFIER_ADDR, word);
    println!("=== SIGNATURE BYPASS (EXPERIMENTAL / untested on RTL8195A) ===");
    println!("target             verifier FUN_3004a1b0 @ 0x{VERIFIER_ADDR:08x}");
    println!(
        "action             {}",
        if restore {
            "RESTORE original"
        } else {
            "write movs r0,#0; bx lr (returns 'valid')"
        }
    );
    println!("read (confirm)     POST /elgato/uart  body: ATSD={VERIFIER_ADDR:08X}");
    println!("write (poke)       POST /elgato/uart  body: {at}");
    println!();
    if !yes {
        println!("DRY-RUN. Nothing sent. Re-run with --yes to actually execute.");
        println!(
            "First: confirm UART recovery is ready and settings are backed up (kl-tool backup)."
        );
        return Ok(());
    }
    // compatibility check before any write
    let info = fetch_info(host)?;
    if info.hardware_board_type != Some(TARGET_BOARD)
        || info.firmware_build_number != Some(TARGET_BUILD)
    {
        bail!("refused: the light is not board 53 / build 222. Run `probe` first.");
    }
    println!("[1/2] reading current word at 0x{VERIFIER_ADDR:08x} (ATSD)…");
    let r = http::request(
        host,
        "POST",
        "/elgato/uart",
        Some(format!("ATSD={VERIFIER_ADDR:08X}").as_bytes()),
    )?;
    println!(
        "      HTTP {} / {} bytes: {}",
        r.status,
        r.body.len(),
        String::from_utf8_lossy(&r.body).trim()
    );
    println!("[2/2] writing (ATSE)…");
    let r = http::request(host, "POST", "/elgato/uart", Some(at.as_bytes()))?;
    println!(
        "      HTTP {} / {} bytes: {}",
        r.status,
        r.body.len(),
        String::from_utf8_lossy(&r.body).trim()
    );
    println!();
    println!("If the response does not confirm the write, the /elgato/uart body format may");
    println!("differ on the RTL8195A — adjust in http/main and retry (no panic).");
    Ok(())
}

fn cmd_flash(host: &str, image: &std::path::Path, yes: bool) -> Result<()> {
    let img = std::fs::read(image).with_context(|| format!("reading {}", image.display()))?;
    println!("=== OTA FLASH (EXPERIMENTAL) ===");
    println!("host               {host}");
    println!(
        "image              {} ({} bytes)",
        image.display(),
        img.len()
    );
    println!("flow               PUT /elgato/firmware-update/prepare");
    println!("                   PUT /elgato/firmware-update/data   (in blocks)");
    println!("                   PUT /elgato/firmware-update/execute");
    println!();
    println!("Prerequisite: the signature bypass must be applied first (the image is not");
    println!("validly signed). Run `kl-tool bypass --yes` before this.");
    println!();
    if !yes {
        println!("DRY-RUN. Nothing sent. Real flashing is NOT implemented with enough safety");
        println!("at this stage (brick risk). See docs/FLASHING.md.");
        return Ok(());
    }
    bail!(
        "real flashing is disabled for safety in this version. Remove this guard only once \
         the bypass and OTA are validated on the bench, with UART recovery ready."
    );
}
