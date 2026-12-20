import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Check, Crosshair, Eye, Monitor, RefreshCw, Square } from "lucide-react";

type Target = { id: string; pid: number; thread: number; title: string };
type Point = { x: number; y: number };
type Action =
  | ({ kind: "click" | "double_click" | "right_click" } & Point)
  | ({ kind: "scroll"; lines: number } & Point)
  | { kind: "type"; text: string }
  | { kind: "press"; key: string }
  | { kind: "done" | "blocked" };
type Proposal = {
  session_id: number; proposal_id: number; title: string; width: number; height: number;
  image: string; decision: { reason: string; action: Action }; applied: number;
};
type Outcome = { message: string; observed: boolean; image: string | null };

function describe(action: Action) {
  switch (action.kind) {
    case "click": return "Click at the marked point";
    case "double_click": return "Double-click at the marked point";
    case "right_click": return "Right-click at the marked point";
    case "scroll": return `Scroll ${action.lines > 0 ? "up" : "down"} ${Math.abs(action.lines)} lines at the marked point`;
    case "type": return `Type: ${action.text}`;
    case "press": return `Press ${action.key.replace(/_/g, " + ").toUpperCase()}`;
    case "done": return "Task complete";
    case "blocked": return "Needs your attention";
  }
}

const terminal = (action: Action) => action.kind === "done" || action.kind === "blocked";

export function ScreenCenter({ model, vision, occupied, onBusy }: {
  model: string; vision: boolean; occupied: boolean; onBusy: (busy: boolean) => void;
}) {
  const [windows, setWindows] = useState<Target[]>([]);
  const [targetId, setTargetId] = useState("");
  const [task, setTask] = useState("");
  const [loadingWindows, setLoadingWindows] = useState(false);
  const [phase, setPhase] = useState("");
  const [session, setSession] = useState<number>();
  const [proposal, setProposal] = useState<Proposal>();
  const [preview, setPreview] = useState("");
  const [notice, setNotice] = useState("");
  const [executed, setExecuted] = useState<string[]>([]);
  const [error, setError] = useState("");
  const lifecycle = useRef({ generation: 0, active: false });
  const running = !!phase;
  const target = windows.find(item => item.id === targetId);
  const decision = proposal?.decision;
  const isTerminal = !!decision && terminal(decision.action);
  const finished = isTerminal || (!proposal && !!notice && !session);

  useEffect(() => {
    let mounted = true;
    const control = lifecycle.current;
    void invoke<Target[]>("screen_windows").then(result => {
      if (mounted) setWindows(result);
    }).catch((cause: unknown) => {
      if (mounted) setError(String(cause));
    });
    return () => {
      mounted = false;
      control.generation++;
      if (control.active) void invoke("screen_stop").catch(() => {});
      onBusy(false);
    };
  }, [onBusy]);

  async function refresh() {
    setLoadingWindows(true);
    try {
      setWindows(await invoke<Target[]>("screen_windows"));
      setError("");
    } catch (cause) {
      setError(String(cause));
    } finally {
      setLoadingWindows(false);
    }
  }

  function startWork(label: string) {
    const id = ++lifecycle.current.generation;
    setPhase(label);
    setError("");
    onBusy(true);
    lifecycle.current.active = true;
    return id;
  }

  function endWork(id: number) {
    if (lifecycle.current.generation === id) {
      setPhase("");
      onBusy(false);
    }
  }

  function show(result: Proposal) {
    setSession(result.session_id);
    setProposal(result);
    setPreview(result.image);
    if (terminal(result.decision.action)) lifecycle.current.active = false;
  }

  async function start() {
    if (!target || running) return;
    const id = startWork("Observing window and planning");
    setSession(undefined);
    setProposal(undefined);
    setPreview("");
    setNotice("");
    setExecuted([]);
    try {
      const result = await invoke<Proposal>("screen_start", { model, target, task });
      if (lifecycle.current.generation === id) show(result);
    } catch (cause) {
      if (lifecycle.current.generation === id) { setError(String(cause)); lifecycle.current.active = false; }
    } finally { endWork(id); }
  }

  async function next() {
    if (session === undefined || running) return;
    const id = startWork("Observing window and planning");
    setProposal(undefined);
    try {
      const result = await invoke<Proposal>("screen_next", { sessionId: session });
      if (lifecycle.current.generation === id) show(result);
    } catch (cause) {
      if (lifecycle.current.generation === id) setError(String(cause));
    } finally { endWork(id); }
  }

  async function approve() {
    if (!proposal || running || isTerminal) return;
    const id = startWork("Checking approved target and sending input");
    setProposal(undefined);
    try {
      const outcome = await invoke<Outcome>("screen_approve", { sessionId: proposal.session_id, proposalId: proposal.proposal_id });
      if (lifecycle.current.generation !== id) return;
      setNotice(outcome.message);
      setExecuted(previous => [...previous, describe(proposal.decision.action)]);
      if (outcome.image) setPreview(outcome.image);
      if (!outcome.observed) {
        lifecycle.current.active = false;
        setSession(undefined);
        return;
      }
      if (proposal.applied + 1 >= 20) {
        setNotice("The task reached the 20-action limit. Review the result.");
        setSession(undefined);
        lifecycle.current.active = false;
        return;
      }
      setPhase("Verifying result and planning next action");
      const result = await invoke<Proposal>("screen_next", { sessionId: proposal.session_id });
      if (lifecycle.current.generation === id) show(result);
    } catch (cause) {
      if (lifecycle.current.generation === id) setError(String(cause));
    } finally { endWork(id); }
  }

  async function stop() {
    lifecycle.current.generation++;
    setProposal(undefined);
    setSession(undefined);
    setPreview("");
    setPhase("Stopping");
    setNotice("");
    try {
      await invoke("screen_stop");
      setNotice("Screen control stopped.");
      lifecycle.current.active = false;
    } catch (cause) {
      setError(String(cause));
    } finally {
      setPhase("");
      onBusy(false);
    }
  }

  return <div className="panel"><section className="panel-content screen-center" aria-labelledby="screen-heading">
    <div className="panel-heading">
      <div><h2 id="screen-heading">Screen control</h2><p>Give ARK a task in a Windows application and review its proposed actions.</p></div>
      {(session !== undefined || running) && <button className="secondary" onClick={() => void stop()} disabled={phase === "Stopping"}><Square size={15} />Stop task</button>}
    </div>
    {!vision && <p className="notice" role="status">Select a connected local vision model in Intelligence to use screen control.</p>}
    {error && <p className="notice" role="alert">{error}</p>}
    <section className="settings-section">
      <h3>Task</h3>
      <div className="settings-surface screen-task">
        <label htmlFor="screen-target">Target window</label>
        <div className="screen-select">
          <select id="screen-target" value={targetId} disabled={running || (session !== undefined && !finished)} onChange={event => setTargetId(event.target.value)}>
            <option value="">Select an open window</option>
            {windows.map(item => <option key={item.id} value={item.id}>{item.title}</option>)}
          </select>
          <button className="secondary" disabled={running || loadingWindows || (session !== undefined && !finished)} onClick={() => void refresh()} aria-label="Refresh windows"><RefreshCw size={16} /></button>
        </div>
        <label htmlFor="screen-task">Instruction</label>
        <textarea id="screen-task" rows={3} placeholder="Open the Find box and search for the word meeting." value={task} disabled={running || (session !== undefined && !finished)} onChange={event => setTask(event.target.value)} />
        <p className="muted">ARK captures the selected window when planning or checking an action. Review each input before execution. Hold Escape during an input check to interrupt.</p>
        <div className="screen-actions">
          <button className="primary" disabled={occupied || running || !vision || !target || !task.trim() || new TextEncoder().encode(task.trim()).length > 1500 || (session !== undefined && !finished)} onClick={() => void start()}><Eye size={16} />{finished ? "Start new task" : "Observe and plan"}</button>
        </div>
      </div>
    </section>
    {(running || notice || preview) && <section className="settings-section" aria-label="Screen observation">
      <h3>Observation</h3>
      {phase && <div className="screen-status" role="status"><span className="indicator checking" />{phase}…</div>}
      {notice && <p className="screen-status" role="status">{notice}</p>}
      {preview && <div className="settings-surface screen-preview">
        <div className="screen-preview-title"><Monitor size={16} /><span>{proposal?.title ?? target?.title ?? "Selected window"}</span>{proposal && <small>{proposal.applied} / 20 actions</small>}</div>
        <div className="screen-image">
          <img src={`data:image/png;base64,${preview}`} alt="Captured target window" />
          {decision && "x" in decision.action && <span aria-hidden="true" className="screen-marker" style={{ left: `${decision.action.x / 10}%`, top: `${decision.action.y / 10}%` }}><Crosshair size={22} /></span>}
        </div>
      </div>}
      {decision && proposal && <div className="settings-surface screen-decision" data-session-id={proposal.session_id} data-proposal-id={proposal.proposal_id} data-action-kind={decision.action.kind}>
        <h3>{describe(decision.action)}</h3>
        <p>{decision.reason}</p>
        {!isTerminal && <div className="screen-actions">
          <button className="primary" disabled={running || occupied} onClick={() => void approve()}><Check size={16} />Approve action</button>
          <button className="secondary" disabled={running || occupied} onClick={() => void next()}><RefreshCw size={15} />Observe again</button>
        </div>}
      </div>}
      {!proposal && !running && session !== undefined && <button className="secondary" disabled={occupied} onClick={() => void next()}><RefreshCw size={15} />Observe again</button>}
    </section>}
    {!!executed.length && <section className="settings-section"><h3>Delivered actions</h3><ol className="settings-surface screen-history">{executed.map((action, index) => <li key={index}>{action}</li>)}</ol></section>}
  </section></div>;
}
