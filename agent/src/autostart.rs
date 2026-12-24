//! "Start with Windows / at login", controlled from the dashboard.
//! Windows: per-user Run key (no admin). macOS: a LaunchAgent in ~/Library/LaunchAgents.

#[cfg(windows)]
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const VALUE_NAME: &str = "EasyRemoteConnect";

fn exe_path() -> Result<String, String> {
    std::env::current_exe().map_err(|e| e.to_string()).map(|p| p.to_string_lossy().to_string())
}

#[cfg(windows)]
fn reg(args: &[&str]) -> std::io::Result<std::process::Output> {
    use std::os::windows::process::CommandExt;
    std::process::Command::new("reg").args(args).creation_flags(0x0800_0000).output()
}

#[cfg(windows)]
pub fn is_enabled() -> bool {
    reg(&["query", RUN_KEY, "/v", VALUE_NAME]).map(|o| o.status.success()).unwrap_or(false)
}

#[cfg(windows)]
pub fn set(enabled: bool) -> Result<(), String> {
    write(enabled.then(exe_path).transpose()?)
}

/// Start the given copy of the program at login.
#[cfg(windows)]
pub fn set_for(exe: &str) -> Result<(), String> {
    write(Some(exe.to_string()))
}

#[cfg(windows)]
fn write(exe: Option<String>) -> Result<(), String> {
    let enabled = exe.is_some();
    let out = if let Some(exe) = exe {
        let value = format!("\"{exe}\" run --background");
        reg(&["add", RUN_KEY, "/v", VALUE_NAME, "/t", "REG_SZ", "/d", &value, "/f"])
    } else {
        reg(&["delete", RUN_KEY, "/v", VALUE_NAME, "/f"])
    }
    .map_err(|e| e.to_string())?;
    if out.status.success() || !enabled {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// Re-launch this program with no console window (used by `run --background` at login).
#[cfg(windows)]
pub fn relaunch_hidden() -> bool {
    use std::os::windows::process::CommandExt;
    match std::env::current_exe() {
        Ok(exe) => std::process::Command::new(exe).args(["run", "--child"]).creation_flags(0x0800_0000).spawn().is_ok(),
        Err(_) => false,
    }
}

pub fn plist_for(exe: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict>\n  <key>Label</key><string>com.easyremoteconnect.agent</string>\n  <key>ProgramArguments</key><array><string>{exe}</string><string>run</string><string>--background</string></array>\n  <key>RunAtLoad</key><true/>\n</dict></plist>\n"
    )
}

#[cfg(target_os = "macos")]
fn plist_path() -> Option<std::path::PathBuf> {
    dirs::home_dir().map(|h| h.join("Library/LaunchAgents/com.easyremoteconnect.agent.plist"))
}

#[cfg(target_os = "macos")]
pub fn is_enabled() -> bool {
    plist_path().map(|p| p.exists()).unwrap_or(false)
}

#[cfg(target_os = "macos")]
pub fn set(enabled: bool) -> Result<(), String> {
    let p = plist_path().ok_or("no home directory")?;
    if enabled {
        std::fs::create_dir_all(p.parent().unwrap()).map_err(|e| e.to_string())?;
        std::fs::write(&p, plist_for(&exe_path()?)).map_err(|e| e.to_string())
    } else {
        match std::fs::remove_file(&p) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn is_enabled() -> bool {
    false
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn set(_enabled: bool) -> Result<(), String> {
    Err("Start at login is not supported on this platform.".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plist_contains_exe_and_background_flag() {
        let p = plist_for("/Applications/erc-agent");
        assert!(p.contains("<string>/Applications/erc-agent</string>"));
        assert!(p.contains("--background"));
        assert!(p.contains("RunAtLoad"));
    }
}
