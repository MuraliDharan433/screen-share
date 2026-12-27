import http from "node:http";
import https from "node:https";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { randomBytes } from "node:crypto";
import { extname, join, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import type { AddressInfo } from "node:net";
import { validateConfig, type ServerConfig } from "./config";
import { Audit, FilePersistence, Store, type Persistence } from "./store";
import { hashPassword, verifyPassword } from "./auth/password";
import { acceptToken, signToken } from "./auth/tokens";
import { RateLimiter } from "./auth/rateLimit";
import { DeviceRegistry, HttpError, isUuid, SETUP_TTL_MS } from "./devices/registry";
import { Hub } from "./websocket/hub";
import { buildIceServers } from "./ice";

const MAX_BODY = 16 * 1024;
const MIN_PASSWORD = 10; // same as set-password.ts

// The controller web page (webapp/, built by `npm run build` there into server/public) — served
// directly, no browser extension needed. Falls back to index.html for any path with no file
// extension so the single-page app's own routing (none yet, but future-proof) still works.
const PUBLIC_DIR = resolve(fileURLToPath(new URL("../public", import.meta.url)));
const MIME: Record<string, string> = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".json": "application/json; charset=utf-8",
  ".svg": "image/svg+xml",
  ".png": "image/png",
  ".ico": "image/x-icon",
  ".woff2": "font/woff2",
  ".zip": "application/zip",
};

// Installer packages (server/downloads/, not touched by the webapp build) — the controller links to
// these so a new device's installer can be fetched straight from the server, no separate file sharing.
const DOWNLOADS_DIR = resolve(fileURLToPath(new URL("../downloads", import.meta.url)));
const FILENAME = /^[a-zA-Z0-9][a-zA-Z0-9._-]*$/;
// One-click setup: the same installer under a name that tells it the server and its one-time code
// (<installer>_<host>_<code>.exe). See agent/src/setup.rs.
const INTERNET_SETUP = /^EasyRemoteConnect-Internet-Setup-[0-9.]+\.exe$/;
const ONE_CLICK = /^(EasyRemoteConnect-Internet-Setup-[0-9.]+)_[a-z0-9.-]+_[0-9a-f]{48}\.exe$/;
const PUBLIC_HOST = /^[a-z0-9-]+(\.[a-z0-9-]+)+$/;

function serveDownload(req: http.IncomingMessage, res: http.ServerResponse, path: string): boolean {
  if (req.method !== "GET" && req.method !== "HEAD") return false;
  const name = path.slice("/downloads/".length);
  if (!FILENAME.test(name)) return false;
  const full = join(DOWNLOADS_DIR, name.replace(ONE_CLICK, "$1.exe"));
  if (!existsSync(full)) return false;
  const type = MIME[extname(full).toLowerCase()] ?? "application/octet-stream";
  const data = readFileSync(full);
  res.writeHead(200, {
    "Content-Type": type,
    "Content-Length": data.length,
    "Content-Disposition": `attachment; filename="${name}"`,
    "Cache-Control": "no-cache",
  });
  res.end(req.method === "HEAD" ? undefined : data);
  return true;
}

function serveStatic(req: http.IncomingMessage, res: http.ServerResponse, path: string): boolean {
  if (req.method !== "GET" && req.method !== "HEAD") return false;
  const rel = path === "/" ? "index.html" : path.slice(1);
  let full = resolve(join(PUBLIC_DIR, rel));
  if (full !== PUBLIC_DIR && !full.startsWith(PUBLIC_DIR + sep)) return false; // no path traversal
  if (!existsSync(full) || !/\.[a-z0-9]+$/i.test(full)) full = join(PUBLIC_DIR, "index.html"); // SPA fallback
  if (!existsSync(full)) return false; // webapp not built yet
  const type = MIME[extname(full).toLowerCase()] ?? "application/octet-stream";
  const data = readFileSync(full);
  res.writeHead(200, { "Content-Type": type, "Content-Length": data.length, "Cache-Control": "no-cache" });
  res.end(req.method === "HEAD" ? undefined : data);
  return true;
}

async function readJson(req: http.IncomingMessage): Promise<Record<string, unknown>> {
  const chunks: Buffer[] = [];
  let size = 0;
  for await (const c of req) {
    size += (c as Buffer).length;
    if (size > MAX_BODY) throw new HttpError(413, "body_too_large");
    chunks.push(c as Buffer);
  }
  try {
    const v = JSON.parse(Buffer.concat(chunks).toString("utf8") || "{}");
    if (typeof v !== "object" || v === null || Array.isArray(v)) throw 0;
    return v as Record<string, unknown>;
  } catch {
    throw new HttpError(400, "invalid_json");
  }
}

function send(res: http.ServerResponse, status: number, body: unknown) {
  const data = JSON.stringify(body);
  res.writeHead(status, { "Content-Type": "application/json", "Content-Length": Buffer.byteLength(data), "Cache-Control": "no-store" });
  res.end(data);
}

export async function createApp(cfg: ServerConfig, persistenceOverride?: Persistence) {
  validateConfig(cfg);
  let persistence: Persistence;
  if (persistenceOverride) persistence = persistenceOverride;
  else if (cfg.mongoUri) persistence = await (await import("./mongo")).MongoPersistence.connect(cfg.mongoUri, cfg.mongoDb);
  else persistence = new FilePersistence(cfg.dataDir);
  const store = await Store.open(persistence, cfg.tokenKey);
  const audit = new Audit(persistence);
  const registry = new DeviceRegistry(store, audit);

  let generatedOwnerPassword: string | undefined;
  if (!store.ownerHash) {
    const pw = cfg.ownerPassword ?? (generatedOwnerPassword = randomBytes(18).toString("base64url"));
    await store.setOwnerHash(hashPassword(pw));
    audit.log("owner_password_initialised");
  }

  const hub = new Hub(cfg, store, registry, audit);
  const loginLimiter = new RateLimiter(5, 60_000);
  // Separate, so a refused device cannot use up the owner's sign-in attempts (device secrets are 256-bit random).
  const deviceLimiter = new RateLimiter(30, 60_000);
  const apiLimiter = new RateLimiter(30, 60_000);
  const openRegistration = cfg.openRegistration ?? !cfg.trustProxy;
  const ttlMs = cfg.accessTokenTtlSec * 1000;

  const authClaims = (req: http.IncomingMessage) => {
    const h = req.headers.authorization ?? "";
    const c = h.startsWith("Bearer ") ? acceptToken(h.slice(7), store) : null;
    if (!c) throw new HttpError(401, "unauthorized");
    return c;
  };
  const requireOwner = (req: http.IncomingMessage) => {
    if (authClaims(req).role !== "owner") throw new HttpError(401, "unauthorized");
  };
  // Behind a trusted proxy the socket address is the proxy's; use the address it appended to X-Forwarded-For.
  const clientIp = (req: http.IncomingMessage) => {
    if (cfg.trustProxy) {
      const xff = String(req.headers["x-forwarded-for"] ?? "").split(",").map((x) => x.trim()).filter(Boolean);
      const hops = cfg.proxyHops ?? 1;
      if (xff.length >= hops) return xff[xff.length - hops];
    }
    return req.socket.remoteAddress ?? "?";
  };
  const limit = (l: RateLimiter, req: http.IncomingMessage) => {
    if (!l.allow(clientIp(req))) throw new HttpError(429, "rate_limited");
  };

  async function route(req: http.IncomingMessage, res: http.ServerResponse) {
    const path = new URL(req.url ?? "/", "http://localhost").pathname;
    const m = req.method;

    if (m === "GET" && path === "/health") return send(res, 200, { ok: true });

    // Installer packages available to hand to a new device — no login needed, same as handing
    // someone a download link. The files themselves are harmless (no secrets); only running them
    // against *your* server and approving a session locally grants anything.
    if (m === "GET" && path === "/downloads") {
      const files = existsSync(DOWNLOADS_DIR) ? readdirSync(DOWNLOADS_DIR).filter((n) => FILENAME.test(n)) : [];
      return send(res, 200, { files, openRegistration });
    }
    if (path.startsWith("/downloads/")) {
      if (serveDownload(req, res, path)) return;
      throw new HttpError(404, "not_found"); // an honest 404, not the SPA fallback below
    }

    if (m === "POST" && path === "/auth/login") {
      limit(loginLimiter, req);
      const b = await readJson(req);
      if (typeof b.password !== "string" || !verifyPassword(b.password, store.ownerHash!)) {
        audit.log("login_failed");
        throw new HttpError(401, "invalid_credentials");
      }
      const token = signToken({ sub: "owner", role: "owner", exp: Date.now() + ttlMs, pw: store.ownerTag }, store.tokenKey);
      audit.log("login_ok");
      return send(res, 200, { token, expiresIn: cfg.accessTokenTtlSec });
    }

    if (m === "POST" && path === "/auth/password") {
      requireOwner(req);
      limit(loginLimiter, req); // guesses at the current password count as sign-in attempts
      const b = await readJson(req);
      if (typeof b.current !== "string" || !verifyPassword(b.current, store.ownerHash!)) {
        audit.log("password_change_failed");
        throw new HttpError(403, "wrong_password");
      }
      if (typeof b.next !== "string" || b.next.length < MIN_PASSWORD) throw new HttpError(400, "password_too_short");
      if (b.next === b.current) throw new HttpError(400, "same_password");
      await store.setOwnerHash(hashPassword(b.next));
      hub.disconnectControllers("password_changed");
      audit.log("owner_password_changed");
      return send(res, 200, { ok: true });
    }

    if (m === "POST" && path === "/devices/enroll") {
      requireOwner(req);
      return send(res, 200, { code: registry.createEnrollCode(), expiresIn: 600 });
    }

    if (m === "POST" && path === "/devices/setup-file") {
      requireOwner(req);
      const host = String(req.headers.host ?? "").toLowerCase();
      const installer = existsSync(DOWNLOADS_DIR) ? readdirSync(DOWNLOADS_DIR).filter((n) => INTERNET_SETUP.test(n)).sort().pop() : undefined;
      // Only for a server with a public HTTPS name; the LAN setup file already registers by itself.
      if (!cfg.trustProxy || !PUBLIC_HOST.test(host) || !installer) throw new HttpError(404, "no_setup_file");
      const file = installer.replace(/\.exe$/, `_${host}_${registry.createSetupCode()}.exe`);
      return send(res, 200, { path: "/downloads/" + file, expiresIn: SETUP_TTL_MS / 1000 });
    }

    if (m === "POST" && path === "/devices/register") {
      limit(apiLimiter, req);
      const b = await readJson(req);
      return send(res, 201, { deviceSecret: await registry.register(b.deviceId, b.name, b.code) });
    }

    if (m === "POST" && path === "/devices/self-register") {
      limit(apiLimiter, req);
      // On the internet a stranger could add a look-alike device and capture the owner's PIN.
      if (!openRegistration) throw new HttpError(403, "pairing_code_required");
      const b = await readJson(req);
      return send(res, 201, { deviceSecret: await registry.selfRegister(b.deviceId, b.name) });
    }

    if (m === "POST" && path === "/auth/device-token") {
      limit(deviceLimiter, req);
      const b = await readJson(req);
      if (!registry.authenticate(b.deviceId, b.deviceSecret)) {
        audit.log("device_auth_failed");
        throw new HttpError(401, "invalid_credentials");
      }
      const token = signToken({ sub: b.deviceId as string, role: "device", exp: Date.now() + ttlMs }, store.tokenKey);
      return send(res, 200, { token, expiresIn: cfg.accessTokenTtlSec });
    }

    if (m === "GET" && path === "/ice") {
      const c = authClaims(req); // owner or device token
      return send(res, 200, { iceServers: buildIceServers(cfg, c.role) });
    }

    if (m === "GET" && path === "/devices") {
      requireOwner(req);
      return send(res, 200, { devices: registry.list(hub.isOnline).map((d) => ({ ...d, inSession: hub.inSession(d.deviceId), version: hub.versionOf(d.deviceId) })) });
    }

    const rev = /^\/devices\/([^/]+)\/revoke$/.exec(path);
    if (m === "POST" && rev) {
      requireOwner(req);
      if (!isUuid(rev[1]) || !(await registry.revoke(rev[1]))) throw new HttpError(404, "not_found");
      hub.disconnectDevice(rev[1], "device_revoked");
      return send(res, 200, { ok: true });
    }

    const back = /^\/devices\/([^/]+)\/restore$/.exec(path);
    if (m === "POST" && back) {
      requireOwner(req);
      if (!isUuid(back[1]) || !(await registry.restore(back[1]))) throw new HttpError(404, "not_found");
      return send(res, 200, { ok: true });
    }

    if (serveStatic(req, res, path)) return;
    throw new HttpError(404, "not_found");
  }

  const handler: http.RequestListener = (req, res) => {
    // CORS only for browser extensions; ordinary web pages never get these headers.
    const origin = req.headers.origin;
    if (origin && origin.startsWith("chrome-extension://")) {
      res.setHeader("Access-Control-Allow-Origin", origin);
      res.setHeader("Vary", "Origin");
      res.setHeader("Access-Control-Allow-Headers", "Content-Type, Authorization");
      res.setHeader("Access-Control-Allow-Methods", "GET, POST, OPTIONS");
    }
    if (req.method === "OPTIONS") {
      res.writeHead(204);
      res.end();
      return;
    }
    route(req, res).catch((e) => {
      if (e instanceof HttpError) return send(res, e.status, { error: e.code });
      audit.log("internal_error");
      send(res, 500, { error: "internal_error" });
    });
  };

  const server =
    cfg.tlsCert && cfg.tlsKey
      ? https.createServer({ cert: readFileSync(cfg.tlsCert), key: readFileSync(cfg.tlsKey) }, handler)
      : http.createServer(handler);
  hub.attach(server as http.Server);

  return {
    store,
    audit,
    hub,
    generatedOwnerPassword,
    tls: !!(cfg.tlsCert && cfg.tlsKey),
    listen: (port = cfg.port, host = cfg.host) =>
      new Promise<number>((resolve) => server.listen(port, host, () => resolve((server.address() as AddressInfo).port))),
    close: () =>
      new Promise<void>((resolve) => {
        hub.close();
        server.close(() => {
          void (persistence.close?.() ?? Promise.resolve()).then(() => resolve());
        });
        server.closeAllConnections();
      }),
  };
}
