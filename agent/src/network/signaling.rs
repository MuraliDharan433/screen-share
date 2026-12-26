//! Server link: authenticates, receives authorization requests, runs signaling and the WebRTC peer.
//!
//! Requests are answered from the local dashboard (Allow / Always allow / View only / Reject / End) or, as a fallback,
//! from this console (`y` / `v` / anything else; Enter during a session ends it).
//! Unattended mode (opt-in, PIN-protected) skips the prompt but keeps the session locked until the PIN is verified.

use crate::auth::{self, pin};
use crate::config::{self, Config};
use crate::device::{Grants, SessionCtl, SessionState, Shared};
use crate::peer;
use crate::ui::{self, Mode, PendingInfo, SessionInfo, UiCommand, UiShared};
use anyhow::{anyhow, Result};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio_tungstenite::{client_async_tls, tungstenite::Message};
use webrtc::peer_connection::RTCPeerConnection;

pub type SharedCfg = Arc<Mutex<Config>>;

/// Everything the link needs from the rest of the agent.
pub struct Env {
    pub dir: std::path::PathBuf,
    pub cfg: SharedCfg,
    pub state: Shared,
    pub ui: UiShared,
    pub dashboard: String,
}

/// The server answers every keepalive ping, so silence this long means the link is dead.
const LINK_TIMEOUT: Duration = Duration::from_secs(65);

/// Closes a WebRTC connection without making the server link wait for it: closing can stall when the
/// other side vanished, and a stalled link could not answer the next access request.
fn close_peer(pc: Arc<RTCPeerConnection>) {
    tokio::spawn(async move {
        if tokio::time::timeout(Duration::from_secs(15), pc.close()).await.is_err() {
            eprintln!("The old WebRTC connection did not close in time; continuing without it.");
        }
    });
}

fn set(s: &Shared, v: SessionState) {
    *s.lock().unwrap() = v;
}

/// Connect, serve, and reconnect with backoff. Waits (without exiting) until the device is registered.
pub async fn run_forever(env: Env, mut stdin: UnboundedReceiver<String>, mut cmds: UnboundedReceiver<UiCommand>) {
    // Max wait between reconnect attempts when the server is down or asleep.
    // Default 30 s; raise it (PRC_RECONNECT_MAX_SECS=300) if the server is only started when needed.
    let max_backoff = std::env::var("PRC_RECONNECT_MAX_SECS").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(30).clamp(5, 3600);
    let mut backoff = 1u64;
    loop {
        let snapshot = env.cfg.lock().unwrap().clone();
        if !snapshot.registered || snapshot.server_url.is_none() || snapshot.device_secret.is_none() {
            ui::set_link(&env.ui, "not_registered", None);
            set(&env.state, SessionState::Online);
            while let Ok(c) = cmds.try_recv() {
                if matches!(c, UiCommand::Quit) {
                    std::process::exit(0);
                }
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
            continue;
        }
        ui::set_link(&env.ui, "connecting", None);
        match connect_once(&env, &snapshot, &mut stdin, &mut cmds).await {
            Ok(()) => {
                backoff = 1;
                ui::set_link(&env.ui, "offline", None);
                eprintln!("Server link closed.");
            }
            Err(e) => {
                ui::set_link(&env.ui, "offline", Some(e.to_string()));
                eprintln!("Server link error: {e}");
            }
        }
        set(&env.state, SessionState::Offline);
        tokio::time::sleep(Duration::from_secs(backoff)).await;
        backoff = (backoff * 2).min(max_backoff);
    }
}

struct Ctx {
    dir: std::path::PathBuf,
    tx: UnboundedSender<String>,
    state: Shared,
    cfg: SharedCfg,
    ui: UiShared,
    dashboard: String,
    server: String,
    token: String,
    label: String,
    pending: Option<String>, // session awaiting the local user's answer
    requested: Grants,       // what the pending request asked for
    active: Option<String>,  // session the user (or unattended mode) allowed
    grants: Grants,          // what was actually allowed
    unlock_info: Option<(String, String)>, // Some(salt, hash) when the active session is unattended (PIN required)
    ctl: Option<Arc<SessionCtl>>,
    peer: Option<Arc<RTCPeerConnection>>,
}

impl Ctx {
    fn send(&self, v: Value) {
        let _ = self.tx.send(v.to_string());
    }

    /// Stop everything tied to the session: kill switch, WebRTC closed, state back to ONLINE.
    async fn end_local(&mut self, message: &str) {
        // Kill switch first: input is refused and capture/audio threads stop before anything else.
        if let Some(c) = self.ctl.take() {
            c.stop();
        }
        if let Some(pc) = self.peer.take() {
            close_peer(pc);
        }
        self.pending = None;
        self.active = None;
        self.unlock_info = None;
        {
            let mut u = self.ui.lock().unwrap();
            u.pending = None;
            u.session = None;
        }
        set(&self.state, SessionState::Online);
        println!("{message}");
    }

    async fn on_text(&mut self, t: &str) {
        let Ok(v) = serde_json::from_str::<Value>(t) else { return };
        let sid = v["sessionId"].as_str().unwrap_or("");
        match v["type"].as_str().unwrap_or("") {
            "auth_ok" => {
                set(&self.state, SessionState::Online);
                ui::set_link(&self.ui, "online", None);
                println!("Connected to server. Status: ONLINE");
            }
            "authorization_request" => self.on_request(&v, sid),
            "session_state" => {
                if v["state"] == "CONNECTED" && self.active.as_deref() == Some(sid) {
                    set(&self.state, SessionState::Connected);
                    println!("Remote session active ({}). End it from the dashboard, or press Enter here.", self.grants.names().join(", "));
                    let mut u = self.ui.lock().unwrap();
                    u.pending = None;
                    u.session = Some(SessionInfo {
                        controller: self.label.clone(),
                        granted: self.grants.names().iter().map(|s| s.to_string()).collect(),
                        unattended: self.unlock_info.is_some(),
                        since: pin::now_secs(),
                    });
                }
            }
            "session_ended" => {
                if self.pending.as_deref() == Some(sid) || self.active.as_deref() == Some(sid) {
                    let reason = v["reason"].as_str().unwrap_or("unknown");
                    self.end_local(&format!("Session ended ({reason}).")).await;
                }
            }
            "signal" => self.on_signal(&v).await,
            "error" => eprintln!("Server error: {}", v["code"].as_str().unwrap_or("unknown")),
            _ => {}
        }
    }

    fn on_request(&mut self, v: &Value, sid: &str) {
        if sid.is_empty() {
            return;
        }
        if self.pending.is_some() || self.active.is_some() {
            self.send(json!({ "type": "authorization_response", "sessionId": sid, "allow": false }));
            return;
        }
        let requested = Grants::from_request(&v["requested"]);
        let label = v["controllerLabel"].as_str().unwrap_or("unknown").to_string();
        let unattended = {
            let c = self.cfg.lock().unwrap();
            match (c.unattended, &c.pin_salt, &c.pin_hash) {
                (true, Some(s), Some(h)) => Some((s.clone(), h.clone())),
                _ => None,
            }
        };

        if let Some(un) = unattended {
            // Opt-in unattended mode: no local prompt, but the session stays locked until the PIN is verified.
            if pin::LOCKOUT.is_locked(pin::now_secs()) {
                println!("\nUnattended request refused: locked out after repeated wrong PINs.");
                self.send(json!({ "type": "authorization_response", "sessionId": sid, "allow": false }));
                return;
            }
            println!("\nUNATTENDED request from {label} ({}). The session stays locked until the PIN is entered.", requested.names().join(", "));
            self.label = label;
            self.grants = requested;
            self.unlock_info = Some(un);
            self.active = Some(sid.to_string());
            set(&self.state, SessionState::AwaitingAuthorization);
            self.send(json!({ "type": "authorization_response", "sessionId": sid, "allow": true }));
            return;
        }

        // "Always allow" was chosen on this device before. Asking for more than was approved prompts again.
        let always = self.cfg.lock().unwrap().always_allow;
        if always.is_some_and(|g| g.covers(&requested)) {
            println!("\nRequest from {label} allowed automatically (\"Always allow\" is on): {}", requested.names().join(", "));
            self.label = label;
            self.grants = requested;
            self.active = Some(sid.to_string());
            set(&self.state, SessionState::AwaitingAuthorization);
            self.send(json!({ "type": "authorization_response", "sessionId": sid, "allow": true }));
            return;
        }

        println!("\nRemote access request\n  Controller: {label}\n  Requested:  {}", requested.names().join(", "));
        println!("Answer in the dashboard ({}), or type here: y = allow all | v = view only | anything else = reject", self.dashboard);
        self.requested = requested;
        self.label = label.clone();
        self.pending = Some(sid.to_string());
        set(&self.state, SessionState::AwaitingAuthorization);
        self.ui.lock().unwrap().pending = Some(PendingInfo {
            controller: label,
            requested: requested.names().iter().map(|s| s.to_string()).collect(),
            since: pin::now_secs(),
        });
        ui::open_in_browser(&self.dashboard);
    }

    async fn on_signal(&mut self, v: &Value) {
        let sid = v["sessionId"].as_str().unwrap_or("");
        if self.active.as_deref() != Some(sid) {
            return;
        }
        let p = &v["payload"];
        match v["kind"].as_str() {
            Some("offer") => {
                if let Err(e) = self.answer(sid, p).await {
                    eprintln!("WebRTC offer failed: {e}");
                }
            }
            Some("ice") => {
                if let Some(pc) = &self.peer {
                    if let Err(e) = peer::add_remote_candidate(pc, p).await {
                        eprintln!("ICE candidate rejected: {e}");
                    }
                }
            }
            _ => {}
        }
    }

    async fn answer(&mut self, sid: &str, p: &Value) -> Result<()> {
        if let Some(old) = self.peer.take() {
            close_peer(old);
        }
        let sdp = p["sdp"].as_str().ok_or_else(|| anyhow!("offer missing sdp"))?;
        let (ctl, unlock) = match &self.unlock_info {
            Some(u) => (SessionCtl::new_locked(self.grants), Some(u.clone())),
            None => (SessionCtl::new(self.grants), None),
        };
        self.ctl = Some(ctl.clone());
        let ice = auth::ice_servers(&self.server, &self.token).await;
        let pc = peer::new_peer(sid.to_string(), self.tx.clone(), ctl, self.state.clone(), ice, unlock).await?;
        self.peer = Some(pc.clone());
        let answer_sdp = peer::accept_offer(&pc, sdp).await?;
        self.send(json!({ "type": "signal", "sessionId": sid, "kind": "answer", "payload": { "type": "answer", "sdp": answer_sdp } }));
        Ok(())
    }

    /// The local user's answer to a pending request (dashboard button or console).
    async fn respond(&mut self, mode: Mode) {
        let Some(sid) = self.pending.take() else { return };
        self.ui.lock().unwrap().pending = None;
        let allow = mode != Mode::Reject;
        self.grants = match mode {
            Mode::All | Mode::Always => self.requested,
            Mode::View => self.requested.view_only(),
            Mode::Reject => Grants::default(),
        };
        if mode == Mode::Always {
            let mut c = self.cfg.lock().unwrap();
            c.always_allow = Some(self.requested);
            if let Err(e) = config::save(&self.dir, &c) {
                eprintln!("Could not save \"Always allow\": {e}");
            }
        }
        self.send(json!({ "type": "authorization_response", "sessionId": sid, "allow": allow }));
        if allow {
            self.active = Some(sid);
        } else {
            set(&self.state, SessionState::Online);
            println!("Session rejected.");
        }
    }

    /// Immediate termination by the local user.
    async fn end_by_user(&mut self) {
        if self.pending.is_some() {
            self.respond(Mode::Reject).await;
        } else if let Some(sid) = self.active.take() {
            self.send(json!({ "type": "session_end", "sessionId": sid }));
            self.end_local("Session terminated by user.").await;
        }
    }

    async fn on_line(&mut self, line: &str) {
        if self.pending.is_some() {
            self.respond(Mode::parse(line)).await;
        } else {
            self.end_by_user().await;
        }
    }
}

async fn connect_once(
    env: &Env,
    cfg: &Config,
    stdin: &mut UnboundedReceiver<String>,
    cmds: &mut UnboundedReceiver<UiCommand>,
) -> Result<()> {
    let server = cfg.server_url.as_deref().ok_or_else(|| anyhow!("no server configured"))?;
    let secret = cfg.device_secret.as_deref().ok_or_else(|| anyhow!("no device secret; pair this device first"))?;
    let token = auth::device_token(server, &cfg.device_id, secret).await?;

    let (ws, _) = client_async_tls(auth::ws_url(server)?, auth::connect_tcp(server).await?).await?;
    let (mut sink, mut stream) = ws.split();
    let (tx, mut rx) = unbounded_channel::<String>();
    let writer = tokio::spawn(async move {
        while let Some(m) = rx.recv().await {
            if sink.send(Message::Text(m)).await.is_err() {
                break;
            }
        }
        let _ = sink.close().await;
    });
    tx.send(json!({ "type": "auth", "token": token, "version": env!("CARGO_PKG_VERSION") }).to_string())?;

    let mut ctx = Ctx {
        dir: env.dir.clone(),
        tx,
        state: env.state.clone(),
        cfg: env.cfg.clone(),
        ui: env.ui.clone(),
        dashboard: env.dashboard.clone(),
        server: server.to_string(),
        token: token.clone(),
        label: String::new(),
        pending: None,
        requested: Grants::default(),
        active: None,
        grants: Grants::default(),
        unlock_info: None,
        ctl: None,
        peer: None,
    };
    let (mut stdin_open, mut cmds_open) = (true, true);
    let mut keepalive = tokio::time::interval(Duration::from_secs(25));
    let mut last_heard = Instant::now();
    let result: Result<()> = loop {
        tokio::select! {
            _ = keepalive.tick() => {
                if last_heard.elapsed() > LINK_TIMEOUT {
                    break Err(anyhow!("the server stopped answering"));
                }
                ctx.send(json!({ "type": "ping" })); // keeps proxies from dropping an idle link
            }
            msg = stream.next() => {
                last_heard = Instant::now();
                match msg {
                    None => break Ok(()),
                    Some(Err(e)) => break Err(e.into()),
                    Some(Ok(Message::Text(t))) => ctx.on_text(&t).await,
                    Some(Ok(Message::Close(_))) => break Ok(()),
                    Some(Ok(_)) => {}
                }
            }
            line = stdin.recv(), if stdin_open => {
                match line {
                    Some(l) => ctx.on_line(&l).await,
                    None => stdin_open = false,
                }
            }
            cmd = cmds.recv(), if cmds_open => {
                match cmd {
                    Some(UiCommand::Respond(m)) => ctx.respond(m).await,
                    Some(UiCommand::End) => ctx.end_by_user().await,
                    Some(UiCommand::Reset) => break Ok(()), // credentials were cleared; leave and wait to be paired again
                    Some(UiCommand::Quit) => {
                        ctx.end_by_user().await;
                        std::process::exit(0);
                    }
                    None => cmds_open = false,
                }
            }
        }
    };

    // Link lost: no session may outlive it. Close WebRTC and stop.
    if ctx.active.is_some() || ctx.pending.is_some() || ctx.peer.is_some() || ctx.ctl.is_some() {
        ctx.end_local("Server link lost: session stopped.").await;
    }
    drop(ctx);
    writer.abort();
    result
}
