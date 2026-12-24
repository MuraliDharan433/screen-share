# erc-agent

    cargo test
    cargo run --release -- run     # every time — self-registers automatically, no code needed
    cargo run -- status

## Zero-touch pairing
On first run, the agent registers itself with the server automatically (no enrollment code, nothing
to type) and shows its Device ID in the console and in its dashboard — just like install-and-show-an-ID
tools such as AnyDesk/TeamViewer. Appearing in the device list grants nothing by itself: connecting still
needs the owner password, and the device owner still approves each session locally (`y`/`v`/PIN).

Which server it registers with is baked in at build time via `PRC_DEFAULT_SERVER`, e.g.:

    $env:PRC_DEFAULT_SERVER = "https://your-server.example.com"; cargo build --release

falling back to `http://127.0.0.1:8443` (same-machine/local dev) if unset. Override at runtime with
`PRC_SERVER_URL` without rebuilding. If the server can't be reached on first run, the agent keeps
retrying on every start, and the dashboard's manual pairing form (server + optional one-time code,
same as `cargo run -- register --server URL --code CODE`) still works as a fallback.

Config: `%APPDATA%\EasyRemoteConnect\config.json` (Windows), `~/Library/Application Support/EasyRemoteConnect/config.json` (macOS);
override with `PRC_CONFIG_DIR`. Status port: `PRC_AGENT_PORT` (default 47820). Optional STUN: `PRC_STUN=stun:host:3478`.

Session prompt: `y` allow all requested, `v` view only, anything else rejects. Enter during a session terminates it.
See ../docs/permissions.md for OS permissions.
