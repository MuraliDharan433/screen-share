import { randomUUID } from "node:crypto";
import type { Audit } from "../store";
import type { Want } from "../signaling/protocol";

export type SessionState = "CONNECTING" | "AWAITING_AUTHORIZATION" | "CONNECTED" | "DISCONNECTING";

export interface Session {
  id: string;
  deviceId: string;
  controllerConnId: string;
  requested: Want;
  controllerLabel: string;
  state: SessionState;
  authDeadline: number;
  expiresAt?: number;
}

export type Target = { kind: "device"; deviceId: string } | { kind: "controller"; connId: string };
export type Result<T = {}> = ({ ok: true } & T) | { ok: false; code: string };

interface Deps {
  now: () => number;
  audit: Audit;
  notify: (to: Target, msg: Record<string, unknown>) => void;
  authorizationTimeoutMs: number;
  maxSessionMs: number;
}

export class SessionManager {
  private sessions = new Map<string, Session>();
  constructor(private d: Deps) {}

  get(id: string) {
    return this.sessions.get(id);
  }
  activeForDevice(deviceId: string) {
    return [...this.sessions.values()].find((s) => s.deviceId === deviceId);
  }

  create(controllerConnId: string, deviceId: string, requested: Want, controllerLabel: string): Result<{ session: Session }> {
    if (this.activeForDevice(deviceId)) return { ok: false, code: "device_busy" };
    const s: Session = {
      id: randomUUID(),
      deviceId,
      controllerConnId,
      requested,
      controllerLabel,
      state: "AWAITING_AUTHORIZATION",
      authDeadline: this.d.now() + this.d.authorizationTimeoutMs,
    };
    this.sessions.set(s.id, s);
    this.d.audit.log("session_requested", { sessionId: s.id, deviceId, requested, controllerLabel });
    this.d.notify({ kind: "device", deviceId }, {
      type: "authorization_request", sessionId: s.id, controllerLabel, requested,
    });
    this.d.notify({ kind: "controller", connId: controllerConnId }, {
      type: "session_state", sessionId: s.id, state: s.state,
    });
    return { ok: true, session: s };
  }

  respond(deviceId: string, sessionId: string, allow: boolean): Result {
    const s = this.sessions.get(sessionId);
    if (!s || s.deviceId !== deviceId) return { ok: false, code: "unknown_session" };
    if (s.state !== "AWAITING_AUTHORIZATION") return { ok: false, code: "bad_state" };
    if (!allow) {
      this.end(s.id, "rejected");
      return { ok: true };
    }
    s.state = "CONNECTED";
    s.expiresAt = this.d.now() + this.d.maxSessionMs;
    this.d.audit.log("session_authorized", { sessionId, deviceId });
    const msg = { type: "session_state", sessionId, state: s.state };
    this.d.notify({ kind: "controller", connId: s.controllerConnId }, msg);
    this.d.notify({ kind: "device", deviceId }, msg);
    return { ok: true };
  }

  end(sessionId: string, reason: string) {
    const s = this.sessions.get(sessionId);
    if (!s) return;
    s.state = "DISCONNECTING";
    this.sessions.delete(sessionId);
    this.d.audit.log("session_ended", { sessionId, deviceId: s.deviceId, reason });
    const msg = { type: "session_ended", sessionId, reason };
    this.d.notify({ kind: "controller", connId: s.controllerConnId }, msg);
    this.d.notify({ kind: "device", deviceId: s.deviceId }, msg);
  }

  endForDevice(deviceId: string, reason: string) {
    for (const s of [...this.sessions.values()]) if (s.deviceId === deviceId) this.end(s.id, reason);
  }
  endForController(connId: string, reason: string) {
    for (const s of [...this.sessions.values()]) if (s.controllerConnId === connId) this.end(s.id, reason);
  }

  /** Returns the session only if `from` is a party to it AND it is CONNECTED. */
  signalTarget(sessionId: string, from: Target): Target | null {
    const s = this.sessions.get(sessionId);
    if (!s || s.state !== "CONNECTED") return null;
    if (from.kind === "controller" && from.connId === s.controllerConnId) return { kind: "device", deviceId: s.deviceId };
    if (from.kind === "device" && from.deviceId === s.deviceId) return { kind: "controller", connId: s.controllerConnId };
    return null;
  }

  /** Authorization timeouts and maximum session duration. */
  sweep() {
    const t = this.d.now();
    for (const s of [...this.sessions.values()]) {
      if (s.state === "AWAITING_AUTHORIZATION" && t >= s.authDeadline) this.end(s.id, "authorization_timeout");
      else if (s.state === "CONNECTED" && s.expiresAt !== undefined && t >= s.expiresAt) this.end(s.id, "session_expired");
    }
  }
}
