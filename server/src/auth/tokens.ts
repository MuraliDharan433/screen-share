import { createHmac, timingSafeEqual } from "node:crypto";

export interface Claims {
  sub: string; // "owner" or a deviceId
  role: "owner" | "device";
  exp: number; // epoch ms
  /** Owner only: which password the sign-in used, so changing the password ends older sign-ins. */
  pw?: string;
}

const b64 = (b: Buffer | string) => Buffer.from(b).toString("base64url");

function mac(body: string, key: Buffer) {
  return createHmac("sha256", key).update(body).digest();
}

export function signToken(claims: Claims, key: Buffer): string {
  const body = b64(JSON.stringify(claims));
  return `${body}.${b64(mac(body, key))}`;
}

/** A token this server accepts right now: genuine, not expired and, for the owner, from the current password. */
export function acceptToken(token: unknown, store: { tokenKey: Buffer; ownerTag: string }): Claims | null {
  const c = verifyToken(token, store.tokenKey);
  return c && (c.role !== "owner" || c.pw === store.ownerTag) ? c : null;
}

export function verifyToken(token: unknown, key: Buffer, now = Date.now()): Claims | null {
  if (typeof token !== "string" || token.length > 1024) return null;
  const [body, sig] = token.split(".");
  if (!body || !sig) return null;
  const expected = mac(body, key);
  const got = Buffer.from(sig, "base64url");
  if (got.length !== expected.length || !timingSafeEqual(got, expected)) return null;
  try {
    const c = JSON.parse(Buffer.from(body, "base64url").toString("utf8")) as Claims;
    if (typeof c.sub !== "string" || (c.role !== "owner" && c.role !== "device")) return null;
    if (typeof c.exp !== "number" || c.exp <= now) return null;
    return c;
  } catch {
    return null;
  }
}
