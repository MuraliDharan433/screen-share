import type { AgentInfo, PopupRequest } from "../types";

const HOST = "com.easyremoteconnect.agent";
const TIMEOUT_MS = 3000;

let port: chrome.runtime.Port | null = null;
let nextId = 1;
const pending = new Map<number, { resolve: (m: any) => void; reject: (e: Error) => void; timer: number }>();

function failAll(msg: string) {
  for (const p of pending.values()) {
    clearTimeout(p.timer);
    p.reject(new Error(msg));
  }
  pending.clear();
}

function open(): chrome.runtime.Port {
  if (port) return port;
  const p = chrome.runtime.connectNative(HOST);
  p.onMessage.addListener((m) => {
    const w = pending.get(m?.id);
    if (w) {
      clearTimeout(w.timer);
      pending.delete(m.id);
      w.resolve(m);
    }
  });
  p.onDisconnect.addListener(() => {
    const msg = chrome.runtime.lastError?.message ?? "Native host disconnected";
    port = null;
    failAll(msg);
  });
  port = p;
  return p;
}

function request(msg: { type: string }): Promise<any> {
  return new Promise((resolve, reject) => {
    const id = nextId++;
    const timer = setTimeout(() => {
      pending.delete(id);
      reject(new Error("Agent did not respond"));
    }, TIMEOUT_MS) as unknown as number;
    pending.set(id, { resolve, reject, timer });
    try {
      open().postMessage({ ...msg, id });
    } catch (e) {
      clearTimeout(timer);
      pending.delete(id);
      reject(e as Error);
    }
  });
}

function closeLink() {
  port?.disconnect();
  port = null;
}

async function info(): Promise<AgentInfo> {
  try {
    const r = await request({ type: "get_status" });
    return { detected: true, linked: true, status: r.status, daemonRunning: r.daemonRunning };
  } catch (e) {
    port?.disconnect();
    port = null;
    return { detected: false, linked: false, error: (e as Error).message };
  }
}

chrome.runtime.onMessage.addListener((req: PopupRequest, _sender, send) => {
  (async () => {
    if (req.type === "agent/disconnect") {
      port?.disconnect();
      port = null;
      failAll("Disconnected");
      send({ detected: true, linked: false } satisfies AgentInfo);
    } else if (req.type === "agent/connect" || req.type === "agent/status") {
      if (req.type === "agent/status" && !port) {
        // Passive refresh while unlinked: probe once, then close if user didn't link.
        const i = await info();
        closeLink();
        send({ ...i, linked: false });
      } else {
        send(await info());
      }
    }
  })();
  return true; // async response
});
