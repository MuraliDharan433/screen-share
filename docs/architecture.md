# Architecture

    Controller web page (webapp/, served by the server itself — no install) Private server (Node/TS)
      browser --WSS signaling---------------------------------------->    REST: login, enroll,
            \                                                              self-register, register,
             \--------------- WebRTC (P2P) -----------------> Native agent (Rust)  device-token, revoke
                                                     screen (scrap) | audio (cpal) | input (enigo)
                                                     WSS /ws: auth, session_request, authorization, signal relay

No browser extension is required: open the server's own URL in any browser to control devices, and
the agent registers itself with the server automatically on first run (see "Zero-touch pairing" in
agent/README.md). A Chrome-extension controller still exists under `extension/` for anyone who prefers
it, but it is no longer the primary path.

## WebRTC data channels (opened by the controller)
- `control`: JSON. Controller→agent: input commands, `select_display`, `ping`. Agent→controller: `grants`, `error`, `pong`.
- `screen`: agent→controller. Text `display_info`; binary JPEG frames in 16 KB chunks (8-byte header: frame id, index, count).
- `audio_system` / `audio_mic`: agent→controller. Text `audio_status`; binary 24 kHz mono s16le PCM, 20 ms chunks.

## Session flow
1. Controller logs in (owner password) and sends `session_request` (screen/audio/microphone/keyboard/mouse).
2. Server notifies the agent; the local user answers `y` (all requested), `v` (view only) or reject.
3. Server marks the session CONNECTED and relays offer/answer/ICE. Media and input never touch the server.
4. Ending (Enter on the agent, Disconnect, timeout, token expiry, revoke, link loss) sets the session kill switch:
   input is refused, capture/audio threads exit, held keys/buttons are released, WebRTC closes.

## Design notes
- Video is JPEG frames over a WebRTC data channel (no native codec dependency, works on macOS and Windows).
  A hardware H.264 video track is the natural upgrade.
- Control is supported on display 1 (primary) only; other displays are view-only.
- Input coordinates are display pixels; the agent scales them to the OS input space (Retina/DPI).
