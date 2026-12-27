import { appendFileSync, existsSync, mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { createHash, randomBytes } from "node:crypto";
import { join } from "node:path";

export interface DeviceRec {
  deviceId: string;
  name: string;
  secretHash: string; // sha256 hex of the device secret; the secret itself is never stored
  registeredAt: number;
  revoked: boolean;
  /** Which one-click setup file registered this device; makes that file work only once. */
  setupId?: string;
}

export interface Secrets {
  tokenKey: string; // hex
  ownerHash?: string;
}

/** Where data lives: local files (default) or MongoDB (hosted, no persistent disk needed). */
export interface Persistence {
  load(): Promise<{ secrets: Secrets | null; devices: Record<string, DeviceRec> }>;
  saveSecrets(s: Secrets): Promise<void>;
  saveDevice(d: DeviceRec): Promise<void>;
  appendAudit(e: Record<string, unknown>): void;
  close?(): Promise<void>;
}

function writeJson(path: string, obj: unknown) {
  const tmp = path + ".tmp";
  writeFileSync(tmp, JSON.stringify(obj, null, 2), { mode: 0o600 });
  renameSync(tmp, path);
}

function readJson<T>(path: string, fallback: T): T {
  return existsSync(path) ? (JSON.parse(readFileSync(path, "utf8")) as T) : fallback;
}

export class FilePersistence implements Persistence {
  private devices: Record<string, DeviceRec>;
  private secrets: Secrets | null;

  constructor(private dir: string) {
    mkdirSync(dir, { recursive: true });
    const s = readJson<Secrets>(join(dir, "secrets.json"), { tokenKey: "" });
    this.secrets = s.tokenKey ? s : null;
    this.devices = readJson<Record<string, DeviceRec>>(join(dir, "devices.json"), {});
  }
  async load() {
    return { secrets: this.secrets, devices: { ...this.devices } };
  }
  async saveSecrets(s: Secrets) {
    this.secrets = s;
    writeJson(join(this.dir, "secrets.json"), s);
  }
  async saveDevice(d: DeviceRec) {
    this.devices[d.deviceId] = d;
    writeJson(join(this.dir, "devices.json"), this.devices);
  }
  appendAudit(e: Record<string, unknown>) {
    try {
      appendFileSync(join(this.dir, "audit.log"), JSON.stringify(e) + "\n", { mode: 0o600 });
    } catch {
      /* audit failure must not crash the server */
    }
  }
}

/** In-memory backend, used by tests to prove the Store is durable across "restarts". */
export class MemoryPersistence implements Persistence {
  secrets: Secrets | null = null;
  devices: Record<string, DeviceRec> = {};
  audit: Array<Record<string, unknown>> = [];
  async load() {
    return { secrets: this.secrets ? { ...this.secrets } : null, devices: JSON.parse(JSON.stringify(this.devices)) };
  }
  async saveSecrets(s: Secrets) {
    this.secrets = { ...s };
  }
  async saveDevice(d: DeviceRec) {
    this.devices[d.deviceId] = { ...d };
  }
  appendAudit(e: Record<string, unknown>) {
    this.audit.push(e);
  }
}

export class Store {
  private constructor(
    private p: Persistence,
    private secrets: Secrets,
    private devices: Record<string, DeviceRec>,
    readonly tokenKey: Buffer,
  ) {}

  /**
   * `tokenKeyEnv` (PRC_TOKEN_KEY) keeps the token-signing key out of the database entirely.
   * Without it the key is generated once and stored with the other secrets.
   */
  static async open(p: Persistence, tokenKeyEnv?: string): Promise<Store> {
    const loaded = await p.load();
    let secrets = loaded.secrets;
    if (!secrets) {
      secrets = { tokenKey: tokenKeyEnv ? "" : randomBytes(32).toString("hex") };
      await p.saveSecrets(secrets);
    }
    if (!tokenKeyEnv && !secrets.tokenKey) {
      // Started without PRC_TOKEN_KEY after a run that used it: generate and store a key rather than sign with an empty one.
      secrets = { ...secrets, tokenKey: randomBytes(32).toString("hex") };
      await p.saveSecrets(secrets);
    }
    const key = tokenKeyEnv ? createHash("sha256").update(tokenKeyEnv).digest() : Buffer.from(secrets.tokenKey, "hex");
    return new Store(p, secrets, loaded.devices, key);
  }

  get ownerHash() {
    return this.secrets.ownerHash;
  }
  /** Identifies the current password without revealing its hash. */
  get ownerTag(): string {
    return createHash("sha256").update("owner-tag:" + (this.secrets.ownerHash ?? "")).digest("hex").slice(0, 16);
  }
  async setOwnerHash(h: string) {
    const next = { ...this.secrets, ownerHash: h };
    await this.p.saveSecrets(next); // saved first: if this fails the old password stays in force
    this.secrets = next;
  }

  getDevice(id: string): DeviceRec | undefined {
    return this.devices[id];
  }
  allDevices(): DeviceRec[] {
    return Object.values(this.devices);
  }
  async saveDevice(d: DeviceRec) {
    this.devices[d.deviceId] = d;
    await this.p.saveDevice(d);
  }
}

/** Append-only audit trail. Never log tokens or secrets. */
export class Audit {
  readonly entries: Array<Record<string, unknown>> = [];
  constructor(private p: Persistence) {}
  log(event: string, data: Record<string, unknown> = {}) {
    const e = { ts: new Date().toISOString(), event, ...data };
    this.entries.push(e);
    if (this.entries.length > 1000) this.entries.shift();
    this.p.appendAudit(e);
  }
}
