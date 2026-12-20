mod accessibility;
mod native;

use crate::desktop::Desktop;
use ark_core::screen::{Action, Decision, ExecutedAction};
use native::{Frame, Target};
use serde::Serialize;
use std::{
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tauri::{State, WebviewWindow};
use tokio_util::sync::CancellationToken;

type Result<T> = std::result::Result<T, String>;
const MAX_ACTIONS: usize = 20;
const MAX_OBSERVATIONS: usize = 40;
const APPROVAL_TTL: Duration = Duration::from_secs(180);

#[derive(Default)]
pub struct Controller {
    session: Mutex<Option<Session>>,
    sequence: AtomicU64,
}

struct Session {
    id: u64,
    target: Target,
    task: String,
    model: String,
    cancellation: CancellationToken,
    history: Vec<ExecutedAction>,
    observations: usize,
    pending: Option<Pending>,
    finished: bool,
}

struct Pending {
    id: u64,
    frame: Frame,
    action: Action,
    reason: String,
    created: Instant,
}

#[derive(Serialize)]
pub struct Proposal {
    session_id: u64,
    proposal_id: u64,
    title: String,
    width: u32,
    height: u32,
    image: String,
    decision: Decision,
    applied: usize,
}

#[derive(Serialize)]
pub struct Outcome {
    message: &'static str,
    observed: bool,
    image: Option<String>,
}

impl Controller {
    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Option<Session>>> {
        self.session
            .lock()
            .map_err(|_| "Screen control state is unavailable.".into())
    }

    fn id(&self) -> u64 {
        self.sequence.fetch_add(1, Ordering::Relaxed) + 1
    }

    pub fn stop(&self) -> Result<()> {
        if let Some(session) = self.lock()?.take() {
            session.cancellation.cancel();
        }
        Ok(())
    }
}

fn current(slot: &mut Option<Session>, id: u64) -> Result<&mut Session> {
    slot.as_mut()
        .filter(|session| session.id == id && !session.cancellation.is_cancelled())
        .ok_or("This screen-control session has ended. Start a new task.".into())
}

fn desktop<'a>(state: &'a State<'_, Result<Desktop>>) -> Result<&'a Desktop> {
    state.inner().as_ref().map_err(Clone::clone)
}

fn restore(window: &WebviewWindow) {
    let _ = window.show();
    let _ = window.set_focus();
}

async fn plan(
    controller: &Controller,
    desktop: &Desktop,
    window: &WebviewWindow,
    session_id: u64,
    operation: &CancellationToken,
) -> Result<Proposal> {
    let (target, task, model, history, cancellation) = {
        let mut slot = controller.lock()?;
        let session = current(&mut slot, session_id)?;
        if session.finished
            || session.history.len() >= MAX_ACTIONS
            || session.observations >= MAX_OBSERVATIONS
        {
            return Err("The task has reached its completion or action limit. Start a new task to continue.".into());
        }
        session.pending = None;
        session.observations += 1;
        (
            session.target.clone(),
            session.task.clone(),
            session.model.clone(),
            session.history.clone(),
            session.cancellation.clone(),
        )
    };

    let capture_token = cancellation.clone();
    let capture_target = target.clone();
    let frame = tauri::async_runtime::spawn_blocking(move || {
        native::observe(&capture_target, &capture_token)
    })
    .await
    .map_err(|_| "Screen capture worker failed.");
    restore(window);
    let frame = frame??;
    if operation.is_cancelled() || cancellation.is_cancelled() {
        return Err("Screen control stopped.".into());
    }
    let image = frame.png()?;
    let mut decision = tokio::select! {
        biased;
        _ = operation.cancelled() => return Err("Screen control stopped.".into()),
        _ = cancellation.cancelled() => return Err("Screen control stopped.".into()),
        result = desktop.ollama.screen_step(&model, &task, ark_core::screen::Observation { target: &frame.title, image: &image, controls: &frame.controls }, &history, &cancellation) => result.map_err(|error| error.to_string())?,
    };
    if let Some(previous) = history.last()
        && previous.action == decision.action
        && let (Some(before), Some(after)) = (&previous.before_control, &previous.after_control)
        && before.name != after.name
    {
        decision = Decision {
            reason: format!(
                "The previous input was delivered and the control changed from {:?} to {:?}. Review the current result before repeating that action.",
                before.name, after.name
            ),
            action: Action::Blocked,
        };
    }
    let proposal_id = controller.id();
    let title = frame.title.clone();
    let width = frame.width;
    let height = frame.height;
    let mut slot = controller.lock()?;
    let session = current(&mut slot, session_id)?;
    if decision.action.terminal() {
        session.finished = true;
    } else {
        session.pending = Some(Pending {
            id: proposal_id,
            frame,
            action: decision.action.clone(),
            reason: decision.reason.clone(),
            created: Instant::now(),
        });
    }
    Ok(Proposal {
        session_id,
        proposal_id,
        title,
        width,
        height,
        image,
        decision,
        applied: session.history.len(),
    })
}

#[tauri::command]
pub fn screen_windows() -> Result<Vec<Target>> {
    native::windows()
}

#[tauri::command]
pub async fn screen_start(
    model: String,
    target: Target,
    task: String,
    window: WebviewWindow,
    state: State<'_, Result<Desktop>>,
    controller: State<'_, Controller>,
) -> Result<Proposal> {
    let desktop = desktop(&state)?;
    desktop.config.validate_model(&model)?;
    let task = task.trim().to_owned();
    if task.is_empty() || task.len() > 1500 {
        return Err("Enter a task of 1–1500 UTF-8 bytes.".into());
    }
    let (_running, operation) = desktop.begin(false)?;
    // Bind the task to a locally enumerated target rather than trusting supplied metadata.
    let target = native::windows()?
        .into_iter()
        .find(|item| item == &target)
        .ok_or("The selected window changed. Refresh the window list.")?;
    let id = controller.id();
    {
        let mut slot = controller.lock()?;
        if let Some(previous) = slot.take() {
            previous.cancellation.cancel();
        }
        *slot = Some(Session {
            id,
            target,
            task,
            model,
            cancellation: CancellationToken::new(),
            history: Vec::new(),
            observations: 0,
            pending: None,
            finished: false,
        });
    }
    let result = plan(&controller, desktop, &window, id, &operation).await;
    if result.is_err() {
        controller.stop()?;
    }
    result
}

#[tauri::command]
pub async fn screen_next(
    session_id: u64,
    window: WebviewWindow,
    state: State<'_, Result<Desktop>>,
    controller: State<'_, Controller>,
) -> Result<Proposal> {
    let desktop = desktop(&state)?;
    let (_running, operation) = desktop.begin(false)?;
    plan(&controller, desktop, &window, session_id, &operation).await
}

#[tauri::command]
pub async fn screen_approve(
    session_id: u64,
    proposal_id: u64,
    window: WebviewWindow,
    state: State<'_, Result<Desktop>>,
    controller: State<'_, Controller>,
) -> Result<Outcome> {
    let desktop = desktop(&state)?;
    let (_running, operation) = desktop.begin(false)?;
    let (target, pending, cancellation) = {
        let mut slot = controller.lock()?;
        let session = current(&mut slot, session_id)?;
        if session.pending.as_ref().map(|pending| pending.id) != Some(proposal_id) {
            return Err("This action has already expired or been consumed.".into());
        }
        let pending = session
            .pending
            .take()
            .ok_or("No proposed action is available.")?;
        if pending.created.elapsed() > APPROVAL_TTL || session.history.len() >= MAX_ACTIONS {
            return Err("Approval expired. Observe the target again.".into());
        }
        (
            session.target.clone(),
            pending,
            session.cancellation.clone(),
        )
    };
    if operation.is_cancelled() || cancellation.is_cancelled() {
        return Err("Screen control stopped.".into());
    }
    let action = pending.action.clone();
    let reason = pending.reason.clone();
    let before_control = pending.frame.control_for(&action);
    let token = cancellation.clone();
    let action_token = token.clone();
    // Cancellation of the shared desktop operation also reaches the native worker.
    let watch = tauri::async_runtime::spawn(async move {
        operation.cancelled().await;
        action_token.cancel();
    });
    let result = tauri::async_runtime::spawn_blocking(move || {
        native::apply(&target, &pending.frame, &pending.action, &token)
    })
    .await
    .map_err(|_| "Input worker failed. Inspect the window before retrying.");
    watch.abort();
    restore(&window);
    let frame = result??;
    let observed = frame.is_some();
    let after_control = frame.as_ref().and_then(|frame| frame.control_for(&action));
    {
        let mut slot = controller.lock()?;
        if let Ok(session) = current(&mut slot, session_id) {
            session.history.push(ExecutedAction {
                action,
                reason,
                before_control,
                after_control,
            });
            if !observed || session.history.len() >= MAX_ACTIONS {
                session.finished = true;
            }
        }
    }
    Ok(Outcome {
        message: if observed {
            "Input delivered. The next observation will verify the task."
        } else {
            "Input delivered. The selected window changed focus or became unavailable; inspect the result and select a window again."
        },
        observed,
        image: frame.and_then(|frame| frame.png().ok()),
    })
}

#[tauri::command]
pub fn screen_stop(controller: State<'_, Controller>) -> Result<()> {
    controller.stop()
}
