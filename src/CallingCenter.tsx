import { invoke } from "@tauri-apps/api/core";
import { AudioLines, Phone, PhoneOff, RefreshCw, ShieldCheck } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import type { FormEvent } from "react";

type Mode = "sip" | "echo" | "conversation";
type Settings = {
  ari_port: number; ari_user: string; media_bind: string; media_peer: string;
  sip_server: string | null; caller_name: string; ring_seconds: number; max_seconds: number;
};
type Call = {
  id: string; mode: Mode; scheduled: boolean; phase: string; outcome: string | null;
  started: number; answered: number | null; finished: number | null;
  media: { received: number; sent: number; lost: number }; turns: number; error: string | null;
};
type Rule = { id: string; at: number; brief: string; after_reply: boolean };
type Status = { settings: Settings; credential_saved: boolean; whisper_installed: boolean;
  kokoro_installed: boolean; active: Call | null; history: Call[]; rules: Rule[] };
type Diagnostics = { asterisk_version: string; endpoint_state: string; registered_contacts: number;
  sip_transport_matches: boolean; ari_events: boolean; rtp_bind: boolean };

const modeNames: Record<Mode, string> = { sip: "SIP test", echo: "RTP echo test", conversation: "AI conversation" };
const timestamp = (value: number) => new Date(value).toLocaleString();
const label = (value: string) => value.charAt(0).toUpperCase() + value.slice(1).replace(/_/g, " ");

export function CallingCenter({ desktopBusy }: { desktopBusy: boolean }) {
  const [status, setStatus] = useState<Status>();
  const [draft, setDraft] = useState<Settings>();
  const [password, setPassword] = useState("");
  const [diagnostics, setDiagnostics] = useState<Diagnostics>();
  const [working, setWorking] = useState(false);
  const [notice, setNotice] = useState("");
  const [failure, setFailure] = useState("");
  const [when, setWhen] = useState("");
  const [brief, setBrief] = useState("");
  const [afterReply, setAfterReply] = useState(false);

  const refresh = useCallback(async () => {
    const result = await invoke<Status>("calling_status");
    setStatus(result);
    setDraft((current) => current ?? result.settings);
  }, []);

  useEffect(() => {
    let mounted = true;
    async function poll() {
      try {
        const result = await invoke<Status>("calling_status");
        if (!mounted) return;
        setStatus(result);
        setDraft((current) => current ?? result.settings);
      } catch (error) {
        if (mounted) setFailure(String(error));
      }
    }
    void poll();
    const timer = window.setInterval(() => void poll(), 750);
    return () => { mounted = false; window.clearInterval(timer); };
  }, []);

  async function perform(task: () => Promise<unknown>, success = "") {
    setWorking(true);
    setFailure("");
    setNotice("");
    try {
      await task();
      await refresh();
      setNotice(success);
    } catch (error) {
      setFailure(String(error));
    } finally {
      setWorking(false);
    }
  }

  function update<K extends keyof Settings>(key: K, value: Settings[K]) {
    setDraft((current) => current ? { ...current, [key]: value } : current);
    setDiagnostics(undefined);
  }

  function save(event: FormEvent) {
    event.preventDefault();
    if (!draft) return;
    void perform(async () => {
      await invoke("calling_save", { settings: draft, password: password || null, clearPassword: false });
      setPassword("");
      setDiagnostics(undefined);
    }, "Calling settings saved.");
  }

  function dial(mode: Mode) {
    if (!window.confirm("Place a " + modeNames[mode].toLowerCase() + " to the registered ark-owner account?")) return;
    void perform(() => invoke("calling_start", { mode }));
  }

  function arm(event: FormEvent) {
    event.preventDefault();
    const at = afterReply ? 0 : new Date(when).getTime();
    if (!Number.isFinite(at)) { setFailure("Choose a valid local time."); return; }
    const trigger = afterReply ? "after the next desktop reply finishes" : "at " + timestamp(at);
    if (!window.confirm("Allow one AI call to ark-owner " + trigger + " while ARK is running?")) return;
    void perform(async () => {
      await invoke("calling_arm", { at, brief, afterReply });
      setWhen("");
      setBrief("");
    }, "One call authorized.");
  }

  const active = status?.active;
  const saved = draft && status && JSON.stringify(draft) === JSON.stringify(status.settings);
  const canCall = !!saved && !!status?.credential_saved && !!status.settings.sip_server && !password && !working && !active && !desktopBusy;
  const voiceReady = !!status?.whisper_installed && !!status.kokoro_installed;
  return <div className="panel"><section className="panel-content" aria-labelledby="calling-heading">
    <div className="panel-heading"><div>
      <h2 id="calling-heading">Calling Center</h2>
      <p>Place private calls to your Linphone account through Asterisk and Tailscale.</p>
    </div></div>
    {failure && <p className="notice" role="alert">{failure}</p>}
    {notice && <p className="voice-feedback" role="status">{notice}</p>}
    {status && draft && <>
      <section className="settings-section">
        <h3>Live call</h3>
        <div className="settings-surface calling-status">
          <div><strong>{active ? modeNames[active.mode] + " · " + label(active.phase) : "No active call"}</strong>
            <p className="muted">{active
              ? active.media.received + " RTP received · " + active.media.sent + " sent · " + active.media.lost + " missing · " + active.turns + " AI turns"
              : "SIP checks ringing and a prompt. RTP echo checks both audio directions. AI conversation uses the local voice pipeline."}</p></div>
          {active && <button type="button" className="primary" onClick={() => void perform(() => invoke("calling_hangup"))}><PhoneOff size={16} aria-hidden="true" /> Hang up</button>}
        </div>
        <div className="voice-actions">
          <button className="secondary" type="button" disabled={!canCall} onClick={() => dial("sip")}><Phone size={16} aria-hidden="true" /> SIP test</button>
          <button className="secondary" type="button" disabled={!canCall} onClick={() => dial("echo")}><AudioLines size={16} aria-hidden="true" /> RTP echo test</button>
          <button className="primary" type="button" disabled={!canCall || !voiceReady} onClick={() => dial("conversation")}><Phone size={16} aria-hidden="true" /> Call Me</button>
        </div>
      </section>
      <section className="settings-section">
        <h3>Private SIP configuration</h3>
        <form onSubmit={save}>
          <div className="settings-surface calling-fields">
            <label>Asterisk ARI port on localhost<input type="number" min={1} max={65535} required value={draft.ari_port} onChange={(e) => update("ari_port", e.target.valueAsNumber || 0)} /></label>
            <label>ARI username<input required maxLength={48} value={draft.ari_user} onChange={(e) => update("ari_user", e.target.value)} /></label>
            <label>ARI password<input type="password" autoComplete="off" maxLength={256} value={password} placeholder={status.credential_saved ? "Saved in Windows Credential Manager" : "Enter the ARI password"} onChange={(e) => setPassword(e.target.value)} /></label>
            <label>Asterisk Tailscale IPv4<input value={draft.sip_server ?? ""} onChange={(e) => update("sip_server", e.target.value || null)} /></label>
            <label>Windows RTP bind IPv4<input required value={draft.media_bind} onChange={(e) => update("media_bind", e.target.value)} /></label>
            <label>Asterisk RTP source IPv4<input required value={draft.media_peer} onChange={(e) => update("media_peer", e.target.value)} /></label>
            <label>Caller display name<input required maxLength={48} value={draft.caller_name} onChange={(e) => update("caller_name", e.target.value)} /></label>
            <label>Ring timeout in seconds<input type="number" min={5} max={60} required value={draft.ring_seconds} onChange={(e) => update("ring_seconds", e.target.valueAsNumber || 0)} /></label>
            <label>Maximum connected time in seconds<input type="number" min={20} max={600} required value={draft.max_seconds} onChange={(e) => update("max_seconds", e.target.valueAsNumber || 0)} /></label>
          </div>
          <div className="voice-actions">
            <button className="primary" disabled={working || !!active}>Save settings</button>
            <button type="button" className="secondary" disabled={working || !!active || !saved || !status.credential_saved || !!password} onClick={() => void perform(async () => {
              setDiagnostics(await invoke<Diagnostics>("calling_diagnose"));
            })}><RefreshCw size={16} aria-hidden="true" /> Validate connection</button>
          </div>
        </form>
        {diagnostics && <dl className="data-list settings-surface">
          <div><dt>Asterisk</dt><dd>{diagnostics.asterisk_version}</dd></div>
          <div><dt>ARI event stream</dt><dd>{diagnostics.ari_events ? "Connected" : "Unavailable"}</dd></div>
          <div><dt>Private SIP transport</dt><dd>{diagnostics.sip_transport_matches ? "Matches saved Tailscale address" : "Address or UDP transport does not match"}</dd></div>
          <div><dt>Owner endpoint</dt><dd>{diagnostics.endpoint_state} · {diagnostics.registered_contacts} registered contacts</dd></div>
          <div><dt>Local RTP socket</dt><dd>{diagnostics.rtp_bind ? "Can bind. Run an echo test to verify end-to-end audio." : "Cannot bind to the saved Windows address"}</dd></div>
        </dl>}
      </section>
      <details className="settings-section settings-surface calling-guide">
        <summary><ShieldCheck size={17} aria-hidden="true" /> Asterisk and Linphone setup</summary>
        <ol>
          <li>Join the Ubuntu Asterisk host and your phone to the same Tailscale network. Use a Tailscale address on the Asterisk host for SIP.</li>
          <li>Apply the lab templates in <code>infrastructure/asterisk</code> using the host’s Tailscale IPv4. Generate separate ARI and SIP passwords. Keep ARI on host loopback port 8088.</li>
          <li>For WSL NAT, set the Windows RTP address to the WSL default gateway and the Asterisk RTP source to the WSL guest IPv4. Verify UDP access through the Windows firewall. For mirrored loopback, use 127.0.0.1 for both after testing it.</li>
          <li>In Linphone, register <strong>ark-owner</strong> with the separate SIP password, the Asterisk Tailscale address, UDP 5060, and PCMU. Leave the app in the foreground.</li>
          <li>Save and validate the connection. Run a SIP test, then an echo test, then an AI conversation. Verify foreground calls before trying locked-screen delivery.</li>
        </ol>
      </details>
      <section className="settings-section">
        <h3>Local call models</h3>
        <div className="settings-surface calling-status">
          <p className="muted">Whisper Small Q5_1 {status.whisper_installed ? "available" : "required"} · Kokoro {status.kokoro_installed ? "available" : "voice pack required"}</p>
          {!status.whisper_installed && <p className="muted">Place <code>ggml-small-q5_1.bin</code> in <code>models/stt</code>.</p>}
        </div>
      </section>
      <section className="settings-section">
        <h3>Autonomous calling rules</h3>
        <p className="muted">Authorize one call to ark-owner at a local time or after a desktop reply finishes. ARK must be running. Saving a changed SIP configuration disarms the rules.</p>
        <form onSubmit={arm}>
          <div className="settings-surface calling-fields">
            <label>Trigger<select value={afterReply ? "reply" : "time"} onChange={(e) => setAfterReply(e.target.value === "reply")}>
              <option value="time">At a local time</option><option value="reply">After the next desktop reply</option>
            </select></label>
            {!afterReply && <label>Local call time<input type="datetime-local" required value={when} onChange={(e) => setWhen(e.target.value)} /></label>}
            <label>Reason for calling<input required maxLength={200} value={brief} onChange={(e) => setBrief(e.target.value)} /></label>
          </div>
          <div className="voice-actions"><button className="secondary" disabled={!canCall || !voiceReady}>Arm one call</button></div>
        </form>
        {status.rules.length > 0 && <ul className="voice-packs settings-surface">{status.rules.map((rule) => (
          <li key={rule.id}><div><strong>{rule.brief}</strong><small>{rule.after_reply ? "Next desktop reply · expires " + timestamp(rule.at) : timestamp(rule.at)}</small></div>
            <button className="secondary" type="button" disabled={working} onClick={() => void perform(() => invoke("calling_disarm", { id: rule.id }))}>Disarm</button></li>
        ))}</ul>}
      </section>
      <section className="settings-section">
        <h3>Call history</h3>
        {status.history.length ? <ul className="activity-list settings-surface">{status.history.map((call) => (
          <li key={call.id}><span className="event-icon"><Phone size={16} aria-hidden="true" /></span><div><strong>{modeNames[call.mode]} · {label(call.outcome ?? "Unknown")}</strong>
            <p>{call.scheduled ? "Scheduled" : "Manual"} · {call.answered && call.finished ? Math.max(0, Math.round((call.finished - call.answered) / 1000)) + " s connected" : "No answer time"} · {call.media.received}/{call.media.sent} RTP packets · {call.turns} AI turns</p>
            {call.error && <p>{call.error}</p>}</div><time>{timestamp(call.started)}</time></li>
        ))}</ul> : <p className="muted">Completed and missed calls appear here.</p>}
      </section>
    </>}
  </section></div>;
}
