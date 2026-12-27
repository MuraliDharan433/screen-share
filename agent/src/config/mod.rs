//! Local configuration: persisted Device ID.
//! The Device ID is a random UUID v4. It is NOT derived from hardware identifiers.

use crate::device::Grants;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    pub device_id: String,
    /// Set to true once the private server has registered this device.
    pub registered: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_url: Option<String>,
    /// Long-lived device credential issued at registration (file is 0600). Never logged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_secret: Option<String>,
    /// Unattended mode (opt-in, set locally with `erc-agent unattended enable`): sessions from the
    /// authenticated controller start without a local prompt but stay locked until the PIN is entered.
    #[serde(default)]
    pub unattended: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin_salt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin_hash: Option<String>,
    /// Set when the local user answered a request with "Always allow": later requests that ask for
    /// nothing more than this start without a prompt. Turned off in the dashboard.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub always_allow: Option<Grants>,
}

impl Config {
    pub fn new(device_id: String) -> Self {
        Config { device_id, registered: false, server_url: None, device_secret: None, unattended: false, pin_salt: None, pin_hash: None, always_allow: None }
    }

    /// Unpaired again, ready for another server. The new ID matters: the old one stays known to the old server.
    pub fn forget_server(&mut self) {
        *self = Config::new(uuid::Uuid::new_v4().to_string());
    }
}

/// Platform config directory, e.g. ~/Library/Application Support/EasyRemoteConnect on macOS.
pub fn default_config_dir() -> io::Result<PathBuf> {
    if let Ok(p) = std::env::var("PRC_CONFIG_DIR") {
        return Ok(PathBuf::from(p));
    }
    dirs::config_dir()
        .map(|d| d.join("EasyRemoteConnect"))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no config directory"))
}

/// Load config from `dir`, creating it (with a fresh UUID) on first run.
pub fn load_or_create(dir: &Path) -> io::Result<Config> {
    let path = dir.join("config.json");
    if path.exists() {
        let raw = fs::read_to_string(&path)?;
        let cfg: Config = serde_json::from_str(&raw)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("corrupt config: {e}")))?;
        if uuid::Uuid::parse_str(&cfg.device_id).is_err() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid deviceId in config"));
        }
        return Ok(cfg);
    }
    fs::create_dir_all(dir)?;
    let cfg = Config::new(uuid::Uuid::new_v4().to_string());
    save(dir, &cfg)?;
    Ok(cfg)
}

/// Atomic write (temp file + rename), owner-only permissions.
pub fn save(dir: &Path, cfg: &Config) -> io::Result<()> {
    let tmp = dir.join("config.json.tmp");
    let mut f = fs::File::create(&tmp)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        f.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    f.write_all(serde_json::to_string_pretty(cfg).unwrap().as_bytes())?;
    f.sync_all()?;
    fs::rename(tmp, dir.join("config.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_then_reuses_device_id() {
        let dir = tempfile::tempdir().unwrap();
        let a = load_or_create(dir.path()).unwrap();
        let b = load_or_create(dir.path()).unwrap();
        assert_eq!(a.device_id, b.device_id);
        assert!(uuid::Uuid::parse_str(&a.device_id).is_ok());
        assert!(!a.registered);
    }

    #[test]
    fn rejects_corrupt_config() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("config.json"), "{ nope").unwrap();
        assert!(load_or_create(dir.path()).is_err());
    }

    #[test]
    fn rejects_invalid_device_id() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("config.json"), r#"{"deviceId":"x","registered":false}"#).unwrap();
        assert!(load_or_create(dir.path()).is_err());
    }
}
