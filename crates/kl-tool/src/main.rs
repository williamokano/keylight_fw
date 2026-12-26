//! kl-tool — conversa com a Key Light pela rede.
//!
//! probe   : lê modelo/board/versão e diz se é compatível com a correção.
//! backup  : salva o que dá pela rede (info/settings/wifi) — NÃO é dump do firmware.
//! bypass  : neutraliza o verificador de assinatura via HTTP (EXPERIMENTAL, dry-run).
//! flash   : grava a imagem patchada via OTA (EXPERIMENTAL, dry-run).
//!
//! AVISO: bypass e flash não foram testados em hardware RTL8195A. Dry-run é o padrão.
//! Tenha o UART de recuperação em mãos antes de usar --yes.

mod http;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use serde::Deserialize;
use std::path::PathBuf;

/// Alvo da correção.
const TARGET_BOARD: u64 = 53;
const TARGET_VERSION: &str = "1.0.3";
const TARGET_BUILD: u64 = 222;

/// Endereço do verificador Ed25519 (FUN_3004a1b0) no firmware 1.0.3-222.
const VERIFIER_ADDR: u32 = 0x3004_a1b0;
/// Palavra original na entrada do verificador: `push {...}` = f0 b5 1f 46 (LE).
const VERIFIER_ORIG_WORD: u32 = 0x461f_b5f0;
/// `movs r0,#0 ; bx lr` = 00 20 70 47 (LE) -> sempre retorna 0 (assinatura "válida").
const VERIFIER_BYPASS_WORD: u32 = 0x4770_2000;

#[derive(Parser)]
#[command(name = "kl-tool", version, about = "Ferramenta de rede da Key Light")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Lê /elgato/accessory-info e avalia compatibilidade.
    Probe {
        #[arg(long, default_value = "192.168.178.51")]
        host: String,
    },
    /// Salva info/settings/wifi em arquivos JSON (não é backup do firmware).
    Backup {
        #[arg(long, default_value = "192.168.178.51")]
        host: String,
        #[arg(long, default_value = "backups")]
        out: PathBuf,
    },
    /// Neutraliza o verificador de assinatura (EXPERIMENTAL). Dry-run sem --yes.
    Bypass {
        #[arg(long, default_value = "192.168.178.51")]
        host: String,
        /// Restaura a palavra original em vez de aplicar o bypass.
        #[arg(long)]
        restore: bool,
        /// Executa de verdade (sem isto, só mostra o que faria).
        #[arg(long)]
        yes: bool,
    },
    /// Grava a imagem patchada via OTA (EXPERIMENTAL). Dry-run sem --yes.
    Flash {
        #[arg(long, default_value = "192.168.178.51")]
        host: String,
        #[arg(long)]
        image: PathBuf,
        #[arg(long)]
        yes: bool,
    },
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
    }
}

fn fetch_info(host: &str) -> Result<AccessoryInfo> {
    let r = http::get(host, "/elgato/accessory-info")?;
    if r.status != 200 {
        bail!("accessory-info respondeu HTTP {}", r.status);
    }
    serde_json::from_slice(&r.body).context("JSON de accessory-info inválido")
}

fn cmd_probe(host: &str) -> Result<()> {
    let info = fetch_info(host)?;
    let name = info.display_name.or(info.product_name).unwrap_or_default();
    let board = info.hardware_board_type.unwrap_or(0);
    let ver = info.firmware_version.unwrap_or_default();
    let build = info.firmware_build_number.unwrap_or(0);
    println!("host               {host}");
    println!("dispositivo        {name}");
    if let Some(sn) = info.serial_number { println!("serial             {sn}"); }
    println!("board type         {board}");
    println!("firmware           {ver}-{build}");
    println!();
    let board_ok = board == TARGET_BOARD;
    let ver_ok = ver == TARGET_VERSION && build == TARGET_BUILD;
    if board_ok && ver_ok {
        println!("✓ COMPATÍVEL: Key Light board 53 rodando 1.0.3-222. A correção vale para esta build.");
    } else if board_ok {
        println!("⚠ É board 53, mas roda {ver}-{build}, não 1.0.3-222.");
        println!("  Os endereços da correção são por-build. NÃO grave a imagem 222 aqui:");
        println!("  ou faça a luz voltar p/ 222, ou refaça a RE para a build atual.");
    } else {
        println!("✗ board {board} não é o alvo (esperado 53). Esta ferramenta é só p/ a Key Light MK.1.");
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
                println!("salvo {}", dst.display());
            }
            Ok(r) => println!("pulo {path}: HTTP {}", r.status),
            Err(e) => println!("pulo {path}: {e}"),
        }
    }
    println!();
    println!("NOTA: a API HTTP é de escrita (OTA); não há leitura do firmware pela rede.");
    println!("Um backup REAL da imagem em execução exige dump SPI/UART no hardware.");
    println!("A imagem 1.0.3-222 de fábrica você já tem do instalador do Control Center.");
    Ok(())
}

fn cmd_bypass(host: &str, restore: bool, yes: bool) -> Result<()> {
    let word = if restore { VERIFIER_ORIG_WORD } else { VERIFIER_BYPASS_WORD };
    let at = format!("ATSE={:08X}[{:08X}]", VERIFIER_ADDR, word);
    println!("=== BYPASS DE ASSINATURA (EXPERIMENTAL / RTL8195A não testado) ===");
    println!("alvo               verificador FUN_3004a1b0 @ 0x{VERIFIER_ADDR:08x}");
    println!("ação               {}", if restore { "RESTAURAR original" } else { "escrever movs r0,#0; bx lr (retorna 'válido')" });
    println!("leitura (confere)  POST /elgato/uart  body: ATSD={VERIFIER_ADDR:08X}");
    println!("escrita (poke)     POST /elgato/uart  body: {at}");
    println!();
    if !yes {
        println!("DRY-RUN. Nada foi enviado. Reenvie com --yes para executar de verdade.");
        println!("Antes: confirme UART de recuperação em mãos e backup dos settings (kl-tool backup).");
        return Ok(());
    }
    // checagem de compatibilidade antes de qualquer escrita
    let info = fetch_info(host)?;
    if info.hardware_board_type != Some(TARGET_BOARD)
        || info.firmware_build_number != Some(TARGET_BUILD)
    {
        bail!("recusado: a luz não está em board 53 / build 222. Rode `probe` primeiro.");
    }
    println!("[1/2] lendo palavra atual em 0x{VERIFIER_ADDR:08x} (ATSD)…");
    let r = http::request(host, "POST", "/elgato/uart", Some(format!("ATSD={VERIFIER_ADDR:08X}").as_bytes()))?;
    println!("      resposta HTTP {} / {} bytes: {}", r.status, r.body.len(),
             String::from_utf8_lossy(&r.body).trim());
    println!("[2/2] escrevendo (ATSE)…");
    let r = http::request(host, "POST", "/elgato/uart", Some(at.as_bytes()))?;
    println!("      resposta HTTP {} / {} bytes: {}", r.status, r.body.len(),
             String::from_utf8_lossy(&r.body).trim());
    println!();
    println!("Se a resposta não confirmar a escrita, o formato do corpo do /elgato/uart");
    println!("pode diferir no RTL8195A — ajuste em http/main e tente de novo (sem pânico).");
    Ok(())
}

fn cmd_flash(host: &str, image: &std::path::Path, yes: bool) -> Result<()> {
    let img = std::fs::read(image).with_context(|| format!("lendo {}", image.display()))?;
    println!("=== GRAVAÇÃO OTA (EXPERIMENTAL) ===");
    println!("host               {host}");
    println!("imagem             {} ({} bytes)", image.display(), img.len());
    println!("fluxo              PUT /elgato/firmware-update/prepare");
    println!("                   PUT /elgato/firmware-update/data   (em blocos)");
    println!("                   PUT /elgato/firmware-update/execute");
    println!();
    println!("Pré-requisito: o bypass de assinatura precisa estar aplicado (a imagem não é");
    println!("validamente assinada). Rode `kl-tool bypass --yes` antes.");
    println!();
    if !yes {
        println!("DRY-RUN. Nada foi enviado. A gravação real NÃO está implementada com segurança");
        println!("suficiente neste estágio (risco de brick). Veja docs/FLASHING.md.");
        return Ok(());
    }
    bail!("gravação real desabilitada por segurança nesta versão. Remova esta trava só quando \
           tiver validado o bypass e o OTA em bancada, com UART de recuperação.");
}
