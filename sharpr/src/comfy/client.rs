//! Zero-dependency LAN-only HTTP/1.1 client for ComfyUI.
//!
//! Mirrors `visual_search::runtime` by using synchronous `std::net::TcpStream`
//! with explicit timeouts and zero external HTTP/TLS crates.

use std::fmt;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::Value;

pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
pub(crate) const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
pub(crate) const UPLOAD_TIMEOUT: Duration = Duration::from_secs(120);

/// Parsed and validated LAN ComfyUI endpoint (`http://<lan-host>:<port>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub host: String,
    pub port: u16,
    pub base_path: String,
}

impl Endpoint {
    /// Parses and validates a user-configured ComfyUI URL.
    ///
    /// Offline-first guardrail (D59): only plain `http://` endpoints targeting
    /// loopback, RFC 1918/4193 private LAN addresses, link-local addresses, or
    /// `.local` mDNS hostnames are accepted. Public internet and HTTPS hosts are
    /// rejected before any socket is opened.
    pub fn parse_lan(raw: &str) -> Result<Self, ComfyError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(ComfyError::InvalidUrl("ComfyUI server URL is empty".into()));
        }
        let rest = if let Some(r) = trimmed.strip_prefix("http://") {
            r
        } else if trimmed.starts_with("https://") {
            return Err(ComfyError::InvalidUrl(
                "Only plain LAN http:// ComfyUI servers are allowed (offline-first policy)".into(),
            ));
        } else {
            return Err(ComfyError::InvalidUrl(
                "Server URL must start with http:// (for example http://192.168.8.104:8188)".into(),
            ));
        };

        let (authority, path_raw) = match rest.find('/') {
            Some(idx) => (&rest[..idx], &rest[idx..]),
            None => (rest, ""),
        };
        if authority.contains('@') {
            return Err(ComfyError::InvalidUrl(
                "Credentials in the ComfyUI URL are not supported".into(),
            ));
        }
        let (host, port) = parse_host_port(authority)?;
        validate_lan_host(&host)?;
        let base_path = path_raw.trim_end_matches('/').to_string();
        Ok(Self {
            host,
            port,
            base_path,
        })
    }

    pub(crate) fn path(&self, suffix: &str) -> String {
        if self.base_path.is_empty() {
            suffix.to_string()
        } else {
            format!("{}{}", self.base_path, suffix)
        }
    }

    pub(crate) fn host_header(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    pub(crate) fn connect(&self, timeout: Duration) -> Result<TcpStream, ComfyError> {
        let addr_str = self.host_header();
        let addrs: Vec<SocketAddr> = addr_str
            .to_socket_addrs()
            .map_err(|e| map_connect_error(&addr_str, e))?
            .collect();
        if addrs.is_empty() {
            return Err(ComfyError::Unreachable(format!(
                "Could not resolve ComfyUI host {}",
                self.host
            )));
        }
        // Re-check resolved IP addresses so a `.local` hostname cannot silently
        // resolve to a public internet address.
        for addr in &addrs {
            if !is_lan_ip(addr.ip()) {
                return Err(ComfyError::InvalidUrl(format!(
                    "Host {} resolved to non-LAN address {} (refused by offline-first policy)",
                    self.host,
                    addr.ip()
                )));
            }
        }
        let mut last_err = None;
        for addr in addrs {
            match TcpStream::connect_timeout(&addr, timeout) {
                Ok(stream) => {
                    let _ = stream.set_nodelay(true);
                    return Ok(stream);
                }
                Err(e) => last_err = Some(e),
            }
        }
        Err(map_connect_error(
            &addr_str,
            last_err.unwrap_or_else(|| std::io::Error::other("connection failed")),
        ))
    }
}

fn parse_host_port(authority: &str) -> Result<(String, u16), ComfyError> {
    if authority.is_empty() {
        return Err(ComfyError::InvalidUrl("Missing host in ComfyUI URL".into()));
    }
    if let Some(rest) = authority.strip_prefix('[') {
        let end = rest
            .find(']')
            .ok_or_else(|| ComfyError::InvalidUrl("Unclosed IPv6 bracket in URL".into()))?;
        let host = rest[..end].to_string();
        let tail = &rest[end + 1..];
        let port = if tail.is_empty() {
            8188
        } else if let Some(p) = tail.strip_prefix(':') {
            p.parse::<u16>()
                .map_err(|_| ComfyError::InvalidUrl(format!("Invalid port {p:?}")))?
        } else {
            return Err(ComfyError::InvalidUrl("Malformed IPv6 authority".into()));
        };
        Ok((host, port))
    } else if let Some((h, p)) = authority.rsplit_once(':') {
        if h.is_empty() {
            return Err(ComfyError::InvalidUrl("Missing host before port".into()));
        }
        let port = p
            .parse::<u16>()
            .map_err(|_| ComfyError::InvalidUrl(format!("Invalid port {p:?}")))?;
        Ok((h.to_string(), port))
    } else {
        Ok((authority.to_string(), 8188))
    }
}

fn validate_lan_host(host: &str) -> Result<(), ComfyError> {
    let lower = host.to_ascii_lowercase();
    if lower == "localhost" || lower.ends_with(".local") {
        return Ok(());
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        if is_lan_ip(ip) {
            return Ok(());
        }
        return Err(ComfyError::InvalidUrl(format!(
            "Refusing non-LAN ComfyUI address {host} (only loopback or private LAN hosts allowed)"
        )));
    }
    Err(ComfyError::InvalidUrl(format!(
        "Refusing non-LAN host {host:?}; use a private LAN IP (e.g. 192.168.x.x), localhost, or a .local name"
    )))
}

pub(crate) fn is_lan_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || (v6.segments()[0] & 0xfe00) == 0xfc00 // RFC 4193 unique local
                || (v6.segments()[0] & 0xffc0) == 0xfe80 // link-local
        }
    }
}

fn is_flatpak() -> bool {
    Path::new("/.flatpak-info").exists()
}

fn map_connect_error(target: &str, err: std::io::Error) -> ComfyError {
    let raw = err.raw_os_error();
    let sandbox_blocked = is_flatpak()
        && matches!(
            raw,
            Some(libc::EACCES | libc::EPERM | libc::ENETUNREACH | libc::EHOSTUNREACH)
        );
    if sandbox_blocked {
        ComfyError::FlatpakSandboxBlocked(format!(
            "Flatpak sandbox blocks LAN access to {target}. Grant it once with: flatpak override --user --share=network io.github.hebbihebb.Sharpr"
        ))
    } else {
        ComfyError::Unreachable(format!("ComfyUI unreachable at {target}: {err}"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComfyError {
    InvalidUrl(String),
    FlatpakSandboxBlocked(String),
    Unreachable(String),
    Http { status: u16, body: String },
    Protocol(String),
    Preset(String),
    Execution(String),
    Cancelled,
    Io(String),
}

impl fmt::Display for ComfyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUrl(m)
            | Self::FlatpakSandboxBlocked(m)
            | Self::Unreachable(m)
            | Self::Protocol(m)
            | Self::Preset(m)
            | Self::Execution(m)
            | Self::Io(m) => f.write_str(m),
            Self::Http { status, body } => {
                let snippet: String = body.chars().take(240).collect();
                write!(f, "ComfyUI HTTP {status}: {snippet}")
            }
            Self::Cancelled => f.write_str("ComfyUI job cancelled"),
        }
    }
}

impl std::error::Error for ComfyError {}

pub(crate) struct HttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

pub(crate) fn http_request(
    endpoint: &Endpoint,
    method: &str,
    path_suffix: &str,
    extra_headers: &[(&str, &str)],
    body: &[u8],
    timeout: Duration,
) -> Result<HttpResponse, ComfyError> {
    let mut stream = endpoint.connect(CONNECT_TIMEOUT)?;
    let deadline = Instant::now() + timeout;
    let _ = stream.set_write_timeout(Some(timeout));

    let full_path = endpoint.path(path_suffix);
    let mut head = format!(
        "{method} {full_path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n",
        endpoint.host_header()
    );
    for (k, v) in extra_headers {
        head.push_str(k);
        head.push_str(": ");
        head.push_str(v);
        head.push_str("\r\n");
    }
    if !body.is_empty() || method == "POST" {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    head.push_str("\r\n");

    stream
        .write_all(head.as_bytes())
        .and_then(|()| stream.write_all(body))
        .map_err(|e| ComfyError::Unreachable(format!("Failed sending request to ComfyUI: {e}")))?;

    let mut raw = Vec::new();
    let mut buf = [0u8; 32 * 1024];
    let mut headers_end: Option<usize> = None;
    let mut content_length: Option<usize> = None;
    let mut chunked = false;
    let mut status = 0u16;

    loop {
        if let Some(split) = headers_end {
            let body_raw = &raw[split + 4..];
            if chunked {
                if let Some(body) = try_decode_chunked_complete(body_raw)? {
                    return Ok(HttpResponse { status, body });
                }
            } else if let Some(expected_len) = content_length {
                if body_raw.len() >= expected_len {
                    return Ok(HttpResponse {
                        status,
                        body: body_raw[..expected_len].to_vec(),
                    });
                }
            }
        }

        let now = Instant::now();
        if now >= deadline {
            return Err(ComfyError::Unreachable(
                "Timed out waiting for ComfyUI HTTP response".into(),
            ));
        }
        let _ = stream.set_read_timeout(Some(deadline.saturating_duration_since(now)));
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&buf[..n]);
                if headers_end.is_none() {
                    if let Some(split) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        let parsed = parse_http_headers(&raw[..split])?;
                        status = parsed.status;
                        content_length = parsed.content_length;
                        chunked = parsed.chunked;
                        headers_end = Some(split);
                    } else if raw.len() > 64 * 1024 {
                        return Err(ComfyError::Protocol(
                            "ComfyUI HTTP response headers exceeded 64 KiB".into(),
                        ));
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => {
                return Err(ComfyError::Unreachable(format!(
                    "Failed reading ComfyUI HTTP response: {e}"
                )))
            }
        }
    }

    let Some(split) = headers_end else {
        return Err(ComfyError::Protocol(
            "Malformed HTTP response from ComfyUI (missing header terminator)".into(),
        ));
    };
    let body_raw = &raw[split + 4..];
    let body = if chunked {
        try_decode_chunked_complete(body_raw)?.ok_or_else(|| {
            ComfyError::Protocol("Truncated chunked HTTP response from ComfyUI".into())
        })?
    } else if let Some(expected_len) = content_length {
        if body_raw.len() < expected_len {
            return Err(ComfyError::Protocol(format!(
                "Truncated HTTP body from ComfyUI (got {} of {expected_len} bytes)",
                body_raw.len()
            )));
        }
        body_raw[..expected_len].to_vec()
    } else {
        body_raw.to_vec()
    };

    Ok(HttpResponse { status, body })
}

struct ParsedHeaders {
    status: u16,
    content_length: Option<usize>,
    chunked: bool,
}

fn parse_http_headers(header_bytes: &[u8]) -> Result<ParsedHeaders, ComfyError> {
    let head_str = String::from_utf8_lossy(header_bytes);
    let mut lines = head_str.split("\r\n");
    let status_line = lines.next().unwrap_or_default();
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| {
            ComfyError::Protocol(format!("Invalid HTTP status line: {status_line:?}"))
        })?;

    let mut chunked = false;
    let mut content_length = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim();
            if key.eq_ignore_ascii_case("transfer-encoding")
                && v.to_ascii_lowercase().contains("chunked")
            {
                chunked = true;
            } else if key.eq_ignore_ascii_case("content-length") {
                if let Ok(len) = v.trim().parse::<usize>() {
                    content_length = Some(len);
                }
            }
        }
    }

    Ok(ParsedHeaders {
        status,
        content_length,
        chunked,
    })
}

/// Decodes an HTTP/1.1 chunked body, returning `Ok(None)` if more bytes are
/// still needed, `Ok(Some(body))` once the terminal `0\r\n` + trailer end
/// (`\r\n`) arrives, or `Err` on malformed framing.
fn try_decode_chunked_complete(input: &[u8]) -> Result<Option<Vec<u8>>, ComfyError> {
    let mut out = Vec::new();
    let mut pos = 0;
    loop {
        let Some(rel) = input[pos..].windows(2).position(|w| w == b"\r\n") else {
            return Ok(None);
        };
        let len_line = std::str::from_utf8(&input[pos..pos + rel])
            .map_err(|_| ComfyError::Protocol("Invalid chunk size encoding".into()))?;
        let len_hex = len_line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(len_hex, 16)
            .map_err(|_| ComfyError::Protocol(format!("Invalid chunk size {len_hex:?}")))?;
        pos += rel + 2;
        if size == 0 {
            // Terminal chunk must end with an empty trailer line (`\r\n`) or
            // trailer headers followed by `\r\n\r\n`.
            let rest = &input[pos..];
            if rest.starts_with(b"\r\n") || rest.windows(4).any(|w| w == b"\r\n\r\n") {
                return Ok(Some(out));
            }
            return Ok(None);
        }
        if pos + size + 2 > input.len() {
            return Ok(None);
        }
        if &input[pos + size..pos + size + 2] != b"\r\n" {
            return Err(ComfyError::Protocol(
                "Malformed chunk terminator in HTTP response".into(),
            ));
        }
        out.extend_from_slice(&input[pos..pos + size]);
        pos += size + 2;
    }
}

pub(crate) fn get_json(endpoint: &Endpoint, path_suffix: &str) -> Result<Value, ComfyError> {
    let resp = http_request(endpoint, "GET", path_suffix, &[], &[], REQUEST_TIMEOUT)?;
    if resp.status != 200 {
        return Err(ComfyError::Http {
            status: resp.status,
            body: String::from_utf8_lossy(&resp.body).into_owned(),
        });
    }
    serde_json::from_slice(&resp.body)
        .map_err(|e| ComfyError::Protocol(format!("Invalid JSON from {path_suffix}: {e}")))
}

pub(crate) fn post_json(
    endpoint: &Endpoint,
    path_suffix: &str,
    payload: &Value,
) -> Result<Value, ComfyError> {
    let bytes = serde_json::to_vec(payload)
        .map_err(|e| ComfyError::Protocol(format!("Failed encoding JSON: {e}")))?;
    let resp = http_request(
        endpoint,
        "POST",
        path_suffix,
        &[("Content-Type", "application/json")],
        &bytes,
        REQUEST_TIMEOUT,
    )?;
    if resp.status != 200 {
        return Err(ComfyError::Http {
            status: resp.status,
            body: String::from_utf8_lossy(&resp.body).into_owned(),
        });
    }
    if resp.body.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_slice(&resp.body)
        .map_err(|e| ComfyError::Protocol(format!("Invalid JSON from {path_suffix}: {e}")))
}

pub(crate) fn upload_image_png(
    endpoint: &Endpoint,
    filename: &str,
    png_bytes: &[u8],
) -> Result<String, ComfyError> {
    let boundary = format!("----SharprBoundary{:016x}", random_u64());
    let mut body = Vec::with_capacity(png_bytes.len() + 512);
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"overwrite\"\r\n\r\ntrue\r\n"
        )
        .as_bytes(),
    );
    let safe_name = filename.replace(['"', '\r', '\n'], "_");
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"image\"; filename=\"{safe_name}\"\r\nContent-Type: image/png\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(png_bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

    let content_type = format!("multipart/form-data; boundary={boundary}");
    let resp = http_request(
        endpoint,
        "POST",
        "/upload/image",
        &[("Content-Type", content_type.as_str())],
        &body,
        UPLOAD_TIMEOUT,
    )?;
    if resp.status != 200 {
        return Err(ComfyError::Http {
            status: resp.status,
            body: String::from_utf8_lossy(&resp.body).into_owned(),
        });
    }
    let val: Value = serde_json::from_slice(&resp.body)
        .map_err(|e| ComfyError::Protocol(format!("Invalid upload JSON: {e}")))?;
    let name = val.get("name").and_then(Value::as_str).ok_or_else(|| {
        ComfyError::Protocol("ComfyUI /upload/image response missing 'name'".into())
    })?;
    let subfolder = val.get("subfolder").and_then(Value::as_str).unwrap_or("");
    if subfolder.is_empty() {
        Ok(name.to_string())
    } else {
        Ok(format!("{subfolder}/{name}"))
    }
}

pub(crate) fn url_encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub(crate) fn random_u64() -> u64 {
    let mut bytes = [0u8; 8];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        if f.read_exact(&mut bytes).is_ok() {
            return u64::from_le_bytes(bytes);
        }
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9e37_79b9_7f4a_7c15);
    nanos ^ (u64::from(std::process::id()) << 32)
}

pub(crate) fn random_uuid_v4() -> String {
    let a = random_u64();
    let b = random_u64();
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&a.to_le_bytes());
    bytes[8..].copy_from_slice(&b.to_le_bytes());
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0], bytes[1], bytes[2], bytes[3],
        bytes[4], bytes[5], bytes[6], bytes[7],
        bytes[8], bytes[9], bytes[10], bytes[11],
        bytes[12], bytes[13], bytes[14], bytes[15]
    )
}
