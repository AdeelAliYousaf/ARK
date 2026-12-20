import { Channel, invoke } from "@tauri-apps/api/core";
import { useState } from "react";
import { Square, Volume2 } from "lucide-react";

export type Provider = "kokoro" | "eleven_labs" | "sapi";
export type SpeechPreferences = {
  provider: Provider;
  kokoro_voice: string;
  sapi_voice: string;
  eleven_voice: string;
  speed: number;
  volume: number;
  auto_read: boolean;
  kokoro_threads: number | null;
  kokoro_continuous: boolean;
};
type VoicePack = { id: string; label: string; path: string | null; bytes: number; voices: string[]; managed: boolean };
export type SpeechStatus = {
  settings: SpeechPreferences;
  models: VoicePack[];
  key_saved: boolean;
  credential_error: string | null;
  sapi_voices: { id: string; label: string }[];
};
export type SpeechEvent =
  { kind: "preparing"; provider: Provider } |
  { kind: "provider"; provider: Provider } |
  { kind: "level"; rms: number } |
  { kind: "fallback"; reason: string } |
  { kind: "playback"; stats: { first_pcm_ms: number; longest_transition_ms: number; pcm_duration_ms: number; underruns: number; underrun_ms: number; synthesis: { first_segment_ms: number; total_ms: number; segments: number } } } |
  { kind: "finished"; error: string | null };

export const providerNames = { kokoro: "Kokoro", eleven_labs: "ElevenLabs", sapi: "Windows SAPI" };
type Usage = { character_count: number; character_limit: number; next_character_count_reset_unix: number | null };
type Progress = { received: number; total: number };

export function SpeechSettings({ status, refresh, preview, stop, occupied, speaking }: {
  status: SpeechStatus;
  refresh: () => Promise<void>;
  preview: (settings: SpeechPreferences) => Promise<void>;
  stop: () => Promise<void>;
  occupied: boolean;
  speaking: boolean;
}) {
  const [draft, setDraft] = useState(status.settings);
  const [key, setKey] = useState("");
  const [statusLine, setStatusLine] = useState("");
  const [notice, setNotice] = useState("");
  const [saving, setSaving] = useState(false);
  const [pack, setPack] = useState("");
  const [progress, setProgress] = useState<Progress>();
  const [usage, setUsage] = useState<Usage>();
  const installed = [...new Set(status.models.filter((model) => model.path).flatMap((model) => model.voices))].sort();
  const localVoiceUnavailable = !installed.includes(draft.kokoro_voice);

  function update<K extends keyof SpeechPreferences>(property: K, value: SpeechPreferences[K]) {
    setDraft((current) => ({ ...current, [property]: value }));
    setStatusLine("");
  }

  async function perform(task: () => Promise<unknown>, success?: string) {
    setSaving(true);
    setNotice("");
    setStatusLine("");
    try {
      await task();
      if (success) setStatusLine(success);
    } catch (cause) {
      setNotice(String(cause));
    } finally {
      setSaving(false);
    }
  }

  async function download(id: string) {
    const channel = new Channel<Progress>();
    channel.onmessage = setProgress;
    setPack(id);
    setProgress(undefined);
    try {
      await perform(async () => {
        await invoke("install_voice", { id, progress: channel });
        await refresh();
      }, "Voice pack installed.");
    } finally {
      setPack("");
    }
  }

  return <div className="voice-settings">
    <div className="voice-layout">
    <section className="settings-section">
    <h3>Voice engine</h3>
    <div className="voice-fields settings-surface">
      <label>Provider <select id="speech-provider" value={draft.provider} onChange={(event) => {
        const provider = event.target.value as Provider;
        setDraft((current) => ({ ...current, provider, auto_read: provider === "eleven_labs" ? false : current.auto_read }));
        setStatusLine("");
      }}>
        <option value="kokoro">Kokoro · offline</option><option value="sapi">Windows SAPI · offline</option>
        <option value="eleven_labs">ElevenLabs · cloud</option>
      </select></label>
      {draft.provider === "kokoro" && <label>Kokoro voice <select id="kokoro-voice" value={draft.kokoro_voice}
        onChange={(event) => update("kokoro_voice", event.target.value)}>
        {localVoiceUnavailable && <option value={draft.kokoro_voice}>{draft.kokoro_voice} · pack required</option>}
        {installed.map((voice) => <option key={voice}>{voice}</option>)}
      </select></label>}
      {draft.provider === "kokoro" && <label>Kokoro CPU threads
        <select value={draft.kokoro_threads ?? ""} onChange={(event) => update("kokoro_threads",
          event.target.value ? Number(event.target.value) : null)}>
          <option value="">Automatic</option>
          {[1, 2, 3, 4].map((threads) => <option key={threads} value={threads}>{threads}</option>)}
        </select>
      </label>}
      {draft.provider !== "eleven_labs" && <label>{draft.provider === "kokoro" ? "Fallback voice" : "Windows voice"}
        <select value={draft.sapi_voice} onChange={(event) => update("sapi_voice", event.target.value)}>
          <option value="">Windows default</option>
          {status.sapi_voices.map((voice) => <option key={voice.id} value={voice.id}>{voice.label}</option>)}
        </select>
      </label>}
      {draft.provider === "eleven_labs" && <label>ElevenLabs voice ID
        <input value={draft.eleven_voice} maxLength={64} onChange={(event) => update("eleven_voice", event.target.value)} />
      </label>}
    </div>
    </section>
    <section className="settings-section">
    <h3>Playback</h3>
    <div className="voice-fields settings-surface">
      <label className="range-field">Speed <input type="range" min={0.7} max={1.2} step={0.05} value={draft.speed}
        onChange={(event) => update("speed", event.target.valueAsNumber)} /> <output>{draft.speed.toFixed(2)}×</output></label>
      <label className="range-field">Volume <input type="range" min={0} max={1} step={0.05} value={draft.volume}
        onChange={(event) => update("volume", event.target.valueAsNumber)} /> <output>{Math.round(draft.volume * 100)}%</output></label>
      {draft.provider === "kokoro" && <label className="toggle-row"><span>Buffer manual Kokoro playback</span><input className="switch" type="checkbox"
        checked={draft.kokoro_continuous} onChange={(event) => update("kokoro_continuous", event.target.checked)} /></label>}
      {draft.provider !== "eleven_labs" && <label className="toggle-row"><span>Speak the full response automatically</span><input className="switch" type="checkbox"
        checked={draft.auto_read} onChange={(event) => update("auto_read", event.target.checked)} /></label>}
    </div>
    </section>
    </div>
    <div className="voice-actions">
      <button className="primary" disabled={saving || occupied} onClick={() => void perform(async () => {
        await invoke("save_speech", { settings: draft });
        await refresh();
      }, "Voice settings saved.")}>Save settings</button>
      <button className="secondary" disabled={saving || (occupied && !speaking)} onClick={() => void (speaking ? stop() : preview(draft))}>
        {speaking ? <Square size={14} aria-hidden="true" /> : <Volume2 size={16} aria-hidden="true" />}
        {speaking ? "Stop speech" : "Preview voice"}
      </button>
    </div>
    {statusLine && <p className="voice-feedback" role="status">{statusLine}</p>}
    {notice && <p className="notice" role="alert">{notice}</p>}
    {draft.provider === "eleven_labs" && <section className="settings-section">
      <h3>ElevenLabs account</h3>
      <p className="muted account-copy">{status.key_saved ? "API key stored in Windows Credential Manager." : "Save an API key to use ElevenLabs."} Playback needs approval each time and can use credits.</p>
      {status.credential_error && <p className="notice" role="alert">{status.credential_error}</p>}
      <div className="voice-fields settings-surface">
        <label>API key <input type="password" autoComplete="off" value={key} maxLength={256} onChange={(event) => setKey(event.target.value)} /></label>
      </div>
      <div className="voice-actions account-actions">
        <button className="secondary" disabled={!key || saving} onClick={() => void perform(async () => {
          try { await invoke("save_speech_key", { key }); } finally { setKey(""); }
          await refresh();
        }, "API key saved.")}>Save API key</button>
        <button className="secondary" disabled={!status.key_saved || saving} onClick={() => void perform(async () => {
          await invoke("remove_speech_key");
          setUsage(undefined);
          await refresh();
        }, "API key removed.")}>Remove key</button>
        <button className="secondary" disabled={!status.key_saved || saving} onClick={() => void perform(async () => {
          setUsage(await invoke<Usage>("speech_usage"));
        })}>Check usage</button>
      </div>
      {usage && <p>{usage.character_count.toLocaleString()} of {usage.character_limit.toLocaleString()} used this billing period
        {usage.next_character_count_reset_unix ? ` · Resets ${new Date(usage.next_character_count_reset_unix * 1000).toLocaleDateString()}` : ""}</p>}
    </section>}
    <section className="settings-section">
    <h3>Local voice packs</h3>
    <ul className="voice-packs settings-surface">
      {status.models.map((model) => <li key={model.id}>
        <div><strong>{model.label}</strong><small>{model.path ?? `${Math.round(model.bytes / 1e6)} MB download`}</small></div>
        {model.path ? model.managed ? <button className="secondary" disabled={saving || occupied} onClick={() => {
          if (window.confirm(`Remove ${model.label} from ARK’s managed voice packs?`)) {
            void perform(async () => {
              await invoke("remove_voice", { id: model.id });
              await refresh();
            }, "Voice pack removed.");
          }
        }}>Remove</button> : <span>Installed</span> : <button className="secondary" disabled={saving || occupied} onClick={() => void download(model.id)}>
          {pack === model.id ? (progress ? (progress.received === progress.total ? "Installing…" : `${Math.floor(progress.received * 100 / progress.total)}%`) : "Starting…") : "Download"}
        </button>}
      </li>)}
    </ul>
    </section>
  </div>;
}

