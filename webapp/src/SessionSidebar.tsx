import { useEffect, useState } from "react";
import type { ReactNode } from "react";
import type { DisplayInfo, Want } from "./services/controller";

export type SidebarMode = "open" | "rail" | "hidden";
export type Toggles = { audio: boolean; microphone: boolean; keyboard: boolean; mouse: boolean };

const ICONS = {
  open: "M9 6l6 6-6 6", close: "M15 6l-6 6 6 6", hide: "M4 5v14M20 12H9M13 8l-4 4 4 4",
  stop: "M7 7h10v10H7z", record: "M12 7a5 5 0 100 10 5 5 0 000-10z",
  clipboard: "M9 4h6v3H9zM15 5h3v15H6V5h3M9 12h6M9 16h4", actions: "M4 6h16v12H4zM7 10h.01M11 10h.01M15 10h.01M8 14h8",
  full: "M4 9V4h5M15 4h5v5M20 15v5h-5M9 20H4v-5", zoom: "M4 5h16v14H4zM8 9v6M16 9v6M12 10.5v.01M12 13.5v.01",
  mouse: "M6 3l12 9-5.5 1.2L16 20l-2.6 1.2L10 14.6 6 18z", keyboard: "M3 7h18v10H3zM7 10h.01M11 10h.01M15 10h.01M8 14h8",
  audio: "M4 9v6h4l5 4V5L8 9zM16 9a4 4 0 010 6M18.5 6.5a8 8 0 010 11", mic: "M12 3a3 3 0 00-3 3v5a3 3 0 006 0V6a3 3 0 00-3-3zM6 11a6 6 0 0012 0M12 17v4",
  camera: "M4 8h4l2-3h4l2 3h4v11H4zM12 10a3.5 3.5 0 100 7 3.5 3.5 0 000-7z", monitor: "M3 5h18v11H3zM9 20h6M12 16v4",
  info: "M12 3a9 9 0 100 18 9 9 0 000-18zM12 11v5M12 8h.01",
};
type IconName = keyof typeof ICONS;

const Icon = ({ name }: { name: IconName }) => (
  <svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
    <path d={ICONS[name]} />
  </svg>
);

const SHORTCUTS: [string, string[]][] = [
  ["Start menu", ["META"]], ["Show desktop", ["META", "d"]], ["File Explorer", ["META", "e"]],
  ["Task Manager", ["CONTROL", "SHIFT", "ESCAPE"]], ["Switch window", ["ALT", "TAB"]], ["Close window", ["ALT", "F4"]],
  ["Copy", ["CONTROL", "c"]], ["Paste", ["CONTROL", "v"]], ["Undo", ["CONTROL", "z"]], ["Select all", ["CONTROL", "a"]],
];

interface Props {
  mode: SidebarMode;
  setMode(m: SidebarMode): void;
  deviceName: string;
  status: string;
  statusClass: string;
  connected: boolean;
  rtt: number | null;
  fps: number;
  grants: Want;
  on: Toggles;
  setOn(key: keyof Toggles, value: boolean): void;
  display: DisplayInfo | null;
  selectDisplay(index: number): void;
  recording: boolean;
  toggleRecording(): void;
  screenshot(): void;
  fit: boolean;
  setFit(v: boolean): void;
  toggleFullscreen(): void;
  sendCombo(keys: string[]): void;
  sendText(text: string): void;
  end(): void;
  note: string;
  log: string[];
}

type Section = "clipboard" | "actions" | "monitor" | "info";

export function SessionSidebar(p: Props) {
  const [section, setSection] = useState<Section | null>(null);
  const [text, setText] = useState("");
  const [clipError, setClipError] = useState("");
  const canType = p.connected && p.grants.keyboard && p.on.keyboard;
  const canSee = !!p.display;

  useEffect(() => {
    if (p.mode !== "open") setSection(null);
  }, [p.mode]);

  if (p.mode === "hidden") {
    return (
      <button className="sb-peek" onClick={() => p.setMode("rail")} title="Show the sidebar" aria-label="Show the sidebar">
        <Icon name="open" />
      </button>
    );
  }

  const open = p.mode === "open";
  const item = (icon: IconName, label: string, onClick: () => void, o: { disabled?: boolean; active?: boolean; toggle?: boolean; trailing?: ReactNode; className?: string } = {}) => (
    <button className={"sb-item" + (o.active ? " on" : "") + (o.className ? " " + o.className : "")} onClick={onClick} disabled={o.disabled}
      title={label} aria-label={label} aria-pressed={o.toggle ? !!o.active : undefined}>
      <Icon name={icon} />
      {open && <span>{label}</span>}
      {open && o.trailing}
    </button>
  );
  const group = (id: Section, icon: IconName, label: string, disabled: boolean, body: ReactNode) => {
    const expanded = open && section === id;
    return (
      <>
        {item(icon, label, () => { p.setMode("open"); setSection(expanded ? null : id); }, { disabled, trailing: <span className="sb-caret">{expanded ? "▾" : "▸"}</span> })}
        {expanded && !disabled && <div className="sb-body">{body}</div>}
      </>
    );
  };
  const toggle = (key: keyof Toggles, icon: IconName, label: string) =>
    item(icon, label, () => p.setOn(key, !p.on[key]), {
      toggle: true, active: p.on[key] && p.grants[key], disabled: !p.connected || !p.grants[key],
      trailing: <span className="sb-state">{!p.grants[key] ? "Not allowed" : p.on[key] ? "On" : "Off"}</span>,
    });

  async function typeClipboard() {
    setClipError("");
    try {
      const t = await navigator.clipboard.readText();
      if (t) p.sendText(t);
      else setClipError("Your clipboard has no text.");
    } catch {
      setClipError("The browser blocked clipboard access. Paste into the box instead.");
    }
  }

  return (
    <aside className={"sb " + p.mode} aria-label="Session controls">
      <div className="sb-head">
        {open && <b title={p.deviceName}>{p.deviceName}</b>}
        <button onClick={() => p.setMode(open ? "rail" : "open")} title={open ? "Collapse to icons" : "Expand"} aria-label={open ? "Collapse to icons" : "Expand"}>
          <Icon name={open ? "close" : "open"} />
        </button>
      </div>
      <div className="sb-scroll">
        {open && (
          <div className="sb-status">
            <span className={"pill " + p.statusClass}>{p.status}</span>
            {p.connected && <span className="mut">{p.rtt !== null ? `${p.rtt} ms` : "…"} · {p.fps} fps</span>}
          </div>
        )}
        {item("stop", "End session", p.end, { className: "danger" })}
        {item("record", p.recording ? "Stop recording" : "Record screen", p.toggleRecording, { disabled: !canSee, className: p.recording ? "recording" : "" })}
        {item("camera", "Take screenshot", p.screenshot, { disabled: !canSee })}
        <hr />
        {group("clipboard", "clipboard", "Send text", !canType, (
          <>
            <textarea rows={3} value={text} onChange={(e) => setText(e.target.value)} placeholder="Text to type on the device" />
            <div className="sb-row">
              <button className="btn sm primary" disabled={!text} onClick={() => { p.sendText(text); setText(""); }}>Send</button>
              <button className="btn sm" onClick={typeClipboard}>Type my clipboard</button>
            </div>
            {clipError && <div className="mut">{clipError}</div>}
          </>
        ))}
        {group("actions", "actions", "Shortcuts", !canType, (
          <div className="sb-keys">
            {SHORTCUTS.map(([label, keys]) => <button key={label} onClick={() => p.sendCombo(keys)}>{label}</button>)}
          </div>
        ))}
        {p.display && p.display.displays.length > 1 && group("monitor", "monitor", "Monitors", false, (
          <div className="sb-keys">
            {p.display.displays.map((d) => (
              <button key={d.index} className={d.index === p.display!.selected ? "on" : ""} onClick={() => p.selectDisplay(d.index)}>
                Display {d.index + 1}{d.index === 0 ? "" : " (view only)"}
              </button>
            ))}
          </div>
        ))}
        <hr />
        {item("full", "Full screen", p.toggleFullscreen)}
        {item("zoom", p.fit ? "Show actual size" : "Fit to window", () => p.setFit(!p.fit), { disabled: !canSee })}
        <hr />
        {toggle("mouse", "mouse", "Mouse")}
        {toggle("keyboard", "keyboard", "Keyboard")}
        {toggle("audio", "audio", "Sound")}
        {toggle("microphone", "mic", "Microphone")}
        <hr />
        {group("info", "info", "Connection details", false, (
          <>
            {p.note && <div className="mut">{p.note}</div>}
            <pre>{p.log.join("\n") || "No messages yet."}</pre>
          </>
        ))}
        {item("hide", "Hide sidebar", () => p.setMode("hidden"))}
      </div>
    </aside>
  );
}
