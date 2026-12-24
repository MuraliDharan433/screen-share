import { MongoClient, type Collection, type Db } from "mongodb";
import type { DeviceRec, Persistence, Secrets } from "./store";

type SecretsDoc = Secrets & { _id: string };
type DeviceDoc = DeviceRec & { _id: string };

/** MongoDB persistence (works with the free Atlas M0 tier). Audit entries expire after 90 days. */
export class MongoPersistence implements Persistence {
  private secrets: Collection<SecretsDoc>;
  private devices: Collection<DeviceDoc>;
  private audit: Collection<Record<string, unknown>>;

  private constructor(private client: MongoClient, db: Db) {
    this.secrets = db.collection<SecretsDoc>("secrets");
    this.devices = db.collection<DeviceDoc>("devices");
    this.audit = db.collection("audit");
  }

  static async connect(uri: string, dbName = "prc"): Promise<MongoPersistence> {
    const client = new MongoClient(uri, { serverSelectionTimeoutMS: 15000 });
    await client.connect();
    const db = client.db(dbName);
    await db.collection("audit").createIndex({ ts: 1 }, { expireAfterSeconds: 90 * 24 * 3600 });
    return new MongoPersistence(client, db);
  }

  async load() {
    const s = await this.secrets.findOne({ _id: "main" });
    const devices: Record<string, DeviceRec> = {};
    for (const d of await this.devices.find().toArray()) {
      const { _id, ...rec } = d;
      devices[_id] = rec;
    }
    return { secrets: s ? { tokenKey: s.tokenKey, ownerHash: s.ownerHash } : null, devices };
  }

  async saveSecrets(s: Secrets) {
    await this.secrets.replaceOne({ _id: "main" }, s, { upsert: true });
  }

  async saveDevice(d: DeviceRec) {
    await this.devices.replaceOne({ _id: d.deviceId }, d, { upsert: true });
  }

  appendAudit(e: Record<string, unknown>) {
    // ts must be a Date for the TTL index; failures must not crash the server.
    this.audit.insertOne({ ...e, ts: new Date(String(e.ts)) }).catch(() => {});
  }

  async close() {
    await this.client.close();
  }
}
