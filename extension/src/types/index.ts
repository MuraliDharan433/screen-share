export type SessionState =
  | "OFFLINE" | "ONLINE" | "CONNECTING" | "AWAITING_AUTHORIZATION"
  | "CONNECTED" | "DISCONNECTING" | "ERROR";

export interface DeviceStatus {
  deviceId: string;
  deviceName: string;
  status: SessionState;
  registered: boolean;
  agentVersion: string;
}

/** Result of a popup -> background request. */
export interface AgentInfo {
  detected: boolean;
  linked: boolean; // native messaging port open
  status?: DeviceStatus;
  daemonRunning?: boolean;
  error?: string;
}

export type PopupRequest =
  | { type: "agent/status" }
  | { type: "agent/connect" }
  | { type: "agent/disconnect" };
