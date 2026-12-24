# Setup (Windows, full application)

Prerequisites: Rust (rustup + Visual Studio C++ Build Tools), Node.js 20+, any modern browser.
No browser extension and no native-messaging host registration are needed — the controller is a
plain web page served by the server itself.

## 1. Build and test everything
    cd agent;   cargo test; cargo build
    cd webapp;  npm install; npm run build    # builds into server/public, served by the server
    cd server;  npm install; npm run typecheck; npm test

## 2. Run
Window A (server). Set your own owner password before the FIRST run:

    cd server
    $env:PRC_OWNER_PASSWORD = "choose-a-long-password"
    npm run dev

Window B (every time):

    cd agent
    cargo run --release -- run

That's it — the agent registers itself with the server automatically on first run (no code to
generate or paste) and prints/shows its Device ID. It just needs to know which server: either it's
baked in at build time (`$env:PRC_DEFAULT_SERVER = "https://..."; cargo build --release`, see
agent/README.md) or defaults to `http://127.0.0.1:8443`, which is already correct for this all-local
setup. If you'd rather use the classic owner-generated pairing code instead (e.g. registering a device
against a server it can't reach automatically), `scripts\enroll-code.ps1` plus
`cargo run -- register --server URL --code CODE` still works, as does pasting that code into the
agent's dashboard.

## 3. Use
Open http://127.0.0.1:8443/ in any browser -> log in with the owner password -> the device appears
under Devices automatically -> pick what to request -> Connect.
On the agent console type `y` (allow all requested) or `v` (view only). Click the remote screen to focus it.
Press Enter in the agent console at any time to terminate the session immediately.

(A Chrome-extension controller still exists under `extension/` — `cd extension; npm install; npm run build`,
then Chrome -> chrome://extensions -> Developer mode -> Load unpacked -> extension\dist — but it's no
longer required for normal use.)

## 4. LAN / TLS
Binding the server to a non-loopback address requires TLS (PRC_TLS_CERT, PRC_TLS_KEY), e.g. a certificate from mkcert
(installed into the OS trust store so the agent and browser trust it). Then use https:// for the server and controller.

## 5. Packaging
Windows: powershell -File scripts\package-windows.ps1. macOS: scripts/package-macos.sh. See docs/permissions.md.
