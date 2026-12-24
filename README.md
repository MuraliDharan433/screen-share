# Easy Remote Connect

A self-hosted remote desktop tool — like a private TeamViewer/AnyDesk you run yourself. Screen, audio,
keyboard and mouse go peer-to-peer over WebRTC; your own server only handles login and signaling, and
never sees the media or input.

## Parts

| Folder | Tech | Role |
|---|---|---|
| `agent/` | Rust | Runs on the PC you want to control. Captures screen/audio, injects input, runs a local dashboard at `http://127.0.0.1:47820/`. Registers itself with the server automatically on first run (no pairing code needed — see [agent/README.md](agent/README.md)). The local user approves each session (`y` allow all, `v` view only, or reject). |
| `server/` | Node + TypeScript | Private signaling server. Handles owner login, device enrollment, and relays WebRTC offers/ICE. Also serves the controller web page (`webapp/`) directly — no install needed to control a device. |
| `webapp/` | React + Vite | The controller UI as a plain web page, served by the server itself. Open the server's URL in any browser, log in, connect. |
| `extension/` | Chrome extension | An optional alternative controller UI, kept for anyone who prefers a browser extension. Not required for normal use. |

See `docs/architecture.md`, `docs/setup.md`, `docs/security.md` and `docs/permissions.md` for details.

## Quick start

    cd agent;   cargo build --release
    cd webapp;  npm install && npm run build   # builds into server/public
    cd server;  npm install
    $env:PRC_OWNER_PASSWORD = "choose-a-long-password"; npm run dev   # prints the password once on first run

Then, on the PC to be controlled:

    cd agent
    cargo run --release -- run

Open `http://127.0.0.1:8443/` in a browser, log in with the owner password — the device appears
automatically. See `docs/setup.md` for the full walkthrough, LAN/TLS setup, and packaging a
distributable installer.

On Windows, `Start.bat` / `Stop.bat` build everything and run the server + agent hidden in the
background.
