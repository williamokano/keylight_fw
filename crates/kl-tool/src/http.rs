//! Minimal HTTP client over TCP. The Key Light serves plain HTTP on port 9123,
//! so we need no TLS and no networking crates.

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
    let mut stream = TcpStream::connect(&addr).with_context(|| format!("connecting to {addr}"))?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;

    let body = body.unwrap_or(&[]);
    let mut req =
        format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nAccept: */*\r\n");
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

    // The server may keep the connection alive and not close; read until EOF or timeout,
    // treating WouldBlock/TimedOut as "no more data".
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&buf[..n]);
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
            Err(e) => return Err(e).context("reading response"),
        }
    }
    if raw.is_empty() {
        bail!("empty response from {addr}");
    }

    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .context("HTTP response without a terminated header")?;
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
        bail!("could not parse status line: {status_line:?}");
    }
    Ok(Resp { status, body })
}

pub fn get(host: &str, path: &str) -> Result<Resp> {
    request(host, "GET", path, None)
}

/// PUT a raw binary body with Content-Type: application/octet-stream (the Wi-Fi provisioning).
pub fn put_octet(host: &str, path: &str, body: &[u8]) -> Result<Resp> {
    let addr = format!("{host}:9123");
    let mut stream = TcpStream::connect(&addr).with_context(|| format!("connecting to {addr}"))?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    let head = format!(
        "PUT {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nAccept: */*\r\n\
         Content-Type: application/octet-stream\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()?;
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&buf[..n]);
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
            Err(e) => return Err(e).context("reading response"),
        }
    }
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .context("HTTP response without a terminated header")?;
    let status: u16 = String::from_utf8_lossy(&raw[..split])
        .lines()
        .next()
        .unwrap_or("")
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    Ok(Resp {
        status,
        body: raw[split + 4..].to_vec(),
    })
}

/// Quick reachability check: can we open a TCP connection to the HTTP port soon?
/// Used to watch a light drop off and come back without long hangs.
pub fn reachable(host: &str, timeout_secs: u64) -> bool {
    use std::net::ToSocketAddrs;
    let addr = format!("{host}:9123");
    let Ok(mut addrs) = addr.to_socket_addrs() else {
        return false;
    };
    let Some(sa) = addrs.next() else {
        return false;
    };
    TcpStream::connect_timeout(&sa, Duration::from_secs(timeout_secs)).is_ok()
}

/// true if `raw` already contains the header plus a body of Content-Length size.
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
