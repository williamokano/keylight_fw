//! Cliente HTTP mínimo sobre TCP. A Key Light serve HTTP puro na porta 9123,
//! então não precisamos de TLS nem de crates de rede.

use anyhow::{bail, Context, Result};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

pub struct Resp {
    pub status: u16,
    pub body: Vec<u8>,
}

pub fn request(host: &str, method: &str, path: &str, body: Option<&[u8]>) -> Result<Resp> {
    let addr = format!("{host}:9123");
    let mut stream = TcpStream::connect(&addr).with_context(|| format!("conectando em {addr}"))?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;

    let body = body.unwrap_or(&[]);
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nAccept: */*\r\n"
    );
    if !body.is_empty() {
        req.push_str(&format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        ));
    }
    req.push_str("\r\n");

    stream.write_all(req.as_bytes())?;
    if !body.is_empty() {
        stream.write_all(body)?;
    }
    stream.flush()?;

    // O servidor pode manter keep-alive e não fechar; lemos até EOF ou timeout,
    // tratando WouldBlock/TimedOut como "acabaram os dados".
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&buf[..n]);
                // se já temos cabeçalho + corpo completo (Content-Length), paramos
                if body_complete(&raw) {
                    break;
                }
            }
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                break
            }
            Err(e) => return Err(e).context("lendo resposta"),
        }
    }
    if raw.is_empty() {
        bail!("resposta vazia de {addr}");
    }

    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .context("resposta HTTP sem cabeçalho terminado")?;
    let head = &raw[..split];
    let body = raw[split + 4..].to_vec();

    let head_str = String::from_utf8_lossy(head);
    let status_line = head_str.lines().next().unwrap_or("");
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    if status == 0 {
        bail!("não entendi a linha de status: {status_line:?}");
    }
    Ok(Resp { status, body })
}

pub fn get(host: &str, path: &str) -> Result<Resp> {
    request(host, "GET", path, None)
}

/// true se `raw` já contém o cabeçalho e um corpo do tamanho do Content-Length.
fn body_complete(raw: &[u8]) -> bool {
    let Some(split) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
        return false;
    };
    let head = String::from_utf8_lossy(&raw[..split]);
    let len = head.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        if k.trim().eq_ignore_ascii_case("content-length") {
            v.trim().parse::<usize>().ok()
        } else {
            None
        }
    });
    match len {
        Some(n) => raw.len() >= split + 4 + n,
        None => false,
    }
}
