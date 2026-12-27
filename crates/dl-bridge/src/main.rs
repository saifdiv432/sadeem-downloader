//! Native Messaging Host for Sadeem Downloader.
//! Speaks the standard WebExtension Native Messaging protocol (4-byte LE length + UTF-8 JSON)
//! over stdin/stdout, ensures the local Sadeem Downloader daemon is running, and forwards
//! requests to `http://127.0.0.1:<port>/api/v1/...`.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::process::{Command, Stdio};
use std::time::Duration;

const DEFAULT_PORT: u16 = 17492;

#[derive(Debug, Deserialize)]
struct BridgeRequest {
    action: String,
    #[serde(default)]
    port: Option<u16>,
    #[serde(default)]
    payload: Value,
}

#[derive(Debug, Serialize)]
struct BridgeResponse {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

fn read_native_message<R: Read>(reader: &mut R) -> io::Result<Option<Vec<u8>>> {
    let mut len_buf = [0u8; 4];
    match reader.read_exact(&mut len_buf) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = u32::from_ne_bytes(len_buf) as usize;
    if len == 0 || len > 16 * 1024 * 1024 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid native message length",
        ));
    }
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload)?;
    Ok(Some(payload))
}

fn write_native_message<W: Write>(writer: &mut W, value: &BridgeResponse) -> io::Result<()> {
    let bytes = serde_json::to_vec(value)
        .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;
    let len = (bytes.len() as u32).to_ne_bytes();
    writer.write_all(&len)?;
    writer.write_all(&bytes)?;
    writer.flush()
}

fn http_local_request(port: u16, method: &str, path: &str, body: Option<&str>) -> io::Result<(u16, String)> {
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(800))?;
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;

    let body_bytes = body.unwrap_or("").as_bytes();
    let req = if body.is_some() {
        format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Sadeem-DL: 1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body_bytes.len()
        )
    } else {
        format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Sadeem-DL: 1\r\nConnection: close\r\n\r\n"
        )
    };
    stream.write_all(req.as_bytes())?;
    if !body_bytes.is_empty() {
        stream.write_all(body_bytes)?;
    }
    stream.flush()?;

    let mut resp_raw = String::new();
    stream.read_to_string(&mut resp_raw)?;

    let (head, resp_body) = resp_raw
        .split_once("\r\n\r\n")
        .unwrap_or((resp_raw.as_str(), ""));
    let status_code = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(500);
    Ok((status_code, resp_body.to_string()))
}

fn ensure_daemon_running(port: u16) -> bool {
    if http_local_request(port, "GET", "/api/v1/health", None).is_ok() {
        return true;
    }
    // Try spawning sadeem-downloader --daemon in the background
    let candidates = [
        "/usr/bin/sadeem-downloader",
        "sadeem-downloader",
    ];
    for bin in candidates {
        if Command::new(bin)
            .arg("--daemon")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
        {
            for _ in 0..25 {
                std::thread::sleep(Duration::from_millis(120));
                if http_local_request(port, "GET", "/api/v1/health", None).is_ok() {
                    return true;
                }
            }
            break;
        }
    }
    false
}

fn handle_request(req: BridgeRequest) -> BridgeResponse {
    let port = req.port.unwrap_or(DEFAULT_PORT);
    if !ensure_daemon_running(port) {
        return BridgeResponse {
            ok: false,
            data: None,
            error: Some("Sadeem Downloader is not running and could not be started".to_string()),
        };
    }

    let (method, path, body) = match req.action.as_str() {
        "ping" | "health" => ("GET", "/api/v1/health", None),
        "downloads" => ("GET", "/api/v1/downloads", None),
        "focus" => ("POST", "/api/v1/focus", Some("{}".to_string())),
        "add" => ("POST", "/api/v1/add", Some(req.payload.to_string())),
        "probe" => ("POST", "/api/v1/probe", Some(req.payload.to_string())),
        other => {
            return BridgeResponse {
                ok: false,
                data: None,
                error: Some(format!("Unknown action: {other}")),
            };
        }
    };

    match http_local_request(port, method, path, body.as_deref()) {
        Ok((status, resp_body)) => {
            let parsed = serde_json::from_str::<Value>(&resp_body)
                .unwrap_or_else(|_| json!({ "raw": resp_body }));
            BridgeResponse {
                ok: (200..300).contains(&status),
                data: Some(parsed),
                error: if (200..300).contains(&status) {
                    None
                } else {
                    Some(format!("HTTP {status}"))
                },
            }
        }
        Err(err) => BridgeResponse {
            ok: false,
            data: None,
            error: Some(err.to_string()),
        },
    }
}

fn main() {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut writer = stdout.lock();

    while let Ok(Some(raw)) = read_native_message(&mut reader) {
        let resp = match serde_json::from_slice::<BridgeRequest>(&raw) {
            Ok(req) => handle_request(req),
            Err(err) => BridgeResponse {
                ok: false,
                data: None,
                error: Some(format!("Malformed JSON request: {err}")),
            },
        };
        if write_native_message(&mut writer, &resp).is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn test_native_messaging_framing_roundtrip() {
        let resp = BridgeResponse {
            ok: true,
            data: Some(json!({ "hello": "sadeem" })),
            error: None,
        };
        let mut buf = Vec::new();
        write_native_message(&mut buf, &resp).unwrap();
        let mut cursor = Cursor::new(buf);
        let decoded = read_native_message(&mut cursor).unwrap().unwrap();
        let v: Value = serde_json::from_slice(&decoded).unwrap();
        assert_eq!(v["ok"], true);
        assert_eq!(v["data"]["hello"], "sadeem");
    }
}
