// Replaces the owner password. The new one is read from stdin, so it never appears in a command line or log.
// Also replaces the token key, which signs out every browser; devices sign back in by themselves.
// Used by Change-Password.bat; the server must be restarted afterwards.
import { randomBytes } from "node:crypto";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { hashPassword } from "./auth/password";
import { FilePersistence } from "./store";

const MIN_LENGTH = 10;

const dir = process.env.PRC_DATA_DIR ?? join(process.cwd(), "data");
const pw = readFileSync(0, "utf8").replace(/^\uFEFF/, "").replace(/\r?\n$/, "");
if (pw.length < MIN_LENGTH) {
  console.error(`The password must have at least ${MIN_LENGTH} characters.`);
  process.exit(1);
}
if (!existsSync(join(dir, "secrets.json"))) {
  console.error("Run Start.bat once first.");
  process.exit(1);
}
const p = new FilePersistence(dir);
await p.saveSecrets({ tokenKey: randomBytes(32).toString("hex"), ownerHash: hashPassword(pw) });
p.appendAudit({ ts: new Date().toISOString(), event: "owner_password_changed" });
console.log("Password changed.");
