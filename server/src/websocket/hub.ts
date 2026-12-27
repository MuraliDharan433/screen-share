import type http from "node:http";
import { randomUUID } from "node:crypto";
import { WebSocket, WebSocketServer, type RawData } from "ws";
import type { ServerConfig } from "../config";
import type { DeviceRegistry } from "../devices/registry";
import type { Audit, Store } from "../store";
import { acceptToken } from "../auth/tokens";
import { RateLimiter } from "../auth/rateLimit";
import { SessionManager, type Target } from "../sessions/manager";
import { parseMsg, ProtocolError, type ClientMsg } from "../signaling/protocol";

interface Conn {
  id: string;
  ws: WebSocket;
  role?: "owner" | "device";
  deviceId?: string;
  version?: string;
  limiter: RateLimiter;
  lastSeen: number;
  timers: NodeJS.Timeout[];
}

/** Native clients send no Origin; browsers must be on our own controller page or the extension. */
function originAllowed(origin: string | undefined, host: string | undefined): boolean {
  if (!origin || origin.startsWith("chrome-extension://")) return true;
  try {
    return new URL(origin).host === host?.toLowerCase();
  } catch {
    return false;
  }
}

export class Hub {
  readonly sessions: SessionManager;
  private wss = new WebSocketServer({ noServer: true, maxPayload: 64 * 1024 });
  private devices = new Map<string, Conn>();
  private controllers = new Map<string, Conn>();
  private sweeper: NodeJS.Timeout;

  constructor(private cfg: ServerConfig, private store: Store, private registry: DeviceRegistry, private audit: Audit) {
    this.sessions = new SessionManager({
      now: Date.now,
      audit,
      notify: (to, msg) => this.sendTo(to, msg),
      authorizationTimeoutMs: cfg.authorizationTimeoutSec * 1000,
      maxSessionMs: cfg.maxSessionSec * 1000,
    });
    this.sweeper = setInterval(() => {
      this.sessions.sweep();
      // Devices ping every 25 s. One that went silent (asleep, off the network) must not stay "Online".
      const limit = Date.now() - (cfg.deviceSilenceMs ?? 70_000);
      for (const c of this.devices.values()) if (c.lastSeen < limit) c.ws.terminate();
    }, cfg.sweepMs);
    this.sweeper.unref();
  }

  isOnline = (deviceId: string) => this.devices.has(deviceId);
  versionOf = (deviceId: string) => this.devices.get(deviceId)?.version;
  inSession = (deviceId: string) => this.sessions.activeForDevice(deviceId)?.state === "CONNECTED";

  attach(server: http.Server) {
    server.on("upgrade", (req, socket, head) => {
      // Reject other websites' origins (cross-site WebSocket hijacking).
      if (req.url !== "/ws" || !originAllowed(req.headers.origin, req.headers.host)) {
        socket.destroy();
        return;
      }
      this.wss.handleUpgrade(req, socket, head, (ws) => this.onConnection(ws));
    });
  }

  /** Immediately cut a device: end sessions and close its socket (used by revocation). */
  disconnectDevice(deviceId: string, reason: string) {
    this.sessions.endForDevice(deviceId, reason);
    const ws = this.devices.get(deviceId)?.ws;
    ws?.close(4003, reason);
    if (ws) setTimeout(() => ws.terminate(), 3000).unref(); // a device that does not answer is cut anyway
  }

  /** Cut every controller page: ends their sessions (used when the owner password changes). */
  disconnectControllers(reason: string) {
    for (const [id, c] of [...this.controllers]) {
      this.sessions.endForController(id, reason);
      c.ws.close(4003, reason);
      setTimeout(() => c.ws.terminate(), 3000).unref();
    }
  }

  close() {
    clearInterval(this.sweeper);
    for (const ws of this.wss.clients) ws.terminate();
    this.wss.close();
  }

  private sendTo(to: Target, msg: Record<string, unknown>) {
    const conn = to.kind === "device" ? this.devices.get(to.deviceId) : this.controllers.get(to.connId);
    if (conn && conn.ws.readyState === WebSocket.OPEN) conn.ws.send(JSON.stringify(msg));
  }

  private reply(c: Conn, msg: Record<string, unknown>) {
    if (c.ws.readyState === WebSocket.OPEN) c.ws.send(JSON.stringify(msg));
  }

  private onConnection(ws: WebSocket) {
    const c: Conn = { id: randomUUID(), ws, limiter: new RateLimiter(200, 10_000), timers: [], lastSeen: Date.now() };
    c.timers.push(setTimeout(() => !c.role && ws.close(4001, "auth_timeout"), 5000));

    ws.on("message", (data: RawData, isBinary: boolean) => {
      c.lastSeen = Date.now();
      if (isBinary) return ws.close(1003, "text_only");
      if (!c.limiter.allow(c.id)) return ws.close(1008, "rate_limited");
      try {
        this.onMessage(c, parseMsg(data.toString()));
      } catch (e) {
        this.reply(c, { type: "error", code: e instanceof ProtocolError ? e.message : "internal_error" });
      }
    });
    ws.on("close", () => this.onClose(c));
    ws.on("error", () => ws.terminate());
  }

  private onClose(c: Conn) {
    c.timers.forEach(clearTimeout);
    if (c.role === "device" && c.deviceId && this.devices.get(c.deviceId) === c) {
      this.devices.delete(c.deviceId);
      this.sessions.endForDevice(c.deviceId, "device_disconnected");
      this.audit.log("device_offline", { deviceId: c.deviceId });
    } else if (c.role === "owner") {
      this.controllers.delete(c.id);
      this.sessions.endForController(c.id, "controller_disconnected");
    }
  }

  private onMessage(c: Conn, m: ClientMsg) {
    if (m.type === "ping") return this.reply(c, { type: "pong" }); // keepalive (also wakes idle hosts)
    if (!c.role) {
      if (m.type !== "auth") return this.reply(c, { type: "error", code: "auth_required" });
      c.version = m.version;
      return this.authenticate(c, m.token);
    }
    const err = (code: string) => this.reply(c, { type: "error", code, requestType: m.type });
    const self: Target = c.role === "device" ? { kind: "device", deviceId: c.deviceId! } : { kind: "controller", connId: c.id };

    switch (m.type) {
      case "auth":
        return err("already_authenticated");
      case "session_request": {
        if (c.role !== "owner") return err("forbidden");
        if (!this.registry.isActive(m.deviceId) || !this.devices.has(m.deviceId)) return err("device_offline");
        const r = this.sessions.create(c.id, m.deviceId, m.want, m.controllerLabel);
        return r.ok ? undefined : err(r.code);
      }
      case "authorization_response": {
        if (c.role !== "device") return err("forbidden");
        const r = this.sessions.respond(c.deviceId!, m.sessionId, m.allow);
        return r.ok ? undefined : err(r.code);
      }
      case "session_end": {
        const s = this.sessions.get(m.sessionId);
        const party = s && (c.role === "device" ? s.deviceId === c.deviceId : s.controllerConnId === c.id);
        if (!party) return err("unknown_session");
        return this.sessions.end(m.sessionId, c.role === "device" ? "ended_by_device" : "ended_by_controller");
      }
      case "signal": {
        const to = this.sessions.signalTarget(m.sessionId, self);
        if (!to) return err("signal_not_allowed");
        return this.sendTo(to, { type: "signal", sessionId: m.sessionId, kind: m.kind, payload: m.payload });
      }
    }
  }

  private authenticate(c: Conn, token: string) {
    const claims = acceptToken(token, this.store);
    if (!claims || (claims.role === "device" && !this.registry.isActive(claims.sub))) {
      this.audit.log("ws_auth_failed");
      this.reply(c, { type: "error", code: "auth_failed" });
      return c.ws.close(4401, "auth_failed");
    }
    c.role = claims.role;
    if (claims.role === "device") {
      c.deviceId = claims.sub;
      const old = this.devices.get(claims.sub);
      this.devices.set(claims.sub, c);
      if (old) old.ws.close(4002, "replaced");
      this.audit.log("device_online", { deviceId: claims.sub, version: c.version });
    } else {
      this.controllers.set(c.id, c);
    }
    // Token expiry also terminates the connection (and any session on it).
    const ms = Math.min(claims.exp - Date.now(), 2 ** 31 - 1);
    c.timers.push(setTimeout(() => c.ws.close(4401, "token_expired"), ms));
    this.reply(c, { type: "auth_ok", role: claims.role, deviceId: c.deviceId });
  }
}
