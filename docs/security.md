# Security

## Agent
- Device ID is a random UUID (identifier only, never a credential, no hardware IDs).
- Local status endpoint: loopback only, read-only, Host-header checked, no CORS.
- Config file is written 0600. Control commands are accepted only in CONNECTED (`device::SessionState`).
- Native messaging host exposes read-only commands only; Chrome restricts it to the allow-listed extension ID.

## Server
- Binds to 127.0.0.1; refuses a non-loopback host without TLS (WSS/HTTPS).
- Owner password stored as a scrypt hash; token signing key generated on first run (no hard-coded secrets).
- Device secrets stored only as SHA-256 hashes; enrollment codes are one-time and expire in 10 minutes.
- Access tokens are short-lived (15 min); WebSocket connections close when their token expires.
- Login and device-token endpoints are rate limited; WebSocket messages are size-limited, validated and rate limited.
- Browser web-page origins are rejected on WebSocket upgrade.
- Every session needs explicit approval from the agent; signaling is relayed only while CONNECTED, only between the two parties.
- Revoking a device ends its sessions, closes its socket and blocks new tokens.
- Audit log (`data/audit.log`) records lifecycle events, never tokens or passwords.

## Still to come
- Mouse/keyboard input gated on an active authorized session (Milestone 7).
- macOS permissions: Screen Recording, Accessibility, Microphone — requested only when needed.

## Milestone 4 notes
- The agent stores its device secret in config.json (owner-only permissions on macOS/Linux). Moving it to the OS credential store (Keychain / Credential Manager) is planned.
- The agent refuses plain http:// server URLs unless the host is loopback.
- Authorization is local and explicit (console prompt); a lost server link stops the session and closes WebRTC.
- The test data channel only answers "ping"; no control path exists yet.
