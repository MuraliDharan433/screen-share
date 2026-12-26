//! Local dashboard plumbing: shared UI state, commands from the dashboard to the signaling loop,
//! browser launching and device registration. The HTTP side lives in `server.rs`.

pub mod server;

use crate::auth;
use crate::config::{self, Config};
use anyhow::{bail, Result};
use serde::Serialize;
use std::path::Path;
use std::sync::{Arc, Mutex};

/// How the local user answers an access request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    All,
    /// Allow, and do not ask again for the same permissions.
    Always,
    View,
    Reject,
}

impl Mode {
    /// Parses dashboard values ("all"/"view"/"reject") and console input ("y"/"v"/anything else).
    pub fn parse(s: &str) -> Mode {
        match s.trim().to_ascii_lowercase().as_str() {
            "y" | "yes" | "all" => Mode::All,
            "always" => Mode::Always,
            "v" | "view" => Mode::View,
            _ => Mode::Reject,
        }
    }
}

#[derive(Debug)]
pub enum UiCommand {
    Respond(Mode),
    End,
    Reset,
    Quit,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingInfo {
    pub controller: String,
    pub requested: Vec<String>,
    pub since: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    pub controller: String,
    pub granted: Vec<String>,
    pub unattended: bool,
    pub since: u64,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UiState {
    /// "not_registered" | "connecting" | "online" | "offline"
    pub link: String,
    pub link_error: Option<String>,
    pub pending: Option<PendingInfo>,
    pub session: Option<SessionInfo>,
}

pub type UiShared = Arc<Mutex<UiState>>;

pub fn new_state() -> UiShared {
    Arc::new(Mutex::new(UiState { link: "connecting".into(), ..Default::default() }))
}

pub fn set_link(ui: &UiShared, link: &str, error: Option<String>) {
    let mut u = ui.lock().unwrap();
    u.link = link.to_string();
    u.link_error = error;
}

/// Open a URL in the default browser without showing a console window.
pub fn open_in_browser(url: &str) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("cmd").args(["/C", "start", "", url]).creation_flags(0x0800_0000).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(url).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }
}

/// Register this device with the server using a one-time enrollment code, then save the credentials.
pub async fn register_device(cfg: &Arc<Mutex<Config>>, dir: &Path, server: &str, code: &str, name: &str) -> Result<()> {
    let (id, already) = {
        let c = cfg.lock().unwrap();
        (c.device_id.clone(), c.registered)
    };
    if already {
        bail!("This device is already registered. Forget the server first to register again.");
    }
    let secret = auth::register(server, &id, name, code).await?;
    let mut c = cfg.lock().unwrap();
    c.server_url = Some(server.trim_end_matches('/').to_string());
    c.device_secret = Some(secret);
    c.registered = true;
    config::save(dir, &c)?;
    Ok(())
}

/// Zero-touch registration: called automatically on first run against the default server, no code
/// needed. Returns Ok(false) without changing anything if the device is already registered.
pub async fn self_register_device(cfg: &Arc<Mutex<Config>>, dir: &Path, server: &str, name: &str) -> Result<bool> {
    let (id, already) = {
        let c = cfg.lock().unwrap();
        (c.device_id.clone(), c.registered)
    };
    if already {
        return Ok(false);
    }
    let secret = auth::self_register(server, &id, name).await?;
    let mut c = cfg.lock().unwrap();
    c.server_url = Some(server.trim_end_matches('/').to_string());
    c.device_secret = Some(secret);
    c.registered = true;
    config::save(dir, &c)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_parsing() {
        assert_eq!(Mode::parse("y"), Mode::All);
        assert_eq!(Mode::parse("always"), Mode::Always);
        assert_eq!(Mode::parse(" YES\n"), Mode::All);
        assert_eq!(Mode::parse("all"), Mode::All);
        assert_eq!(Mode::parse("v"), Mode::View);
        assert_eq!(Mode::parse("view"), Mode::View);
        assert_eq!(Mode::parse(""), Mode::Reject);
        assert_eq!(Mode::parse("n"), Mode::Reject);
        assert_eq!(Mode::parse("anything"), Mode::Reject);
    }
}
