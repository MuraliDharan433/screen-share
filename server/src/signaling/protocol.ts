import { isUuid } from "../devices/registry";

export interface Want {
  screen: boolean;
  audio: boolean;
  microphone: boolean;
  keyboard: boolean;
  mouse: boolean;
}

export type ClientMsg =
  | { type: "ping" }
  | { type: "auth"; token: string; version?: string }
  | { type: "session_request"; deviceId: string; want: Want; controllerLabel: string }
  | { type: "authorization_response"; sessionId: string; allow: boolean }
  | { type: "session_end"; sessionId: string }
  | { type: "signal"; sessionId: string; kind: "offer" | "answer" | "ice"; payload: Record<string, unknown> };

export class ProtocolError extends Error {}

const isObj = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);

export function parseMsg(raw: string): ClientMsg {
  let m: unknown;
  try {
    m = JSON.parse(raw);
  } catch {
    throw new ProtocolError("invalid_json");
  }
  if (!isObj(m) || typeof m.type !== "string") throw new ProtocolError("invalid_message");
  switch (m.type) {
    case "ping":
      return { type: "ping" };
    case "auth":
      if (typeof m.token !== "string") break;
      return { type: "auth", token: m.token, version: typeof m.version === "string" ? m.version.slice(0, 16) : undefined };
    case "session_request": {
      if (!isUuid(m.deviceId) || !isObj(m.want)) break;
      const w = m.want;
      const want: Want = { screen: w.screen === true, audio: w.audio === true, microphone: w.microphone === true, keyboard: w.keyboard === true, mouse: w.mouse === true };
      if (!(want.screen || want.audio || want.microphone || want.keyboard || want.mouse)) break;
      const label = typeof m.controllerLabel === "string" ? m.controllerLabel.slice(0, 64) : "Controller";
      return { type: "session_request", deviceId: m.deviceId, want, controllerLabel: label };
    }
    case "authorization_response":
      if (!isUuid(m.sessionId) || typeof m.allow !== "boolean") break;
      return { type: "authorization_response", sessionId: m.sessionId, allow: m.allow };
    case "session_end":
      if (!isUuid(m.sessionId)) break;
      return { type: "session_end", sessionId: m.sessionId };
    case "signal":
      if (!isUuid(m.sessionId) || !isObj(m.payload)) break;
      if (m.kind !== "offer" && m.kind !== "answer" && m.kind !== "ice") break;
      return { type: "signal", sessionId: m.sessionId, kind: m.kind, payload: m.payload };
  }
  throw new ProtocolError("invalid_message");
}
