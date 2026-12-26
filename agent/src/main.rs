//! Easy Remote Connect — native device agent.
//!
//! Everyday use needs no terminal: start the agent, and the dashboard opens in your browser
//! (http://127.0.0.1:47820/) to pair the device, answer access requests, end sessions and change settings.
//!
//! Command line (optional, for power users and scripts):
//!   erc-agent          start in the background and open the dashboard (Windows)
//!   erc-agent run      start the agent in this console
//!   erc-agent status   print Device ID/status JSON and exit
//!   erc-agent register --server URL --code CODE [--name NAME]
//!   erc-agent unattended enable|disable|status
//!
//! Screen, audio and input are streamed/executed only inside a locally authorized session.

mod audio;
mod auth;
mod autostart;
mod config;
mod device;
mod input;
mod network;
mod screen;
#[cfg(windows)]
mod setup;
mod ui;
#[path = "webrtc/mod.rs"]
mod peer; // named `peer` to avoid clashing with the `webrtc` crate

use device::{DeviceStatus, SessionState};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

const DEFAULT_PORT: u16 = 47820;

/// Zero-touch pairing: on first run (not yet registered) the agent registers itself against this
/// server, no enrollment code needed — it just shows its Device ID. Baked in at build time via
/// `PRC_DEFAULT_SERVER` (e.g. `$env:PRC_DEFAULT_SERVER="https://your-server.example.com"; cargo build --release`),
/// falling back to loopback for local development. `PRC_SERVER_URL` overrides it at runtime.
fn default_server_url() -> String {
    std::env::var("PRC_SERVER_URL")
        .ok()
        .or_else(|| option_env!("PRC_DEFAULT_SERVER").map(String::from))
        .unwrap_or_else(|| "http://127.0.0.1:8443".to_string())
}

fn build_status(cfg: &config::Config, state: SessionState) -> DeviceStatus {
    DeviceStatus {
        device_id: cfg.device_id.clone(),
        device_name: device::device_name(),
        status: state,
        registered: cfg.registered,
        agent_version: env!("CARGO_PKG_VERSION"),
    }
}

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(windows)]
    if args.is_empty() {
        let exe = std::env::current_exe().unwrap_or_default();
        if setup::is_setup_file(&exe) {
            return setup::run_installer(&exe);
        }
        return setup::start_in_background().unwrap_or_else(|e| fatal(&e));
    }
    let cmd = args.first().cloned().unwrap_or_else(|| "run".into());
    let dir = config::default_config_dir().unwrap_or_else(|e| fatal(&e.to_string()));
    let cfg = config::load_or_create(&dir).unwrap_or_else(|e| fatal(&e.to_string()));

    // Chrome launches native hosts with the caller origin as the first argument.
    if cmd.starts_with("chrome-extension://") {
        let (stdin, stdout) = (std::io::stdin(), std::io::stdout());
        if let Err(e) = network::native::serve(&mut stdin.lock(), &mut stdout.lock(), &cfg, DEFAULT_PORT) {
            eprintln!("native host error: {e}");
        }
        return;
    }

    match cmd.as_str() {
        "status" => println!("{}", serde_json::to_string_pretty(&build_status(&cfg, SessionState::Offline)).unwrap()),
        "register" => register(cfg, &dir, &args),
        "unattended" => unattended_cmd(cfg, &dir, &args),
        "run" => run(cfg, dir, &args),
        _ => fatal("usage: erc-agent [run|status|register --server URL --code CODE [--name NAME]|unattended enable|disable|status]"),
    }
}

fn fatal(msg: &str) -> ! {
    eprintln!("error: {msg}");
    std::process::exit(1)
}

/// Opt-in unattended mode, configured locally on the device. Sessions from the authenticated
/// controller then start without a prompt here, but stay locked until the PIN is entered.
/// (The dashboard offers the same switch.)
fn unattended_cmd(mut cfg: config::Config, dir: &std::path::Path, args: &[String]) {
    match args.get(1).map(String::as_str) {
        Some("enable") => {
            if !cfg.registered {
                fatal("register this device with the server first");
            }
            println!("UNATTENDED MODE lets your logged-in controller start sessions on this device without");
            println!("anyone approving here. Every session is still locked until the PIN is entered on the");
            println!("controller, 5 wrong PINs lock it for 15 minutes, and you can always end a session from");
            println!("the dashboard or by pressing Enter in this window.\n");
            let a = rpassword::prompt_password("New PIN (min 8 characters): ").unwrap_or_else(|e| fatal(&e.to_string()));
            let b = rpassword::prompt_password("Repeat PIN: ").unwrap_or_else(|e| fatal(&e.to_string()));
            if a != b {
                fatal("the PINs do not match");
            }
            let (salt, hash) = auth::pin::create(&a).unwrap_or_else(|e| fatal(&e));
            cfg.unattended = true;
            cfg.pin_salt = Some(salt);
            cfg.pin_hash = Some(hash);
            config::save(dir, &cfg).unwrap_or_else(|e| fatal(&e.to_string()));
            println!("Unattended mode ENABLED. Restart the agent to apply it.");
        }
        Some("disable") => {
            cfg.unattended = false;
            cfg.pin_salt = None;
            cfg.pin_hash = None;
            config::save(dir, &cfg).unwrap_or_else(|e| fatal(&e.to_string()));
            println!("Unattended mode disabled. Restart the agent to apply it.");
        }
        _ => println!("Unattended mode: {}", if cfg.unattended && cfg.pin_hash.is_some() { "ON" } else { "off" }),
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Runtime::new().unwrap_or_else(|e| fatal(&format!("runtime: {e}")))
}

fn register(mut cfg: config::Config, dir: &std::path::Path, args: &[String]) {
    if cfg.registered {
        fatal("this device is already registered");
    }
    let server = arg(args, "--server").unwrap_or_else(|| fatal("--server URL is required"));
    let code = arg(args, "--code").unwrap_or_else(|| fatal("--code CODE is required"));
    let name = arg(args, "--name").unwrap_or_else(device::device_name);
    let secret = runtime()
        .block_on(auth::register(&server, &cfg.device_id, &name, &code))
        .unwrap_or_else(|e| fatal(&e.to_string()));
    cfg.server_url = Some(server.trim_end_matches('/').to_string());
    cfg.device_secret = Some(secret);
    cfg.registered = true;
    config::save(dir, &cfg).unwrap_or_else(|e| fatal(&e.to_string()));
    println!("Registered. Device ID: {}", cfg.device_id);
}

#[cfg(windows)]
#[link(name = "user32")]
extern "system" {
    fn SetProcessDPIAware() -> i32;
}

fn run(cfg: config::Config, dir: PathBuf, args: &[String]) {
    // `run --background` (used by "start at login") re-launches itself without a console window.
    #[cfg(windows)]
    {
        if args.iter().any(|a| a == "--background") && !args.iter().any(|a| a == "--child") && autostart::relaunch_hidden() {
            return;
        }
    }
    // Windows: use physical pixels so screen capture and input coordinates agree on scaled displays.
    #[cfg(windows)]
    unsafe {
        SetProcessDPIAware();
    }
    let background = args.iter().any(|a| a == "--background" || a == "--child");

    let port = std::env::var("PRC_AGENT_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(DEFAULT_PORT);
    // Loopback only. Never bind 0.0.0.0.
    let server = tiny_http::Server::http(("127.0.0.1", port)).unwrap_or_else(|e| {
        fatal(&format!("cannot start the dashboard on 127.0.0.1:{port} ({e}). Is the agent already running?"))
    });
    let dashboard = format!("http://127.0.0.1:{port}/");
    let device_id = cfg.device_id.clone();
    let unattended_on = cfg.unattended && cfg.pin_hash.is_some();

    let rt = runtime();
    let shared_cfg = Arc::new(Mutex::new(cfg));

    // Zero-touch pairing: try to register with the default server automatically, no code needed.
    // Safe to skip silently on failure (offline, server not set up yet) — the dashboard's manual
    // pairing form still works, and this is retried on every start until it succeeds.
    let was_unregistered = !shared_cfg.lock().unwrap().registered;
    if was_unregistered {
        let target = default_server_url();
        match rt.block_on(ui::self_register_device(&shared_cfg, &dir, &target, &device::device_name())) {
            Ok(true) => println!("Registered automatically with {target}"),
            Ok(false) => {} // already registered (race with another start)
            Err(e) => println!("Automatic registration with {target} failed ({e}); pair manually from the dashboard."),
        }
    }

    let registered = shared_cfg.lock().unwrap().registered;
    println!("Device ID: {device_id}");
    if unattended_on {
        println!("*** UNATTENDED MODE is ON: sessions start without a prompt here but need the PIN. Turn it off in the dashboard. ***");
    }
    println!("Dashboard: {dashboard}  (pair this device, answer access requests, change settings)");

    let state: device::Shared = Arc::new(Mutex::new(if registered { SessionState::Offline } else { SessionState::Online }));
    let ui_state = ui::new_state();
    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel::<ui::UiCommand>();
    // Per-run secret the dashboard page needs to call the local API (see ui/server.rs).
    let token = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());

    let link_dir = dir.clone();
    ui::server::spawn(
        server,
        ui::server::Ctx {
            token,
            port,
            cfg: shared_cfg.clone(),
            dir,
            state: state.clone(),
            ui: ui_state.clone(),
            cmd: cmd_tx,
            handle: rt.handle().clone(),
        },
    );

    // Open the dashboard once on first run, whether auto-registration just succeeded (to show the
    // Device ID / confirm it's paired) or failed (to show the manual pairing form).
    if was_unregistered && !background {
        ui::open_in_browser(&dashboard);
    }

    // Console fallback: `y`/`v` answers a request, Enter ends a session.
    let (stx, srx) = tokio::sync::mpsc::unbounded_channel::<String>();
    std::thread::spawn(move || {
        let mut line = String::new();
        loop {
            line.clear();
            match std::io::stdin().read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    if stx.send(line.clone()).is_err() {
                        break;
                    }
                }
            }
        }
    });

    rt.block_on(network::signaling::run_forever(
        network::signaling::Env { dir: link_dir, cfg: shared_cfg, state, ui: ui_state, dashboard },
        srx,
        cmd_rx,
    ));
}
