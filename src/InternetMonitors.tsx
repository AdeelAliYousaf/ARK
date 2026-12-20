import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { RefreshCw, Trash2 } from "lucide-react";

type Monitor = { id: number; query: string; interval_minutes: number; next_check: number; last_check: number | null; last_change: number | null; status: string; changes: number };
const date = (timestamp: number | null) => timestamp ? new Date(timestamp * 1000).toLocaleString() : "Not yet";

export function InternetMonitors({ disabled, enabled }: { disabled: boolean; enabled: boolean }) {
  const [items, setItems] = useState<Monitor[]>([]);
  const [query, setQuery] = useState("");
  const [interval, setInterval] = useState("60");
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);
  const refresh = useCallback(async () => {
    try { setItems(await invoke<Monitor[]>("internet_monitors")); setError(""); }
    catch (cause) { setError(String(cause)); }
  }, []);
  useEffect(() => {
    void refresh();
    const timer = window.setInterval(() => void refresh(), 30_000);
    return () => window.clearInterval(timer);
  }, [refresh]);
  async function change(action: () => Promise<void>) {
    setSaving(true);
    try { await action(); await refresh(); }
    catch (cause) { setError(String(cause)); }
    finally { setSaving(false); }
  }
  return <section className="settings-section">
    <h3>Internet monitoring</h3>
    <div className="settings-surface screen-task">
      <p>Authorize recurring checks of a public URL or topic while ARK is running. Changes are detected in retrieved evidence. Checks pause when memory is disabled.</p>
      {error && <p className="notice" role="alert">{error}</p>}
      <label htmlFor="monitor-query">Public URL or topic</label>
      <textarea id="monitor-query" rows={2} value={query} onChange={(event) => setQuery(event.target.value)} maxLength={800} placeholder="https://example.org/releases" />
      <div className="screen-select"><label htmlFor="monitor-interval">Check every</label><select id="monitor-interval" value={interval} onChange={(event) => setInterval(event.target.value)}><option value="15">15 minutes</option><option value="60">Hour</option><option value="360">6 hours</option><option value="1440">Day</option><option value="10080">Week</option></select>
        <button className="primary" disabled={disabled || saving || !enabled || !query.trim()} onClick={() => void change(async () => { await invoke("internet_monitor_add", { query: query.trim(), intervalMinutes: Number(interval) }); setQuery(""); })}>Authorize monitoring</button>
        <button className="secondary" onClick={() => void refresh()} aria-label="Refresh monitors"><RefreshCw size={15} /></button></div>
      {items.map((item) => <div className="internet-source" key={item.id}><strong>{item.query}</strong><p>{item.status} · {item.changes} changes detected</p><p className="technical">Last check {date(item.last_check)} · Last change {date(item.last_change)} · Next check {date(item.next_check)}</p><button className="secondary" disabled={disabled || saving} onClick={() => void change(() => invoke("internet_monitor_remove", { id: item.id }))}><Trash2 size={15} /> Stop monitoring</button></div>)}
      {!items.length && <p className="muted">No authorized monitors.</p>}
    </div>
  </section>;
}
