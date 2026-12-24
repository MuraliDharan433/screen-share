import { createHmac } from "node:crypto";
import type { ServerConfig } from "./config";

export interface IceServer {
  urls: string[];
  username?: string;
  credential?: string;
}

/**
 * STUN/TURN servers for WebRTC. TURN credentials use the coturn "REST API" scheme:
 * username = "<expiry-unix-seconds>:<label>", credential = base64(HMAC-SHA1(secret, username)).
 * They expire, and the shared secret never leaves the server.
 */
export function buildIceServers(cfg: ServerConfig, label: string, now = Date.now(), ttlSec = 3600): IceServer[] {
  const out: IceServer[] = [];
  if (cfg.stunUrls?.length) out.push({ urls: cfg.stunUrls });
  if (cfg.turnUrls?.length && cfg.turnSecret) {
    const username = `${Math.floor(now / 1000) + ttlSec}:${label}`;
    const credential = createHmac("sha1", cfg.turnSecret).update(username).digest("base64");
    out.push({ urls: cfg.turnUrls, username, credential });
  } else if (cfg.turnUrls?.length && cfg.turnUsername && cfg.turnCredential) {
    out.push({ urls: cfg.turnUrls, username: cfg.turnUsername, credential: cfg.turnCredential });
  }
  return out;
}
