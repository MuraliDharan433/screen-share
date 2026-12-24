import { createRoot } from "react-dom/client";
import { useEffect, useRef, useState } from "react";
import type { KeyboardEvent as RKeyEvent, MouseEvent as RMouseEvent } from "react";
import {
  AuthError, createEnrollCode, keyName, listDevices, login, pairingString, RemoteSession, revokeDevice,
  type AudioSource, type DeviceRow, type DisplayInfo, type UiState, type Want,
} from "./services/controller";
import "./styles.css";

// Served by the private server itself, so by default it controls devices on the very server that
// served this page — no separate server URL to type in for the common case.
const DEFAULT_SERVER = window.location.origin;
const NO_GRANTS: Want = { screen: false, audio: false, microphone: false, keyboard: false, mouse: false };
const PRESETS = {
  view: { screen: true, audio: true, microphone: false, keyboard: false, mouse: false },
  control: { screen: true, audio: true, microphone: false, keyboard: true, mouse: true },
} as const;
type Preset = "view" | "control" | "custom";

const errText = (e: unknown) => String((e as Error)?.message ?? e);
const hostOf = (s: string) => { try { return new URL(s).host; } catch { return s; } };

function App() {
  // --- sign in
  const [server, setServer] = useState(() => {
    try { return localStorage.getItem("server") ?? DEFAULT_SERVER; } catch { return DEFAULT_SERVER; }
  });
  const [password, setPassword] = useState("");
  const [token, setToken] = useState<string | null>(null);
  const [signingIn, setSigningIn] = useState(false);
  const [error, setError] = useState("");

  // stay signed in across a page refresh: remember the token until it expires
  const SESSION_KEY = "session";
  function saveSession(srv: string, tok: string, expiresInSec: number) {
    try { localStorage.setItem(SESSION_KEY, JSON.stringify({ server: srv, token: tok, expiresAt: Date.now() + expiresInSec * 1000 })); } catch { /* ignore */ }
  }
  function clearSession() {
    try { localStorage.removeItem(SESSION_KEY); } catch { /* ignore */ }
  }
  useEffect(() => {
    try {
      const raw = localStorage.getItem(SESSION_KEY);
      if (!raw) return;
      const s = JSON.parse(raw) as { server: string; token: string; expiresAt: number };
      if (s.expiresAt > Date.now()) { setServer(s.server); setToken(s.token); setState("ONLINE"); }
      else clearSession();
    } catch { clearSession(); }
  }, []);

  // --- devices / add device
  const [view, setView] = useState<"devices" | "add">("devices");
  const [devices, setDevices] = useState<DeviceRow[] | null>(null);
  const [preset, setPreset] = useState<Preset>("control");
  const [want, setWant] = useState<Want>({ ...PRESETS.control });
  const [pairing, setPairing] = useState<{ code: string; text: string; expires: number } | null>(null);
  const [now, setNow] = useState(Date.now());
  const [copied, setCopied] = useState("");
  const [downloads, setDownloads] = useState<string[]>([]);
  const [openRegistration, setOpenRegistration] = useState(true);

  // Installer packages this server can hand out (server/downloads/) — fetched once per visit to
  // the Add device tab; no login needed, same endpoint the download link itself hits.
  useEffect(() => {
    if (view !== "add") return;
    fetch(server.trim().replace(/\/+$/, "") + "/downloads")
      .then((r) => r.json())
      .then((d) => { setDownloads(d.files ?? []); setOpenRegistration(d.openRegistration !== false); })
      .catch(() => setDownloads([]));
  }, [view, server]);

  // --- quick connect (device name + its unattended PIN, instead of browsing the list)
  const [qcName, setQcName] = useState("");
  const [qcPin, setQcPin] = useState("");
  const [qcError, setQcError] = useState("");
  const pendingPin = useRef<string | null>(null);

  // --- session
  const [state, setState] = useState<UiState>("OFFLINE");
  const [detail, setDetail] = useState("");
  const [deviceName, setDeviceName] = useState("");
  const [grants, setGrants] = useState<Want>(NO_GRANTS);
  const [display, setDisplay] = useState<DisplayInfo | null>(null);
  const [locked, setLocked] = useState(false);
  const [pin, setPin] = useState("");
  const [audioNote, setAudioNote] = useState<Record<string, string>>({});
  const [log, setLog] = useState<string[]>([]);
  const [rtt, setRtt] = useState<number | null>(null);
  const [fps, setFps] = useState(0);
  const [audioOn, setAudioOn] = useState(true);
  const [micOn, setMicOn] = useState(true);
  const [kbOn, setKbOn] = useState(false);
  const [ctlOn, setCtlOn] = useState(false);
  const [textToSend, setTextToSend] = useState("");

  const session = useRef<RemoteSession | null>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const stage = useRef<HTMLDivElement>(null);
  const displayRef = useRef<DisplayInfo | null>(null);
  const lastMove = useRef(0);
  const frames = useRef(0);
  displayRef.current = display;

  // Remote input is only sent while this tab is in front and focused.
  const isTabActive = () => document.visibilityState === "visible" && document.hasFocus();
  const [tabActive, setTabActive] = useState(isTabActive);
  useEffect(() => {
    const update = () => setTabActive(isTabActive());
    window.addEventListener("focus", update);
    window.addEventListener("blur", update);
    document.addEventListener("visibilitychange", update);
    return () => {
      window.removeEventListener("focus", update);
      window.removeEventListener("blur", update);
      document.removeEventListener("visibilitychange", update);
    };
  }, []);

  const busy = ["CONNECTING", "AWAITING_AUTHORIZATION", "CONNECTED", "DISCONNECTING"].includes(state);
  const connected = state === "CONNECTED";
  useEffect(() => {
    document.title = connected ? `● Connected: ${deviceName}` : "Easy Remote Connect";
  }, [connected, deviceName]);
  const addLog = (l: string) => setLog((x) => [...x.slice(-100), l]);

  function fail(e: unknown) {
    if (e instanceof AuthError) { logout(e.message); return; }
    setError(errText(e));
  }
  function logout(msg = "") {
    session.current?.end();
    clearSession();
    setToken(null); setDevices(null); setPairing(null); setState("OFFLINE"); setError(msg);
  }

  // mute toggles apply to the live session
  useEffect(() => session.current?.setMuted("system", !audioOn), [audioOn]);
  useEffect(() => session.current?.setMuted("microphone", !micOn), [micOn]);

  // device list: load on sign-in and keep fresh while browsing
  async function refresh() {
    if (!token) return;
    try { setDevices(await listDevices(server, token)); } catch (e) { fail(e); }
  }
  useEffect(() => {
    if (!token || busy) return;
    refresh();
    const t = setInterval(refresh, 5000);
    return () => clearInterval(t);
  }, [token, busy]);

  // clock for the pairing-code countdown, fps counter
  useEffect(() => {
    const t = setInterval(() => { setNow(Date.now()); setFps(frames.current); frames.current = 0; }, 1000);
    return () => clearInterval(t);
  }, []);

  // wheel needs a non-passive listener to stop the page from scrolling
  useEffect(() => {
    const el = canvas.current;
    if (!el) return;
    const h = (e: WheelEvent) => {
      if (!ctlOn || !grants.mouse || !isTabActive()) return;
      e.preventDefault();
      const step = (d: number) => (d === 0 ? 0 : Math.sign(d) * Math.max(1, Math.round(Math.abs(d) / 100)));
      session.current?.sendControl({ type: "mouse_scroll", dx: step(e.deltaX), dy: step(e.deltaY) });
    };
    el.addEventListener("wheel", h, { passive: false });
    return () => el.removeEventListener("wheel", h);
  });

  async function doLogin() {
    setError(""); setSigningIn(true);
    try {
      try { localStorage.setItem("server", server); } catch { /* ignore */ }
      const { token: t, expiresIn } = await login(server, password);
      setPassword(""); // never kept; only the short-lived token, in memory
      setToken(t); setState("ONLINE");
      saveSession(server, t, expiresIn);
    } catch (e) {
      const m = errText(e);
      setError(m.includes("Failed to fetch") ? "Cannot reach the server. If it is on a free host it may be waking up — wait a minute and try again." : m);
    }
    setSigningIn(false);
  }

  function pickPreset(p: Preset) {
    setPreset(p);
    if (p !== "custom") setWant({ ...PRESETS[p] });
  }

  async function makeCode() {
    if (!token) return;
    setError("");
    try {
      const code = await createEnrollCode(server, token);
      setPairing({ code, text: pairingString(server, code), expires: Date.now() + 10 * 60_000 });
    } catch (e) { fail(e); }
  }

  async function copy(label: string, text: string) {
    try { await navigator.clipboard.writeText(text); setCopied(label); setTimeout(() => setCopied(""), 1500); } catch { /* ignore */ }
  }

  async function remove(d: DeviceRow) {
    if (!token || !confirm(`Remove "${d.name}"? It will be disconnected and can no longer be controlled. You can pair it again later.`)) return;
    try { await revokeDevice(server, token, d.deviceId); await refresh(); } catch (e) { fail(e); }
  }

  function connect(d: DeviceRow) {
    if (!token) return;
    setLog([]); setError(""); setDisplay(null); setGrants(NO_GRANTS); setAudioNote({}); setLocked(false); setPin("");
    setKbOn(false); setCtlOn(false); setRtt(null); setDeviceName(d.name);
    const s = new RemoteSession(server, token, {
      onState: (st, det) => { setState(st); setDetail(det ?? ""); if (det) addLog(det); },
      onLog: addLog,
      onChannel: () => {},
      onFrame: (bmp) => {
        const c = canvas.current;
        const ctx = c?.getContext("2d");
        if (c && ctx) {
          if (c.width !== bmp.width || c.height !== bmp.height) { c.width = bmp.width; c.height = bmp.height; }
          ctx.drawImage(bmp, 0, 0);
          frames.current++;
        }
        bmp.close();
      },
      onDisplay: setDisplay,
      onLocked: (l) => { setLocked(l); if (!l) setPin(""); },
      onRtt: setRtt,
      onGrants: (g) => { setGrants(g); setKbOn(g.keyboard); setCtlOn(g.mouse); },
      onAudioStatus: (src: AudioSource, status, msg) => {
        setAudioNote((n) => ({ ...n, [src]: status === "ok" ? "" : msg || status }));
        if (status !== "ok") addLog(`${src} audio: ${msg || status}`);
      },
    });
    session.current = s;
    s.start(d.deviceId, want);
  }

  // auto-unlock once, right after a quick connect, using the PIN typed alongside the device name
  useEffect(() => {
    if (locked && pendingPin.current) {
      session.current?.unlock(pendingPin.current);
      pendingPin.current = null;
    }
  }, [locked]);

  function quickConnect() {
    setQcError("");
    const name = qcName.trim();
    if (!name || !qcPin) { setQcError("Enter the device name and its PIN."); return; }
    const d = (devices ?? []).find((x) => !x.revoked && x.name.toLowerCase() === name.toLowerCase());
    if (!d) { setQcError(`No device named "${name}". Check the name shown in that device's dashboard.`); return; }
    if (!d.online) { setQcError(`"${d.name}" is offline.`); return; }
    pendingPin.current = qcPin;
    setQcPin("");
    connect(d);
  }

  // pointer → remote display pixels
  function pos(e: RMouseEvent) {
    const c = canvas.current, info = displayRef.current;
    if (!c || !info) return null;
    const r = c.getBoundingClientRect();
    const nx = Math.min(1, Math.max(0, (e.clientX - r.left) / r.width));
    const ny = Math.min(1, Math.max(0, (e.clientY - r.top) / r.height));
    return { x: Math.round(nx * info.width), y: Math.round(ny * info.height) };
  }
  const btn = (b: number) => (b === 2 ? "right" : b === 1 ? "middle" : "left");
  const canMouse = ctlOn && grants.mouse;
  const canKb = kbOn && grants.keyboard;

  function onMouseMove(e: RMouseEvent) {
    if (!canMouse || !isTabActive()) return;
    const t = performance.now();
    if (t - lastMove.current < 25) return;
    lastMove.current = t;
    const p = pos(e);
    if (p) session.current?.sendControl({ type: "mouse_move", ...p });
  }
  function onMouse(e: RMouseEvent, type: "mouse_down" | "mouse_up") {
    if (!canMouse) return;
    const p = pos(e);
    if (p) session.current?.sendControl({ type, button: btn(e.button), ...p });
    canvas.current?.focus();
  }
  function onKey(e: RKeyEvent, down: boolean) {
    if (!canKb) return;
    const name = keyName(e);
    if (!name) return;
    e.preventDefault();
    const printable = name.length === 1;
    const modified = e.ctrlKey || e.altKey || e.metaKey;
    if (printable && !modified) {
      if (down) session.current?.sendControl({ type: "text_input", text: name });
    } else {
      session.current?.sendControl({ type: down ? "key_down" : "key_up", key: name });
    }
  }
  function sendText() {
    if (!canKb || !textToSend) return;
    session.current?.sendControl({ type: "text_input", text: textToSend.slice(0, 256) });
    setTextToSend("");
  }
  const toggle = (on: boolean, set: (v: boolean) => void, allowed: boolean, label: string) => (
    <span className={"tog" + (on && allowed ? " on" : "") + (allowed ? "" : " disabled")} onClick={() => allowed && set(!on)} title={allowed ? "" : "Not granted for this session"}>
      {label}
    </span>
  );

  // ---------------------------------------------------------------- screens
  const topbar = (
    <div className="topbar">
      <div className="logo">R</div>
      <h1>Easy Remote Connect</h1>
      <span className="spacer" />
      {token && <span className="mut">{hostOf(server)}</span>}
      {token && !busy && <button className="btn sm ghost" onClick={() => logout()}>Log out</button>}
    </div>
  );

  if (!token) {
    return (
      <>
        {topbar}
        <div className="container">
          <div className="card center">
            <h2>Sign in</h2>
            <div className="mut">Use the server address and owner password you set up.</div>
            <div className="field">
              <label>Server address</label>
              <input type="text" value={server} onChange={(e) => setServer(e.target.value)} spellCheck={false} />
            </div>
            <div className="field">
              <label>Password</label>
              <input type="password" value={password} onChange={(e) => setPassword(e.target.value)} autoFocus
                onKeyDown={(e) => e.key === "Enter" && doLogin()} />
            </div>
            {error && <div className="error">{error}</div>}
            <div style={{ marginTop: 16 }}>
              <button className="btn primary" onClick={doLogin} disabled={signingIn || !password}>{signingIn ? "Signing in…" : "Sign in"}</button>
            </div>
          </div>
        </div>
      </>
    );
  }

  if (busy) {
    const shown = state === "CONNECTED" ? "Connected" : state === "AWAITING_AUTHORIZATION" ? "Waiting for approval" : state === "CONNECTING" ? "Connecting" : "Disconnecting";
    return (
      <>
        {topbar}
        <div className="container wide">
          <div className="session">
            <div className="bar">
              <b>{deviceName}</b>
              <span className={"pill " + state}>{shown}</span>
              {connected && canMouse && !tabActive && <span className="pill off">Mouse paused: click this tab</span>}
              {connected && <span className="mut">{rtt !== null ? `${rtt} ms` : "…"} · {fps} fps</span>}
              <span className="spacer" />
              {toggle(audioOn, setAudioOn, grants.audio, "🔊 System audio")}
              {toggle(micOn, setMicOn, grants.microphone, "🎤 Mic")}
              {toggle(kbOn, setKbOn, grants.keyboard, "⌨ Keyboard")}
              {toggle(ctlOn, setCtlOn, grants.mouse, "🖱 Mouse")}
              <button className="btn sm" onClick={() => stage.current?.requestFullscreen?.()} disabled={!display}>⛶ Full screen</button>
              <button className="btn sm danger" onClick={() => session.current?.end()}>Disconnect</button>
            </div>
            {locked && (
              <div className="lock">
                <b>Unattended session is locked.</b> Enter this device's PIN to start.
                <input type="password" value={pin} onChange={(e) => setPin(e.target.value)} placeholder="PIN" autoFocus
                  onKeyDown={(e) => e.key === "Enter" && session.current?.unlock(pin)} />
                <button className="btn sm primary" onClick={() => session.current?.unlock(pin)}>Unlock</button>
              </div>
            )}
            <div className="stage" ref={stage}>
              <canvas
                ref={canvas} tabIndex={0}
                style={{ cursor: canMouse ? "crosshair" : "default", display: display ? "block" : "none" }}
                onMouseMove={onMouseMove}
                onMouseDown={(e) => onMouse(e, "mouse_down")}
                onMouseUp={(e) => onMouse(e, "mouse_up")}
                onContextMenu={(e) => e.preventDefault()}
                onKeyDown={(e) => onKey(e, true)}
                onKeyUp={(e) => onKey(e, false)}
              />
              {!display && (
                <div className="overlay">
                  {locked ? "Locked — enter the PIN above."
                    : connected ? "Waiting for the screen…"
                    : state === "AWAITING_AUTHORIZATION" ? `Waiting for someone at "${deviceName}" to approve the request.`
                    : "Connecting…"}
                </div>
              )}
            </div>
            <div className="bar bottom">
              {canKb && (
                <>
                  <input type="text" value={textToSend} onChange={(e) => setTextToSend(e.target.value)} placeholder="Type text to send to the device"
                    onKeyDown={(e) => e.key === "Enter" && sendText()} style={{ flex: 1, minWidth: 180, padding: "7px 10px", border: "1px solid var(--line)", borderRadius: 8, background: "var(--bg)" }} />
                  <button className="btn sm" onClick={sendText}>Send</button>
                </>
              )}
              {display && display.displays.length > 1 && (
                <select value={display.selected} onChange={(e) => session.current?.sendControl({ type: "select_display", index: Number(e.target.value) })}>
                  {display.displays.map((d) => (
                    <option key={d.index} value={d.index}>Display {d.index + 1}{d.index === 0 ? " (control)" : " (view only)"}</option>
                  ))}
                </select>
              )}
              <span className="mut">{Object.values(audioNote).filter(Boolean).join(" · ") || "Click the screen to focus it for keyboard input."}</span>
            </div>
          </div>
          <details className="log"><summary className="mut">Connection log</summary><pre>{log.join("\n")}</pre></details>
        </div>
      </>
    );
  }

  const remaining = pairing ? Math.max(0, Math.round((pairing.expires - now) / 1000)) : 0;
  const visible = (devices ?? []).filter((d) => !d.revoked);

  return (
    <>
      {topbar}
      <div className="container">
        <div className="tabs">
          <button className={"tab" + (view === "devices" ? " active" : "")} onClick={() => setView("devices")}>Devices</button>
          <button className={"tab" + (view === "add" ? " active" : "")} onClick={() => setView("add")}>Add device</button>
        </div>
        {error && <div className="error" style={{ marginBottom: 14 }}>{error}</div>}
        {state === "ERROR" && detail && <div className="error" style={{ marginBottom: 14 }}>Could not connect: {detail}</div>}
        {state === "ONLINE" && detail && <div className="info" style={{ marginBottom: 14 }}>{detail}</div>}

        {view === "devices" && (
          <>
            <div className="quick-connect">
              <div className="mut" style={{ marginBottom: 6 }}>Quick connect — type a device's name and its unattended PIN</div>
              <div className="qc-row">
                <input type="text" placeholder="Device name" value={qcName}
                  onChange={(e) => setQcName(e.target.value)} onKeyDown={(e) => e.key === "Enter" && quickConnect()} />
                <input type="password" placeholder="PIN" value={qcPin}
                  onChange={(e) => setQcPin(e.target.value)} onKeyDown={(e) => e.key === "Enter" && quickConnect()} />
                <button className="btn primary" disabled={busy} onClick={quickConnect}>Connect</button>
              </div>
              {qcError && <div className="error" style={{ marginTop: 8 }}>{qcError}</div>}
              <div className="mut" style={{ marginTop: 6 }}>Needs unattended access turned on for that device (set in its agent dashboard). Otherwise pick it below and approve there.</div>
            </div>
            <div className="mut">What do you want to do on the device?</div>
            <div className="presets">
              <span className={"preset" + (preset === "view" ? " on" : "")} onClick={() => pickPreset("view")}>👁 View only</span>
              <span className={"preset" + (preset === "control" ? " on" : "")} onClick={() => pickPreset("control")}>🖱 Full control</span>
              <span className={"preset" + (preset === "custom" ? " on" : "")} onClick={() => pickPreset("custom")}>⚙ Custom</span>
            </div>
            {preset === "custom" && (
              <div className="checks">
                {(["screen", "audio", "microphone", "keyboard", "mouse"] as const).map((k) => (
                  <label key={k}><input type="checkbox" checked={want[k]} onChange={(e) => setWant({ ...want, [k]: e.target.checked })} />{k === "audio" ? "system audio" : k}</label>
                ))}
              </div>
            )}
            {devices === null ? (
              <div className="mut">Loading devices…</div>
            ) : visible.length === 0 ? (
              <div className="empty">
                <b>No devices yet</b>
                <div className="mut" style={{ margin: "6px 0 14px" }}>Pair the first PC you want to control.</div>
                <button className="btn primary" onClick={() => setView("add")}>Add a device</button>
              </div>
            ) : (
              <div className="grid">
                {visible.map((d) => (
                  <div className="dev" key={d.deviceId}>
                    <div className="dev-top">
                      <div className="dev-icon">🖥</div>
                      <div><b title={d.name}>{d.name}</b><div className="mut">{d.deviceId.slice(0, 8)}…</div></div>
                      <span className={"pill " + (d.inSession ? "CONNECTED" : d.online ? "on" : "off")}>{d.inSession ? "Connected" : d.online ? "Online" : "Offline"}</span>
                    </div>
                    <div className="dev-actions">
                      <button className="btn primary" disabled={!d.online || d.inSession || !(want.screen || want.audio || want.microphone || want.keyboard || want.mouse)} onClick={() => connect(d)}>Connect</button>
                      <button className="btn ghost" onClick={() => remove(d)}>Remove</button>
                    </div>
                  </div>
                ))}
              </div>
            )}
          </>
        )}

        {view === "add" && (
          <div className="card">
            <h2 style={{ marginTop: 0 }}>Add a device</h2>
            {downloads.length > 0 && (
              <div className="mut" style={{ marginBottom: 14 }}>
                <b style={{ color: "var(--fg)" }}>Send this to the PC you want to control:</b>
                <div className="row" style={{ marginTop: 8, flexWrap: "wrap", gap: 8 }}>
                  {downloads.map((f) => (
                    <a key={f} className="btn primary" href={server.trim().replace(/\/+$/, "") + "/downloads/" + f} download>
                      Download {f}
                    </a>
                  ))}
                </div>
              </div>
            )}
            <ol className="steps">
              <li><b>On the PC you want to control</b>, run the downloaded installer (unzip it, then run <code>Install.bat</code>) — or install the agent any other way.</li>
              {openRegistration ? <li>That's it — it registers itself with your server automatically and shows up under <b>Devices</b> within a few seconds, with its Device ID shown on its own dashboard (<code>http://127.0.0.1:47820</code> on that PC).</li>
                : <li>Generate a pairing code below, then paste it into <b>Pairing code</b> on that PC's dashboard (<code>http://127.0.0.1:47820</code>) and press <b>Register this device</b>.</li>}
            </ol>
            {openRegistration && <div className="mut" style={{ marginTop: 10 }}>
              Don't see it? Check the Devices tab — it refreshes automatically. If that PC can't reach your
              server on its own (no default server baked into that build), use the one-time pairing code below instead.
            </div>}
            <details key={String(openRegistration)} open={!openRegistration} style={{ marginTop: 14 }}>
              <summary className="mut">{openRegistration ? "Pair with a one-time code instead" : "Pairing code"}</summary>
              <p className="mut" style={{ marginTop: 10 }}>
                Generate a code here, then paste it into that device's dashboard and press <i>Register</i>.
              </p>
              <div className="row">
                <button className="btn primary" onClick={makeCode}>{pairing ? "Generate a new code" : "Generate pairing code"}</button>
              </div>
              {pairing && (
                <>
                  <div className="codebox">
                    <code>{pairing.text}</code>
                    <button className="btn" onClick={() => copy("pair", pairing.text)}>{copied === "pair" ? "Copied ✓" : "Copy"}</button>
                  </div>
                  <div className="mut">{remaining > 0 ? `Valid for ${Math.floor(remaining / 60)}:${String(remaining % 60).padStart(2, "0")}. Works once.` : "This code has expired. Generate a new one."}</div>
                  <details style={{ marginTop: 12 }}>
                    <summary className="mut">Prefer separate fields?</summary>
                    <p className="mut">Server: <code>{server.trim().replace(/\/+$/, "")}</code> <button className="btn sm" onClick={() => copy("srv", server.trim().replace(/\/+$/, ""))}>{copied === "srv" ? "Copied ✓" : "Copy"}</button></p>
                    <p className="mut">One-time code: <code>{pairing.code}</code> <button className="btn sm" onClick={() => copy("code", pairing.code)}>{copied === "code" ? "Copied ✓" : "Copy"}</button></p>
                  </details>
                </>
              )}
            </details>
          </div>
        )}
      </div>
    </>
  );
}

createRoot(document.getElementById("root")!).render(<App />);
