//! Minimal RFC 6455 WebSocket client over `std::net::TcpStream`.
//!
//! Supports the subset needed by ComfyUI's `/ws?clientId=...` stream:
//! HTTP 101 upgrade handshake, text/binary frame reading (including fragmented
//! frames), ping→pong keepalive, close frames, and 250 ms poll-driven
//! cancellation checks. Zero external crates.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::client::{random_u64, ComfyError, Endpoint, CONNECT_TIMEOUT};

const POLL_TIMEOUT: Duration = Duration::from_millis(250);
const MAX_WS_TEXT_BYTES: usize = 16 * 1024 * 1024;
const MAX_WS_BINARY_BYTES: usize = 128 * 1024 * 1024;

pub(crate) enum WsMessage {
    Text(String),
    Binary(Vec<u8>),
}

pub(crate) struct MiniWs {
    stream: TcpStream,
    buf: Vec<u8>,
}

impl MiniWs {
    pub(crate) fn connect(endpoint: &Endpoint, path_suffix: &str) -> Result<Self, ComfyError> {
        let mut stream = endpoint.connect(CONNECT_TIMEOUT)?;
        let _ = stream.set_write_timeout(Some(CONNECT_TIMEOUT));
        let _ = stream.set_read_timeout(Some(CONNECT_TIMEOUT));

        let mut key_bytes = [0u8; 16];
        key_bytes[..8].copy_from_slice(&random_u64().to_le_bytes());
        key_bytes[8..].copy_from_slice(&random_u64().to_le_bytes());
        let ws_key = base64_encode(&key_bytes);

        let full_path = endpoint.path(path_suffix);
        let req = format!(
            "GET {full_path} HTTP/1.1\r\n\
             Host: {}\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Key: {ws_key}\r\n\
             Sec-WebSocket-Version: 13\r\n\r\n",
            endpoint.host_header()
        );
        stream.write_all(req.as_bytes()).map_err(|e| {
            ComfyError::Unreachable(format!("WebSocket handshake send failed: {e}"))
        })?;

        let mut buf = Vec::with_capacity(1024);
        let mut tmp = [0u8; 1024];
        let header_end = loop {
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos;
            }
            if buf.len() > 16 * 1024 {
                return Err(ComfyError::Protocol(
                    "WebSocket handshake header too large".into(),
                ));
            }
            let n = stream.read(&mut tmp).map_err(|e| {
                ComfyError::Unreachable(format!("WebSocket handshake read failed: {e}"))
            })?;
            if n == 0 {
                return Err(ComfyError::Protocol(
                    "ComfyUI closed WebSocket during handshake".into(),
                ));
            }
            buf.extend_from_slice(&tmp[..n]);
        };

        let head_str = String::from_utf8_lossy(&buf[..header_end]);
        let mut lines = head_str.split("\r\n");
        let first_line = lines.next().unwrap_or_default();
        if !first_line.contains(" 101 ") {
            return Err(ComfyError::Protocol(format!(
                "ComfyUI rejected WebSocket upgrade: {first_line}"
            )));
        }
        let mut has_upgrade = false;
        let mut has_connection = false;
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                if k.trim().eq_ignore_ascii_case("upgrade")
                    && v.to_ascii_lowercase().contains("websocket")
                {
                    has_upgrade = true;
                } else if k.trim().eq_ignore_ascii_case("connection")
                    && v.to_ascii_lowercase().contains("upgrade")
                {
                    has_connection = true;
                }
            }
        }
        if !has_upgrade || !has_connection {
            return Err(ComfyError::Protocol(
                "ComfyUI WebSocket upgrade response missing Upgrade/Connection headers".into(),
            ));
        }

        let rest = buf.split_off(header_end + 4);
        let _ = stream.set_read_timeout(Some(POLL_TIMEOUT));
        Ok(Self { stream, buf: rest })
    }

    /// Reads the next complete WebSocket text or binary message, answering Ping
    /// frames automatically. Returns `Ok(None)` on a clean close frame, or
    /// `Err(ComfyError::Cancelled)` if `cancel` becomes true while waiting.
    pub(crate) fn recv_message(
        &mut self,
        cancel: &AtomicBool,
        idle_timeout: Duration,
    ) -> Result<Option<WsMessage>, ComfyError> {
        let mut assembled: Vec<u8> = Vec::new();
        let mut assembling_opcode: Option<u8> = None;
        let mut last_activity = Instant::now();

        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(ComfyError::Cancelled);
            }
            let hdr = match self.read_exact_poll(2, cancel, &mut last_activity, idle_timeout)? {
                Some(b) => b,
                None => return Ok(None),
            };
            let fin = (hdr[0] & 0x80) != 0;
            let opcode = hdr[0] & 0x0f;
            let masked = (hdr[1] & 0x80) != 0;
            let mut len = u64::from(hdr[1] & 0x7f);
            if opcode >= 0x8 && (!fin || len > 125) {
                return Err(ComfyError::Protocol(
                    "Invalid WebSocket control frame (fragmented or > 125 bytes)".into(),
                ));
            }
            if len == 126 {
                let Some(ext) =
                    self.read_exact_poll(2, cancel, &mut last_activity, idle_timeout)?
                else {
                    return Ok(None);
                };
                len = u64::from(u16::from_be_bytes([ext[0], ext[1]]));
            } else if len == 127 {
                let Some(ext) =
                    self.read_exact_poll(8, cancel, &mut last_activity, idle_timeout)?
                else {
                    return Ok(None);
                };
                len = u64::from_be_bytes([
                    ext[0], ext[1], ext[2], ext[3], ext[4], ext[5], ext[6], ext[7],
                ]);
            }
            let limit = match opcode {
                0x2 => MAX_WS_BINARY_BYTES,
                0x0 if assembling_opcode == Some(0x2) => MAX_WS_BINARY_BYTES,
                _ => MAX_WS_TEXT_BYTES,
            };
            if len > limit as u64 {
                return Err(ComfyError::Protocol(format!(
                    "WebSocket frame too large ({len} bytes)"
                )));
            }
            let mask_key = if masked {
                self.read_exact_poll(4, cancel, &mut last_activity, idle_timeout)?
            } else {
                None
            };
            let mut payload = if len > 0 {
                match self.read_exact_poll(
                    len as usize,
                    cancel,
                    &mut last_activity,
                    idle_timeout,
                )? {
                    Some(p) => p,
                    None => return Ok(None),
                }
            } else {
                Vec::new()
            };
            if let Some(mask) = mask_key {
                for (i, b) in payload.iter_mut().enumerate() {
                    *b ^= mask[i % 4];
                }
            }

            match opcode {
                0x1 => {
                    if fin && assembling_opcode.is_none() {
                        return Ok(Some(WsMessage::Text(
                            String::from_utf8_lossy(&payload).into_owned(),
                        )));
                    }
                    assembled.clear();
                    assembled.extend_from_slice(&payload);
                    assembling_opcode = Some(0x1);
                    if fin {
                        return Ok(Some(WsMessage::Text(
                            String::from_utf8_lossy(&assembled).into_owned(),
                        )));
                    }
                }
                0x2 => {
                    if fin && assembling_opcode.is_none() {
                        return Ok(Some(WsMessage::Binary(payload)));
                    }
                    assembled.clear();
                    assembled.extend_from_slice(&payload);
                    assembling_opcode = Some(0x2);
                    if fin {
                        return Ok(Some(WsMessage::Binary(std::mem::take(&mut assembled))));
                    }
                }
                0x0 => {
                    if let Some(op) = assembling_opcode {
                        let cap = if op == 0x2 {
                            MAX_WS_BINARY_BYTES
                        } else {
                            MAX_WS_TEXT_BYTES
                        };
                        if assembled.len().saturating_add(payload.len()) > cap {
                            return Err(ComfyError::Protocol(
                                "Fragmented WebSocket message exceeded size limit".into(),
                            ));
                        }
                        assembled.extend_from_slice(&payload);
                        if fin {
                            let data = std::mem::take(&mut assembled);
                            return Ok(Some(if op == 0x2 {
                                WsMessage::Binary(data)
                            } else {
                                WsMessage::Text(String::from_utf8_lossy(&data).into_owned())
                            }));
                        }
                    }
                }
                0x8 => {
                    let _ = self.send_masked_frame(0x8, &[]);
                    return Ok(None);
                }
                0x9 => {
                    let _ = self.send_masked_frame(0xA, &payload);
                }
                0xA => {}
                other => {
                    return Err(ComfyError::Protocol(format!(
                        "Unsupported WebSocket opcode 0x{other:x}"
                    )));
                }
            }
        }
    }

    fn read_exact_poll(
        &mut self,
        needed: usize,
        cancel: &AtomicBool,
        last_activity: &mut Instant,
        idle_timeout: Duration,
    ) -> Result<Option<Vec<u8>>, ComfyError> {
        let mut tmp = [0u8; 8192];
        while self.buf.len() < needed {
            if cancel.load(Ordering::Relaxed) {
                return Err(ComfyError::Cancelled);
            }
            if last_activity.elapsed() > idle_timeout {
                return Err(ComfyError::Unreachable(
                    "Timed out waiting for ComfyUI execution updates".into(),
                ));
            }
            match self.stream.read(&mut tmp) {
                Ok(0) => return Ok(None),
                Ok(n) => {
                    *last_activity = Instant::now();
                    self.buf.extend_from_slice(&tmp[..n]);
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock
                            | std::io::ErrorKind::TimedOut
                            | std::io::ErrorKind::Interrupted
                    ) =>
                {
                    continue;
                }
                Err(e) => {
                    return Err(ComfyError::Unreachable(format!(
                        "WebSocket read error: {e}"
                    )));
                }
            }
        }
        let rest = self.buf.split_off(needed);
        let out = std::mem::replace(&mut self.buf, rest);
        Ok(Some(out))
    }

    fn send_masked_frame(&mut self, opcode: u8, payload: &[u8]) -> std::io::Result<()> {
        let mask = (random_u64() as u32).to_le_bytes();
        let mut frame = Vec::with_capacity(payload.len() + 14);
        frame.push(0x80 | (opcode & 0x0f));
        let len = payload.len();
        if len < 126 {
            frame.push(0x80 | (len as u8));
        } else if len <= u16::MAX as usize {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(len as u64).to_be_bytes());
        }
        frame.extend_from_slice(&mask);
        for (i, &b) in payload.iter().enumerate() {
            frame.push(b ^ mask[i % 4]);
        }
        self.stream.write_all(&frame)
    }
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 {
            u32::from(chunk[1])
        } else {
            0
        };
        let b2 = if chunk.len() > 2 {
            u32::from(chunk[2])
        } else {
            0
        };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}
