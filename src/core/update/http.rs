//! Minimal synchronous HTTP/1.1 + rustls transport helpers for update and endpoint feeds.

use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, OnceLock};

use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection};

use super::{current_version, CONNECT_TIMEOUT, IO_TIMEOUT, MAX_BODY};

/// Client configuration for TLS. Reuses the project's standard pattern with WebPKI roots
/// and HTTP/1.1 ALPN protocol.
pub(super) fn tls_config() -> Arc<ClientConfig> {
    static CFG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    CFG.get_or_init(|| {
        let roots = rustls::RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        };
        // rustls 0.23.49 deprecates `builder()` / `ring::default_provider()` in
        // favour of aws-lc-rs (which pulls CMake/C build toolchains).
        #[allow(deprecated)]
        let mut cfg = ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth();
        cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
        Arc::new(cfg)
    })
    .clone()
}

/// A feed URL taken apart into the pieces one HTTP request needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ParsedUrl {
    pub tls: bool,
    pub host: String,
    pub port: u16,
    pub path: String,
}

/// Parses `http(s)://host[:port]/path`. Everything else is rejected with a
/// message meant to be shown to the person who typed the variable, not logged
/// away.
pub(super) fn parse_url(url: &str) -> Result<ParsedUrl, String> {
    let url = url.trim();
    let (tls, rest) = if let Some(r) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("HTTPS://"))
    {
        (true, r)
    } else if let Some(r) = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("HTTP://"))
    {
        (false, r)
    } else {
        return Err(format!(
            "URL должен начинаться с http:// или https:// (сейчас: {url})"
        ));
    };

    let (hostport, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if hostport.is_empty() {
        return Err("в URL нет хоста".to_string());
    }
    let path = if path.is_empty() { "/" } else { path };

    let (host, port) = if let Some(end) = hostport.strip_prefix('[') {
        match end.split_once(']') {
            Some((h, tail)) => {
                let port = match tail.strip_prefix(':') {
                    Some(p) => p.parse::<u16>().map_err(|_| "неверный порт в URL")?,
                    None => 0,
                };
                (h.to_string(), port)
            }
            None => return Err("незакрытая скобка IPv6 в URL".to_string()),
        }
    } else {
        match hostport.rsplit_once(':') {
            Some((h, p)) => (
                h.to_string(),
                p.parse::<u16>().map_err(|_| "неверный порт в URL")?,
            ),
            None => (hostport.to_string(), 0),
        }
    };

    Ok(ParsedUrl {
        tls,
        host,
        port: if port == 0 {
            if tls { 443 } else { 80 }
        } else {
            port
        },
        path: path.to_string(),
    })
}

/// Connects a TCP stream to `host:port` with a connection timeout.
pub(super) fn connect_tcp(host: &str, port: u16) -> Result<TcpStream, String> {
    let mut addrs: Vec<_> = (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("DNS resolution failed for {}: {}", host, e))?
        .collect();
    addrs.sort_by_key(|a| if a.is_ipv4() { 0 } else { 1 });

    let mut last_err = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) {
            Ok(sock) => {
                sock.set_read_timeout(Some(IO_TIMEOUT)).ok();
                sock.set_write_timeout(Some(IO_TIMEOUT)).ok();
                return Ok(sock);
            }
            Err(e) => last_err = Some(e),
        }
    }
    Err(format!(
        "could not connect to {}:{}: {}",
        host,
        port,
        last_err.map_or_else(|| "no address resolved".to_string(), |e| e.to_string())
    ))
}

/// Decodes HTTP chunked transfer encoding if present in response.
pub(super) fn decode_chunked(raw: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut cursor = 0;
    while cursor < raw.len() {
        let rem = &raw[cursor..];
        let Some(pos) = rem.windows(2).position(|w| w == b"\r\n") else {
            break;
        };
        let line = std::str::from_utf8(&rem[..pos])
            .map_err(|e| format!("invalid chunk size encoding: {}", e))?
            .trim();
        let chunk_size = usize::from_str_radix(line.split(';').next().unwrap_or("").trim(), 16)
            .map_err(|e| format!("invalid chunk size hex '{}': {}", line, e))?;
        if chunk_size == 0 {
            break;
        }
        let chunk_start = cursor + pos + 2;
        let Some(chunk_end) = chunk_start.checked_add(chunk_size) else {
            return Err("chunk size out of range".to_string());
        };
        if chunk_end > raw.len() {
            return Err("truncated chunk data in HTTP response".to_string());
        }
        out.extend_from_slice(&raw[chunk_start..chunk_end]);
        cursor = chunk_end + 2;
    }
    Ok(out)
}

pub(super) type HttpResponse = (u16, Option<String>, Vec<u8>);

/// One HTTP/1.1 GET against an already-parsed URL. Returns `(status, Location, body)`.
pub(super) fn http_request(url: &ParsedUrl) -> Result<HttpResponse, String> {
    let mut sock = connect_tcp(&url.host, url.port)?;

    if url.tls {
        let server_name = ServerName::try_from(url.host.clone())
            .map_err(|e| format!("invalid TLS server name {}: {}", url.host, e))?;
        let mut conn = ClientConnection::new(tls_config(), server_name)
            .map_err(|e| format!("failed to initialize TLS client connection: {}", e))?;
        let mut stream = rustls::Stream::new(&mut conn, &mut sock);
        let body = roundtrip(&mut stream, url)?;
        parse_response(&body)
    } else {
        let body = roundtrip(&mut sock, url)?;
        parse_response(&body)
    }
}

fn roundtrip<S: Read + Write>(stream: &mut S, url: &ParsedUrl) -> Result<Vec<u8>, String> {
    let req = format!(
        "GET {} HTTP/1.1\r\n\
         Host: {}\r\n\
         User-Agent: open_antigravity/{}\r\n\
         Accept: application/json\r\n\
         Cache-Control: no-cache, no-store, must-revalidate\r\n\
         Pragma: no-cache\r\n\
         Connection: close\r\n\r\n",
        url.path,
        url.host,
        current_version()
    );

    stream
        .write_all(req.as_bytes())
        .map_err(|e| format!("failed to write HTTP request: {}", e))?;
    stream
        .flush()
        .map_err(|e| format!("failed to flush request: {}", e))?;

    let mut response_buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                response_buf.extend_from_slice(&chunk[..n]);
                if response_buf.len() > MAX_BODY {
                    return Err(format!("response body exceeded limit ({} bytes)", MAX_BODY));
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(format!("error reading HTTP response: {}", e)),
        }
    }

    if response_buf.is_empty() {
        return Err("empty response received from the update feed".to_string());
    }
    Ok(response_buf)
}

pub(super) fn parse_response(raw: &[u8]) -> Result<HttpResponse, String> {
    let header_delim = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| "missing header delimiter in HTTP response".to_string())?;

    let header_str = String::from_utf8_lossy(&raw[..header_delim]);
    let body_raw = &raw[header_delim + 4..];

    let mut lines = header_str.lines();
    let status_line = lines.next().unwrap_or("");
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| format!("unreadable status line: {status_line}"))?;

    let mut location = None;
    let mut is_chunked = false;
    for line in lines {
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("location:") {
            location = Some(line[9..].trim().to_string());
        } else if lower.starts_with("transfer-encoding:") && lower.contains("chunked") {
            is_chunked = true;
        }
    }

    let body = if is_chunked {
        decode_chunked(body_raw)?
    } else {
        body_raw.to_vec()
    };
    Ok((status, location, body))
}

pub(super) fn resolve_redirect(base: &ParsedUrl, location: &str) -> Result<ParsedUrl, String> {
    let loc = location.trim();
    if loc.starts_with("http://") || loc.starts_with("https://") {
        parse_url(loc)
    } else if let Some(rest) = loc.strip_prefix('/') {
        Ok(ParsedUrl {
            path: format!("/{rest}"),
            ..base.clone()
        })
    } else {
        let up_to = base.path.rfind('/').unwrap_or(0);
        Ok(ParsedUrl {
            path: format!("{}/{}", &base.path[..up_to], loc),
            ..base.clone()
        })
    }
}
