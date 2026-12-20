import { Activity as ActivityIcon, Brain, Monitor, Aperture, ArrowDownLeft, ArrowRight, AudioLines, Cpu, GitFork, ListChecks, MessageSquare, Mic, MicOff, Phone, Plus, RefreshCw, Square, Volume2 } from "lucide-react";
import { ScreenCenter } from "./ScreenCenter";
import { MemoryCenter } from "./MemoryCenter";
import { CallingCenter } from "./CallingCenter";
import { InternetMonitors } from "./InternetMonitors";
import Markdown from "react-markdown";
import remarkGfm from "remark-gfm";
import coreArtwork from "./assets/ark-core.jpg";

import { Channel, invoke } from "@tauri-apps/api/core";
import { useCallback, useEffect, useRef, useState } from "react";
import type { CSSProperties } from "react";
import { SpeechSettings, providerNames } from "./SpeechSettings";
import type { SpeechEvent, SpeechPreferences, SpeechStatus } from "./SpeechSettings";
import "./App.css";
import MorphOrb from "@/components/ui/ai-thiking-orb-and-input";
import type { MorphOrbHandle } from "@/components/ui/ai-thiking-orb-and-input";

type InternetMode = "auto" | "instant" | "balanced" | "deep";
type InternetReport = { mode: InternetMode; query: string; sources: { url: string; title: string; evidence: string; retrieved_at: string; published_at: string | null; extracted: boolean }[]; errors: string[]; duration_ms: number; cached: boolean };
type InternetProgress = { stage: string; detail: string };
type Message = { role: "user" | "assistant"; content: string; research?: InternetReport; citationWarning?: string };
type Model = { name: string; size: number };
type Details = { capabilities: string[] };
type Startup = { model: string; context_length: number; response_tokens: number; max_input_bytes: number; cpu_only: boolean; gpu_layers: number | null; base_url: string; config_path: string; internet: { enabled: boolean; mode: InternetMode; searxng_url: string | null; duckduckgo_fallback: boolean; timeout_seconds: number; cache_seconds: number } };
type Metrics = { eval_count: number; total_duration: number; load_duration: number; done_reason: string; cpu_fallback: boolean; memory_warning?: string | null; research?: InternetReport; citation_warning?: string };
type Activity = { id: number; time: string; title: string; description: string };
type Page = "Command Center" | "Intelligence" | "Activity" | "Voice" | "Calling Center" | "Memory" | "Screen Control";

const nav = [
  { name: "Command Center", icon: MessageSquare },
  { name: "Intelligence", icon: Cpu },
  { name: "Voice", icon: AudioLines },
  { name: "Calling Center", icon: Phone },
  { name: "Screen Control", icon: Monitor },
  { name: "Memory", icon: Brain },
  { name: "Activity", icon: ActivityIcon },
] as const;
const prompts = [
  { title: "Think through a decision", prompt: "Help me think through a decision.", icon: GitFork },
  { title: "Outline a project", prompt: "Help me outline a project plan.", icon: ListChecks },
  { title: "Break down a concept", prompt: "Help me understand a technical concept.", icon: MessageSquare },
];
const markdownPlugins = [remarkGfm];

const errorText = (cause: unknown) => cause instanceof Error ? cause.message : String(cause);

export default function App() {
  const [page, setPage] = useState<Page>("Command Center");
  const [startup, setStartup] = useState<Startup>();
  const [models, setModels] = useState<Model[]>([]);
  const [model, setModel] = useState("");
  const [details, setDetails] = useState<Details>();
  const [warmingModel, setWarmingModel] = useState("");
  const [connection, setConnection] = useState<"checking" | "online" | "offline">("checking");
  const [connectionError, setConnectionError] = useState("");
  const [modelError, setModelError] = useState("");
  const [chatError, setChatError] = useState("");
  const [messages, setMessages] = useState<Message[]>([]);
  const [presentingReply, setPresentingReply] = useState(false);
  const [inFlight, setInFlight] = useState("");
  const [streamingAnswer, setStreamingAnswer] = useState("");
  const [screenBusy, setScreenBusy] = useState(false);
  const [busy, setBusy] = useState(false);
  const [stopping, setStopping] = useState(false);
  const [speaking, setSpeaking] = useState(false);
  const [dictation, setDictation] = useState<"Preparing microphone" | "Listening" | "Transcribing">();
  const dictating = !!dictation;
  const [muted, setMuted] = useState(false);
  const [mutePending, setMutePending] = useState(false);
  const [voiceStatus, setVoiceStatus] = useState<SpeechStatus>();
  const [voiceError, setVoiceError] = useState("");
  const [level, setLevel] = useState(0);
  const [speechProvider, setSpeechProvider] = useState("");
  const [preparingSpeech, setPreparingSpeech] = useState(false);
  const [prompt, setPrompt] = useState("");
  const [activity, setActivity] = useState<Activity[]>([]);
  const [internetMode, setInternetMode] = useState<InternetMode>();
  const [internetDisabled, setInternetDisabled] = useState(false);
  const [internetProgress, setInternetProgress] = useState<InternetProgress>();
  const [reducedMotion, setReducedMotion] = useState(false);
  const orb = useRef<MorphOrbHandle>(null);
  const thread = useRef<HTMLDivElement>(null);
  const [followThread, setFollowThread] = useState(true);
  const requestActive = useRef(false);
  const microphoneActive = useRef(false);
  const playbackActive = useRef(false);
  const refreshId = useRef(0);
  const activityId = useRef(0);

  const record = useCallback((title: string, description: string) => {
    const item = { id: ++activityId.current, time: new Date().toLocaleTimeString(), title, description };
    setActivity((items) => [item, ...items].slice(0, 50));
  }, []);

  const refreshSpeech = useCallback(async () => {
    setVoiceStatus(await invoke<SpeechStatus>("speech_status"));
    setVoiceError("");
  }, []);

  useEffect(() => {
    void refreshSpeech().catch((cause: unknown) => setVoiceError(errorText(cause)));
  }, [refreshSpeech]);

  function speechChannel() {
    const channel = new Channel<SpeechEvent>();
    channel.onmessage = (event) => {
      if (event.kind === "level") setLevel(event.rms);
      if (event.kind === "provider" || event.kind === "preparing") {
        setSpeaking(true);
        setPreparingSpeech(event.kind === "preparing");
        setSpeechProvider(providerNames[event.provider]);
      }
      if (event.kind === "fallback") record("Voice switched to Windows SAPI", event.reason);
      if (event.kind === "playback") {
        record("Voice playback", `${event.stats.first_pcm_ms} ms to audio Â· ${event.stats.synthesis.total_ms} ms synthesis Â· longest transition ${event.stats.longest_transition_ms} ms Â· ${event.stats.underruns} buffer underruns`);
      }
      if (event.kind === "finished") {
        setSpeaking(false);
        setPreparingSpeech(false);
        setLevel(0);
        if (event.error) setChatError(event.error);
      }
    };
    return channel;
  }

  const refresh = useCallback(async (signal?: AbortSignal) => {
    const id = ++refreshId.current;
    setConnection("checking");
    setConnectionError("");
    try {
      const config = await invoke<Startup>("startup");
      if (signal?.aborted || id !== refreshId.current) return;
      setStartup(config);
      const installed = await invoke<Model[]>("list_models");
      if (signal?.aborted || id !== refreshId.current) return;
      setModels(installed);
      setModel((current) => installed.some(({ name }) => name === current) ? current :
        installed.find(({ name }) => name === config.model)?.name ?? installed[0]?.name ?? "");
      setConnection("online");
    } catch (cause) {
      if (signal?.aborted || id !== refreshId.current) return;
      setConnection("offline");
      setConnectionError(errorText(cause));
    }
  }, []);

  useEffect(() => {
    const controller = new AbortController();
    void refresh(controller.signal);
    return () => controller.abort();
  }, [refresh]);

  useEffect(() => {
    if (!model || connection !== "online") return;
    let active = true;
    void invoke<Details>("inspect_model", { model }).then(async (result) => {
      if (!active) return;
      setDetails(result);
      if (!result.capabilities.includes("completion")) return;
      setWarmingModel(model);
      try {
        await invoke("preload_model", { model });
      } catch {
        // Generation handles its own connection errors and CPU retry.
      } finally {
        if (active) setWarmingModel("");
      }
    }).catch((cause: unknown) => {
      if (active) setModelError(errorText(cause));
    });
    return () => { active = false; };
  }, [model, connection]);

  useEffect(() => {
    const element = thread.current;
    if (page === "Command Center" && element && followThread) {
      element.scrollTop = element.scrollHeight;
    }
  }, [messages, presentingReply, inFlight, streamingAnswer, page, followThread]);

  useEffect(() => {
    if (page === "Command Center") orb.current?.focus();
  }, [page]);

  const ready = connection === "online" && details?.capabilities.includes("completion");
  const occupied = busy || speaking || dictating || screenBusy;
  const state = dictation ?? (speaking ? (preparingSpeech ? "Preparing speech" : "Speaking") : busy ? (streamingAnswer ? "Responding" : "Processing") : presentingReply ? "Finishing reply" :
    connection === "checking" ? "Connecting" : connection === "offline" ? "Offline" :
      warmingModel === model && ready ? "Loading model" : ready ? "Ready" : "Setup required");
  const maxBytes = startup?.max_input_bytes ?? 0;
  const promptBytes = new TextEncoder().encode(prompt.trim()).length;

  function reset() {
    if (occupied || requestActive.current) return;
    setFollowThread(true);
    setMessages([]);
    newQuestion();
    setPage("Command Center");
  }

  function newQuestion() {
    setChatError("");
    orb.current?.newQuestion();
  }

  async function generateReply(text: string, signal: AbortSignal) {
    const content = text.trim();
    if (occupied || requestActive.current) throw new Error("ARK is already working.");
    if (!ready) throw new Error("Choose a connected chat model in Intelligence.");
    if (!content) throw new Error("Enter a message.");
    if (new TextEncoder().encode(content).length > maxBytes) {
      throw new Error(`Messages can contain up to ${maxBytes} bytes.`);
    }
    requestActive.current = true;
    const question: Message = { role: "user", content };
    const outgoing = [...messages.slice(-100), question].map(({role, content}) => ({role, content}));
    const output = new Channel<string>();
    const internetOutput = new Channel<InternetProgress>();
    internetOutput.onmessage = (event) => {
      if (requestActive.current) setInternetProgress(event);
    };
    let answer = "";
    output.onmessage = (delta) => {
      if (!requestActive.current) return;
      answer += delta;
      setStreamingAnswer(answer);
    };
    setPrompt("");
    setChatError("");
    setBusy(true);
    setInFlight(content);
    setStreamingAnswer("");
    setPresentingReply(true);
    setFollowThread(true);

    try {
      const metrics = await invoke<Metrics>("generate", {
        model, messages: outgoing, output, internet: { output: internetOutput, mode: internetMode ?? null, disabled: internetDisabled },
        speechOutput: voiceStatus?.settings.auto_read ? speechChannel() : null,
      });
      if (signal.aborted) throw new Error("Generation cancelled.");
      if (!answer.trim()) throw new Error("The model finished without generating text.");
      setMessages((history) => [...history, question, { role: "assistant", content: answer, research: metrics.research, citationWarning: metrics.citation_warning }]);
      if (metrics.research) record("Internet research completed", `${metrics.research.sources.length} sources · ${metrics.research.duration_ms} ms${metrics.research.cached ? " · cached" : ""}`);
      if (metrics.memory_warning) setChatError(metrics.memory_warning);
      if (metrics.done_reason === "length") setChatError("The response reached the configured token limit.");
      record("Generation completed", `${model} Â· ${metrics.eval_count} tokens Â· ${(metrics.total_duration / 1e9).toFixed(1)} s${metrics.cpu_fallback ? " Â· CPU fallback" : ""}`);
      return answer;
    } catch (cause) {
      const message = signal.aborted ? "Generation cancelled." : errorText(cause);
      setPresentingReply(false);
      if (signal.reason !== "new-question" && !(microphoneActive.current && message === "Generation cancelled.")) {
        setPrompt((draft) => draft || content);
        setChatError(message);
      }
      record(message === "Generation cancelled." ? "Generation cancelled" : "Generation failed", message);
      throw cause;
    } finally {
      output.onmessage = () => {};
      internetOutput.onmessage = () => {};
      setInternetProgress(undefined);
      requestActive.current = false;
      setInFlight("");
      setStreamingAnswer("");
      setBusy(false);
      setStopping(false);
    }
  }

  async function submitOrb(text: string, signal: AbortSignal) {
    signal.throwIfAborted();
    const cancelRequest = () => void stop();
    signal.addEventListener("abort", cancelRequest, { once: true });
    try {
      return await generateReply(text, signal);
    } finally {
      signal.removeEventListener("abort", cancelRequest);
    }
  }

  async function stop() {
    if (stopping) return;
    setStopping(true);
    try {
      await invoke("cancel");
    } catch (cause) {
      setChatError(errorText(cause));
      setStopping(false);
    }
  }

  async function playSpeech(preview?: SpeechPreferences) {
    if (occupied || requestActive.current || playbackActive.current) return;
    const text = preview ? undefined : messages[messages.length - 1]?.content;
    if (!preview && !text) return;
    const provider = (preview || voiceStatus?.settings)?.provider;
    playbackActive.current = true;
    setChatError("");
    setSpeaking(true);
    setPreparingSpeech(false);
    setSpeechProvider(provider ? providerNames[provider] : "");
    try {
      await invoke("play_speech", { text, preview, output: speechChannel() });
    } catch (cause) {
      setChatError(errorText(cause));
    } finally {
      playbackActive.current = false;
      setSpeaking(false);
      setPreparingSpeech(false);
      setLevel(0);
      setStopping(false);
    }
  }

  async function stopSpeech() {
    try {
      await invoke("stop_speech");
    } catch (cause) {
      setChatError(errorText(cause));
    }
  }

  async function dictate() {
    if ((requestActive.current && !speaking) || microphoneActive.current || muted || mutePending) return;
    microphoneActive.current = true;
    setChatError("");
    setDictation("Preparing microphone");
    const progress = new Channel<"listening" | "transcribing">();
    progress.onmessage = (phase) => setDictation(phase === "listening" ? "Listening" : "Transcribing");
    try {
      const text = await invoke<string | null>("dictate", { bargeIn: requestActive.current && speaking, progress });
      if (text) {
        setPrompt((draft) => [draft.trimEnd(), text.trim()].filter(Boolean).join(" "));
        orb.current?.focus();
      }
    } catch (cause) {
      setChatError(errorText(cause));
    } finally {
      progress.onmessage = () => {};
      microphoneActive.current = false;
      setDictation(undefined);
      setStopping(false);
    }
  }

  async function setMicrophoneMute(next: boolean) {
    setMutePending(true);
    try {
      await invoke("mute_microphone", { muted: next });
      setMuted(next);
    } catch (cause) {
      setChatError(errorText(cause));
    } finally {
      setMutePending(false);
    }
  }

  const connectionLabel = connection === "online" ? "Connected locally" : connection === "checking" ? "Checking connection" : "Connection unavailable";
  const audioLabel = dictation ?? (speaking ? (preparingSpeech ? "Preparing " : "Playing ") + (speechProvider || "speech") : "");
  const warning = chatError || connectionError || modelError;

  function choosePrompt(value: string) {
    setPrompt(value);
    orb.current?.focus();
  }

  return (
    <div className={reducedMotion ? "app reduced-motion" : "app"}>
      <aside className="rail" aria-label="ARK workspace">
        <button type="button" className="brand" aria-label="ARK Command Center" onClick={() => setPage("Command Center")}>
          <span className="mark"><Aperture strokeWidth={1.8} aria-hidden="true" /></span>
          <strong>ARK</strong>
        </button>
        <button className="new-session" type="button" onClick={reset} disabled={occupied} aria-label="New session" title="New session">
          <Plus size={17} aria-hidden="true" /><span>New session</span>
        </button>
        <nav aria-label="Workspace">
          {nav.map(({ name, icon: Icon }) => (
            <button key={name} type="button" className={"nav-item" + (name === page ? " active" : "")}
              title={name} aria-label={name} aria-current={name === page ? "page" : undefined} onClick={() => setPage(name)}>
              <Icon size={18} strokeWidth={1.7} aria-hidden="true" /><span>{name}</span>
            </button>
          ))}
        </nav>
        <div className="rail-footer" title={"Ollama Â· " + connectionLabel}>
          <span className={"indicator " + connection} />
          <div><strong>Ollama</strong><small>{connectionLabel}</small></div>
        </div>
      </aside>

      <main className="workspace">
        <header className="topbar">
          <h1>{page}</h1>
          {audioLabel && <span className="audio-state" aria-live="polite">
            <span className={"audio-meter" + (speaking ? " amplitude-core" : "")} aria-hidden="true"
              style={{ "--audio-level": level } as CSSProperties}><i /><i /><i /><i /><i /></span>
            <span>{audioLabel}</span>
          </span>}
          {page === "Intelligence"
            ? <div className="model-button"><Cpu size={16} aria-hidden="true" /><span>{model || "No active model"}</span></div>
            : <button type="button" className="model-button" onClick={() => setPage("Intelligence")}
              aria-label={model ? "Manage active model, " + model : "Choose a model"} title="Manage the active model">
              <Cpu size={16} aria-hidden="true" /><span>{model || "Choose a model"}</span><ArrowRight size={13} aria-hidden="true" />
            </button>}
        </header>

          <section className="command" aria-label="Command Center" hidden={page !== "Command Center"} data-reading-history={!followThread || undefined}>
            <div className="thread" ref={thread} onScroll={(event) => {
              const { scrollHeight, scrollTop, clientHeight } = event.currentTarget;
              setFollowThread(scrollHeight - scrollTop - clientHeight < 130);
            }}>
              {!messages.length && !busy && (
                <div className="welcome content-width">
                  <div className="welcome-hero">
                    <img className="core-art" src={coreArtwork} alt="" fetchPriority="high" />
                    <div className="hero-copy">
                      <h2>What are we<br className="hero-break" /> working on?</h2>
                      <p>Ask a question, work through an idea, or start with your voice.</p>
                    </div>
                  </div>
                  <div className="suggestions" aria-label="Suggested prompts">
                    {prompts.map(({ title, prompt: suggestion, icon: Icon }) => (
                      <button key={title} type="button" onClick={() => choosePrompt(suggestion)}>
                        <Icon size={18} aria-hidden="true" /><span>{title}</span><ArrowDownLeft className="suggestion-arrow" size={15} aria-hidden="true" />
                      </button>
                    ))}
                  </div>
                </div>
              )}
              {(messages.length > 0 || busy) && (
                <div className="turns content-width" aria-label="Conversation">
                  {messages.map((message, index) => <Turn key={index} message={message} />)}
                  {!!messages.length && !busy && !presentingReply && (
                    <button className="secondary speak-action" type="button" onClick={() => void (speaking ? stopSpeech() : playSpeech())} disabled={stopping || dictating}>
                      {speaking ? <Square size={15} aria-hidden="true" /> : <Volume2 size={16} aria-hidden="true" />}
                      {speaking ? "Stop speech" : "Read last response aloud"}
                    </button>
                  )}
                  {inFlight && <Turn message={{ role: "user", content: inFlight }} />}
                  {internetProgress && <div className="internet-progress" role="status"><ActivityIcon size={16} aria-hidden="true" /> <strong>{internetProgress.stage}</strong> {internetProgress.detail}</div>}
                  {streamingAnswer && <Turn message={{ role: "assistant", content: streamingAnswer }} />}
                  {presentingReply && <div className="turn-arrival" aria-hidden="true" />}
                </div>
              )}
            </div>
            <footer className="console content-width">
              {warning && <p role="alert" className="notice">{warning}</p>}
              <MorphOrb ref={orb} onSubmit={submitOrb} conversation={{ draft: prompt, onDraftChange: setPrompt, onSettled: () => setPresentingReply(false) }}
                disabled={!ready || occupied || promptBytes > maxBytes} minThinkMs={0} />
              <div className="console-meta">
                <span className="console-status"><span className={"indicator " + connection} /><span role="status">{state}</span></span>
                {promptBytes > maxBytes && maxBytes > 0 && <span>{promptBytes} / {maxBytes} bytes</span>}
                <div className="composer-tools">
                  {busy && <button type="button" className="primary" onClick={() => void stop()} disabled={stopping}><Square size={14} aria-hidden="true" />{stopping ? "Stoppingâ€¦" : "Stop"}</button>}
                  <button type="button" className="secondary new-question" onClick={newQuestion} disabled={dictating}><Plus size={15} aria-hidden="true" />New question</button>
                  <button type="button" className="secondary dictation" aria-label={dictation === "Listening" ? "Stop mic" : dictating ? "Cancel dictation" : speaking ? "Interrupt & dictate" : "Dictate"}
                    disabled={(busy && !speaking && !dictating) || muted || mutePending || stopping || !startup}
                    onClick={() => void (dictating ? stop() : dictate())}>
                    {muted ? <MicOff size={17} aria-hidden="true" /> : <Mic size={17} aria-hidden="true" />}
                    <span>{dictation === "Listening" ? "Stop mic" : dictating ? "Cancel dictation" : speaking ? "Interrupt & dictate" : "Dictate"}</span>
                  </button>
                </div>
              </div>
            </footer>
          </section>

        {page === "Intelligence" && (
          <div className="panel">
            <section className="panel-content" aria-labelledby="intelligence-heading">
              <div className="panel-heading">
                <div><h2 id="intelligence-heading">Intelligence</h2><p>Manage the local model and device preferences for this session.</p></div>
                <button className="secondary" type="button" onClick={() => {
                  setDetails(undefined);
                  setModelError("");
                  void refresh();
                }} disabled={busy || connection === "checking"}><RefreshCw size={16} aria-hidden="true" /> Refresh</button>
              </div>
              {warning && <p role="alert" className="notice">{warning}</p>}
              <section className="settings-section">
                <h3>Model and runtime</h3>
                <div className="settings-surface">
                  <div className="settings-row model-row">
                    <div><label htmlFor="model">Active model</label><p>{connection === "online" && !models.length ? "Install a model in Ollama, then refresh." : "Choose from the models installed in Ollama."}</p></div>
                    <select id="model" value={model} disabled={busy || connection !== "online" || !models.length} onChange={(event) => {
                      setDetails(undefined);
                      setModelError("");
                      setModel(event.target.value);
                    }}>
                      {!models.length && <option value="">No local models found</option>}
                      {models.map((item) => <option key={item.name} value={item.name}>{item.name} Â· {(item.size / 1e9).toFixed(1)} GB</option>)}
                    </select>
                  </div>
                  <dl className="data-list">
                    <div><dt>Capabilities</dt><dd>{details?.capabilities.length
                      ? <ul className="capabilities">{details.capabilities.map((item) => <li key={item}>{item}</li>)}</ul>
                      : "Unavailable"}</dd></div>
                    <div><dt>Context window</dt><dd>{startup ? startup.context_length.toLocaleString() + " tokens" : "Unavailable"}</dd></div>
                    <div><dt>Response limit</dt><dd>{startup ? startup.response_tokens.toLocaleString() + " tokens" : "Unavailable"}</dd></div>
                    <div><dt>Acceleration</dt><dd>{startup ? (startup.cpu_only ? "CPU only" :
                      startup.gpu_layers === null ? "Automatic with CPU fallback" : startup.gpu_layers + " GPU layers requested Â· CPU fallback available") : "Unavailable"}</dd></div>
                    <div><dt>Endpoint</dt><dd className="technical">{startup?.base_url || "Unavailable"}</dd></div>
                    <div><dt>Configuration file</dt><dd className="technical">{startup?.config_path || "Unavailable"}</dd></div>
                  </dl>
                </div>
              </section>
              <section className="settings-section">
                <h3>Internet intelligence</h3>
                <div className="settings-surface">
                  <label className="toggle-row"><span>Allow public internet retrieval in chat</span><input className="switch" type="checkbox" checked={!!startup?.internet.enabled && !internetDisabled} disabled={occupied || !startup?.internet.enabled} onChange={(event) => setInternetDisabled(!event.target.checked)} /></label>
                  <div className="settings-row model-row"><div><label htmlFor="research-mode">Research mode</label><p>Automatic selection or a manual research budget.</p></div><select id="research-mode" disabled={occupied || internetDisabled} value={internetMode ?? startup?.internet.mode ?? "auto"} onChange={(event) => setInternetMode(event.target.value as InternetMode)}><option value="auto">Automatic</option><option value="instant">Instant</option><option value="balanced">Balanced</option><option value="deep">Deep research</option></select></div>
                  <dl className="data-list"><div><dt>Search provider</dt><dd>{startup?.internet.searxng_url ? "Local SearXNG" : startup?.internet.duckduckgo_fallback ? "DuckDuckGo fallback" : "Unavailable"}</dd></div><div><dt>Research time limit</dt><dd>{startup?.internet.timeout_seconds ?? "–"} seconds</dd></div><div><dt>Temporary cache</dt><dd>{startup?.internet.cache_seconds ?? "–"} seconds</dd></div></dl>
                </div>
              </section>
              <InternetMonitors disabled={occupied} enabled={!!startup?.internet.enabled} />
              <section className="settings-section">
                <h3>Session preferences</h3>
                <div className="settings-surface">
                  <label className="toggle-row"><span>Reduce animation for this session</span><input className="switch" type="checkbox" checked={reducedMotion} onChange={(event) => setReducedMotion(event.target.checked)} /></label>
                  <label className="toggle-row"><span>Mute ARK microphone for this session</span><input className="switch" type="checkbox" checked={muted} disabled={mutePending || !startup} onChange={(event) => void setMicrophoneMute(event.target.checked)} /></label>
                </div>
              </section>
            </section>
          </div>
        )}

        {page === "Voice" && <div className="panel"><section className="panel-content" aria-labelledby="voice-heading">
          <div className="panel-heading"><div><h2 id="voice-heading">Voice</h2><p>Choose how ARK sounds and when it reads replies aloud.</p></div></div>
          {chatError && <p className="notice" role="alert">{chatError}</p>}
          {voiceStatus ? <SpeechSettings status={voiceStatus} refresh={refreshSpeech}
            preview={playSpeech} stop={stopSpeech} occupied={occupied} speaking={speaking} />
            : voiceError ? <p className="notice" role="alert">{voiceError}</p> : <p className="muted" role="status">Loading voice settingsâ€¦</p>}
        </section></div>}

        {page === "Screen Control" && <ScreenCenter model={model} vision={!!(ready && details?.capabilities.includes("vision"))} occupied={busy || speaking || dictating} onBusy={setScreenBusy} />}
        {page === "Memory" && <MemoryCenter occupied={occupied} />}
        {page === "Calling Center" && <CallingCenter desktopBusy={occupied} />}

        {page === "Activity" && <div className="panel"><section className="panel-content" aria-labelledby="activity-heading">
          <div className="panel-heading"><div><h2 id="activity-heading">Activity</h2><p>Model responses, speech playback, and errors from this session.</p></div></div>
          {activity.length ? <div className="settings-surface activity-surface">
            <div className="activity-columns" aria-hidden="true"><span>Event</span><span>Time</span></div>
            <ul className="activity-list">{activity.map((item) => (
              <li key={item.id}>
                <span className="event-icon" aria-hidden="true">{item.title.startsWith("Voice") ? <AudioLines size={17} /> : <ActivityIcon size={17} />}</span>
                <div><strong>{item.title}</strong><p>{item.description}</p></div>
                <time>{item.time}</time>
              </li>
            ))}</ul>
          </div> : <div className="empty-state">
            <ActivityIcon size={27} strokeWidth={1.6} aria-hidden="true" />
            <h3>No activity yet</h3><p>Start a conversation or preview a voice to see an event here.</p>
            <button className="secondary" type="button" onClick={() => setPage("Command Center")}>Open Command Center <ArrowRight size={16} aria-hidden="true" /></button>
          </div>}
        </section></div>}
      </main>
    </div>
  );
}

function Turn({ message }: { message: Message }) {
  return <article className={"turn " + message.role}>
    <div className="turn-label">
      {message.role === "assistant" && <Aperture size={16} aria-hidden="true" />}
      <span>{message.role === "user" ? "You" : "ARK"}</span>
    </div>
    <div className="turn-copy">
      {message.role === "user" ? <p>{message.content}</p> :
        <Markdown remarkPlugins={markdownPlugins} skipHtml disallowedElements={["img", "a"]} unwrapDisallowed>{message.content}</Markdown>}
      {message.research && <details className="internet-report"><summary>Internet evidence · {message.research.sources.length} sources · {(message.research.duration_ms / 1000).toFixed(1)} s</summary>
        {message.citationWarning && <p className="notice" role="status">{message.citationWarning}</p>}
        <p className="technical">{message.research.query} · {message.research.mode}{message.research.cached ? " · cached" : ""}</p>
        {message.research.sources.map((source, index) => <section className="internet-source" key={source.url + index}><strong>[{index + 1}] {source.title || source.url}</strong><p className="technical">{source.url}</p><small>{source.extracted ? "Page read" : "Search snippet"} · Retrieved {new Date(source.retrieved_at).toLocaleString()}{source.published_at ? ` · Published ${source.published_at}` : ""}</small><details><summary>Evidence</summary><p>{source.evidence}</p></details></section>)}
        {message.research.errors.length > 0 && <details><summary>Retrieval diagnostics ({message.research.errors.length})</summary><ul>{message.research.errors.map((error, index) => <li key={index}>{error}</li>)}</ul></details>}
      </details>}
    </div>
  </article>;
}

