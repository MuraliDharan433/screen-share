// Controller logic: server REST + WebSocket signaling + WebRTC. Served by the private server itself
// as a plain web page — no browser extension required. Screen capture and input injection are done
// by the native agent, never by this page.

export type UiState =
  | "OFFLINE" | "ONLINE" | "CONNECTING" | "AWAITING_AUTHORIZATION"
  | "CONNECTED" | "DISCONNECTING" | "ERROR";

export interface DeviceRow {
  deviceId: string;
  name: string;
  online: boolean;
  inSession: boolean;
  /** Undefined when offline or older than 0.5.0. */
  version?: string;
  revoked: boolean;
}

export interface Want {
  screen: boolean;
  audio: boolean;
  microphone: boolean;
  keyboard: boolean;
  mouse: boolean;
}

export interface DisplayInfo {
  displays: { index: number; width: number; height: number }[];
  selected: number;
  width: number;
  height: number;
}

export type AudioSource = "system" | "microphone";

export interface SessionEvents {
  onState(state: UiState, detail?: string): void;
  onLog(line: string): void;
  onChannel(open: boolean): void;
  onFrame(bitmap: ImageBitmap): void;
  onDisplay(info: DisplayInfo): void;
  onGrants(g: Want): void;
  /** true while an unattended session waits for the PIN */
  onLocked(locked: boolean): void;
  /** control-channel round-trip time in ms */
  onRtt(ms: number): void;
  onAudioStatus(source: AudioSource, status: string, message: string): void;
}

const norm = (server: string) => server.trim().replace(/\/+$/, "");

export function wsUrl(server: string): string {
  const s = norm(server);
  if (s.startsWith("https://")) return "wss://" + s.slice(8) + "/ws";
  if (s.startsWith("http://")) return "ws://" + s.slice(7) + "/ws";
  throw new Error("Server URL must start with http:// or https://");
}

/** Thrown when the server rejects our token (expired or invalid). */
export class AuthError extends Error {
  constructor() {
    super("Your session expired. Please log in again.");
  }
}

async function api(server: string, path: string, init: { method?: string; body?: string; token?: string } = {}) {
  const r = await fetch(norm(server) + path, {
    method: init.method ?? "GET",
    headers: {
      "Content-Type": "application/json",
      ...(init.token ? { Authorization: "Bearer " + init.token } : {}),
    },
    body: init.body,
  });
  const body = await r.json().catch(() => ({}));
  if (r.status === 401 && init.token) throw new AuthError();
  if (!r.ok) throw new Error(body.error ?? "HTTP " + r.status);
  return body;
}

export async function login(server: string, password: string): Promise<{ token: string; expiresIn: number }> {
  const r = await api(server, "/auth/login", { method: "POST", body: JSON.stringify({ password }) });
  return { token: r.token, expiresIn: r.expiresIn };
}

/** Changes the owner password; every signed-in page, this one included, has to sign in again. */
export async function changePassword(server: string, token: string, current: string, next: string): Promise<void> {
  await api(server, "/auth/password", { method: "POST", body: JSON.stringify({ current, next }), token });
}

/** One-time code (valid 10 minutes) that lets a new device register itself. */
export async function createEnrollCode(server: string, token: string): Promise<string> {
  return (await api(server, "/devices/enroll", { method: "POST", body: "{}", token })).code;
}

/** Link to a setup file that pairs one PC with this server by itself (valid 24 hours, works once). */
export async function createSetupLink(server: string, token: string): Promise<{ url: string; expiresIn: number }> {
  const r = await api(server, "/devices/setup-file", { method: "POST", body: "{}", token });
  return { url: norm(server) + r.path, expiresIn: r.expiresIn };
}

export async function revokeDevice(server: string, token: string, deviceId: string): Promise<void> {
  await api(server, `/devices/${deviceId}/revoke`, { method: "POST", body: "{}", token });
}

/** Undo a removal; the device reconnects by itself within about 30 seconds. */
export async function restoreDevice(server: string, token: string, deviceId: string): Promise<void> {
  await api(server, `/devices/${deviceId}/restore`, { method: "POST", body: "{}", token });
}

/** A single string to paste into the agent's dashboard: server URL + one-time code. */
export function pairingString(server: string, code: string): string {
  const json = JSON.stringify({ s: norm(server), c: code });
  return "PRC1." + btoa(json).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

export async function listDevices(server: string, token: string): Promise<DeviceRow[]> {
  return (await api(server, "/devices", { token })).devices;
}

/** Reassembles JPEG frames from chunks: [frameId u32 LE][index u16 LE][count u16 LE][payload]. */
export class FrameAssembler {
  private frames = new Map<number, { total: number; parts: Uint8Array[]; got: number }>();

  /** Returns the complete JPEG when the last chunk of a frame arrives, otherwise null. */
  push(buf: ArrayBuffer): Uint8Array | null {
    if (buf.byteLength < 8) return null;
    const dv = new DataView(buf);
    const id = dv.getUint32(0, true);
    const idx = dv.getUint16(4, true);
    const total = dv.getUint16(6, true);
    if (total === 0 || idx >= total) return null;
    let f = this.frames.get(id);
    if (!f) {
      f = { total, parts: new Array(total), got: 0 };
      this.frames.set(id, f);
      if (this.frames.size > 4) this.frames.delete(this.frames.keys().next().value as number);
    }
    if (!f.parts[idx]) {
      f.parts[idx] = new Uint8Array(buf, 8);
      f.got++;
    }
    if (f.got < f.total) return null;
    this.frames.delete(id);
    for (const k of [...this.frames.keys()]) if (k !== id && ((id - k) | 0) > 0) this.frames.delete(k); // older partials
    const out = new Uint8Array(f.parts.reduce((n, p) => n + p.length, 0));
    let o = 0;
    for (const p of f.parts) {
      out.set(p, o);
      o += p.length;
    }
    return out;
  }
}

/** Plays 24 kHz mono s16le PCM chunks with small, bounded latency. */
class AudioPlayer {
  private ctx: AudioContext | null = null;
  private gain: GainNode | null = null;
  private next = 0;
  private muted = false;

  prime() {
    if (!this.ctx) {
      this.ctx = new AudioContext({ sampleRate: 24000 });
      this.gain = this.ctx.createGain();
      this.gain.connect(this.ctx.destination);
    }
    if (this.ctx.state === "suspended") void this.ctx.resume();
  }

  setMuted(m: boolean) {
    this.muted = m;
    if (this.gain) this.gain.gain.value = m ? 0 : 1;
  }

  play(buf: ArrayBuffer) {
    if (this.muted || !this.ctx || !this.gain) return;
    const i16 = new Int16Array(buf, 0, Math.floor(buf.byteLength / 2));
    const ab = this.ctx.createBuffer(1, i16.length, 24000);
    const ch = ab.getChannelData(0);
    for (let i = 0; i < i16.length; i++) ch[i] = i16[i] / 32768;
    const src = this.ctx.createBufferSource();
    src.buffer = ab;
    src.connect(this.gain);
    const now = this.ctx.currentTime;
    if (this.next < now + 0.02 || this.next > now + 0.6) this.next = now + 0.08;
    src.start(this.next);
    this.next += ab.duration;
  }

  close() {
    void this.ctx?.close();
    this.ctx = null;
    this.gain = null;
  }
}

export class RemoteSession {
  private ws: WebSocket | null = null;
  private pc: RTCPeerConnection | null = null;
  private control: RTCDataChannel | null = null;
  private sessionId: string | null = null;
  private queued: RTCIceCandidateInit[] = [];
  private remoteSet = false;
  private finished = false;
  private pingTimer: number | null = null;
  private pingSentAt = 0;
  private assembler = new FrameAssembler();
  private decoding = false;
  private nextJpeg: Uint8Array | null = null;
  private players: Record<AudioSource, AudioPlayer> = { system: new AudioPlayer(), microphone: new AudioPlayer() };

  constructor(private server: string, private token: string, private ev: SessionEvents) {}

  /** Call from a click handler so audio playback is allowed by the browser. */
  start(deviceId: string, want: Want) {
    this.players.system.prime();
    this.players.microphone.prime();
    this.ev.onState("CONNECTING");
    const ws = new WebSocket(wsUrl(this.server));
    this.ws = ws;
    ws.onopen = () => ws.send(JSON.stringify({ type: "auth", token: this.token }));
    ws.onmessage = (e) => this.onMessage(JSON.parse(e.data), deviceId, want);
    ws.onerror = () => this.finish("ERROR", "WebSocket error");
    ws.onclose = (e) => this.finish("ONLINE", "Server connection closed (" + e.code + ")");
  }

  setMuted(source: AudioSource, muted: boolean) {
    this.players[source].setMuted(muted);
  }

  /** Send an input command (mouse_*, key_*, text_input) or other control message. */
  sendControl(msg: Record<string, unknown>) {
    if (this.control?.readyState === "open") this.control.send(JSON.stringify(msg));
  }

  /** Unattended sessions: send the PIN over the encrypted WebRTC channel (never via the server). */
  unlock(pin: string) {
    this.sendControl({ type: "unlock", pin });
  }

  /** Immediate termination: tell the server, close WebRTC, close the socket. */
  end() {
    if (this.finished) return;
    this.ev.onState("DISCONNECTING");
    if (this.sessionId) this.send({ type: "session_end", sessionId: this.sessionId });
    this.finish("ONLINE", "Disconnected");
  }

  private send(o: unknown) {
    if (this.ws?.readyState === WebSocket.OPEN) this.ws.send(JSON.stringify(o));
  }

  private finish(state: UiState, detail: string) {
    if (this.finished) return;
    this.finished = true;
    if (this.pingTimer !== null) window.clearInterval(this.pingTimer);
    this.pingTimer = null;
    this.pc?.close(); // closes every data channel
    this.pc = null;
    this.control = null;
    this.players.system.close();
    this.players.microphone.close();
    this.ev.onChannel(false);
    const ws = this.ws;
    this.ws = null;
    if (ws && ws.readyState <= WebSocket.OPEN) ws.close();
    this.ev.onState(state, detail);
  }

  private onMessage(m: any, deviceId: string, want: Want) {
    switch (m.type) {
      case "auth_ok":
        this.send({ type: "session_request", deviceId, want, controllerLabel: "Web controller" });
        break;
      case "session_state":
        this.sessionId = m.sessionId;
        if (m.state === "AWAITING_AUTHORIZATION") this.ev.onState("AWAITING_AUTHORIZATION", "Waiting for approval on the device…");
        if (m.state === "CONNECTED") {
          this.ev.onState("CONNECTED", "Authorized");
          this.beginRtc().catch((e) => this.finish("ERROR", String(e)));
        }
        break;
      case "session_ended":
        this.finish("ONLINE", "Session ended: " + m.reason);
        break;
      case "signal":
        this.onSignal(m).catch((e) => this.ev.onLog("signal error: " + e));
        break;
      case "error":
        this.finish("ERROR", m.code);
        break;
    }
  }

  private async beginRtc() {
    // STUN/TURN from the server (empty on a plain LAN setup). Needed to connect across networks.
    let iceServers: RTCIceServer[] = [];
    try {
      iceServers = (await api(this.server, "/ice", { token: this.token })).iceServers ?? [];
    } catch {
      this.ev.onLog("Could not fetch ICE servers; using direct connections only");
    }
    const pc = new RTCPeerConnection({ iceServers });
    this.pc = pc;
    pc.onicecandidate = (e) => {
      if (e.candidate && this.sessionId) {
        this.send({ type: "signal", sessionId: this.sessionId, kind: "ice", payload: e.candidate.toJSON() });
      }
    };
    pc.onconnectionstatechange = () => this.ev.onLog("WebRTC: " + pc.connectionState);

    const control = pc.createDataChannel("control");
    this.control = control;
    control.onopen = () => {
      this.ev.onChannel(true);
      const ping = () => {
        this.pingSentAt = performance.now();
        this.sendControl({ type: "ping" });
      };
      ping();
      this.pingTimer = window.setInterval(ping, 2000);
    };
    control.onclose = () => this.ev.onChannel(false);
    control.onmessage = (e) => {
      if (typeof e.data !== "string") return;
      if (e.data === "pong") return;
      let m: any;
      try { m = JSON.parse(e.data); } catch { return; }
      if (m.type === "pong") this.ev.onRtt(Math.round(performance.now() - this.pingSentAt));
      else if (m.type === "grants") {
        this.ev.onGrants(m.grants);
        this.ev.onLocked(!!m.locked);
      } else if (m.type === "unlocked") this.ev.onLocked(false);
      else if (m.type === "error") this.ev.onLog("agent: " + m.code + (m.message ? " — " + m.message : ""));
    };

    const screen = pc.createDataChannel("screen");
    screen.binaryType = "arraybuffer";
    screen.onmessage = (e) => {
      if (typeof e.data === "string") {
        const m = JSON.parse(e.data);
        if (m.type === "display_info") this.ev.onDisplay(m);
        else if (m.type === "error") this.ev.onLog("screen: " + (m.message ?? m.code));
        return;
      }
      const jpeg = this.assembler.push(e.data as ArrayBuffer);
      if (jpeg) {
        this.nextJpeg = jpeg; // only the newest frame is worth decoding
        if (!this.decoding) void this.decodeFrames();
      }
    };

    for (const [label, source] of [["audio_system", "system"], ["audio_mic", "microphone"]] as const) {
      const ch = pc.createDataChannel(label);
      ch.binaryType = "arraybuffer";
      ch.onmessage = (e) => {
        if (typeof e.data === "string") {
          const m = JSON.parse(e.data);
          if (m.type === "audio_status") this.ev.onAudioStatus(source, m.status, m.message ?? "");
        } else {
          this.players[source].play(e.data as ArrayBuffer);
        }
      };
    }

    await pc.setLocalDescription(await pc.createOffer());
    const d = pc.localDescription!;
    this.send({ type: "signal", sessionId: this.sessionId, kind: "offer", payload: { type: d.type, sdp: d.sdp } });
  }

  private async decodeFrames() {
    this.decoding = true;
    while (this.nextJpeg) {
      const jpeg = this.nextJpeg;
      this.nextJpeg = null;
      try {
        this.ev.onFrame(await createImageBitmap(new Blob([jpeg as unknown as BlobPart], { type: "image/jpeg" })));
      } catch { /* skip a corrupt frame */ }
    }
    this.decoding = false;
  }

  private async onSignal(m: any) {
    const pc = this.pc;
    if (!pc) return;
    if (m.kind === "answer") {
      await pc.setRemoteDescription({ type: "answer", sdp: m.payload.sdp });
      this.remoteSet = true;
      for (const c of this.queued.splice(0)) await pc.addIceCandidate(c);
    } else if (m.kind === "ice") {
      if (this.remoteSet) await pc.addIceCandidate(m.payload);
      else this.queued.push(m.payload); // candidates can arrive before the answer
    }
  }
}

/** Map a DOM KeyboardEvent to an agent key name, or null if it should be ignored. */
export function keyName(e: { key: string }): string | null {
  const named: Record<string, string> = {
    Enter: "ENTER", Tab: "TAB", Escape: "ESCAPE", Backspace: "BACKSPACE", Delete: "DELETE", " ": "SPACE",
    ArrowUp: "UP", ArrowDown: "DOWN", ArrowLeft: "LEFT", ArrowRight: "RIGHT", Home: "HOME", End: "END",
    PageUp: "PAGEUP", PageDown: "PAGEDOWN", Shift: "SHIFT", Control: "CONTROL", Alt: "ALT", Meta: "META",
  };
  if (named[e.key]) return named[e.key];
  if (/^F([1-9]|1[0-2])$/.test(e.key)) return e.key;
  return e.key.length === 1 ? e.key : null;
}
