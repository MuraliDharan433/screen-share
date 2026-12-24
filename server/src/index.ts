import { loadConfig } from "./config";
import { createApp } from "./app";

const cfg = loadConfig();
const app = await createApp(cfg);
const port = await app.listen();
const scheme = app.tls ? "https/wss" : "http/ws";

console.log(`Easy Remote Connect server listening on ${cfg.host}:${port} (${scheme})`);
if (cfg.trustProxy) console.log("Proxy mode: TLS must be terminated by your reverse proxy / hosting platform.");
else if (!app.tls) console.log("WARNING: TLS is off. Acceptable on loopback only; configure PRC_TLS_CERT/PRC_TLS_KEY for LAN use.");
if (app.generatedOwnerPassword) {
  console.log("\nOwner password (shown ONCE, not stored in plaintext):");
  console.log(`  ${app.generatedOwnerPassword}\n`);
}
