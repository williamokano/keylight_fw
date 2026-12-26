//! kl-patcher — detecta a imagem da Key Light e aplica a correção da reconexão.
//!
//! NÃO distribuímos o firmware da Elgato. Você fornece o seu `Firmware_Key_Light.bin`
//! (extraído do instalador oficial do Control Center). O patcher só age sobre a
//! versão exata 1.0.3-222 (board 53), validada por SHA-256.

mod elgato;
mod thumb;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use elgato::{inspect, sha256_hex, Target, HEADER_SIZE};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "kl-patcher", version, about = "Patcher da correção de reconexão da Elgato Key Light")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Inspeciona um .bin e diz se é o alvo compatível.
    Inspect { bin: PathBuf },
    /// Aplica a correção e grava a imagem patchada.
    Patch {
        bin: PathBuf,
        #[arg(short, long)]
        out: PathBuf,
        #[arg(long, value_enum, default_value_t = Strategy::NopDisable)]
        strategy: Strategy,
        /// Bytes crus do stub (firmware-fix/stub.bin), necessário para `detour`.
        #[arg(long)]
        stub: Option<PathBuf>,
        /// Prosseguir mesmo que o .bin não seja o alvo exato (NÃO recomendado).
        #[arg(long)]
        force: bool,
    },
    /// Confere que o patchado difere do original só onde deveria.
    Verify { original: PathBuf, patched: PathBuf },
}

#[derive(Copy, Clone, ValueEnum)]
enum Strategy {
    /// Troca o `bl desabilitar` por 2 NOPs. Sem código novo, sem estender.
    /// Self-healing, mas pode reconectar mesmo saudável (ver README).
    NopDisable,
    /// Estende a imagem com nosso stub e redireciona a chamada para ele.
    Detour,
}

fn main() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::Inspect { bin } => cmd_inspect(&bin),
        Cmd::Patch { bin, out, strategy, stub, force } => {
            cmd_patch(&bin, &out, strategy, stub.as_deref(), force)
        }
        Cmd::Verify { original, patched } => cmd_verify(&original, &patched),
    }
}

fn cmd_inspect(path: &std::path::Path) -> Result<()> {
    let bin = std::fs::read(path).with_context(|| format!("lendo {}", path.display()))?;
    let c = inspect(&bin)?;
    let h = &c.header;
    println!("arquivo            {}", path.display());
    println!("tamanho            {} bytes", bin.len());
    println!("magic              0x{:04x} {}", h.magic, yesno(c.is_elgato));
    println!("board type         {} {}", h.board, yesno(c.is_board53));
    println!("versão             {}", h.version_string());
    println!("payload_size       {}", h.payload_size);
    let full_match = if c.full_sha256 == Target::FULL_SHA256 { " (bate com a build de referência)" } else { "" };
    println!("sha256 (completo)  {}{}", c.full_sha256, full_match);
    println!("sha256 (payload)   {}", c.payload_sha256);
    println!();
    if c.is_exact_target {
        println!("✓ ALVO EXATO: Elgato Key Light 1.0.3-222. Compatível com a correção.");
    } else if c.is_board53 && c.is_elgato {
        println!("⚠ É uma Key Light (board 53), mas NÃO é a build 1.0.3-222.");
        println!("  A correção é específica dessa build (endereços por-build). Não patchar.");
    } else {
        println!("✗ Não é o alvo. (Elgato? {}  board53? {})", yesno(c.is_elgato), yesno(c.is_board53));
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
    let bin = std::fs::read(path).with_context(|| format!("lendo {}", path.display()))?;
    let c = inspect(&bin)?;
    if !c.is_exact_target && !force {
        bail!("recusado: não é a build alvo 1.0.3-222. Use `inspect` para conferir, ou --force para insistir.");
    }

    // confere os bytes originais no local do patch
    let site = HEADER_SIZE + Target::PATCH_SITE_PAYLOAD_OFF;
    let orig = bin.get(site..site + 4).context("arquivo curto demais no local do patch")?;
    if orig != Target::PATCH_SITE_ORIG && !force {
        bail!("os bytes no local do patch não são o BL esperado ({:02x?}); abortando", orig);
    }

    let mut out_bin = bin.clone();
    let report;
    match strategy {
        Strategy::NopDisable => {
            out_bin[site..site + 2].copy_from_slice(&thumb::NOP16);
            out_bin[site + 2..site + 4].copy_from_slice(&thumb::NOP16);
            let got = sha256_hex(&out_bin);
            let gate = if got == Target::EXPECTED_NOP_DISABLE_SHA256 {
                "✓ bate com o checksum esperado"
            } else {
                "⚠ NÃO bate com o checksum esperado (regressão?)"
            };
            report = format!(
                "estratégia nop-disable: 4 bytes em 0x{site:x} (bl desabilitar) -> nop; nop.\n\
                 O timer de reconexão deixa de ser desligado após a 1ª tentativa.\n\
                 checksum de saída: {gate}\n\
                 AVISO: sem checagem de link, pode reconectar periodicamente mesmo conectado."
            );
        }
        Strategy::Detour => {
            let stub_path = stub.context("--stub é obrigatório para a estratégia detour")?;
            let stub_bytes =
                std::fs::read(stub_path).with_context(|| format!("lendo stub {}", stub_path.display()))?;
            if stub_bytes.is_empty() {
                bail!("stub vazio");
            }
            // onde o stub deve ficar (offset no payload) para cair em STUB_BASE
            let stub_payload_off =
                Target::SDRAM_PAYLOAD_OFF + (Target::STUB_BASE - Target::SDRAM_BASE) as usize;
            let stub_full_off = HEADER_SIZE + stub_payload_off;
            // estende: padding até o offset do stub, depois o stub
            if out_bin.len() > stub_full_off {
                bail!("imagem maior que o offset reservado do stub — layout inesperado");
            }
            out_bin.resize(stub_full_off, 0x00);
            out_bin.extend_from_slice(&stub_bytes);
            // redireciona a chamada para o stub
            let bl = thumb::encode_bl(Target::PATCH_SITE_ADDR, Target::STUB_BASE)?;
            out_bin[site..site + 4].copy_from_slice(&bl);
            // corrige payload_size no cabeçalho
            let new_payload_size = (out_bin.len() - HEADER_SIZE) as u32;
            out_bin[54..58].copy_from_slice(&new_payload_size.to_le_bytes());
            report = format!(
                "estratégia detour: stub de {} B anexado em 0x{stub_full_off:x} (addr 0x{:08x}).\n\
                 BL em 0x{:08x} redirecionado p/ o stub. payload_size atualizado p/ {}.",
                stub_bytes.len(),
                Target::STUB_BASE,
                Target::PATCH_SITE_ADDR,
                new_payload_size
            );
        }
    }

    std::fs::write(out, &out_bin).with_context(|| format!("gravando {}", out.display()))?;
    println!("{report}\n");
    println!("saída              {}", out.display());
    println!("sha256 (patchado)  {}", sha256_hex(&out_bin));
    println!();
    println!("IMPORTANTE: a assinatura Ed25519 agora é INVÁLIDA (não temos a chave privada).");
    println!("O OTA normal vai rejeitar. Para gravar é preciso o bypass por HTTP (ver kl-tool / docs).");
    Ok(())
}

fn cmd_verify(orig_p: &std::path::Path, patched_p: &std::path::Path) -> Result<()> {
    let orig = std::fs::read(orig_p)?;
    let patched = std::fs::read(patched_p)?;
    let site = HEADER_SIZE + Target::PATCH_SITE_PAYLOAD_OFF;

    // diferenças byte a byte dentro do comprimento comum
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
    println!("tamanho original   {}", orig.len());
    println!("tamanho patchado   {}", patched.len());
    println!("bytes acrescidos   {}", patched.len().saturating_sub(orig.len()));
    println!("regiões alteradas (dentro do comprimento comum):");
    for (a, b) in &diff_ranges {
        let tag = if *a == site && *b == site + 4 {
            "  <- LOCAL DO PATCH (bl)"
        } else if *a == 54 && *b <= 58 {
            "  <- payload_size no cabeçalho"
        } else {
            ""
        };
        println!("  0x{a:06x}..0x{b:06x} ({} B){tag}", b - a);
    }

    // decodifica o que ficou no local do patch
    if patched.len() >= site + 4 {
        let bytes = [patched[site], patched[site + 1], patched[site + 2], patched[site + 3]];
        if bytes == [thumb::NOP16[0], thumb::NOP16[1], thumb::NOP16[0], thumb::NOP16[1]] {
            println!("local do patch     nop; nop (estratégia nop-disable)");
        } else {
            let tgt = thumb::decode_bl(bytes, Target::PATCH_SITE_ADDR);
            println!("local do patch     bl 0x{tgt:08x} (estratégia detour)");
            if tgt != Target::STUB_BASE {
                println!("  ⚠ destino != STUB_BASE (0x{:08x})", Target::STUB_BASE);
            }
        }
    }
    println!("sha256 (patchado)  {}", sha256_hex(&patched));
    Ok(())
}

fn yesno(b: bool) -> &'static str {
    if b { "✓" } else { "✗" }
}
