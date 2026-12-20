import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Brain, Pencil, Plus, Search, Trash2 } from "lucide-react";

type Entry = { id: number; kind: "fact" | "episode"; content: string; reply: string; created_at: string };
type Snapshot = { enabled: boolean; entries: Entry[] };

export function MemoryCenter({ occupied }: { occupied: boolean }) {
  const [snapshot, setSnapshot] = useState<Snapshot>();
  const [query, setQuery] = useState("");
  const [draft, setDraft] = useState("");
  const [editing, setEditing] = useState<number>();
  const [pending, setPending] = useState(false);
  const [hasMore, setHasMore] = useState(false);
  const [error, setError] = useState("");
  const [confirmClear, setConfirmClear] = useState(false);
  const refresh = useCallback(async (before?: number) => {
    const result = await invoke<Snapshot>("memory_snapshot", { query, before: before ?? null });
    setSnapshot(previous => before && previous ? { ...result, entries: [...previous.entries, ...result.entries] } : result);
    setHasMore(result.entries.length === 50);
    setError("");
  }, [query]);

  useEffect(() => {
    let active = true;
    const timer = window.setTimeout(() => {
      void invoke<Snapshot>("memory_snapshot", { query, before: null }).then(result => {
        if (active) { setSnapshot(result); setHasMore(result.entries.length === 50); setError(""); }
      }).catch((cause: unknown) => { if (active) setError(String(cause)); });
    }, 180);
    return () => { active = false; window.clearTimeout(timer); };
  }, [query, occupied]);

  async function mutate(command: string, args: Record<string, unknown> = {}) {
    setPending(true);
    setError("");
    try {
      await invoke(command, args);
      await refresh();
      return true;
    } catch (cause) {
      setError(String(cause));
      return false;
    } finally {
      setPending(false);
    }
  }

  async function loadMore() {
    if (!snapshot?.entries.length) return;
    setPending(true);
    try {
      await refresh(snapshot.entries[snapshot.entries.length - 1].id);
    } catch (cause) {
      setError(String(cause));
    } finally {
      setPending(false);
    }
  }

  const disabled = occupied || pending;
  return <div className="panel"><section className="panel-content" aria-labelledby="memory-heading">
    <div className="panel-heading"><div><h2 id="memory-heading">Memory</h2><p>Manage what ARK remembers across sessions on this device.</p></div></div>
    {error && <p className="notice" role="alert">{error}</p>}
    <section className="settings-section">
      <h3>Memory settings</h3>
      <div className="settings-surface">
        <label className="toggle-row"><span>Recall and retain conversations</span><input className="switch" type="checkbox" checked={snapshot?.enabled ?? false} disabled={!snapshot || disabled} onChange={event => void mutate("memory_set_enabled", { enabled: event.target.checked })} /></label>
        <div className="settings-row"><div><p>ARK stores up to 5,000 completed desktop exchanges locally and recalls relevant past exchanges and saved facts. Start a message with &quot;remember that&quot; to save a fact until you delete it. Turning memory off pauses recall and automatic recording.</p></div></div>
      </div>
    </section>
    <section className="settings-section">
      <h3>{editing === undefined ? "Save a fact" : "Edit remembered fact"}</h3>
      <form className="settings-surface memory-form" onSubmit={event => {
        event.preventDefault();
        void mutate("memory_save", { id: editing ?? null, content: draft }).then(saved => {
          if (saved) { setDraft(""); setEditing(undefined); }
        });
      }}>
        <label htmlFor="memory-fact">Preference, project detail, or personal fact</label>
        <textarea id="memory-fact" value={draft} onChange={event => setDraft(event.target.value)} placeholder="I prefer concise technical explanations." rows={3} />
        <div className="memory-actions"><button className="primary" disabled={disabled || !draft.trim() || new TextEncoder().encode(draft.trim()).length > 800}><Plus size={15} />{editing === undefined ? "Save fact" : "Save changes"}</button>
        {editing !== undefined && <button className="secondary" type="button" onClick={() => { setEditing(undefined); setDraft(""); }}>Cancel</button>}</div>
      </form>
    </section>
    <section className="settings-section">
      <h3>Stored memories</h3>
      <div className="memory-search"><Search size={17} /><input aria-label="Search memories" value={query} disabled={pending} onChange={event => { setQuery(event.target.value); setHasMore(false); }} placeholder="Search memories" /></div>
      {snapshot?.entries.length ? <div className="settings-surface memory-list">
        {snapshot.entries.map(entry => <article className="memory-entry" key={entry.id}>
          <div className="memory-entry-meta"><strong>{entry.kind === "fact" ? "Saved fact" : "Conversation"}</strong><time>{new Date(entry.created_at).toLocaleString()}</time></div>
          <p>{entry.content}</p>
          {entry.reply && <details><summary>Previous reply</summary><p>{entry.reply}</p></details>}
          <div className="memory-actions">
            {entry.kind === "fact" && <button className="secondary" disabled={disabled} onClick={() => { setEditing(entry.id); setDraft(entry.content); }}><Pencil size={14} /> Edit</button>}
            <button className="secondary" disabled={disabled} onClick={() => void mutate("memory_forget", { id: entry.id })}><Trash2 size={14} /> Forget</button>
          </div>
        </article>)}
        {hasMore && <button className="secondary" disabled={pending} onClick={() => void loadMore()}>Load more</button>}
      </div> : <div className="empty-state"><Brain size={26} /><h3>{snapshot ? "No matching memories" : "Loading memory"}</h3><p>{snapshot && "Saved facts and completed conversations appear here."}</p></div>}
    </section>
    <section className="settings-section">
      <h3>Delete memory</h3>
      <div className="settings-surface settings-row"><div><p>Delete all saved facts and recorded conversations from persistent memory.</p>{confirmClear && <p>Confirm deletion of all stored memories.</p>}</div>
        {confirmClear ? <div className="memory-actions"><button className="secondary" disabled={disabled} onClick={() => void mutate("memory_clear").then(saved => { if (saved) setConfirmClear(false); })}>Delete all</button><button className="secondary" onClick={() => setConfirmClear(false)}>Cancel</button></div> : <button className="secondary" disabled={disabled || !snapshot} onClick={() => setConfirmClear(true)}>Clear memory</button>}
      </div>
    </section>
  </section></div>;
}


