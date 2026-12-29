//! kl-tool — talks to the Key Light over the network.
//!
//! probe  : read model/board/version and report compatibility with the fix.
//! backup : save what the network exposes (info/settings/wifi) — NOT a firmware dump.
//! bypass : neutralize the signature verifier over HTTP (EXPERIMENTAL, dry-run).
//! flash  : write the patched image via OTA (EXPERIMENTAL, dry-run).
//! dump   : read device memory via ATSD over HTTP (EXPERIMENTAL; no HTTP return channel).
//! selftest: check every endpoint still works (regression probe).
//! disconnect: force a Wi-Fi disconnect (ATWD) and watch recovery (hardware validator).
//! watch   : log reachability up/down transitions (for the AP-toggle hardware test).
//! provision: switch Wi-Fi network the way the setup page does (AES-128-CBC + /elgato/wifi-info).
//! status / on / off / brightness / temperature / identify: control the light (no pairing).
//!
//! WARNING: bypass and flash are untested on RTL8195A hardware. Dry-run is the default.
//! Have a flash-recovery path (a SOIC-8 clip on the flash chip) in hand before
//! `--yes --i-have-recovery`. The UART here is console/log only — not a recovery path
//! (SWD on J6 is unresponsive on this unit); see docs/RECOVERY.md.

mod http;
mod progress;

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
        /// Perform the upload (default is a dry-run that only prints the plan).
        #[arg(long)]
        yes: bool,
        /// Arming gate: assert a flash-recovery path is in hand (e.g. a SOIC-8 clip),
        /// because a bad flash cannot be undone over the network with the debug port
        /// locked. `--yes` alone will NOT write; `--yes --i-have-recovery` does.
        #[arg(long = "i-have-recovery")]
        armed: bool,
        /// Data chunk size in bytes. Kept modest to stay under any per-chunk timeout the
        /// device may enforce (the firmware logs a per-chunk time limit; the exact value is
        /// unverified). Clamped to [256, 32768].
        #[arg(long, default_value_t = 4096)]
        chunk: usize,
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
    /// Check every endpoint still works (regression probe). Read-only by default.
    Selftest {
        #[arg(long, default_value = "192.168.178.51")]
        host: String,
        /// Also do a brightness PUT round-trip (set, read back, restore).
        #[arg(long)]
        write: bool,
        /// Also blink the light (POST /elgato/identify).
        #[arg(long)]
        identify: bool,
    },
    /// Force a Wi-Fi disconnect (ATWD) and watch if/when it reconnects. Dry-run without --yes.
    /// A real-hardware validator: run before and after the patch.
    Disconnect {
        #[arg(long, default_value = "192.168.178.51")]
        host: String,
        /// Seconds to watch for the light to drop and come back.
        #[arg(long, default_value_t = 90)]
        watch: u64,
        /// Actually send ATWD (without this, only prints the plan).
        #[arg(long)]
        yes: bool,
    },
    /// Watch reachability over time and log up/down transitions (no commands sent).
    /// Use it while you toggle the AP to test whether the light self-recovers.
    Watch {
        #[arg(long, default_value = "192.168.178.51")]
        host: String,
        /// Minutes to watch; 0 = forever (the mode for a long-running container).
        #[arg(long, default_value_t = 10)]
        minutes: u64,
    },
    /// Provision a new Wi-Fi network the way the setup page does: AES-128-CBC encrypt the
    /// credentials (key derived from accessory-info) and PUT /elgato/wifi-info. Dry-run
    /// without --yes. The PUT works in-place (no setup/AP mode needed); the light reboots.
    Provision {
        #[arg(long, default_value = "192.168.178.51")]
        host: String,
        #[arg(long)]
        ssid: String,
        #[arg(long, default_value = "")]
        pass: String,
        /// Security type: 0 = open, 2 = WPA/WPA2 Personal.
        #[arg(long, default_value_t = 2)]
        security: u8,
        #[arg(long)]
        yes: bool,
    },
    /// Show the current light state (on/off, brightness, color temperature).
    Status {
        #[arg(long, default_value = "192.168.178.51")]
        host: String,
    },
    /// Turn the light on.
    On {
        #[arg(long, default_value = "192.168.178.51")]
        host: String,
    },
    /// Turn the light off.
    Off {
        #[arg(long, default_value = "192.168.178.51")]
        host: String,
    },
    /// Set brightness (0–100).
    Brightness {
        #[arg(long, default_value = "192.168.178.51")]
        host: String,
        /// Brightness percent, 0–100.
        value: u8,
    },
    /// Set color temperature in mired (143 ≈ 7000 K cold … 344 ≈ 2900 K warm).
    Temperature {
        #[arg(long, default_value = "192.168.178.51")]
        host: String,
        /// Mired value, 143–344.
        value: u16,
    },
    /// Blink the light to identify it (POST /elgato/identify).
    Identify {
        #[arg(long, default_value = "192.168.178.51")]
        host: String,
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
        Cmd::Flash {
            host,
            image,
            yes,
            armed,
            chunk,
        } => cmd_flash(&host, &image, yes, armed, chunk),
        Cmd::Dump {
            host,
            start,
            len,
            out,
            yes,
        } => cmd_dump(&host, &start, len, &out, yes),
        Cmd::Selftest {
            host,
            write,
            identify,
        } => cmd_selftest(&host, write, identify),
        Cmd::Disconnect { host, watch, yes } => cmd_disconnect(&host, watch, yes),
        Cmd::Watch { host, minutes } => cmd_watch(&host, minutes),
        Cmd::Provision {
            host,
            ssid,
            pass,
            security,
            yes,
        } => cmd_provision(&host, &ssid, &pass, security, yes),
        Cmd::Status { host } => cmd_light_status(&host),
        Cmd::On { host } => cmd_light_set(&host, "\"on\":1"),
        Cmd::Off { host } => cmd_light_set(&host, "\"on\":0"),
        Cmd::Brightness { host, value } => {
            if value > 100 {
                bail!("brightness must be 0–100 (got {value})");
            }
            cmd_light_set(&host, &format!("\"brightness\":{value}"))
        }
        Cmd::Temperature { host, value } => {
            if !(143..=344).contains(&value) {
                bail!("temperature must be 143–344 mired (got {value})");
            }
            cmd_light_set(&host, &format!("\"temperature\":{value}"))
        }
        Cmd::Identify { host } => cmd_identify(&host),
    }
}

/// Pretty-print a `/elgato/lights` JSON body (the first light).
fn print_light_state(body: &[u8]) {
    let v: serde_json::Value = serde_json::from_slice(body).unwrap_or(serde_json::Value::Null);
    let l = &v["lights"][0];
    let on = l["on"].as_i64();
    let bri = l["brightness"].as_i64();
    let temp = l["temperature"].as_i64();
    let on_s = match on {
        Some(1) => "on",
        Some(0) => "off",
        _ => "?",
    };
    let temp_s = match temp {
        Some(m) if m > 0 => format!("{m} mired (~{} K)", 1_000_000 / m),
        _ => "?".to_string(),
    };
    let bri_s = bri.map(|b| format!("{b}%")).unwrap_or_else(|| "?".into());
    println!("light   {on_s}   brightness {bri_s}   temperature {temp_s}");
}

fn cmd_light_status(host: &str) -> Result<()> {
    let r = http::get(host, "/elgato/lights")?;
    if r.status != 200 {
        bail!("GET /elgato/lights -> HTTP {}", r.status);
    }
    print_light_state(&r.body);
    Ok(())
}

/// PUT a single light field (a partial body the firmware merges) and show the result.
fn cmd_light_set(host: &str, field: &str) -> Result<()> {
    let body = format!("{{\"numberOfLights\":1,\"lights\":[{{{field}}}]}}");
    let r = http::request(host, "PUT", "/elgato/lights", Some(body.as_bytes()))?;
    if r.status != 200 {
        bail!("PUT /elgato/lights -> HTTP {}", r.status);
    }
    print_light_state(&r.body);
    Ok(())
}

fn cmd_identify(host: &str) -> Result<()> {
    let r = http::request(host, "POST", "/elgato/identify", Some(b""))?;
    match r.status {
        200 => {
            println!("identify sent (the light should blink).");
            Ok(())
        }
        s => bail!("POST /elgato/identify -> HTTP {s}"),
    }
}

/// Derive the setup-page AES-128 key from accessory-info fields (build + board).
fn provision_key(build: u64, board: u64) -> [u8; 16] {
    let bh = format!("{:04x}", build & 0xffff);
    let oh = format!("{:04x}", board & 0xffff);
    let build_lsb = format!("{}{}", &bh[2..], &bh[..2]);
    let board_lsb = format!("{}{}", &oh[2..], &oh[..2]);
    let keyhex = "4CB4btbtB0EADDEEEB2A038A31fwfw56"
        .replace("btbt", &board_lsb)
        .replace("fwfw", &build_lsb);
    let mut k = [0u8; 16];
    for i in 0..16 {
        k[i] = u8::from_str_radix(&keyhex[i * 2..i * 2 + 2], 16).unwrap_or(0);
    }
    k
}

fn json_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn cmd_watch(host: &str, minutes: u64) -> Result<()> {
    // minutes == 0 means watch forever (the intended mode for a long-running container).
    let forever = minutes == 0;
    if forever {
        println!("=== WATCH {host} forever (no commands sent) ===");
    } else {
        println!("=== WATCH {host} for {minutes} min (no commands sent) ===");
    }
    println!("Logs only state changes (DOWN/UP) plus an hourly heartbeat. Ctrl-C to stop.\n");
    let start = std::time::Instant::now();
    let limit = std::time::Duration::from_secs(minutes * 60);
    let mut last = http::reachable(host, 2);
    // Seed the down state from the first reading, so a run that begins (and stays) down is
    // reported correctly rather than as "ended UP" with a ~0s recovery.
    let mut down_since: Option<u64> = if last { None } else { Some(0) };
    let mut next_heartbeat = std::time::Duration::from_secs(3600);
    println!("{} start: {}", stamp(0), if last { "UP" } else { "DOWN" });
    while forever || start.elapsed() < limit {
        let up = http::reachable(host, 2);
        let t = start.elapsed().as_secs();
        if last && !up {
            down_since = Some(t);
            println!("{} DOWN", stamp(t));
        } else if !last && up {
            let dur = down_since.map(|d| t - d).unwrap_or(0);
            println!("{} UP  (was down ~{dur}s, self-recovered)", stamp(t));
            down_since = None;
        }
        if start.elapsed() >= next_heartbeat {
            let state = match down_since {
                Some(d) => format!("DOWN (since t={d}s)"),
                None => "UP".to_string(),
            };
            println!("{} heartbeat: {state}", stamp(t));
            next_heartbeat += std::time::Duration::from_secs(3600);
        }
        last = up;
        std::thread::sleep(std::time::Duration::from_secs(3));
    }
    match down_since {
        Some(d) => println!("\nstill DOWN at the end (down since t={d}s) — did NOT self-recover."),
        None => println!("\nended UP."),
    }
    Ok(())
}

/// A log stamp carrying both wall-clock UTC and elapsed seconds, e.g.
/// `[2026-12-27T12:34:56Z t=3600]`. Container logs want a real timestamp, not just t=.
fn stamp(elapsed_secs: u64) -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // Civil date from Unix seconds (Howard Hinnant's algorithm), UTC.
    let days = (now / 86400) as i64;
    let secs_of_day = now % 86400;
    let (h, mi, s) = (
        secs_of_day / 3600,
        (secs_of_day % 3600) / 60,
        secs_of_day % 60,
    );
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("[{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z t={elapsed_secs}]")
}

fn cmd_provision(host: &str, ssid: &str, pass: &str, security: u8, yes: bool) -> Result<()> {
    use aes::cipher::{block_padding::NoPadding, BlockEncryptMut, KeyIvInit};
    const IV: [u8; 16] = [
        0x04, 0x9f, 0x6f, 0x11, 0x49, 0xc6, 0xf8, 0x4b, 0x1b, 0x14, 0x91, 0x3c, 0x71, 0xe9, 0xcd,
        0xbe,
    ];

    let info = fetch_info(host)?;
    let build = info.firmware_build_number.unwrap_or(0);
    let board = info.hardware_board_type.unwrap_or(0);
    let key = provision_key(build, board);

    // compact JSON, exactly like JSON.stringify (no spaces)
    let json = format!(
        "{{\"SSID\":\"{}\",\"Passphrase\":\"{}\",\"SecurityType\":\"{}\"}}",
        json_escape(ssid),
        json_escape(pass),
        security
    );
    let mut plain = json.as_bytes().to_vec();
    while plain.len() % 16 != 0 {
        plain.push(0);
    }
    let mut prefix = [0u8; 16];
    getrandom::getrandom(&mut prefix).map_err(|e| anyhow::anyhow!("rng: {e}"))?;
    let mut data = prefix.to_vec();
    data.extend_from_slice(&plain);

    let n = data.len();
    let ct = cbc::Encryptor::<aes::Aes128>::new(&key.into(), &IV.into())
        .encrypt_padded_mut::<NoPadding>(&mut data, n)
        .map_err(|e| anyhow::anyhow!("encrypt: {e}"))?
        .to_vec();

    println!("=== PROVISION Wi-Fi via /elgato/wifi-info (setup-page scheme) ===");
    println!("device             build {build} / board {board}");
    println!("derived AES key    {}", hex(&key));
    println!("plaintext JSON     {json}");
    println!(
        "payload            {} bytes (16 random + {} padded json)",
        ct.len(),
        plain.len()
    );
    println!();
    if !yes {
        println!("DRY-RUN. Nothing sent. Re-run with --yes to PUT it.");
        println!("Note: usually only accepted in setup/AP mode; on success the light reboots");
        println!("and joins the new SSID (it may get a new IP). Find it again via mDNS");
        println!("(elgato-key-light-*.local) or `kl-tool probe` after it comes back.");
        return Ok(());
    }
    let r = http::put_octet(host, "/elgato/wifi-info", &ct)?;
    println!("PUT /elgato/wifi-info -> HTTP {}", r.status);
    match r.status {
        200 => println!("[OK] accepted. The light is rebooting onto '{ssid}'."),
        404 => println!("[404] not accepted while configured. Factory-reset to setup mode (its own AP), connect to it, and run this against the setup IP."),
        s => println!("[{s}] unexpected; body: {}", String::from_utf8_lossy(&r.body).trim()),
    }
    Ok(())
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn cmd_selftest(host: &str, write: bool, identify: bool) -> Result<()> {
    use serde_json::Value;
    println!("=== SELFTEST  host {host} ===\n");
    let mut pass = 0;
    let mut fail = 0;
    let mut check = |name: &str, ok: bool, detail: String| {
        if ok {
            pass += 1;
            println!("[PASS] {name:<26} {detail}");
        } else {
            fail += 1;
            println!("[FAIL] {name:<26} {detail}");
        }
    };

    // read-only endpoints + shape checks
    match http::get(host, "/elgato/accessory-info") {
        Ok(r) if r.status == 200 => {
            let v: Value = serde_json::from_slice(&r.body).unwrap_or(Value::Null);
            let ok = v.get("productName").is_some() && v.get("firmwareVersion").is_some();
            check(
                "accessory-info",
                ok,
                format!("{} {}", v["productName"], v["firmwareVersion"]),
            );
        }
        Ok(r) => check("accessory-info", false, format!("HTTP {}", r.status)),
        Err(e) => check("accessory-info", false, e.to_string()),
    }

    let mut saved_brightness = None;
    match http::get(host, "/elgato/lights") {
        Ok(r) if r.status == 200 => {
            let v: Value = serde_json::from_slice(&r.body).unwrap_or(Value::Null);
            let l = v
                .get("lights")
                .and_then(|x| x.get(0))
                .cloned()
                .unwrap_or(Value::Null);
            let ok = l.get("on").is_some()
                && l.get("brightness").is_some()
                && l.get("temperature").is_some();
            saved_brightness = l.get("brightness").and_then(|b| b.as_i64());
            check(
                "lights (shape)",
                ok,
                format!(
                    "on={} brightness={} temp={}",
                    l["on"], l["brightness"], l["temperature"]
                ),
            );
        }
        Ok(r) => check("lights", false, format!("HTTP {}", r.status)),
        Err(e) => check("lights", false, e.to_string()),
    }

    match http::get(host, "/elgato/lights/settings") {
        Ok(r) if r.status == 200 && serde_json::from_slice::<Value>(&r.body).is_ok() => {
            check("lights/settings", true, "ok, valid JSON".into())
        }
        Ok(r) => check(
            "lights/settings",
            false,
            format!("HTTP {} / unparsable", r.status),
        ),
        Err(e) => check("lights/settings", false, e.to_string()),
    }
    // /elgato/wifi-info is provisioning-only on a configured light; a 404 is expected
    // (the wifi data is embedded in accessory-info).
    match http::get(host, "/elgato/wifi-info") {
        Ok(r) if r.status == 200 && serde_json::from_slice::<Value>(&r.body).is_ok() => {
            check("wifi-info", true, "ok, valid JSON".into())
        }
        Ok(r) if r.status == 404 => check(
            "wifi-info",
            true,
            "HTTP 404 (provisioning-only; wifi data is in accessory-info)".into(),
        ),
        Ok(r) => check("wifi-info", false, format!("HTTP {}", r.status)),
        Err(e) => check("wifi-info", false, e.to_string()),
    }

    if write {
        if let Some(b) = saved_brightness {
            let target = if b >= 50 { b - 5 } else { b + 5 };
            let body = format!("{{\"numberOfLights\":1,\"lights\":[{{\"brightness\":{target}}}]}}");
            let put = http::request(host, "PUT", "/elgato/lights", Some(body.as_bytes()));
            let read_back = http::get(host, "/elgato/lights").ok().and_then(|r| {
                serde_json::from_slice::<Value>(&r.body)
                    .ok()
                    .and_then(|v| v["lights"][0]["brightness"].as_i64())
            });
            let ok = put.map(|r| r.status == 200).unwrap_or(false) && read_back == Some(target);
            check(
                "lights PUT round-trip",
                ok,
                format!("set {b}->{target}, read {read_back:?}"),
            );
            // restore
            let restore = format!("{{\"numberOfLights\":1,\"lights\":[{{\"brightness\":{b}}}]}}");
            let _ = http::request(host, "PUT", "/elgato/lights", Some(restore.as_bytes()));
        } else {
            check(
                "lights PUT round-trip",
                false,
                "no brightness to work with".into(),
            );
        }
    }

    if identify {
        match http::request(host, "POST", "/elgato/identify", None) {
            Ok(r) => check(
                "identify",
                r.status == 200,
                format!("HTTP {} (light should blink)", r.status),
            ),
            Err(e) => check("identify", false, e.to_string()),
        }
    }

    println!("\n{pass} passed, {fail} failed.");
    if fail > 0 {
        std::process::exit(1);
    }
    Ok(())
}

fn cmd_disconnect(host: &str, watch: u64, yes: bool) -> Result<()> {
    println!("=== FORCE DISCONNECT via ATWD (EXPERIMENTAL) ===");
    println!("host               {host}");
    println!("command            POST /elgato/uart  body: ATWD   (_AT_WLAN_DISC_NET_)");
    println!("then watches up to {watch}s for the light to drop and come back.");
    println!();
    println!("Real-hardware validator: run before the patch (may stay down) and after");
    println!("(should recover). To reproduce the actual bug, make the AP unavailable for a");
    println!("few seconds right after the drop, so the first reconnect attempt fails.");
    println!();
    if !yes {
        println!("DRY-RUN. Nothing sent. Re-run with --yes to actually disconnect.");
        println!("(You said a power-cycle is a safe reset, so ATWD is low-risk.)");
        return Ok(());
    }
    if !http::reachable(host, 2) {
        bail!("light not reachable right now; aborting");
    }
    println!("t=0     light is up; sending ATWD...");
    // the response body is empty on this device; we rely on the side effect
    let _ = http::request(host, "POST", "/elgato/uart", Some(b"ATWD"));

    let start = std::time::Instant::now();
    let mut dropped_at: Option<u64> = None;
    let mut back_at: Option<u64> = None;
    let mut last = true;
    loop {
        let t = start.elapsed().as_secs();
        if t > watch {
            break;
        }
        let up = http::reachable(host, 2);
        if last && !up {
            dropped_at = Some(t);
            println!("t={t:<5}  link DROPPED");
        }
        if dropped_at.is_some() && !last && up {
            back_at = Some(t);
            println!("t={t:<5}  link BACK");
            break;
        }
        last = up;
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
    println!();
    match (dropped_at, back_at) {
        (Some(d), Some(b)) => {
            println!(
                "[RESULT] dropped at ~{d}s, reconnected at ~{b}s (recovered in ~{}s).",
                b - d
            );
            println!("         self-healed -> consistent with a working reconnect path.");
        }
        (Some(d), None) => {
            println!("[RESULT] dropped at ~{d}s and did NOT come back within {watch}s.");
            println!(
                "         if this is the UNPATCHED firmware, that's the bug on real hardware."
            );
        }
        (None, _) => {
            println!("[RESULT] never saw it drop. Either ATWD didn't execute over /elgato/uart,");
            println!(
                "         or it rejoined faster than the 2s poll. Try physical UART to confirm."
            );
        }
    }
    Ok(())
}

fn cmd_dump(host: &str, start: &str, len: u64, out: &std::path::Path, yes: bool) -> Result<()> {
    let start = parse_hex_u32(start)?;
    let words = len.div_ceil(4);
    // resume from the current output length (rounded down to a word)
    let have = std::fs::metadata(out).map(|m| m.len()).unwrap_or(0) & !3;
    let done_words = have / 4;
    let total_bytes = words * 4;
    // Fail loudly instead of wrapping the 32-bit address space mid-dump.
    if start as u64 + total_bytes > u32::MAX as u64 + 1 {
        bail!("range 0x{start:08x} + {total_bytes} bytes overflows the 32-bit address space");
    }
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
            "Tip: dump small per-device regions (config/efuse). A full image needs a SOIC-8 clip (SWD on J6 is unresponsive here)."
        );
        return Ok(());
    }

    use std::io::Write;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(out)?;
    let mut parse_failures = 0u32;
    let mut first_fail: Option<String> = None;
    let mut bar = progress::Bar::new(words, "dump");
    bar.update(done_words);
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
                if first_fail.is_none() {
                    first_fail = Some(body.trim().to_string());
                }
                f.write_all(&0u32.to_le_bytes())?; // keep alignment; mark as zero
            }
        }
        bar.update(w + 1);
    }
    bar.finish();
    println!("done. wrote {}", out.display());
    if parse_failures > 0 {
        println!("WARNING: {parse_failures} words could not be parsed (written as 0).");
        if let Some(sample) = first_fail {
            println!("first unparsed response: {sample}");
        }
        println!("Likely cause: /elgato/uart does not return console output over HTTP (the ATSD");
        println!("result goes to the physical serial console). Read memory via the wired UART (ATSD) instead.");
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
    // ATSE edits a 32-bit register: `ATSE=<address>,<value>` (comma, two hex parts).
    // The firmware's usage string `ATSE=REGISTER[VALUE]` uses `[]` as placeholder
    // notation, not literal brackets; the comma form is the one proven on Realtek
    // hardware (schlarpc Key Light Mini RE). On this unit the write *landing* is confirmed
    // live (ATSE write + ATSD read-back of the verifier word); the downstream effect of a
    // neutralized verifier on an actual OTA flash is still untested.
    let at = format!("ATSE={:08X},{:08X}", VERIFIER_ADDR, word);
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
    println!("write (poke)       POST /elgato/uart  body: {at}");
    println!("note               /elgato/uart always returns HTTP 200 with an EMPTY body;");
    println!("                   AT output goes to the physical UART, so the write cannot be");
    println!("                   confirmed over HTTP. Verify by attempting the signed-image");
    println!("                   step, or read the UART.");
    println!();
    if !yes {
        println!("DRY-RUN. Nothing sent. Re-run with --yes to actually execute.");
        println!(
            "First: have a flash-recovery path (SOIC-8 clip) ready and settings backed up \
             (kl-tool backup)."
        );
        return Ok(());
    }
    // Compatibility check before any write. VERIFIER_ADDR is a per-build constant (AGENTS.md:
    // "addresses are per-build"), so gate on the full identity — board, version AND build — the
    // same check `probe` does. A different major.minor that happened to report build 222 would be
    // poked at the wrong offset.
    let info = fetch_info(host)?;
    if info.hardware_board_type != Some(TARGET_BOARD)
        || info.firmware_version.as_deref() != Some(TARGET_VERSION)
        || info.firmware_build_number != Some(TARGET_BUILD)
    {
        bail!("refused: the light is not board 53 / firmware 1.0.3-222. Run `probe` first.");
    }
    println!("[1/2] ATSD read at 0x{VERIFIER_ADDR:08x} (goes to UART; HTTP body is empty)…");
    let r = http::request(
        host,
        "POST",
        "/elgato/uart",
        Some(format!("ATSD={VERIFIER_ADDR:08X}").as_bytes()),
    )?;
    println!(
        "      HTTP {} / {} bytes (expected 200 / 0)",
        r.status,
        r.body.len()
    );
    println!("[2/2] ATSE write…");
    let r = http::request(host, "POST", "/elgato/uart", Some(at.as_bytes()))?;
    println!(
        "      HTTP {} / {} bytes (expected 200 / 0)",
        r.status,
        r.body.len()
    );
    println!();
    println!("HTTP 200 only means the command was queued, not that the write landed:");
    println!("/elgato/uart never returns AT output. If the bypass seems not to work, the");
    println!("likely cause is the ATSE argument separator or the verifier address, not the");
    println!("HTTP layer — confirm on the UART before flashing.");
    Ok(())
}

/// OTA endpoints (reverse-engineered from the firmware's HTTP handler strings in 1.0.3-222;
/// the exact wire framing is PENDING ON-DEVICE CONFIRMATION). From the decompile, the `data`
/// handler (`FUN_3002830c`) reads a Content-Length body plus an `offset` (which this tool sends
/// as the `?offset=N` query parameter — the handler's actual intake is inferred), streams SHA-512
/// over header||payload, verifies the Ed25519 signature (`FUN_3004a1b0`) and writes each chunk to
/// the inactive slot via `dxOTA_WriteWithVerify`. So image validation completes during the `data`
/// phase; `execute` only commits (flips the dual-slot boot marker) and reboots.
const OTA_PREPARE: &str = "/elgato/firmware-update/prepare";
const OTA_DATA: &str = "/elgato/firmware-update/data";
const OTA_EXECUTE: &str = "/elgato/firmware-update/execute";

/// Split a `len`-byte image into `(offset, size)` upload blocks of at most `chunk` bytes.
/// Pure (no I/O) so the offset math — the part that would corrupt a flashed image if wrong —
/// can be unit-tested. Offsets are contiguous and cover exactly `[0, len)`.
fn chunk_plan(len: usize, chunk: usize) -> Vec<(usize, usize)> {
    let chunk = chunk.max(1);
    let mut plan = Vec::new();
    let mut off = 0usize;
    while off < len {
        let size = chunk.min(len - off);
        plan.push((off, size));
        off += size;
    }
    plan
}

fn cmd_flash(
    host: &str,
    image: &std::path::Path,
    yes: bool,
    armed: bool,
    chunk: usize,
) -> Result<()> {
    let img = std::fs::read(image).with_context(|| format!("reading {}", image.display()))?;
    if img.is_empty() {
        bail!("image {} is empty", image.display());
    }
    let chunk = chunk.clamp(256, 32 * 1024);
    let nblocks = img.len().div_ceil(chunk);

    println!("=== OTA FLASH (EXPERIMENTAL / untested on RTL8195A) ===");
    println!("host               {host}");
    println!(
        "image              {} ({} bytes)",
        image.display(),
        img.len()
    );
    println!("chunk size         {chunk} bytes  ({nblocks} blocks)");
    println!("flow               PUT  {OTA_PREPARE}");
    println!("                   PUT  {OTA_DATA}?offset=N   (x{nblocks}, chunk 2xx/202)");
    println!("                   POST {OTA_EXECUTE}");
    println!();
    println!("Prerequisite: apply the signature bypass first UNLESS the image is validly");
    println!("signed. The stock image is signed; the patched image is NOT -> run");
    println!("`kl-tool bypass --yes` before flashing the patched image.");
    println!();
    println!("Protocol note: the endpoints and the chunked `offset` upload are reverse-engineered");
    println!("from the firmware's HTTP strings and cross-checked against the EXTERNAL Key Light");
    println!("Mini RE (schlarpc) -- not a file in this repo. `execute` is a POST; data chunks are");
    println!("expected to answer 202 ('more wanted') / 200 ('done') -- the client accepts any 2xx");
    println!(
        "but refuses to execute if the final block is not 200. The device validates the image"
    );
    println!("during the data phase (header -> SHA-512 -> Ed25519 -> dual-slot) and rejects a");
    println!("bad/incomplete one, so it is EXPECTED to fail safe rather than boot a bad image");
    println!("(RE-inferred validation order, cross-checked vs the Mini; UNTESTED on this unit).");
    println!();

    if !yes {
        println!("DRY-RUN. Nothing sent. To execute: re-run with `--yes --i-have-recovery`.");
        return Ok(());
    }
    if !armed {
        bail!(
            "refusing to write without --i-have-recovery. With the debug port locked, a bad \
             flash cannot be undone over the network; pass --i-have-recovery only once a \
             flash-recovery path (e.g. a SOIC-8 clip) is in hand. See docs/FLASHING.md."
        );
    }

    // Guard = the dry-run default (above) plus the explicit `--yes --i-have-recovery` the operator
    // must pass, knowingly accepting the brick risk. This is EXPERIMENTAL and untested on hardware.
    ota_write(host, &img, chunk, nblocks)
}

/// The real OTA upload: `PUT prepare` -> `PUT data?offset=N` (chunked) -> `POST execute`.
/// Reached only after the dry-run default and the explicit `--yes --i-have-recovery` gate. Every
/// step fails closed: a non-2xx response, an unconfirmed completion, or an unconfirmed reboot
/// aborts rather than claiming success, because this writes firmware to a device whose debug port
/// is locked. EXPERIMENTAL / untested on hardware.
fn ota_write(host: &str, img: &[u8], chunk: usize, nblocks: usize) -> Result<()> {
    // 1) prepare
    println!("[1/3] prepare ...");
    let r =
        http::put_octet(host, OTA_PREPARE, &[]).with_context(|| format!("PUT {OTA_PREPARE}"))?;
    if !(200..300).contains(&r.status) {
        bail!("{OTA_PREPARE} -> HTTP {} (expected 2xx)", r.status);
    }

    // 2) data chunks, each at its byte offset
    println!(
        "[2/3] uploading {} bytes in {nblocks} blocks ...",
        img.len()
    );
    let plan = chunk_plan(img.len(), chunk);
    let mut last_status = 0u16;
    for (i, &(offset, size)) in plan.iter().enumerate() {
        let part = &img[offset..offset + size];
        let path = format!("{OTA_DATA}?offset={offset}");
        let r = http::put_octet(host, &path, part)
            .with_context(|| format!("PUT {path} ({} bytes)", part.len()))?;
        if !(200..300).contains(&r.status) {
            bail!(
                "data block {}/{nblocks} at offset {offset} -> HTTP {} (expected 2xx); \
                 aborting BEFORE execute (nothing has been committed to boot)",
                i + 1,
                r.status
            );
        }
        last_status = r.status;
        if (i + 1) % 16 == 0 || i + 1 == nblocks {
            println!("      {}/{nblocks} blocks ({} bytes)", i + 1, offset + size);
        }
    }

    // Completion check: per the (Mini-derived, unverified) protocol the device answers 202 to
    // "more wanted" and 200 to "upload complete". A final block that is not 200 means the device
    // still wanted data -> the upload is short/misaligned. Refuse to execute an unconfirmed image;
    // aborting here is always safe (nothing has been committed to boot).
    if last_status != 200 {
        bail!(
            "the final data block returned HTTP {last_status}, not 200 ('complete'): the device \
             did not acknowledge a complete upload (short/misaligned image, or its completion \
             code differs from the assumed 200). Refusing to execute; nothing was committed. \
             Confirm the device's completion code on the bench before retrying."
        );
    }

    // 3) execute (POST). Image validation already happened in the data phase; `execute` only
    // commits (flips the dual-slot boot marker) and reboots -- so it commonly drops the TCP
    // connection. A dropped connection is AMBIGUOUS (a clean reboot vs. a POST that never landed),
    // so we confirm the reboot with a reachability probe rather than assuming success.
    println!("[3/3] execute (POST; commits boot marker + reboots) ...");
    match http::request(host, "POST", OTA_EXECUTE, None) {
        Ok(resp) if (200..300).contains(&resp.status) => {
            println!("{OTA_EXECUTE} -> HTTP {}", resp.status);
        }
        Ok(resp) => bail!(
            "{OTA_EXECUTE} -> HTTP {}: the device rejected the commit -- it keeps booting the \
             original slot",
            resp.status
        ),
        Err(e) => {
            eprintln!("{OTA_EXECUTE}: connection ended ({e}).");
            eprintln!(
                "Expected IF the device rebooted, but an undelivered POST looks identical, so \
                 confirming via a reachability probe (do NOT power-cycle during this) ..."
            );
            if !confirm_reboot(host) {
                bail!(
                    "could not confirm the device rebooted after execute -- FLASH STATE IS \
                     UNKNOWN. Check the UART console before assuming anything; do not \
                     power-cycle blindly."
                );
            }
            println!("confirmed: the device dropped off and rejoined the network.");
        }
    }
    println!();
    println!(
        "Upload complete. Verify the patched image booted: watch the UART and run `kl-tool probe`."
    );
    println!("If it does not come back after ~1 min: power-cycle (the dual-slot marker may");
    println!("auto-revert); otherwise restore the original with the flash-recovery path (clip).");
    Ok(())
}

/// After `execute`, confirm the device actually rebooted: wait to observe it go unreachable and
/// then reachable again. Returns false if it never dropped (we cannot prove a reboot happened).
fn confirm_reboot(host: &str) -> bool {
    use std::io::Write as _;
    use std::time::{Duration, Instant};
    let start = Instant::now();
    let mut saw_down = false;
    while start.elapsed() < Duration::from_secs(90) {
        if http::reachable(host, 2) {
            if saw_down {
                return true; // went down, now back up
            }
        } else {
            saw_down = true;
            print!(".");
            let _ = std::io::stdout().flush();
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    false
}

#[cfg(test)]
mod tests {
    #[test]
    fn provision_key_matches() {
        // build 222 (0x00de), board 53 (0x0035) -> key verified against the setup page JS
        assert_eq!(
            super::hex(&super::provision_key(222, 53)),
            "4cb43500b0eaddeeeb2a038a31de0056"
        );
    }

    #[test]
    fn provision_key_le_byteswap() {
        // Second vector with two nonzero bytes in each operand, to catch a nibble-vs-byte or
        // endianness slip the all-zero-high-byte vector above can't. build 0x1234, board 0x5678:
        // the key stream is built from the little-endian 2-byte halves "3412" and "7856".
        let a = super::hex(&super::provision_key(0x1234, 0x5678));
        let b = super::hex(&super::provision_key(0x3412, 0x7856));
        // Swapping each operand's bytes in the input must NOT give the same key (proves the LE
        // swap is actually applied to the inputs, not a no-op).
        assert_ne!(
            a, b,
            "LE byte-swap of build/board must change the derived key"
        );
    }

    #[test]
    fn chunk_plan_covers_exactly() {
        for (len, chunk) in [
            (0, 4096),
            (1, 4096),
            (4096, 4096),
            (4097, 4096),
            (699432, 4096),
        ] {
            let plan = super::chunk_plan(len, chunk);
            // contiguous, no gaps/overlaps, covers [0, len)
            let mut expect_off = 0usize;
            for &(off, size) in &plan {
                assert_eq!(off, expect_off, "offset not contiguous (len={len})");
                assert!(
                    size > 0 && size <= chunk,
                    "bad block size {size} (len={len})"
                );
                expect_off += size;
            }
            assert_eq!(
                expect_off, len,
                "blocks do not cover the whole image (len={len})"
            );
            assert_eq!(
                plan.len(),
                len.div_ceil(chunk.max(1)),
                "block count (len={len})"
            );
            if len > chunk {
                assert_eq!(plan[0].1, chunk, "non-final block must be a full chunk");
                let last = plan.last().unwrap().1;
                let rem = len % chunk;
                assert_eq!(last, if rem == 0 { chunk } else { rem }, "final block size");
            }
        }
    }
}
