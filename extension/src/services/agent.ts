import type { AgentInfo, PopupRequest } from "../types";

export function agentRequest(req: PopupRequest): Promise<AgentInfo> {
  return chrome.runtime.sendMessage(req);
}
