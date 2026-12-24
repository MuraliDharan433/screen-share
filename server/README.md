# erc-server (Milestone 3)

    cd server
    npm install
    npm run typecheck
    npm test
    npm run dev          # 127.0.0.1:8443, prints the owner password ONCE on first run

Env: PRC_HOST, PRC_PORT, PRC_DATA_DIR (default ./data), PRC_TLS_CERT, PRC_TLS_KEY,
PRC_OWNER_PASSWORD (first run only). A non-loopback PRC_HOST requires TLS.

REST: POST /auth/login, /devices/enroll, /devices/register, /devices/self-register, /auth/device-token,
/devices/:id/revoke; GET /devices, /health. WebSocket: /ws (first message must be `auth`).

`/devices/self-register` lets an agent register itself with no enrollment code (zero-touch pairing —
see agent/README.md). It's rate-limited but otherwise open: that's safe because appearing in the device
list grants no access by itself — connecting still needs the owner password, and the device owner still
approves each session locally.
