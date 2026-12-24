//! Chrome Native Messaging host (Milestone 2).
//! Framing: 4-byte little-endian length + UTF-8 JSON. stdout carries ONLY framed messages.
//! Read-only commands only: ping, get_status, get_device_id. No control capability exists here.

use crate::config::Config;
use crate::device::{device_name, DeviceStatus, SessionState};
use serde_json::{json, Value};
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

const MAX_MSG: usize = 1024 * 1024;

pub fn read_message<R: Read>(r: &mut R) -> io::Result<Option<Value>> {
    let mut len = [0u8; 4];
    match r.read_exact(&mut len) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let n = u32::from_le_bytes(len) as usize;
    if n > MAX_MSG {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "message too large"));
    }
    let mut buf = vec![0u8; n];
    r.read_exact(&mut buf)?;
    serde_json::from_slice(&buf)
        .map(Some)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

pub fn write_message<W: Write>(w: &mut W, v: &Value) -> io::Result<()> {
    let data = serde_json::to_vec(v).unwrap();
    w.write_all(&(data.len() as u32).to_le_bytes())?;
    w.write_all(&data)?;
    w.flush()
}

/// True if the long-running `erc-agent run` process is listening locally.
fn daemon_running(port: u16) -> bool {
    let addr: SocketAddr = ([127, 0, 0, 1], port).into();
    TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_ok()
}

pub fn handle(req: &Value, cfg: &Config, port: u16) -> Value {
    let id = req.get("id").cloned().unwrap_or(Value::Null);
    let kind = req.get("type").and_then(Value::as_str).unwrap_or("");
    let mut resp = match kind {
        "ping" => json!({ "type": "pong" }),
        "get_device_id" => json!({ "type": "device_id", "deviceId": cfg.device_id }),
        "get_status" => {
            let st = DeviceStatus {
                device_id: cfg.device_id.clone(),
                device_name: device_name(),
                status: SessionState::Online,
                registered: cfg.registered,
                agent_version: env!("CARGO_PKG_VERSION"),
            };
            json!({ "type": "status", "status": st, "daemonRunning": daemon_running(port) })
        }
        _ => json!({ "type": "error", "error": "unknown_command" }),
    };
    resp["id"] = id;
    resp
}

/// Serve until the browser closes the port (EOF on stdin).
pub fn serve<R: Read, W: Write>(r: &mut R, w: &mut W, cfg: &Config, port: u16) -> io::Result<()> {
    while let Some(req) = read_message(r)? {
        write_message(w, &handle(&req, cfg, port))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> Config {
        Config::new("8f32c7a1-7c6d-4f6a-9b21-000000000000".into())
    }

    #[test]
    fn framing_roundtrip() {
        let mut buf = Vec::new();
        write_message(&mut buf, &json!({"type":"ping","id":1})).unwrap();
        let v = read_message(&mut &buf[..]).unwrap().unwrap();
        assert_eq!(v["type"], "ping");
    }

    #[test]
    fn rejects_oversized() {
        let buf = (MAX_MSG as u32 + 1).to_le_bytes();
        assert!(read_message(&mut &buf[..]).is_err());
    }

    #[test]
    fn commands() {
        let c = cfg();
        assert_eq!(handle(&json!({"type":"ping","id":7}), &c, 1)["type"], "pong");
        let r = handle(&json!({"type":"get_device_id","id":8}), &c, 1);
        assert_eq!(r["deviceId"], c.device_id);
        assert_eq!(r["id"], 8);
        let s = handle(&json!({"type":"get_status","id":9}), &c, 1);
        assert_eq!(s["status"]["status"], "ONLINE");
        assert_eq!(handle(&json!({"type":"mouse_click"}), &c, 1)["error"], "unknown_command");
    }

    #[test]
    fn serve_ends_on_eof() {
        let mut input = Vec::new();
        write_message(&mut input, &json!({"type":"ping","id":1})).unwrap();
        let mut out = Vec::new();
        serve(&mut &input[..], &mut out, &cfg(), 1).unwrap();
        assert_eq!(read_message(&mut &out[..]).unwrap().unwrap()["type"], "pong");
    }
}
