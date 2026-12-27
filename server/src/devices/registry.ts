import { createHash, createHmac, randomBytes, timingSafeEqual } from "node:crypto";
import type { Audit, Store } from "../store";

export class HttpError extends Error {
  constructor(public status: number, public code: string) {
    super(code);
  }
}

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const sha = (s: string) => createHash("sha256").update(s).digest("hex");
const ENROLL_TTL_MS = 10 * 60 * 1000;
export const SETUP_TTL_MS = 24 * 60 * 60 * 1000;
const SETUP_CODE = /^([0-9a-f]{8})([0-9a-f]{16})([0-9a-f]{24})$/;

export const isUuid = (s: unknown): s is string => typeof s === "string" && UUID.test(s);

export class DeviceRegistry {
  private codes = new Map<string, number>();
  constructor(private store: Store, private audit: Audit, private now: () => number = Date.now) {}

  createEnrollCode(): string {
    const code = randomBytes(8).toString("hex");
    this.codes.set(code, this.now() + ENROLL_TTL_MS);
    this.audit.log("enroll_code_created");
    return code;
  }

  /**
   * Code carried by a one-click setup file: expiry (8 hex) + random id (16) + MAC (24). Signed rather than
   * remembered, so it survives a restart or sleep of the hosted server. The id is stored with the device
   * it registers, which is what makes it single use.
   */
  createSetupCode(): string {
    const exp = Math.floor((this.now() + SETUP_TTL_MS) / 1000).toString(16).padStart(8, "0");
    const body = exp + randomBytes(8).toString("hex");
    this.audit.log("setup_file_created");
    return body + this.setupMac(body);
  }

  private setupMac(body: string): string {
    return createHmac("sha256", this.store.tokenKey).update("setup-file:" + body).digest("hex").slice(0, 24);
  }

  /** The setup id if the code is genuine, not expired and not used yet. */
  private checkSetupCode(code: string): string | null {
    const m = SETUP_CODE.exec(code);
    if (!m) return null;
    const [, exp, id, mac] = m;
    if (!timingSafeEqual(Buffer.from(mac), Buffer.from(this.setupMac(exp + id)))) return null;
    if (parseInt(exp, 16) * 1000 <= this.now()) return null;
    return this.store.allDevices().some((d) => d.setupId === id) ? null : id;
  }

  async register(deviceId: unknown, name: unknown, code: unknown): Promise<string> {
    if (!isUuid(deviceId)) throw new HttpError(400, "invalid_device_id");
    if (typeof name !== "string" || name.length < 1 || name.length > 64) throw new HttpError(400, "invalid_name");
    if (typeof code !== "string") throw new HttpError(400, "invalid_code");
    const setupId = this.checkSetupCode(code);
    const exp = this.codes.get(code);
    if (!setupId && (exp === undefined || exp <= this.now())) throw new HttpError(403, "bad_enroll_code");
    if (this.store.getDevice(deviceId)) throw new HttpError(409, "already_registered");
    this.codes.delete(code); // one-time use
    const secret = randomBytes(32).toString("base64url");
    await this.store.saveDevice({ deviceId, name, secretHash: sha(secret), registeredAt: this.now(), revoked: false, ...(setupId ? { setupId } : {}) });
    this.audit.log("device_registered", { deviceId, name });
    return secret;
  }

  /**
   * Zero-touch registration: the agent registers itself on first run, no enrollment code needed.
   * Safe to leave open because appearing in the device list grants nothing by itself — connecting
   * still needs the owner's password, and the device owner still approves each session locally.
   */
  async selfRegister(deviceId: unknown, name: unknown): Promise<string> {
    if (!isUuid(deviceId)) throw new HttpError(400, "invalid_device_id");
    if (typeof name !== "string" || name.length < 1 || name.length > 64) throw new HttpError(400, "invalid_name");
    if (this.store.getDevice(deviceId)) throw new HttpError(409, "already_registered");
    const secret = randomBytes(32).toString("base64url");
    await this.store.saveDevice({ deviceId, name, secretHash: sha(secret), registeredAt: this.now(), revoked: false });
    this.audit.log("device_self_registered", { deviceId, name });
    return secret;
  }

  authenticate(deviceId: unknown, secret: unknown): boolean {
    if (!isUuid(deviceId) || typeof secret !== "string") return false;
    const rec = this.store.getDevice(deviceId);
    if (!rec || rec.revoked) return false;
    const a = Buffer.from(sha(secret), "hex");
    const b = Buffer.from(rec.secretHash, "hex");
    return a.length === b.length && timingSafeEqual(a, b);
  }

  isActive(deviceId: string): boolean {
    const rec = this.store.getDevice(deviceId);
    return !!rec && !rec.revoked;
  }

  async revoke(deviceId: string): Promise<boolean> {
    const rec = this.store.getDevice(deviceId);
    if (!rec) return false;
    rec.revoked = true;
    await this.store.saveDevice(rec); // durable before we report success
    this.audit.log("device_revoked", { deviceId });
    return true;
  }

  /** Undo a removal: the device's own credential works again, so it reconnects by itself. */
  async restore(deviceId: string): Promise<boolean> {
    const rec = this.store.getDevice(deviceId);
    if (!rec) return false;
    rec.revoked = false;
    await this.store.saveDevice(rec);
    this.audit.log("device_restored", { deviceId });
    return true;
  }

  list(isOnline: (id: string) => boolean) {
    return this.store.allDevices().map((d) => ({
      deviceId: d.deviceId,
      name: d.name,
      revoked: d.revoked,
      online: !d.revoked && isOnline(d.deviceId),
    }));
  }
}
