import type { AgentInfo } from "../types";

export function StatusCard({ info }: { info: AgentInfo | null }) {
  if (!info) return <p>Checking agent…</p>;
  if (!info.detected) {
    return (
      <div>
        <p>● Agent not detected</p>
        <small>{info.error}</small>
        <p><small>Install the native host (docs/setup.md), then reopen.</small></p>
      </div>
    );
  }
  const s = info.status;
  return (
    <div>
      <p><b>{s?.deviceName ?? "Device"}</b></p>
      <p>Device ID<br /><code style={{ fontSize: 11, wordBreak: "break-all" }}>{s?.deviceId ?? "—"}</code></p>
      <p>Status: {s?.status === "ONLINE" ? "● Online" : s?.status ?? "—"}</p>
      <p>Link: {info.linked ? "connected" : "not connected"}</p>
      <p><small>Local daemon: {info.daemonRunning ? "running" : "not running"}</small></p>
    </div>
  );
}
