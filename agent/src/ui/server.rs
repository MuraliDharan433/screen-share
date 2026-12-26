//! Local dashboard HTTP server (127.0.0.1 only).
//!
//! Defences against hostile web pages in the user's own browser:
//!  - Host header must be 127.0.0.1:PORT or localhost:PORT (DNS rebinding)
//!  - every /api request needs the per-run secret in `X-PRC-Token`; a custom header forces a CORS
//!    preflight, and no CORS headers are ever sent, so other origins cannot call or read the API
//!  - state-changing requests must carry no Origin or exactly this page's Origin
//!  - the page cannot be framed (clickjacking of the Allow button)

use crate::auth;
use crate::autostart;
use crate::config::{self, Config};
use crate::device::{self, DeviceStatus, Shared};
use crate::ui::{self, Mode, UiCommand, UiShared};
use serde_json::{json, Value};
use std::io::{Cursor, Read};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tiny_http::{Header, Method, Request, Response, Server};
use tokio::sync::mpsc::UnboundedSender;

type Resp = Response<Cursor<Vec<u8>>>;

const PAGE: &str = include_str!("../../ui/dashboard.html");
const MAX_BODY: u64 = 16 * 1024;

pub struct Ctx {
    pub token: String,
    pub port: u16,
    pub cfg: Arc<Mutex<Config>>,
    pub dir: PathBuf,
    pub state: Shared,
    pub ui: UiShared,
    pub cmd: UnboundedSender<UiCommand>,
    pub handle: tokio::runtime::Handle,
}

pub fn spawn(server: Server, ctx: Ctx) {
    std::thread::spawn(move || {
        for mut req in server.incoming_requests() {
            let resp = route(&ctx, &mut req);
            let _ = req.respond(resp);
        }
    });
}

fn h(k: &str, v: &str) -> Header {
    Header::from_bytes(k.as_bytes(), v.as_bytes()).unwrap()
}

fn header(req: &Request, name: &str) -> Option<String> {
    req.headers().iter().find(|x| x.field.to_string().eq_ignore_ascii_case(name)).map(|x| x.value.as_str().to_string())
}

fn json_resp(code: u16, v: Value) -> Resp {
    Response::from_string(v.to_string())
        .with_status_code(code)
        .with_header(h("Content-Type", "application/json"))
        .with_header(h("Cache-Control", "no-store"))
        .with_header(h("X-Content-Type-Options", "nosniff"))
}

fn err(code: u16, msg: &str) -> Resp {
    json_resp(code, json!({ "ok": false, "error": msg }))
}

pub fn host_ok(host: Option<&str>, port: u16) -> bool {
    matches!(host, Some(h) if h == format!("127.0.0.1:{port}") || h == format!("localhost:{port}"))
}

/// Requests without an Origin (curl, same-origin GET) are fine; otherwise it must be this very page.
pub fn origin_ok(origin: Option<&str>, port: u16) -> bool {
    match origin {
        None => true,
        Some(o) => o == format!("http://127.0.0.1:{port}") || o == format!("http://localhost:{port}"),
    }
}

fn route(ctx: &Ctx, req: &mut Request) -> Resp {
    if !host_ok(header(req, "host").as_deref(), ctx.port) {
        return err(403, "bad host");
    }
    let path = req.url().split('?').next().unwrap_or("").to_string();
    let method = req.method().clone();

    if method == Method::Get && path == "/" {
        return Response::from_string(PAGE.replace("__TOKEN__", &ctx.token))
            .with_header(h("Content-Type", "text/html; charset=utf-8"))
            .with_header(h("Cache-Control", "no-store"))
            .with_header(h("X-Frame-Options", "DENY"))
            .with_header(h(
                "Content-Security-Policy",
                "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
            ));
    }
    if method == Method::Get && path == "/status" {
        let cfg = ctx.cfg.lock().unwrap().clone();
        let st = *ctx.state.lock().unwrap();
        return json_resp(200, serde_json::to_value(status(&cfg, st)).unwrap());
    }
    if !path.starts_with("/api/") {
        return err(404, "not found");
    }
    if header(req, "x-prc-token").as_deref() != Some(ctx.token.as_str()) {
        return err(401, "unauthorized");
    }
    if method != Method::Get && !origin_ok(header(req, "origin").as_deref(), ctx.port) {
        return err(403, "bad origin");
    }
    let mut body = String::new();
    if method == Method::Post {
        let _ = req.as_reader().take(MAX_BODY).read_to_string(&mut body);
    }
    let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    api(ctx, &method, &path, &v)
}

fn status(cfg: &Config, st: device::SessionState) -> DeviceStatus {
    DeviceStatus {
        device_id: cfg.device_id.clone(),
        device_name: device::device_name(),
        status: st,
        registered: cfg.registered,
        agent_version: env!("CARGO_PKG_VERSION"),
    }
}

fn api(ctx: &Ctx, method: &Method, path: &str, v: &Value) -> Resp {
    let send = |c: UiCommand| {
        let _ = ctx.cmd.send(c);
    };
    match (method, path) {
        (Method::Get, "/api/state") => {
            let cfg = ctx.cfg.lock().unwrap().clone();
            let ui = ctx.ui.lock().unwrap().clone();
            json_resp(
                200,
                json!({
                    "version": env!("CARGO_PKG_VERSION"),
                    "platform": std::env::consts::OS,
                    "deviceId": cfg.device_id,
                    "deviceName": device::device_name(),
                    "version": env!("CARGO_PKG_VERSION"),
                    "registered": cfg.registered,
                    "serverUrl": cfg.server_url,
                    "unattended": cfg.unattended && cfg.pin_hash.is_some(),
                    "alwaysAllow": cfg.always_allow.map(|g| g.names()),
                    "autostart": autostart::is_enabled(),
                    "link": ui.link,
                    "linkError": ui.link_error,
                    "pending": ui.pending,
                    "session": ui.session,
                }),
            )
        }
        (Method::Post, "/api/register") => {
            let Some(server) = v["server"].as_str() else {
                return err(400, "Server URL is required.");
            };
            let name = v["name"].as_str().filter(|n| !n.trim().is_empty()).map(str::to_string).unwrap_or_else(device::device_name);
            let code = v["code"].as_str().map(str::trim).filter(|c| !c.is_empty());
            // No code: self-register (zero-touch). A code: the classic owner-generated pairing flow.
            let r = match code {
                Some(code) => ctx.handle.block_on(ui::register_device(&ctx.cfg, &ctx.dir, server.trim(), code, name.trim())),
                None => ctx.handle.block_on(ui::self_register_device(&ctx.cfg, &ctx.dir, server.trim(), name.trim())).map(|_| ()),
            };
            match r {
                Ok(()) => json_resp(200, json!({ "ok": true })),
                Err(e) => err(400, &e.to_string()),
            }
        }
        (Method::Post, "/api/respond") => {
            send(UiCommand::Respond(Mode::parse(v["mode"].as_str().unwrap_or("reject"))));
            json_resp(200, json!({ "ok": true }))
        }
        (Method::Post, "/api/end") => {
            send(UiCommand::End);
            json_resp(200, json!({ "ok": true }))
        }
        (Method::Post, "/api/unattended") => {
            let mut cfg = ctx.cfg.lock().unwrap();
            if v["enable"].as_bool() == Some(true) {
                if !cfg.registered {
                    return err(400, "Register this device first.");
                }
                let Some(pin) = v["pin"].as_str() else { return err(400, "Choose a PIN.") };
                match auth::pin::create(pin) {
                    Ok((salt, hash)) => {
                        cfg.unattended = true;
                        cfg.pin_salt = Some(salt);
                        cfg.pin_hash = Some(hash);
                    }
                    Err(m) => return err(400, &m),
                }
            } else {
                cfg.unattended = false;
                cfg.pin_salt = None;
                cfg.pin_hash = None;
            }
            match config::save(&ctx.dir, &cfg) {
                Ok(()) => json_resp(200, json!({ "ok": true })),
                Err(e) => err(500, &e.to_string()),
            }
        }
        // Only turning it off is possible here; it is turned on by answering a real request.
        (Method::Post, "/api/always-allow/off") => {
            let mut cfg = ctx.cfg.lock().unwrap();
            cfg.always_allow = None;
            match config::save(&ctx.dir, &cfg) {
                Ok(()) => json_resp(200, json!({ "ok": true })),
                Err(e) => err(500, &e.to_string()),
            }
        }
        (Method::Post, "/api/autostart") => match autostart::set(v["enable"].as_bool() == Some(true)) {
            Ok(()) => json_resp(200, json!({ "ok": true })),
            Err(e) => err(400, &e),
        },
        (Method::Post, "/api/reset") => {
            {
                let mut cfg = ctx.cfg.lock().unwrap();
                cfg.registered = false;
                cfg.device_id = uuid::Uuid::new_v4().to_string(); // the old ID stays registered (or revoked) on the old server
                cfg.server_url = None;
                cfg.device_secret = None;
                cfg.unattended = false;
                cfg.pin_salt = None;
                cfg.pin_hash = None;
                cfg.always_allow = None;
                if let Err(e) = config::save(&ctx.dir, &cfg) {
                    return err(500, &e.to_string());
                }
            }
            send(UiCommand::Reset);
            json_resp(200, json!({ "ok": true }))
        }
        (Method::Post, "/api/quit") => {
            send(UiCommand::Quit);
            json_resp(200, json!({ "ok": true }))
        }
        _ => err(404, "not found"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_and_origin_checks() {
        assert!(host_ok(Some("127.0.0.1:47820"), 47820));
        assert!(host_ok(Some("localhost:47820"), 47820));
        assert!(!host_ok(Some("evil.com:47820"), 47820));
        assert!(!host_ok(Some("127.0.0.1:1"), 47820));
        assert!(!host_ok(None, 47820));

        assert!(origin_ok(None, 47820));
        assert!(origin_ok(Some("http://127.0.0.1:47820"), 47820));
        assert!(!origin_ok(Some("https://evil.com"), 47820));
        assert!(!origin_ok(Some("http://127.0.0.1:9999"), 47820));
        assert!(!origin_ok(Some("null"), 47820));
    }
}
