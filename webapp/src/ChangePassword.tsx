import { useState } from "react";
import { AuthError } from "./services/controller";

const MIN = 10;
const TEXT: Record<string, string> = {
  wrong_password: "The current password is not correct.",
  password_too_short: `The new password needs at least ${MIN} characters.`,
  same_password: "The new password is the same as the current one.",
  rate_limited: "Too many attempts. Wait a minute and try again.",
};

export function ChangePassword(p: {
  onSave: (current: string, next: string) => Promise<void>;
  onCancel: () => void;
  onSignedOut: (e: unknown) => void;
}) {
  const [current, setCurrent] = useState("");
  const [next, setNext] = useState("");
  const [repeat, setRepeat] = useState("");
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);

  async function save() {
    if (next.length < MIN) return setError(TEXT.password_too_short);
    if (next !== repeat) return setError("The two new passwords do not match.");
    setError(""); setSaving(true);
    try { await p.onSave(current, next); return; } catch (e) {
      if (e instanceof AuthError) return p.onSignedOut(e);
      const m = e instanceof Error ? e.message : String(e);
      setError(TEXT[m] ?? (m.includes("Failed to fetch") ? "Cannot reach the server. Try again in a minute." : m));
    }
    setSaving(false);
  }

  const field = (label: string, value: string, set: (v: string) => void, auto: string) => (
    <div className="field">
      <label>{label}</label>
      <input type="password" aria-label={label} autoComplete={auto} value={value} onChange={(e) => set(e.target.value)} />
    </div>
  );

  return (
    <form className="card center" onSubmit={(e) => { e.preventDefault(); void save(); }}>
      <h2>Change password</h2>
      <div className="mut">Everyone signed in to this page is signed out, including you. Your devices stay connected to the server.</div>
      {field("Current password", current, setCurrent, "current-password")}
      {field(`New password (at least ${MIN} characters)`, next, setNext, "new-password")}
      {field("New password again", repeat, setRepeat, "new-password")}
      {error && <div className="error">{error}</div>}
      <div className="row" style={{ marginTop: 16 }}>
        <button type="submit" className="btn primary" disabled={saving || !current || !next || !repeat}>{saving ? "Saving…" : "Change password"}</button>
        <button type="button" className="btn" onClick={p.onCancel}>Cancel</button>
      </div>
    </form>
  );
}
