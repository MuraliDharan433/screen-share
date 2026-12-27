import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createHmac, randomUUID } from "node:crypto";
import { WebSocket } from "ws";
import { createApp } from "../src/app";
import { Audit, MemoryPersistence, Store } from "../src/store";
import { DeviceRegistry } from "../src/devices/registry";
import { loadConfig, type ServerConfig } from "../src/config";
import { signToken, verifyToken } from "../src/auth/tokens";
import { RateLimiter } from "../src/auth/rateLimit";

const PASSWORD = "test-password-123";
const dirs: string[] = [];

function baseCfg(over: Partial<ServerConfig> = {}): ServerConfig {
  const dir = mkdtempSync(join(tmpdir(), "prc-"));
  dirs.push(dir);
  return {
    host: "127.0.0.1", port: 0, dataDir: dir, ownerPassword: PASSWORD,
    accessTokenTtlSec: 900, authorizationTimeoutSec: 60, maxSessionSec: 3600, sweepMs: 50, ...over,
  };
}

async function start(over: Partial<ServerConfig> = {}, cfg = baseCfg(over)) {
  const app = await createApp(cfg);
  const port = await app.listen(0, "127.0.0.1");
  return { app, cfg, http: `http://127.0.0.1:${port}`, ws: `ws://127.0.0.1:${port}/ws` };
}
type Srv = Awaited<ReturnType<typeof start>>;

async function post(srv: Srv, path: string, body: unknown, token?: string) {
  const r = await fetch(srv.http + path, {
    method: "POST",
    headers: { "Content-Type": "application/json", ...(token ? { Authorization: `Bearer ${token}` } : {}) },
    body: JSON.stringify(body),
  });
  return { status: r.status, body: (await r.json()) as any };
}
const login = async (srv: Srv) => (await post(srv, "/auth/login", { password: PASSWORD })).body.token as string;

async function registerDevice(srv: Srv, owner: string) {
  const deviceId = randomUUID();
  const code = (await post(srv, "/devices/enroll", {}, owner)).body.code;
  const r = await post(srv, "/devices/register", { deviceId, name: "Test Mac", code });
  const deviceSecret = r.body.deviceSecret as string;
  const token = (await post(srv, "/auth/device-token", { deviceId, deviceSecret })).body.token as string;
  return { deviceId, deviceSecret, token };
}

class Client {
  msgs: any[] = [];
  waiters: Array<() => void> = [];
  closeCode: Promise<number>;
  constructor(public ws: WebSocket) {
    ws.on("message", (d) => {
      this.msgs.push(JSON.parse(d.toString()));
      this.waiters.splice(0).forEach((w) => w());
    });
    this.closeCode = new Promise<number>((res) => ws.on("close", (c) => res(c)));
  }
  static async open(url: string, token?: string) {
    const ws = new WebSocket(url);
    await new Promise((res, rej) => (ws.once("open", res), ws.once("error", rej)));
    const c = new Client(ws);
    if (token) {
      c.send({ type: "auth", token });
      await c.next("auth_ok");
    }
    return c;
  }
  send(o: unknown) {
    this.ws.send(JSON.stringify(o));
  }
  async next(type: string, ms = 2000): Promise<any> {
    const end = Date.now() + ms;
    for (;;) {
      const i = this.msgs.findIndex((m) => m.type === type);
      if (i >= 0) return this.msgs.splice(i, 1)[0];
      if (Date.now() > end) throw new Error(`timeout waiting for ${type}; got ${JSON.stringify(this.msgs)}`);
      await new Promise<void>((r) => (this.waiters.push(r), setTimeout(r, 50)));
    }
  }
  async none(type: string, ms = 300) {
    await new Promise((r) => setTimeout(r, ms));
    assert.equal(this.msgs.find((m) => m.type === type), undefined, `unexpected ${type}`);
  }
}

const want = { screen: true, audio: false, microphone: false, keyboard: true, mouse: true };

async function connectedPair(srv: Srv) {
  const owner = await login(srv);
  const dev = await registerDevice(srv, owner);
  const agent = await Client.open(srv.ws, dev.token);
  const ctl = await Client.open(srv.ws, owner);
  ctl.send({ type: "session_request", deviceId: dev.deviceId, want, controllerLabel: "My Computer" });
  const req = await agent.next("authorization_request");
  return { owner, dev, agent, ctl, sessionId: req.sessionId as string, req };
}

const servers: Srv[] = [];
const track = async (over: Partial<ServerConfig> = {}) => {
  const s = await start(over);
  servers.push(s);
  return s;
};
after(async () => {
  for (const s of servers) await s.app.close();
  dirs.forEach((d) => rmSync(d, { recursive: true, force: true }));
});

// ---- config / tokens / rate limit ----
test("refuses non-loopback host without TLS", () => {
  assert.throws(() => loadConfig({ PRC_HOST: "0.0.0.0" }));
});

test("tokens: tamper and expiry rejected", () => {
  const key = Buffer.alloc(32, 1);
  const t = signToken({ sub: "owner", role: "owner", exp: Date.now() + 1000 }, key);
  assert.equal(verifyToken(t, key)?.sub, "owner");
  assert.equal(verifyToken(t + "x", key), null);
  assert.equal(verifyToken(t, Buffer.alloc(32, 2)), null);
  assert.equal(verifyToken(signToken({ sub: "owner", role: "owner", exp: Date.now() - 1 }, key), key), null);
});

test("rate limiter blocks after max", () => {
  const l = new RateLimiter(2, 1000);
  assert.ok(l.allow("a") && l.allow("a"));
  assert.equal(l.allow("a"), false);
  assert.ok(l.allow("b"));
});

// ---- authentication & registration ----
test("login: wrong password rejected, right password works, brute force limited", async () => {
  const s = await track();
  for (let i = 0; i < 5; i++) assert.equal((await post(s, "/auth/login", { password: "bad" })).status, 401);
  assert.equal((await post(s, "/auth/login", { password: PASSWORD })).status, 429);
  const s2 = await track();
  assert.equal((await post(s2, "/auth/login", { password: PASSWORD })).status, 200);
});

test("device registration: needs owner, one-time code, no duplicates, secret not stored", async () => {
  const s = await track();
  assert.equal((await post(s, "/devices/enroll", {})).status, 401);
  const owner = await login(s);
  const code = (await post(s, "/devices/enroll", {}, owner)).body.code;
  const deviceId = randomUUID();
  assert.equal((await post(s, "/devices/register", { deviceId, name: "x", code: "wrong" })).status, 403);
  assert.equal((await post(s, "/devices/register", { deviceId: "nope", name: "x", code })).status, 400);
  const ok = await post(s, "/devices/register", { deviceId, name: "x", code });
  assert.equal(ok.status, 201);
  assert.notEqual(s.app.store.getDevice(deviceId)!.secretHash, ok.body.deviceSecret);
  assert.equal((await post(s, "/devices/register", { deviceId: randomUUID(), name: "y", code })).status, 403); // code reused
  const code2 = (await post(s, "/devices/enroll", {}, owner)).body.code;
  assert.equal((await post(s, "/devices/register", { deviceId, name: "x", code: code2 })).status, 409);
});

test("one-click setup code: signed, single use, expires, survives a restart", async () => {
  let t = 1_800_000_000_000;
  const p = new MemoryPersistence();
  const make = async () => {
    const store = await Store.open(p);
    return new DeviceRegistry(store, new Audit(p), () => t);
  };
  const code = (await make()).createSetupCode();
  assert.match(code, /^[0-9a-f]{48}$/);
  const reg = await make(); // restarted server: nothing in memory
  const bad = code.slice(0, -1) + (code.endsWith("0") ? "1" : "0");
  await assert.rejects(reg.register(randomUUID(), "x", bad), /bad_enroll_code/);
  await assert.rejects(reg.register(randomUUID(), "x", "f" + code.slice(1)), /bad_enroll_code/); // expiry is signed
  assert.ok(await reg.register(randomUUID(), "x", code));
  await assert.rejects(reg.register(randomUUID(), "y", code), /bad_enroll_code/);
  await assert.rejects((await make()).register(randomUUID(), "y", code), /bad_enroll_code/); // still used after restart
  const late = reg.createSetupCode();
  t += 24 * 3600_000 + 1000;
  await assert.rejects(reg.register(randomUUID(), "z", late), /bad_enroll_code/);
});

test("change password: needs the current one, ends older sign-ins, survives a restart", async () => {
  const mem = new MemoryPersistence();
  const cfg = baseCfg({ tokenKey: "x".repeat(40) });
  const app = await createApp(cfg, mem);
  const port = await app.listen(0, "127.0.0.1");
  const s = { app, cfg, http: `http://127.0.0.1:${port}`, ws: `ws://127.0.0.1:${port}/ws` };
  const old = await login(s);
  const dev = await registerDevice(s, old);
  const page = await Client.open(s.ws, old);
  const next = "a-new-password-1";
  assert.equal((await post(s, "/auth/password", { current: cfg.ownerPassword, next })).status, 401);
  assert.equal((await post(s, "/auth/password", { current: cfg.ownerPassword, next }, dev.token)).status, 401); // a device cannot
  assert.equal((await post(s, "/auth/password", { current: "nope", next }, old)).status, 403);
  assert.equal((await post(s, "/auth/password", { current: cfg.ownerPassword, next: "short" }, old)).body.error, "password_too_short");
  assert.equal((await post(s, "/auth/password", { current: cfg.ownerPassword, next }, old)).status, 200);
  assert.equal(await page.closeCode, 4003); // open pages are cut
  assert.equal((await post(s, "/devices/enroll", {}, old)).status, 401); // old sign-in is over
  assert.equal((await post(s, "/auth/device-token", { deviceId: dev.deviceId, deviceSecret: dev.deviceSecret })).status, 200);
  await app.close();

  const again = await createApp(cfg, mem); // still started with the old password in its settings
  const p2 = await again.listen(0, "127.0.0.1");
  const sign = async (password: unknown) => (await fetch(`http://127.0.0.1:${p2}/auth/login`, { method: "POST", body: JSON.stringify({ password }) })).status;
  assert.equal(await sign(cfg.ownerPassword), 401);
  assert.equal(await sign(next), 200);
  await again.close();
});

test("setup-file link needs the owner", async () => {
  const s = await start({ trustProxy: true });
  assert.equal((await post(s, "/devices/setup-file", {})).status, 401);
  await s.app.close();
});

test("self-register: no owner token needed, no duplicates, secret not stored", async () => {
  const s = await track();
  const deviceId = randomUUID();
  assert.equal((await post(s, "/devices/self-register", { deviceId: "nope", name: "x" })).status, 400);
  const ok = await post(s, "/devices/self-register", { deviceId, name: "x" });
  assert.equal(ok.status, 201);
  assert.notEqual(s.app.store.getDevice(deviceId)!.secretHash, ok.body.deviceSecret);
  assert.equal((await post(s, "/devices/self-register", { deviceId, name: "x" })).status, 409); // no duplicates
  // appearing in the list grants nothing: the owner token is still required to see or use it
  assert.equal((await post(s, "/devices/self-register", { deviceId: randomUUID(), name: "y" })).status, 201);
});

test("self-register is refused on an internet-facing server; pairing codes still work", async () => {
  const s = await start({ trustProxy: true });
  const r = await post(s, "/devices/self-register", { deviceId: randomUUID(), name: "x" });
  assert.equal(r.status, 403);
  assert.equal(r.body.error, "pairing_code_required");
  assert.ok((await registerDevice(s, await login(s))).token);
  await s.app.close();
  assert.equal(loadConfig({ PRC_TRUST_PROXY: "1" }).openRegistration, false);
  assert.equal(loadConfig({}).openRegistration, true);
});

test("downloads: lists and serves files with no login, rejects path traversal and bad names", async () => {
  const s = await track();
  const list = await (await fetch(s.http + "/downloads")).json();
  assert.ok(Array.isArray(list.files)); // server/downloads/ may be empty in CI, just needs to not throw

  // A literal ".." segment is resolved away by URL parsing before it reaches the server at all (so
  // "/downloads/../package.json" never even hits this route); the real attack surface is an encoded
  // separator smuggled past that resolution, which the filename allow-list below must still reject.
  assert.equal((await fetch(s.http + "/downloads/..%2Fpackage.json")).status, 404);
  assert.equal((await fetch(s.http + "/downloads/does-not-exist.zip")).status, 404);
});

test("device token requires the right secret", async () => {
  const s = await track();
  const d = await registerDevice(s, await login(s));
  assert.equal((await post(s, "/auth/device-token", { deviceId: d.deviceId, deviceSecret: "wrong" })).status, 401);
});

test("device registration persists across server restart", async () => {
  const cfg = baseCfg();
  const a = await start({}, cfg);
  const d = await registerDevice(a, await login(a));
  await a.app.close();
  const b = await start({}, cfg);
  servers.push(b);
  assert.equal((await post(b, "/auth/device-token", { deviceId: d.deviceId, deviceSecret: d.deviceSecret })).status, 200);
});

// ---- websocket auth ----
test("unauthenticated websocket cannot do anything and bad tokens are closed", async () => {
  const s = await track();
  const c = await Client.open(s.ws);
  c.send({ type: "session_request", deviceId: randomUUID(), want, controllerLabel: "x" });
  assert.equal((await c.next("error")).code, "auth_required");
  c.send({ type: "auth", token: "garbage" });
  assert.equal(await c.closeCode, 4401);
});

test("web-page origins are rejected on upgrade", async () => {
  const s = await track();
  const ws = new WebSocket(s.ws, { headers: { Origin: "https://evil.example" } });
  await new Promise<void>((res) => ws.on("error", () => res()));
});

test("the controller page served by this server can open the websocket", async () => {
  const s = await start();
  const ws = new WebSocket(s.ws, { headers: { Origin: s.http } });
  await new Promise((res, rej) => (ws.once("open", res), ws.once("error", rej)));
  ws.close();
  await s.app.close();
});

test("invalid messages return an error and do not crash", async () => {
  const s = await track();
  const c = await Client.open(s.ws, await login(s));
  c.ws.send("not json");
  assert.equal((await c.next("error")).code, "invalid_json");
  c.send({ type: "mouse_click", x: 1 });
  assert.equal((await c.next("error")).code, "invalid_message");
  c.send({ type: "session_request", deviceId: "bad", want, controllerLabel: "x" });
  assert.equal((await c.next("error")).code, "invalid_message");
});

test("session request to offline device fails", async () => {
  const s = await track();
  const owner = await login(s);
  const d = await registerDevice(s, owner);
  const c = await Client.open(s.ws, owner);
  c.send({ type: "session_request", deviceId: d.deviceId, want, controllerLabel: "x" });
  assert.equal((await c.next("error")).code, "device_offline");
});

// ---- session authorization ----
test("allow: both sides CONNECTED, signaling relays both ways", async () => {
  const s = await track();
  const { agent, ctl, sessionId, req } = await connectedPair(s);
  assert.equal(req.controllerLabel, "My Computer");
  assert.deepEqual(req.requested, want);
  agent.send({ type: "authorization_response", sessionId, allow: true });
  assert.equal((await ctl.next("session_state")).state, "AWAITING_AUTHORIZATION");
  assert.equal((await ctl.next("session_state")).state, "CONNECTED");
  assert.equal((await agent.next("session_state")).state, "CONNECTED");
  ctl.send({ type: "signal", sessionId, kind: "offer", payload: { sdp: "o" } });
  assert.equal((await agent.next("signal")).payload.sdp, "o");
  agent.send({ type: "signal", sessionId, kind: "answer", payload: { sdp: "a" } });
  assert.equal((await ctl.next("signal")).kind, "answer");
  const list = async () => ((await (await fetch(s.http + "/devices", { headers: { Authorization: "Bearer " + (await login(s)) } })).json()) as any).devices[0].inSession;
  assert.equal(await list(), true);
  ctl.send({ type: "session_end", sessionId });
  await agent.next("session_ended");
  assert.equal(await list(), false);
});

test("device list shows the version a device reports", async () => {
  const s = await start();
  const owner = await login(s);
  const d = await registerDevice(s, owner);
  const agent = await Client.open(s.ws);
  agent.send({ type: "auth", token: d.token, version: "0.5.0" });
  await agent.next("auth_ok");
  const r = (await (await fetch(s.http + "/devices", { headers: { Authorization: "Bearer " + owner } })).json()) as any;
  assert.equal(r.devices[0].version, "0.5.0");
  await s.app.close();
});

test("signaling is blocked before authorization", async () => {
  const s = await track();
  const { agent, ctl, sessionId } = await connectedPair(s);
  ctl.send({ type: "signal", sessionId, kind: "offer", payload: {} });
  assert.equal((await ctl.next("error")).code, "signal_not_allowed");
  await agent.none("signal");
});

test("reject: session ends, no signaling", async () => {
  const s = await track();
  const { agent, ctl, sessionId } = await connectedPair(s);
  agent.send({ type: "authorization_response", sessionId, allow: false });
  assert.equal((await ctl.next("session_ended")).reason, "rejected");
  ctl.send({ type: "signal", sessionId, kind: "offer", payload: {} });
  assert.equal((await ctl.next("error")).code, "signal_not_allowed");
});

test("only the target device can authorize its session; controller cannot self-authorize", async () => {
  const s = await track();
  const { ctl, sessionId } = await connectedPair(s);
  ctl.send({ type: "authorization_response", sessionId, allow: true });
  assert.equal((await ctl.next("error")).code, "forbidden");
});

test("second session for a busy device is refused", async () => {
  const s = await track();
  const { dev, owner } = await connectedPair(s);
  const c2 = await Client.open(s.ws, owner);
  c2.send({ type: "session_request", deviceId: dev.deviceId, want, controllerLabel: "x" });
  assert.equal((await c2.next("error")).code, "device_busy");
});

test("authorization times out", async () => {
  const s = await track({ authorizationTimeoutSec: 0.2 });
  const { ctl } = await connectedPair(s);
  assert.equal((await ctl.next("session_ended")).reason, "authorization_timeout");
});

test("session expires after max duration", async () => {
  const s = await track({ maxSessionSec: 0.3 });
  const { agent, ctl, sessionId } = await connectedPair(s);
  agent.send({ type: "authorization_response", sessionId, allow: true });
  assert.equal((await ctl.next("session_ended", 3000)).reason, "session_expired");
});

test("token expiry closes the connection", async () => {
  const s = await track({ accessTokenTtlSec: 1 });
  const c = await Client.open(s.ws, await login(s));
  assert.equal(await c.closeCode, 4401);
});

// ---- disconnect / reconnect / revoke ----
test("disconnect by either side ends the session and blocks further signaling", async () => {
  const s = await track();
  const { agent, ctl, sessionId } = await connectedPair(s);
  agent.send({ type: "authorization_response", sessionId, allow: true });
  await ctl.next("session_state"); await ctl.next("session_state");
  ctl.send({ type: "session_end", sessionId });
  assert.equal((await agent.next("session_ended")).reason, "ended_by_controller");
  agent.send({ type: "signal", sessionId, kind: "answer", payload: {} });
  assert.equal((await agent.next("error")).code, "signal_not_allowed");
});

test("agent dropping ends the session; agent can reconnect and take a new session", async () => {
  const s = await track();
  const { dev, owner, agent, ctl, sessionId } = await connectedPair(s);
  agent.send({ type: "authorization_response", sessionId, allow: true });
  await ctl.next("session_state"); await ctl.next("session_state");
  agent.ws.close();
  assert.equal((await ctl.next("session_ended")).reason, "device_disconnected");
  const agent2 = await Client.open(s.ws, dev.token);
  ctl.send({ type: "session_request", deviceId: dev.deviceId, want, controllerLabel: "again" });
  await agent2.next("authorization_request");
});

test("controller dropping ends the session", async () => {
  const s = await track();
  const { agent, ctl, sessionId } = await connectedPair(s);
  agent.send({ type: "authorization_response", sessionId, allow: true });
  await agent.next("session_state");
  ctl.ws.close();
  assert.equal((await agent.next("session_ended")).reason, "controller_disconnected");
});

test("revoking a device ends its session, closes its socket and blocks new tokens", async () => {
  const s = await track();
  const { dev, owner, agent, ctl, sessionId } = await connectedPair(s);
  agent.send({ type: "authorization_response", sessionId, allow: true });
  await ctl.next("session_state"); await ctl.next("session_state");
  assert.equal((await post(s, `/devices/${dev.deviceId}/revoke`, {}, owner)).status, 200);
  assert.equal((await ctl.next("session_ended")).reason, "device_revoked");
  assert.equal(await agent.closeCode, 4003);
  assert.equal((await post(s, "/auth/device-token", { deviceId: dev.deviceId, deviceSecret: dev.deviceSecret })).status, 401);
  const late = await Client.open(s.ws);
  late.send({ type: "auth", token: dev.token }); // old token, device now revoked
  assert.equal(await late.closeCode, 4401);
});

test("a removed device can be added back by the owner only", async () => {
  const s = await track();
  const owner = await login(s);
  const dev = await registerDevice(s, owner);
  const auth = async () => (await post(s, "/auth/device-token", { deviceId: dev.deviceId, deviceSecret: dev.deviceSecret })).status;
  await post(s, `/devices/${dev.deviceId}/revoke`, {}, owner);
  assert.equal(await auth(), 401);
  assert.equal((await post(s, `/devices/${dev.deviceId}/restore`, {})).status, 401);
  assert.equal(await auth(), 401);
  assert.equal((await post(s, `/devices/${dev.deviceId}/restore`, {}, owner)).status, 200);
  assert.equal(await auth(), 200);
  assert.equal((await post(s, `/devices/${randomUUID()}/restore`, {}, owner)).status, 404);
});

test("a device that goes silent is dropped instead of staying online", async () => {
  const s = await track();
  const { agent, ctl } = await connectedPair(s);
  s.cfg.deviceSilenceMs = 50;
  assert.equal((await ctl.next("session_ended", 3000)).reason, "device_disconnected");
  assert.equal(await agent.closeCode, 1006);
});

test("audit log records the session lifecycle without secrets", async () => {
  const s = await track();
  const { agent, sessionId } = await connectedPair(s);
  agent.send({ type: "authorization_response", sessionId, allow: false });
  await new Promise((r) => setTimeout(r, 100));
  const events = s.app.audit.entries.map((e) => e.event);
  for (const e of ["login_ok", "device_registered", "session_requested", "session_ended"]) assert.ok(events.includes(e), e);
  assert.ok(!JSON.stringify(s.app.audit.entries).includes(PASSWORD));
});

test("microphone-only requests are valid and reach the agent; empty requests are not", async () => {
  const s = await track();
  const owner = await login(s);
  const dev = await registerDevice(s, owner);
  const agent = await Client.open(s.ws, dev.token);
  const ctl = await Client.open(s.ws, owner);
  ctl.send({ type: "session_request", deviceId: dev.deviceId, want: { screen: false, audio: false, keyboard: false, mouse: false }, controllerLabel: "x" });
  assert.equal((await ctl.next("error")).code, "invalid_message");
  ctl.send({ type: "session_request", deviceId: dev.deviceId, want: { microphone: true }, controllerLabel: "x" });
  const req = await agent.next("authorization_request");
  assert.equal(req.requested.microphone, true);
  assert.equal(req.requested.screen, false);
});

test("ice: /ice needs a token and returns time-limited TURN credentials", async () => {
  const s = await track({ stunUrls: ["stun:s.example:3478"], turnUrls: ["turn:t.example:3478?transport=udp"], turnSecret: "sekret" });
  assert.equal((await fetch(s.http + "/ice")).status, 401);
  const owner = await login(s);
  const body = (await (await fetch(s.http + "/ice", { headers: { Authorization: "Bearer " + owner } })).json()) as any;
  assert.equal(body.iceServers.length, 2);
  const turn = body.iceServers[1];
  assert.ok(Number(turn.username.split(":")[0]) > Date.now() / 1000);
  assert.equal(turn.credential, createHmac("sha1", "sekret").update(turn.username).digest("base64"));
});

test("config: proxy mode allows non-loopback without TLS; TURN needs a secret", () => {
  assert.doesNotThrow(() => loadConfig({ PRC_TRUST_PROXY: "1" }));
  assert.equal(loadConfig({ PRC_TRUST_PROXY: "1" }).host, "0.0.0.0");
  assert.throws(() => loadConfig({ PRC_TRUST_PROXY: "1", PRC_TURN_URLS: "turn:x:3478" }));
});

test("ice: static TURN credentials for hosted TURN services", async () => {
  const s = await track({ turnUrls: ["turn:hosted.example:443"], turnUsername: "user1", turnCredential: "pass1" });
  const owner = await login(s);
  const body = (await (await fetch(s.http + "/ice", { headers: { Authorization: "Bearer " + owner } })).json()) as any;
  assert.deepEqual(body.iceServers, [{ urls: ["turn:hosted.example:443"], username: "user1", credential: "pass1" }]);
  assert.throws(() => loadConfig({ PRC_TRUST_PROXY: "1", PRC_TURN_URLS: "turn:x:3478", PRC_TURN_USERNAME: "u" }));
});

test("storage backend: registrations, revocation and owner login survive a restart (MongoDB-style persistence)", async () => {
  const mem = new MemoryPersistence();
  const cfg = baseCfg({ tokenKey: "x".repeat(40) });
  const a = await createApp(cfg, mem);
  const portA = await a.listen(0, "127.0.0.1");
  const sa = { app: a, cfg, http: `http://127.0.0.1:${portA}`, ws: `ws://127.0.0.1:${portA}/ws` } as Srv;
  const owner = await login(sa);
  const d = await registerDevice(sa, owner);
  const d2 = await registerDevice(sa, owner);
  assert.equal((await post(sa, `/devices/${d2.deviceId}/revoke`, {}, owner)).status, 200);
  await a.close();

  const b = await createApp(cfg, mem); // "restart": new process, same database
  const portB = await b.listen(0, "127.0.0.1");
  const sb = { app: b, cfg, http: `http://127.0.0.1:${portB}`, ws: `ws://127.0.0.1:${portB}/ws` } as Srv;
  servers.push(sb);
  assert.equal((await post(sb, "/auth/login", { password: PASSWORD })).status, 200);
  assert.equal((await post(sb, "/auth/device-token", { deviceId: d.deviceId, deviceSecret: d.deviceSecret })).status, 200);
  assert.equal((await post(sb, "/auth/device-token", { deviceId: d2.deviceId, deviceSecret: d2.deviceSecret })).status, 401); // still revoked
  // the token key came from PRC_TOKEN_KEY, not from the database
  assert.equal(mem.secrets?.tokenKey, "");
  assert.ok(mem.audit.some((e) => e.event === "device_revoked"));
});

test("keepalive ping is answered", async () => {
  const s = await track();
  const c = await Client.open(s.ws);
  c.send({ type: "ping" });
  assert.equal((await c.next("pong")).type, "pong");
});
