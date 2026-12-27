//! One-file setup (Windows): when the program's file name contains "setup", opening it installs it for
//! the current user, replaces any older copy and starts it in the background. No admin rights needed.

use crate::{auth, autostart, config, device, ui, DEFAULT_PORT};
use std::net::{SocketAddr, TcpStream};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

const NO_WINDOW: u32 = 0x0800_0000;
const EXE: &str = "erc-agent.exe";

/// Base64 body of the LAN server's CA certificate, baked in by scripts/build-installer.ps1.
const CA_BASE64: Option<&str> = option_env!("PRC_CA_BASE64");

pub fn is_setup_file(exe: &Path) -> bool {
    exe.file_stem().is_some_and(|n| n.to_string_lossy().to_lowercase().contains("setup"))
}

fn dashboard_port() -> u16 {
    std::env::var("PRC_AGENT_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(DEFAULT_PORT)
}

fn is_running() -> bool {
    TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], dashboard_port())), Duration::from_millis(300)).is_ok()
}

fn wait_until(running: bool, limit: Duration) -> bool {
    let end = Instant::now() + limit;
    while Instant::now() < end {
        if is_running() == running {
            return true;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    false
}

fn open_dashboard() {
    ui::open_in_browser(&format!("http://127.0.0.1:{}/", dashboard_port()));
}

/// Opened with no arguments (double-click): keep running with no window, and show the dashboard.
pub fn start_in_background() -> Result<(), String> {
    if !is_running() {
        if !autostart::relaunch_hidden() {
            return Err("could not start in the background".into());
        }
        if !wait_until(true, Duration::from_secs(20)) {
            return Err("the app was started but is not responding".into());
        }
    }
    open_dashboard();
    Ok(())
}

pub fn pem(base64: &str) -> String {
    let lines: Vec<&str> = (0..base64.len()).step_by(64).map(|i| &base64[i..(i + 64).min(base64.len())]).collect();
    format!("-----BEGIN CERTIFICATE-----\r\n{}\r\n-----END CERTIFICATE-----\r\n", lines.join("\r\n"))
}

fn trust_server(dir: &Path) -> Result<(), String> {
    let Some(ca) = CA_BASE64 else { return Ok(()) };
    let file = dir.join("server-ca.pem");
    std::fs::write(&file, pem(ca)).map_err(|e| e.to_string())?;
    let out = Command::new("certutil").args(["-user", "-addstore", "Root"]).arg(&file).creation_flags(NO_WINDOW).output();
    match out {
        Ok(o) if o.status.success() => Ok(()),
        Ok(o) => Err(String::from_utf8_lossy(&o.stdout).trim().to_string()),
        Err(e) => Err(e.to_string()),
    }
}

/// Points an already paired device at the server this setup was built for. Returns true if it changed.
/// LAN setup (carries the LAN server's certificate): same server at a new address, so the pairing is kept.
/// Internet setup: a different server that does not know this device, so it must be paired again.
fn point_to(cfg: &mut config::Config, server: &str, lan: bool) -> bool {
    if !cfg.registered || cfg.server_url.as_deref() == Some(server) {
        return false;
    }
    if lan {
        cfg.server_url = Some(server.to_string());
    } else {
        cfg.forget_server();
    }
    true
}

/// Server and one-time code from a one-click setup file: `<installer>_<host>_<48 hex digits>.exe`, possibly
/// followed by " (1)" when downloaded twice. Always https: the name cannot point the app at a plain-http server.
fn one_click(exe: &Path) -> Option<(String, String)> {
    let stem = exe.file_stem()?.to_string_lossy().to_lowercase();
    let mut parts = stem.splitn(3, '_').skip(1);
    let (host, rest) = (parts.next()?, parts.next()?);
    let code: String = rest.chars().take_while(char::is_ascii_hexdigit).collect();
    let host_ok = host.contains('.') && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    (host_ok && code.len() == 48).then(|| (format!("https://{host}"), code))
}

/// Registers with the server and returns the new configuration, without saving it: if this fails the
/// device keeps working exactly as before. A sleeping free server can take a minute to answer.
fn pair(mut cfg: config::Config, server: &str, code: &str, wait: Duration) -> Result<config::Config, String> {
    point_to(&mut cfg, server, false);
    if cfg.registered {
        return Ok(cfg); // this server already knows this device
    }
    let rt = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    let end = Instant::now() + wait;
    loop {
        match rt.block_on(auth::register(server, &cfg.device_id, &device::device_name(), code)) {
            Ok(secret) => {
                cfg.server_url = Some(server.to_string());
                cfg.device_secret = Some(secret);
                cfg.registered = true;
                return Ok(cfg);
            }
            Err(e) => {
                let e = e.to_string();
                if e.contains("bad_enroll_code") {
                    return Err("this setup file was already used or is older than 24 hours.\nOn the controller page open Add device and create a new one".into());
                }
                if e.contains("rejected (4") || Instant::now() >= end {
                    return Err(format!("could not connect to {server} ({e}). Check the internet connection and run this setup again"));
                }
            }
        }
        std::thread::sleep(Duration::from_secs(3));
    }
}

fn update_server(dir: &Path) -> Result<(), String> {
    let Some(server) = option_env!("PRC_DEFAULT_SERVER") else { return Ok(()) };
    if !dir.join("config.json").exists() {
        return Ok(());
    }
    let mut cfg = config::load_or_create(dir).map_err(|e| e.to_string())?;
    let server = server.trim_end_matches('/');
    if point_to(&mut cfg, server, CA_BASE64.is_some()) {
        config::save(dir, &cfg).map_err(|e| e.to_string())?;
        println!("Server address updated to {server}");
    }
    Ok(())
}

fn copy_over(from: &Path, to: &Path) -> Result<(), String> {
    let mut last = String::new();
    for _ in 0..25 {
        match std::fs::copy(from, to) {
            Ok(_) => return Ok(()),
            Err(e) => last = e.to_string(),
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Err(format!("could not replace {}: {last}", to.display()))
}

fn install(me: &Path) -> Result<PathBuf, String> {
    let base = std::env::var("LOCALAPPDATA").map_err(|_| "LOCALAPPDATA is not set".to_string())?;
    let dir = Path::new(&base).join("EasyRemoteConnect");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;

    let config_dir = config::default_config_dir().map_err(|e| e.to_string())?;
    let paired = match one_click(me) {
        Some((server, code)) => {
            println!("Connecting this PC to {server} (this can take a minute)...");
            let cfg = config::load_or_create(&config_dir).map_err(|e| e.to_string())?;
            Some(pair(cfg, &server, &code, Duration::from_secs(120))?)
        }
        None => None,
    };

    println!("Closing the old version...");
    let _ = Command::new("taskkill").args(["/F", "/IM", EXE]).creation_flags(NO_WINDOW).output();
    if !wait_until(false, Duration::from_secs(10)) {
        return Err("the old version is still running. Open its dashboard, choose Advanced > Quit agent, then run this setup again".into());
    }

    println!("Copying the new version...");
    let exe = dir.join(EXE);
    copy_over(me, &exe)?;

    if let Err(e) = trust_server(&dir) {
        println!("Note: the server's certificate was not added ({e}).");
    }
    match paired {
        Some(cfg) => config::save(&config_dir, &cfg).map_err(|e| e.to_string())?,
        None => update_server(&config_dir)?,
    }
    autostart::set_for(&exe.to_string_lossy())?;

    println!("Starting it in the background...");
    Command::new(&exe).args(["run", "--background"]).current_dir(&dir).creation_flags(NO_WINDOW).spawn().map_err(|e| format!("could not start it: {e}"))?;
    if !wait_until(true, Duration::from_secs(30)) {
        return Err("it was installed but did not start. Check Windows Security > Protection history".into());
    }
    Ok(exe)
}

pub fn run_installer(me: &Path) {
    println!("Easy Remote Connect {} setup\n", env!("CARGO_PKG_VERSION"));
    match install(me) {
        Ok(exe) => {
            println!("\nINSTALLED: version {} at {}", env!("CARGO_PKG_VERSION"), exe.display());
            println!("It runs in the background and starts when you sign in. This window closes by itself.");
            open_dashboard();
            std::thread::sleep(Duration::from_secs(6));
        }
        Err(e) => {
            println!("\nNOT INSTALLED: {e}\n\nPress Enter to close.");
            let _ = std::io::stdin().read_line(&mut String::new());
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_is_recognised_by_file_name() {
        assert!(is_setup_file(Path::new(r"C:\x\EasyRemoteConnect-Setup-0.5.0.exe")));
        assert!(is_setup_file(Path::new(r"C:\x\EasyRemoteConnect-Setup-0.5.0 (1).exe")));
        assert!(!is_setup_file(Path::new(r"C:\setup\erc-agent.exe")));
    }

    #[test]
    fn lan_setup_keeps_pairing_and_internet_setup_asks_again() {
        let mut paired = config::Config::new("old-id".into());
        paired.registered = true;
        paired.server_url = Some("https://pc.local:8443".into());
        paired.device_secret = Some("s".into());

        let mut lan = paired.clone();
        assert!(point_to(&mut lan, "https://other.local:8443", true));
        assert_eq!((lan.registered, lan.device_id.as_str(), lan.device_secret.as_deref()), (true, "old-id", Some("s")));

        let mut net = paired.clone();
        assert!(point_to(&mut net, "https://x.onrender.com", false));
        assert!(!net.registered && net.device_secret.is_none() && net.device_id != "old-id");

        let mut same = paired.clone();
        assert!(!point_to(&mut same, "https://pc.local:8443", false));
        assert_eq!(same, paired);
    }

    #[test]
    fn one_click_file_names() {
        let code = "0123456789abcdef".repeat(3);
        let want = Some(("https://x-1.onrender.com".to_string(), code.clone()));
        let name = |s: &str| PathBuf::from(format!(r"C:\d_l\EasyRemoteConnect-Internet-Setup-0.5.5{s}.exe"));
        assert_eq!(one_click(&name(&format!("_x-1.onrender.com_{code}"))), want);
        assert_eq!(one_click(&name(&format!("_x-1.onrender.com_{code} (1)"))), want);
        assert!(is_setup_file(&name(&format!("_x-1.onrender.com_{code}"))));
        assert_eq!(one_click(&name("")), None);
        assert_eq!(one_click(&name("_x.com_1234")), None);
        assert_eq!(one_click(&name(&format!("_a@b.com_{code}"))), None);
        assert_eq!(one_click(&name(&format!("_nodots_{code}"))), None);
    }

    /// Against a real server: ERC_TEST_SERVER and ERC_TEST_CODE, run by hand with --ignored.
    #[test]
    #[ignore]
    fn pairs_with_a_live_server_once() {
        let (server, code) = (std::env::var("ERC_TEST_SERVER").unwrap(), std::env::var("ERC_TEST_CODE").unwrap());
        let mut old = config::Config::new(uuid::Uuid::new_v4().to_string());
        old.registered = true;
        old.server_url = Some("https://pc.local:8443".into());
        old.device_secret = Some("old".into());
        let new = pair(old.clone(), &server, &code, Duration::from_secs(20)).unwrap();
        assert!(new.registered && new.server_url.as_deref() == Some(server.as_str()) && new.device_id != old.device_id);
        assert_eq!(pair(new.clone(), &server, &code, Duration::ZERO).unwrap(), new); // running it again keeps the pairing
        assert!(pair(old, &server, &code, Duration::ZERO).unwrap_err().contains("already used"));
    }

    #[test]
    fn pem_wraps_lines() {
        let p = pem(&"A".repeat(130));
        assert_eq!(p.lines().map(str::len).collect::<Vec<_>>(), vec![27, 64, 64, 2, 25]);
    }
}
