# OS permissions

The agent asks for a permission only when an authorized session needs it. It never tries to bypass them.

| Capability | macOS | Windows |
|---|---|---|
| Screen capture | **Screen Recording** — System Settings → Privacy & Security → Screen Recording | none |
| Keyboard / mouse | **Accessibility** — System Settings → Privacy & Security → Accessibility | none (cannot control elevated/UAC windows unless the agent also runs elevated) |
| Microphone | **Microphone** — prompted on first use | Settings → Privacy → Microphone must allow desktop apps |
| System audio | **Unavailable** (needs ScreenCaptureKit or a virtual device, not implemented) → "System audio is unavailable on this configuration." | WASAPI loopback of the default output device, no prompt |
| Network | none | Windows Firewall may ask about erc-agent.exe (UDP for WebRTC): allow Private networks |

macOS: the permission belongs to the app that launched the agent. If you run it from Terminal, grant Terminal.
After granting Screen Recording or Accessibility, restart the agent.
When a permission is missing the agent prints, and the controller shows:

    Screen Recording permission is required.

    Open System Settings → Privacy & Security → Screen Recording
