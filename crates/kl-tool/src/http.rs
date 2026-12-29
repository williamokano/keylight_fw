//! Minimal HTTP client over TCP. The Key Light serves plain HTTP on port 9123,
//! so we need no TLS and no networking crates.
//!
//! All requests go through `send`, and all responses through `read_response`, so every
//! entry point (`get`, `request`, `put_octet`) fails identically: an empty reply, an
//! unparseable status line, or a reply truncated by a timeout is surfaced as an error
//! rather than returned as a bogus `Resp { status: 0 }` or a partial body. That matters
//! because `put_octet` carries the OTA `prepare`/`data` chunks, where a silent
//! partial-success would be dangerous.

use anyhow::{bail, Context, Result};
use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

const IO_TIMEOUT: Duration = Duration::from_secs(10);

pub struct Resp {
    pub status: u16,
    pub body: Vec<u8>,
}

/// Core: open a connection, send one request, read one response.
fn send(
    host: &str,
    method: &str,
    path: &str,
    content_type: Option<&str>,
    body: &[u8],
) -> Result<Resp> {
    let addr = format!("{host}:9123");
    let mut stream = TcpStream::connect(&addr).with_context(|| format!("connecting to {addr}"))?;
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;

    let mut head =
        format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nAccept: */*\r\n");
    if !body.is_empty() {
        let ct = content_type.unwrap_or("application/octet-stream");
        head.push_str(&format!(
            "Content-Type: {ct}\r\nContent-Length: {}\r\n",
            body.len()
        ));
    }
    head.push_str("\r\n");

    stream
        .write_all(head.as_bytes())
        .with_context(|| format!("sending {method} {path} to {addr}"))?;
    if !body.is_empty() {
        stream
            .write_all(body)
            .with_context(|| format!("sending body of {method} {path} to {addr}"))?;
    }
    stream.flush()?;

    read_response(&mut stream, &addr)
}

/// Read until the body is complete (`Content-Length` satisfied), EOF, or a timeout. A timeout
/// that leaves a declared `Content-Length` unmet, or that never produced a terminated header, is
/// an error — not silently treated as a complete response.
fn read_response(stream: &mut TcpStream, addr: &str) -> Result<Resp> {
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    let mut timed_out = false;
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break, // clean EOF (server closed after Connection: close)
            Ok(n) => {
                raw.extend_from_slice(&buf[..n]);
                if body_complete(&raw) {
                    break;
                }
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock || e.kind() == ErrorKind::TimedOut => {
                timed_out = true;
                break;
            }
            Err(e) => return Err(e).context("reading response"),
        }
    }
    parse_response(&raw, timed_out).with_context(|| format!("from {addr}"))
}

/// Pure parse + guard ladder for a raw HTTP response. Fails closed: an empty reply, a header that
/// never terminated, a status line that won't parse, or a timeout that left a declared
/// `Content-Length` unmet all become errors rather than a bogus `Resp { status: 0 }` or a silently
/// truncated body. Separated from the socket I/O so it is unit-testable.
fn parse_response(raw: &[u8], timed_out: bool) -> Result<Resp> {
    if raw.is_empty() {
        bail!("empty response (connection produced no data)");
    }
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .context("response had no complete HTTP header (connection ended early)")?;
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let body = raw[split + 4..].to_vec();

    // A timeout that cut the body short (declared Content-Length not reached) is a truncated
    // reply — the operation's outcome is unknown, so do not parse it as a valid response.
    if timed_out {
        if let Some(n) = content_length(&head) {
            if body.len() < n {
                bail!(
                    "response timed out mid-body ({} of {n} bytes received); outcome is UNKNOWN",
                    body.len()
                );
            }
        }
    }

    let status: u16 = head
        .lines()
        .next()
        .unwrap_or("")
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    if status == 0 {
        bail!(
            "could not parse HTTP status line: {:?}",
            head.lines().next().unwrap_or("")
        );
    }
    Ok(Resp { status, body })
}

pub fn request(host: &str, method: &str, path: &str, body: Option<&[u8]>) -> Result<Resp> {
    send(
        host,
        method,
        path,
        Some("application/json"),
        body.unwrap_or(&[]),
    )
}

pub fn get(host: &str, path: &str) -> Result<Resp> {
    request(host, "GET", path, None)
}

/// PUT a raw binary body with `Content-Type: application/octet-stream` (Wi-Fi provisioning and
/// OTA firmware upload). Uses the same read/parse path as `request`, so it has identical
/// empty-response, unparseable-status and truncation guards.
pub fn put_octet(host: &str, path: &str, body: &[u8]) -> Result<Resp> {
    send(host, "PUT", path, Some("application/octet-stream"), body)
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

/// Parse a `Content-Length` header value from a header block, if present.
fn content_length(head: &str) -> Option<usize> {
    head.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        if k.trim().eq_ignore_ascii_case("content-length") {
            v.trim().parse::<usize>().ok()
        } else {
            None
        }
    })
}

/// true if `raw` already contains the header plus a body of Content-Length size.
fn body_complete(raw: &[u8]) -> bool {
    let Some(split) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
        return false;
    };
    let head = String::from_utf8_lossy(&raw[..split]);
    match content_length(&head) {
        Some(n) => raw.len() >= split + 4 + n,
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::{body_complete, content_length, parse_response};

    #[test]
    fn content_length_parse() {
        assert_eq!(
            content_length("HTTP/1.1 200 OK\r\nContent-Length: 12"),
            Some(12)
        );
        // case-insensitive key, surrounding whitespace
        assert_eq!(content_length("x\r\ncontent-length:  7  "), Some(7));
        assert_eq!(content_length("HTTP/1.1 200 OK\r\nX: y"), None); // absent
        assert_eq!(content_length("content-length: notnum"), None); // non-numeric
    }

    #[test]
    fn body_complete_rules() {
        // header not terminated yet
        assert!(!body_complete(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n"));
        // terminated, body short / exact / over
        assert!(!body_complete(
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nA"
        ));
        assert!(body_complete(
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nAB"
        ));
        assert!(body_complete(
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nABCD"
        ));
        // no Content-Length -> never "complete" by this rule (relies on EOF)
        assert!(!body_complete(b"HTTP/1.1 200 OK\r\n\r\nhello"));
    }

    #[test]
    fn parse_response_guard_ladder() {
        // empty -> error
        assert!(parse_response(b"", false).is_err());
        // no terminated header -> error
        assert!(parse_response(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n", false).is_err());
        // unparseable status line -> error (not a bogus status:0)
        assert!(parse_response(b"garbage line\r\n\r\n", false).is_err());
        // timeout + Content-Length unmet -> truncation error
        assert!(
            parse_response(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nshort", true).is_err()
        );
        // timeout but body satisfied -> OK (not a false truncation)
        let ok = parse_response(
            b"HTTP/1.1 202 Accepted\r\nContent-Length: 2\r\n\r\nAB",
            true,
        )
        .unwrap();
        assert_eq!(ok.status, 202);
        // clean EOF, no Content-Length -> OK on status
        let ok = parse_response(b"HTTP/1.1 200 OK\r\n\r\nbody", false).unwrap();
        assert_eq!(ok.status, 200);
        assert_eq!(ok.body, b"body");
        // 400 parses fine (callers decide it's a rejection)
        assert_eq!(
            parse_response(b"HTTP/1.1 400 Bad\r\n\r\n", false)
                .unwrap()
                .status,
            400
        );
    }
}
