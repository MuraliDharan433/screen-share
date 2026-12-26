import { join } from "node:path";

export interface ServerConfig {
  host: string;
  port: number;
  dataDir: string;
  tlsCert?: string;
  tlsKey?: string;
  /** Only used the first time, to set the owner password. Never stored in plaintext. */
  ownerPassword?: string;
  accessTokenTtlSec: number;
  authorizationTimeoutSec: number;
  maxSessionSec: number;
  sweepMs: number;
  /** A device silent for this long is dropped (default 70 s; it pings every 25 s). */
  deviceSilenceMs?: number;
  /** Behind a TLS-terminating reverse proxy (Caddy, Fly, Render...): allow non-loopback without own TLS. */
  trustProxy?: boolean;
  /** Let agents register with no pairing code. Default: only when not internet-facing (no trustProxy). */
  openRegistration?: boolean;
  /** WebRTC NAT traversal handed to controllers and agents via GET /ice. */
  stunUrls?: string[];
  turnUrls?: string[];
  turnSecret?: string;
  /** Static TURN credentials, for hosted TURN services that don't use the coturn shared-secret scheme. */
  turnUsername?: string;
  turnCredential?: string;
  /** Number of trusted reverse-proxy hops in front of the server (client IP = Nth address from the right). */
  proxyHops?: number;
  /** MongoDB connection string (e.g. free Atlas M0). When set, data lives in MongoDB instead of local files. */
  mongoUri?: string;
  mongoDb?: string;
  /** Secret used to sign tokens (PRC_TOKEN_KEY, >= 32 chars). Keeps the key out of the database. */
  tokenKey?: string;
}

const list = (v?: string) => (v ?? "").split(",").map((x) => x.trim()).filter(Boolean);

const LOOPBACK = new Set(["127.0.0.1", "localhost", "::1"]);

export function loadConfig(env: NodeJS.ProcessEnv = process.env): ServerConfig {
  const trustProxy = env.PRC_TRUST_PROXY === "1";
  const cfg: ServerConfig = {
    host: env.PRC_HOST ?? (trustProxy ? "0.0.0.0" : "127.0.0.1"),
    port: Number(env.PRC_PORT ?? env.PORT ?? 8443),
    dataDir: env.PRC_DATA_DIR ?? join(process.cwd(), "data"),
    tlsCert: env.PRC_TLS_CERT,
    tlsKey: env.PRC_TLS_KEY,
    ownerPassword: env.PRC_OWNER_PASSWORD,
    accessTokenTtlSec: Number(env.PRC_TOKEN_TTL_SEC ?? 12 * 60 * 60),
    authorizationTimeoutSec: 60,
    maxSessionSec: 4 * 60 * 60,
    sweepMs: 1000,
    trustProxy,
    openRegistration: env.PRC_OPEN_REGISTRATION ? env.PRC_OPEN_REGISTRATION === "1" : !trustProxy,
    stunUrls: list(env.PRC_STUN_URLS),
    turnUrls: list(env.PRC_TURN_URLS),
    turnSecret: env.PRC_TURN_SECRET,
    turnUsername: env.PRC_TURN_USERNAME,
    turnCredential: env.PRC_TURN_CREDENTIAL,
    mongoUri: env.PRC_MONGODB_URI,
    mongoDb: env.PRC_MONGODB_DB ?? "prc",
    tokenKey: env.PRC_TOKEN_KEY,
    proxyHops: Math.max(1, Number(env.PRC_PROXY_HOPS ?? 1) || 1),
  };
  validateConfig(cfg);
  return cfg;
}

export function validateConfig(cfg: ServerConfig): void {
  if (!LOOPBACK.has(cfg.host) && !(cfg.tlsCert && cfg.tlsKey) && !cfg.trustProxy) {
    throw new Error("Refusing to listen on a non-loopback address without TLS (set PRC_TLS_CERT and PRC_TLS_KEY, or PRC_TRUST_PROXY=1 behind an HTTPS proxy).");
  }
  if (cfg.tokenKey !== undefined && cfg.tokenKey.length < 32) {
    throw new Error("PRC_TOKEN_KEY must be at least 32 characters.");
  }
  const staticCreds = !!(cfg.turnUsername && cfg.turnCredential);
  if (cfg.turnUrls?.length && !cfg.turnSecret && !staticCreds) {
    throw new Error("PRC_TURN_URLS requires PRC_TURN_SECRET (coturn) or PRC_TURN_USERNAME + PRC_TURN_CREDENTIAL (hosted TURN).");
  }
}
