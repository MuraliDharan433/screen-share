//! Server authentication: device registration and short-lived device tokens.

pub mod pin;

use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpStream;

/// Addresses of a host, IPv4 first: a PC's network name also returns IPv6 addresses, which the LAN
/// server does not listen on, and waiting for those to time out would stall every connection.
async fn resolve(host: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
    let mut addrs: Vec<SocketAddr> = tokio::net::lookup_host((host, port)).await?.collect();
    addrs.sort_by_key(SocketAddr::is_ipv6);
    Ok(addrs)
}

struct Ipv4First;

impl Resolve for Ipv4First {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let addrs = resolve(name.as_str(), 0).await?;
            Ok(Box::new(addrs.into_iter()) as Addrs)
        })
    }
}

fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder().timeout(Duration::from_secs(10)).dns_resolver(Arc::new(Ipv4First)).build()?)
}

/// TCP connection to the server for the WebSocket.
pub async fn connect_tcp(server: &str) -> Result<TcpStream> {
    let url = reqwest::Url::parse(server)?;
    let port = url.port_or_known_default().ok_or_else(|| anyhow!("server URL has no port"))?;
    let mut last = anyhow!("server address not found");
    for addr in resolve(host_of(server), port).await? {
        match tokio::time::timeout(Duration::from_secs(5), TcpStream::connect(addr)).await {
            Ok(Ok(s)) => {
                let _ = s.set_nodelay(true);
                return Ok(s);
            }
            Ok(Err(e)) => last = e.into(),
            Err(_) => last = anyhow!("timed out connecting to {addr}"),
        }
    }
    Err(last)
}

fn host_of(url: &str) -> &str {
    let rest = url.split("://").nth(1).unwrap_or("");
    let authority = rest.split('/').next().unwrap_or("");
    if let Some(stripped) = authority.strip_prefix('[') {
        return stripped.split(']').next().unwrap_or(""); // [::1]:port
    }
    authority.split(':').next().unwrap_or("")
}

/// https is always allowed. Plain http is allowed only for loopback (local development).
pub fn validate_server_url(url: &str) -> Result<()> {
    if url.starts_with("https://") {
        return Ok(());
    }
    if url.starts_with("http://") && matches!(host_of(url), "127.0.0.1" | "localhost" | "::1") {
        return Ok(());
    }
    Err(anyhow!("server URL must be https://, or http:// on loopback only"))
}

pub fn ws_url(server: &str) -> Result<String> {
    validate_server_url(server)?;
    let s = server.trim_end_matches('/');
    Ok(match s.strip_prefix("https://") {
        Some(r) => format!("wss://{r}/ws"),
        None => format!("ws://{}/ws", &s["http://".len()..]),
    })
}

pub async fn register(server: &str, device_id: &str, name: &str, code: &str) -> Result<String> {
    validate_server_url(server)?;
    let url = format!("{}/devices/register", server.trim_end_matches('/'));
    let r = client()?.post(url).json(&json!({ "deviceId": device_id, "name": name, "code": code })).send().await?;
    let status = r.status();
    let v: Value = r.json().await.unwrap_or(Value::Null);
    if !status.is_success() {
        return Err(anyhow!("registration rejected ({status}): {}", v["error"].as_str().unwrap_or("unknown")));
    }
    v["deviceSecret"].as_str().map(String::from).ok_or_else(|| anyhow!("server response missing deviceSecret"))
}

/// Zero-touch registration: no enrollment code, so the agent can do this on its own on first run.
/// Safe to leave open on the server side — appearing in the device list grants nothing by itself.
pub async fn self_register(server: &str, device_id: &str, name: &str) -> Result<String> {
    validate_server_url(server)?;
    let url = format!("{}/devices/self-register", server.trim_end_matches('/'));
    let r = client()?.post(url).json(&json!({ "deviceId": device_id, "name": name })).send().await?;
    let status = r.status();
    let v: Value = r.json().await.unwrap_or(Value::Null);
    if !status.is_success() {
        return Err(anyhow!("self-registration rejected ({status}): {}", v["error"].as_str().unwrap_or("unknown")));
    }
    v["deviceSecret"].as_str().map(String::from).ok_or_else(|| anyhow!("server response missing deviceSecret"))
}

pub async fn device_token(server: &str, device_id: &str, secret: &str) -> Result<String> {
    validate_server_url(server)?;
    let url = format!("{}/auth/device-token", server.trim_end_matches('/'));
    let r = client()?.post(url).json(&json!({ "deviceId": device_id, "deviceSecret": secret })).send().await?;
    let status = r.status();
    let v: Value = r.json().await.unwrap_or(Value::Null);
    if status == reqwest::StatusCode::UNAUTHORIZED {
        return Err(anyhow!("This device was removed from the server. On the controller page open Devices > Removed devices and click \"Add back\". This device then reconnects by itself."));
    }
    if !status.is_success() {
        return Err(anyhow!("token request rejected ({status}): {}", v["error"].as_str().unwrap_or("unknown")));
    }
    v["token"].as_str().map(String::from).ok_or_else(|| anyhow!("server response missing token"))
}

/// STUN/TURN servers from the private server (short-lived TURN credentials). Empty on failure.
pub async fn ice_servers(server: &str, token: &str) -> Vec<Value> {
    let url = format!("{}/ice", server.trim_end_matches('/'));
    let Ok(c) = client() else { return vec![] };
    let Ok(r) = c.get(url).bearer_auth(token).send().await else { return vec![] };
    let Ok(v) = r.json::<Value>().await else { return vec![] };
    v["iceServers"].as_array().cloned().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_policy() {
        assert!(validate_server_url("http://127.0.0.1:8443").is_ok());
        assert!(validate_server_url("http://localhost:8443").is_ok());
        assert!(validate_server_url("http://[::1]:8443").is_ok());
        assert!(validate_server_url("https://pc.lan:8443").is_ok());
        assert!(validate_server_url("http://192.168.1.5:8443").is_err());
        assert!(validate_server_url("http://localhost.evil.com").is_err());
        assert!(validate_server_url("ftp://x").is_err());
    }

    #[test]
    fn ws_urls() {
        assert_eq!(ws_url("http://127.0.0.1:8443/").unwrap(), "ws://127.0.0.1:8443/ws");
        assert_eq!(ws_url("https://pc.lan:8443").unwrap(), "wss://pc.lan:8443/ws");
    }
}
