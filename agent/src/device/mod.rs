//! Device status, session state, per-session grants and OS permission checks.
//! Only CONNECTED may accept control, and only for what the user granted.

use serde::Serialize;
use serde_json::Value;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
#[allow(dead_code)]
pub enum SessionState {
    Offline,
    Online,
    Connecting,
    AwaitingAuthorization,
    Connected,
    Disconnecting,
    Error,
}

impl SessionState {
    /// Control commands are accepted ONLY in CONNECTED.
    pub fn accepts_control(self) -> bool {
        self == SessionState::Connected
    }
}

pub type Shared = Arc<Mutex<SessionState>>;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceStatus {
    pub device_id: String,
    pub device_name: String,
    pub status: SessionState,
    pub registered: bool,
    pub agent_version: &'static str,
}

pub fn device_name() -> String {
    std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .or_else(|_| std::env::var("HOST"))
        .or_else(|_| {
            std::process::Command::new("hostname")
                .output()
                .ok()
                .and_then(|o| String::from_utf8(o.stdout).ok())
                .map(|s| s.trim().to_string())
                .ok_or(std::env::VarError::NotPresent)
        })
        .unwrap_or_else(|_| "unknown".into())
}

/// What the local user allowed for one session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct Grants {
    pub screen: bool,
    pub audio: bool,
    pub microphone: bool,
    pub keyboard: bool,
    pub mouse: bool,
}

impl Grants {
    pub fn from_request(v: &Value) -> Grants {
        let b = |k: &str| v[k].as_bool() == Some(true);
        Grants { screen: b("screen"), audio: b("audio"), microphone: b("microphone"), keyboard: b("keyboard"), mouse: b("mouse") }
    }
    pub fn view_only(self) -> Grants {
        Grants { keyboard: false, mouse: false, ..self }
    }
    /// True when `asked` wants nothing beyond what is granted here.
    pub fn covers(&self, asked: &Grants) -> bool {
        (self.screen || !asked.screen)
            && (self.audio || !asked.audio)
            && (self.microphone || !asked.microphone)
            && (self.keyboard || !asked.keyboard)
            && (self.mouse || !asked.mouse)
    }
    pub fn names(&self) -> Vec<&'static str> {
        let mut v = vec![];
        if self.screen { v.push("screen"); }
        if self.audio { v.push("system audio"); }
        if self.microphone { v.push("microphone"); }
        if self.keyboard { v.push("keyboard"); }
        if self.mouse { v.push("mouse"); }
        v
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputKind {
    Mouse,
    Keyboard,
}

/// Per-session control block. `stop()` is the kill switch: capture, audio and input
/// threads all watch it and exit; input is refused immediately afterwards.
pub struct SessionCtl {
    pub grants: Grants,
    stop: AtomicBool,
    pub display: AtomicUsize,
    pub disp_w: AtomicU32,
    pub disp_h: AtomicU32,
    /// Unattended sessions start locked: nothing is streamed or executed until the PIN is verified.
    pub require_unlock: bool,
    unlocked: watch::Sender<bool>,
}

impl SessionCtl {
    pub fn new(grants: Grants) -> Arc<Self> {
        Self::build(grants, false)
    }
    pub fn new_locked(grants: Grants) -> Arc<Self> {
        Self::build(grants, true)
    }
    fn build(grants: Grants, require_unlock: bool) -> Arc<Self> {
        Arc::new(SessionCtl {
            grants,
            stop: AtomicBool::new(false),
            display: AtomicUsize::new(0),
            disp_w: AtomicU32::new(0),
            disp_h: AtomicU32::new(0),
            require_unlock,
            unlocked: watch::channel(false).0,
        })
    }
    pub fn is_unlocked(&self) -> bool {
        !self.require_unlock || *self.unlocked.borrow()
    }
    pub fn unlock(&self) {
        self.unlocked.send_replace(true);
    }
    /// Resolves true once the session may stream/execute; false if it was stopped first.
    pub async fn wait_unlocked(&self) -> bool {
        let mut rx = self.unlocked.subscribe();
        loop {
            if self.is_stopped() {
                return false;
            }
            if self.is_unlocked() {
                return true;
            }
            if let Ok(Err(_)) = tokio::time::timeout(Duration::from_secs(1), rx.changed()).await {
                return false;
            }
        }
    }
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }
    pub fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }
}

/// The single gate for remote input: CONNECTED state, session not stopped, and the grant exists.
pub fn control_allowed(state: SessionState, ctl: &SessionCtl, kind: InputKind) -> bool {
    state.accepts_control()
        && !ctl.is_stopped()
        && ctl.is_unlocked()
        && match kind {
            InputKind::Mouse => ctl.grants.mouse,
            InputKind::Keyboard => ctl.grants.keyboard,
        }
}

pub const SCREEN_PERMISSION_MSG: &str =
    "Screen Recording permission is required.\n\nOpen System Settings → Privacy & Security → Screen Recording";
pub const ACCESSIBILITY_PERMISSION_MSG: &str =
    "Accessibility permission is required for remote keyboard/mouse.\n\nOpen System Settings → Privacy & Security → Accessibility";

/// OS permission checks. Only called when a session actually needs the capability.
pub mod perm {
    #[cfg(target_os = "macos")]
    mod ffi {
        #[link(name = "CoreGraphics", kind = "framework")]
        extern "C" {
            pub fn CGPreflightScreenCaptureAccess() -> bool;
            pub fn CGRequestScreenCaptureAccess() -> bool;
        }
        #[link(name = "ApplicationServices", kind = "framework")]
        extern "C" {
            pub fn AXIsProcessTrusted() -> bool;
        }
    }

    #[cfg(target_os = "macos")]
    pub fn screen_recording_ok() -> bool {
        unsafe {
            if ffi::CGPreflightScreenCaptureAccess() {
                return true;
            }
            ffi::CGRequestScreenCaptureAccess(); // shows the system prompt once; effective after restart
            false
        }
    }
    #[cfg(not(target_os = "macos"))]
    pub fn screen_recording_ok() -> bool {
        true
    }

    #[cfg(target_os = "macos")]
    pub fn accessibility_ok() -> bool {
        unsafe { ffi::AXIsProcessTrusted() }
    }
    #[cfg(not(target_os = "macos"))]
    pub fn accessibility_ok() -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn always_allow_never_covers_more_than_was_approved() {
        let approved = Grants { screen: true, audio: true, keyboard: true, mouse: true, microphone: false };
        assert!(approved.covers(&approved));
        assert!(approved.covers(&approved.view_only()));
        assert!(!approved.covers(&Grants { microphone: true, ..approved }));
        assert!(!approved.view_only().covers(&approved));
    }

    #[test]
    fn only_connected_accepts_control() {
        use SessionState::*;
        for s in [Offline, Online, Connecting, AwaitingAuthorization, Disconnecting, Error] {
            assert!(!s.accepts_control());
        }
        assert!(Connected.accepts_control());
    }

    #[test]
    fn grants_parse_and_view_only() {
        let g = Grants::from_request(&json!({"screen":true,"keyboard":true,"mouse":true,"audio":false}));
        assert!(g.screen && g.keyboard && g.mouse && !g.audio && !g.microphone);
        let v = g.view_only();
        assert!(v.screen && !v.keyboard && !v.mouse);
    }

    #[test]
    fn locked_session_blocks_control_until_unlocked() {
        let ctl = SessionCtl::new_locked(Grants { mouse: true, ..Default::default() });
        assert!(!control_allowed(SessionState::Connected, &ctl, InputKind::Mouse));
        ctl.unlock();
        assert!(control_allowed(SessionState::Connected, &ctl, InputKind::Mouse));
        ctl.stop();
        assert!(!control_allowed(SessionState::Connected, &ctl, InputKind::Mouse));
    }

    #[tokio::test]
    async fn wait_unlocked_resolves_and_respects_stop() {
        let ctl = SessionCtl::new_locked(Grants::default());
        let c2 = ctl.clone();
        let t = tokio::spawn(async move { c2.wait_unlocked().await });
        tokio::time::sleep(Duration::from_millis(50)).await;
        ctl.unlock();
        assert!(t.await.unwrap());
        let stopped = SessionCtl::new_locked(Grants::default());
        stopped.stop();
        assert!(!stopped.wait_unlocked().await);
        assert!(SessionCtl::new(Grants::default()).wait_unlocked().await);
    }

    #[test]
    fn control_gate() {
        let ctl = SessionCtl::new(Grants { screen: true, mouse: true, ..Default::default() });
        assert!(control_allowed(SessionState::Connected, &ctl, InputKind::Mouse));
        assert!(!control_allowed(SessionState::Connected, &ctl, InputKind::Keyboard)); // not granted
        for s in [SessionState::Offline, SessionState::Online, SessionState::Connecting,
                  SessionState::AwaitingAuthorization, SessionState::Disconnecting, SessionState::Error] {
            assert!(!control_allowed(s, &ctl, InputKind::Mouse));
        }
        ctl.stop();
        assert!(!control_allowed(SessionState::Connected, &ctl, InputKind::Mouse)); // kill switch
    }
}
