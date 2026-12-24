//! WebRTC peer for one authorized session. The controller opens four data channels:
//!   control       JSON both ways: input commands, grants, ping/pong, errors
//!   screen        agent -> controller: display info (text) + JPEG frame chunks (binary)
//!   audio_system  agent -> controller: status (text) + 24 kHz mono s16le PCM (binary)
//!   audio_mic     same, for the microphone
//! Everything is gated by the session's grants and stops when the session's kill switch is set.
//! Local network first: no STUN/TURN unless PRC_STUN is set.

use crate::audio::{self, Source};
use crate::auth::pin;
use crate::device::{Grants, SessionCtl, Shared};
use crate::input::{self, InputHandle};
use crate::screen::{self, CaptureMsg};
use anyhow::{anyhow, Result};
use bytes::Bytes;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{channel, Receiver, UnboundedSender};
use webrtc::api::interceptor_registry::register_default_interceptors;
use webrtc::api::media_engine::MediaEngine;
use webrtc::api::setting_engine::SettingEngine;
use webrtc::api::APIBuilder;
use webrtc::data_channel::data_channel_message::DataChannelMessage;
use webrtc::data_channel::data_channel_state::RTCDataChannelState;
use webrtc::data_channel::RTCDataChannel;
use webrtc::ice::mdns::MulticastDnsMode;
use webrtc::ice_transport::ice_candidate::RTCIceCandidateInit;
use webrtc::ice_transport::ice_server::RTCIceServer;
use webrtc::interceptor::registry::Registry;
use webrtc::peer_connection::configuration::RTCConfiguration;
use webrtc::peer_connection::peer_connection_state::RTCPeerConnectionState;
use webrtc::peer_connection::sdp::session_description::RTCSessionDescription;
use webrtc::peer_connection::RTCPeerConnection;

/// ICE servers from the private server (STUN + short-lived TURN credentials); PRC_STUN is a manual fallback.
fn ice_servers(from_server: &[Value]) -> Vec<RTCIceServer> {
    let mut out: Vec<RTCIceServer> = from_server
        .iter()
        .filter_map(|s| {
            let urls: Vec<String> = s["urls"].as_array()?.iter().filter_map(|u| u.as_str().map(String::from)).collect();
            if urls.is_empty() {
                return None;
            }
            Some(RTCIceServer {
                urls,
                username: s["username"].as_str().unwrap_or("").to_string(),
                credential: s["credential"].as_str().unwrap_or("").to_string(),
                ..Default::default()
            })
        })
        .collect();
    if out.is_empty() {
        if let Ok(url) = std::env::var("PRC_STUN") {
            if !url.is_empty() {
                out.push(RTCIceServer { urls: vec![url], ..Default::default() });
            }
        }
    }
    out
}

fn text(v: Value) -> String {
    v.to_string()
}

pub async fn new_peer(
    session_id: String,
    out: UnboundedSender<String>,
    ctl: Arc<SessionCtl>,
    state: Shared,
    ice: Vec<Value>,
    unlock: Option<(String, String)>,
) -> Result<Arc<RTCPeerConnection>> {
    let mut media = MediaEngine::default();
    media.register_default_codecs()?;
    let registry = register_default_interceptors(Registry::new(), &mut media)?;

    // Chrome hides host IPs behind mDNS names (xxxx.local); resolve them on the LAN.
    let mut setting = SettingEngine::default();
    setting.set_ice_multicast_dns_mode(MulticastDnsMode::QueryOnly);

    let api = APIBuilder::new()
        .with_media_engine(media)
        .with_interceptor_registry(registry)
        .with_setting_engine(setting)
        .build();
    let pc = Arc::new(api.new_peer_connection(RTCConfiguration { ice_servers: ice_servers(&ice), ..Default::default() }).await?);

    pc.on_ice_candidate(Box::new(move |c| {
        let out = out.clone();
        let sid = session_id.clone();
        Box::pin(async move {
            if let Some(init) = c.and_then(|c| c.to_json().ok()) {
                let payload = json!({
                    "candidate": init.candidate,
                    "sdpMid": init.sdp_mid,
                    "sdpMLineIndex": init.sdp_mline_index,
                    "usernameFragment": init.username_fragment,
                });
                let _ = out.send(text(json!({ "type": "signal", "sessionId": sid, "kind": "ice", "payload": payload })));
            }
        })
    }));

    pc.on_peer_connection_state_change(Box::new(|s: RTCPeerConnectionState| {
        println!("WebRTC state: {s}");
        Box::pin(async {})
    }));

    // Input executor exists only if keyboard/mouse were granted (and the OS allows it).
    let (input, input_err) = match input::spawn(ctl.clone(), state) {
        Ok(h) => (h, None),
        Err(m) => (None, Some(m)),
    };

    pc.on_data_channel(Box::new(move |dc: Arc<RTCDataChannel>| {
        let ctl = ctl.clone();
        let input = input.clone();
        let input_err = input_err.clone();
        let unlock = unlock.clone();
        Box::pin(async move {
            let label = dc.label().to_owned();
            match label.as_str() {
                "control" => setup_control(dc, ctl, input, input_err, unlock),
                "screen" => setup_screen(dc, ctl),
                "audio_system" => setup_audio(dc, ctl, Source::System),
                "audio_mic" => setup_audio(dc, ctl, Source::Microphone),
                other => {
                    eprintln!("Ignoring unknown data channel '{other}'");
                    let _ = dc.close().await;
                }
            }
        })
    }));

    Ok(pc)
}

fn setup_control(dc: Arc<RTCDataChannel>, ctl: Arc<SessionCtl>, input: Option<Arc<InputHandle>>, input_err: Option<String>, unlock: Option<(String, String)>) {
    let grants: Grants = ctl.grants;
    let ctl_open = ctl.clone();
    let d = dc.clone();
    dc.on_open(Box::new(move || {
        println!("Control channel open");
        let (d, input_err, ctl_open) = (d.clone(), input_err.clone(), ctl_open.clone());
        Box::pin(async move {
            let _ = d.send_text(text(json!({ "type": "grants", "grants": grants, "locked": !ctl_open.is_unlocked() }))).await;
            if let Some(m) = input_err {
                let _ = d.send_text(text(json!({ "type": "error", "code": "accessibility_permission", "message": m }))).await;
            }
        })
    }));

    let d = dc.clone();
    dc.on_message(Box::new(move |msg: DataChannelMessage| {
        let (d, ctl, input, unlock) = (d.clone(), ctl.clone(), input.clone(), unlock.clone());
        Box::pin(async move {
            if ctl.is_stopped() {
                return;
            }
            let Ok(s) = String::from_utf8(msg.data.to_vec()) else { return };
            if s == "ping" {
                let _ = d.send_text("pong").await;
                return;
            }
            let Ok(v) = serde_json::from_str::<Value>(&s) else { return };
            let t = v["type"].as_str().unwrap_or("").to_string();
            if t == "ping" {
                let _ = d.send_text(text(json!({ "type": "pong" }))).await;
            } else if t == "unlock" {
                // PIN arrives over the DTLS-encrypted data channel, not through the server.
                let reply = match (&unlock, v["pin"].as_str()) {
                    _ if !ctl.require_unlock || ctl.is_unlocked() => json!({ "type": "unlocked" }),
                    (Some((salt, hash)), Some(p)) => {
                        let now = pin::now_secs();
                        if pin::LOCKOUT.is_locked(now) {
                            json!({ "type": "error", "code": "locked_out" })
                        } else {
                            let (p, salt, hash) = (p.to_string(), salt.clone(), hash.clone());
                            let ok = tokio::task::spawn_blocking(move || pin::verify(&p, &salt, &hash)).await.unwrap_or(false);
                            if ok {
                                pin::LOCKOUT.reset();
                                ctl.unlock();
                                println!("Controller unlocked the unattended session.");
                                json!({ "type": "unlocked" })
                            } else if pin::LOCKOUT.record_failure(now) {
                                ctl.stop(); // too many wrong PINs: kill the session
                                eprintln!("Too many wrong PINs: session stopped, unattended access locked for 15 minutes.");
                                json!({ "type": "error", "code": "locked_out" })
                            } else {
                                json!({ "type": "error", "code": "wrong_pin" })
                            }
                        }
                    }
                    _ => json!({ "type": "error", "code": "invalid_unlock" }),
                };
                let _ = d.send_text(text(reply)).await;
            } else if !ctl.is_unlocked() {
                let _ = d.send_text(text(json!({ "type": "error", "code": "locked" }))).await;
            } else if t == "select_display" {
                if let Some(i) = v["index"].as_u64() {
                    ctl.display.store(i as usize, Ordering::Relaxed);
                }
            } else if t.starts_with("mouse_") || t.starts_with("key_") || t == "text_input" {
                let res = match &input {
                    Some(h) => h.submit(&v),
                    None => Err("not_permitted"),
                };
                if let Err(code) = res {
                    if code != "rate_limited" {
                        let _ = d.send_text(text(json!({ "type": "error", "code": code, "command": t }))).await;
                    }
                }
            } else {
                let _ = d.send_text(text(json!({ "type": "error", "code": "unknown_command" }))).await;
            }
        })
    }));
}

fn setup_screen(dc: Arc<RTCDataChannel>, ctl: Arc<SessionCtl>) {
    let d = dc.clone();
    dc.on_open(Box::new(move || {
        let (d, ctl) = (d.clone(), ctl.clone());
        Box::pin(async move {
            if !ctl.grants.screen {
                let _ = d.send_text(text(json!({ "type": "error", "code": "not_granted", "message": "Screen was not authorized." }))).await;
                return;
            }
            tokio::spawn(async move {
                if !ctl.wait_unlocked().await {
                    return;
                }
                println!("Screen streaming");
                let (tx, rx) = channel::<CaptureMsg>(1);
                let quality = Arc::new(AtomicU8::new(screen::MAX_QUALITY));
                screen::spawn(ctl, tx, quality.clone());
                pump_screen(d, rx, quality).await;
            });
        })
    }));
}

/// Sends frames, holding capture back while the network drains and trading quality for smoothness.
async fn pump_screen(dc: Arc<RTCDataChannel>, mut rx: Receiver<CaptureMsg>, quality: Arc<AtomicU8>) {
    let mut frame_id: u32 = 0;
    while let Some(m) = rx.recv().await {
        let ok = match m {
            CaptureMsg::Info(s) => dc.send_text(s).await.is_ok(),
            CaptureMsg::Error(s) => dc.send_text(text(json!({ "type": "error", "code": "screen_permission", "message": s }))).await.is_ok(),
            CaptureMsg::Frame(jpeg) => {
                let started = Instant::now();
                let mut ok = true;
                for part in screen::chunk(frame_id, &jpeg, 16_000) {
                    if dc.send(&Bytes::from(part)).await.is_err() {
                        ok = false;
                        break;
                    }
                }
                frame_id = frame_id.wrapping_add(1);
                while ok && dc.buffered_amount().await > 128_000 {
                    ok = dc.ready_state() == RTCDataChannelState::Open;
                    tokio::time::sleep(Duration::from_millis(3)).await;
                }
                let q = quality.load(Ordering::Relaxed);
                let next = match started.elapsed().as_millis() {
                    0..=25 => (q + 2).min(screen::MAX_QUALITY),
                    26..=50 => q,
                    _ => q.saturating_sub(6).max(screen::MIN_QUALITY),
                };
                quality.store(next, Ordering::Relaxed);
                ok
            }
        };
        if !ok {
            break;
        }
    }
}

fn setup_audio(dc: Arc<RTCDataChannel>, ctl: Arc<SessionCtl>, source: Source) {
    let name = if source == Source::System { "system" } else { "microphone" };
    let granted = if source == Source::System { ctl.grants.audio } else { ctl.grants.microphone };
    let d = dc.clone();
    dc.on_open(Box::new(move || {
        let (d, ctl) = (d.clone(), ctl.clone());
        Box::pin(async move {
            let status = move |s: &str, m: &str| text(json!({ "type": "audio_status", "source": name, "status": s, "message": m }));
            if !granted {
                let _ = d.send_text(status("not_granted", "Not authorized for this session.")).await;
                return;
            }
            tokio::spawn(async move {
                if !ctl.wait_unlocked().await {
                    return;
                }
                let (tx, rx) = channel::<Vec<u8>>(8);
                let started = tokio::task::spawn_blocking(move || audio::spawn(source, ctl, tx)).await;
                match started {
                    Ok(Ok(())) => {
                        println!("Audio ({name}) streaming");
                        let _ = d.send_text(status("ok", "")).await;
                        pump_audio(d, rx).await;
                    }
                    Ok(Err(m)) => {
                        eprintln!("Audio ({name}): {m}");
                        let _ = d.send_text(status("unavailable", &m)).await;
                    }
                    Err(e) => {
                        let _ = d.send_text(status("unavailable", &e.to_string())).await;
                    }
                }
            });
        })
    }));
}

async fn pump_audio(dc: Arc<RTCDataChannel>, mut rx: Receiver<Vec<u8>>) {
    while let Some(chunk) = rx.recv().await {
        if dc.buffered_amount().await > 500_000 {
            continue; // keep latency bounded
        }
        if dc.send(&Bytes::from(chunk)).await.is_err() {
            break;
        }
    }
}

/// Apply the controller's offer and return our answer SDP.
pub async fn accept_offer(pc: &RTCPeerConnection, sdp: &str) -> Result<String> {
    pc.set_remote_description(RTCSessionDescription::offer(sdp.to_string())?).await?;
    let answer = pc.create_answer(None).await?;
    pc.set_local_description(answer).await?;
    let local = pc.local_description().await.ok_or_else(|| anyhow!("no local description"))?;
    Ok(local.sdp)
}

pub async fn add_remote_candidate(pc: &RTCPeerConnection, p: &Value) -> Result<()> {
    let candidate = p["candidate"].as_str().ok_or_else(|| anyhow!("candidate missing"))?;
    pc.add_ice_candidate(RTCIceCandidateInit {
        candidate: candidate.to_string(),
        sdp_mid: p["sdpMid"].as_str().map(String::from),
        sdp_mline_index: p["sdpMLineIndex"].as_u64().map(|n| n as u16),
        username_fragment: p["usernameFragment"].as_str().map(String::from),
    })
    .await?;
    Ok(())
}
