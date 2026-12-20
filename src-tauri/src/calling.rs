use ark_core::{
    calling::{
        Ari, Diagnostics, Error, Media, MediaCounts, Mode, Outcome, Phase, Settings, new_id,
    },
    ollama::{Message, Ollama, Role},
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Manager, State};
use tokio_util::sync::CancellationToken;
use windows::core::{PCWSTR, w};

use crate::stt::Stt;

const CREDENTIAL: PCWSTR = w!("com.adeel.ark/AsteriskARI");
const MISSED_WINDOW: i64 = 60_000;

#[derive(Clone, Deserialize, Serialize)]
struct Rule {
    id: String,
    at: i64,
    brief: String,
    #[serde(default)]
    after_reply: bool,
    #[serde(default)]
    armed_at: i64,
}

#[derive(Clone, Deserialize, Serialize)]
struct Call {
    id: String,
    mode: Mode,
    scheduled: bool,
    started: i64,
    answered: Option<i64>,
    finished: Option<i64>,
    phase: Phase,
    outcome: Option<Outcome>,
    media: MediaCounts,
    turns: u32,
    #[serde(default)]
    interruptions: u32,
    error: Option<String>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
struct Store {
    settings: Settings,
    rules: Vec<Rule>,
    history: Vec<Call>,
}

struct StateData {
    store: Store,
    active: Option<(Call, CancellationToken)>,
    last_reply: i64,
}

pub(crate) struct Calling {
    file: PathBuf,
    state: Mutex<StateData>,
    _lock: File,
}

type Shared = Result<Calling, String>;

#[derive(Serialize)]
pub(crate) struct Status {
    settings: Settings,
    credential_saved: bool,
    whisper_installed: bool,
    kokoro_installed: bool,
    active: Option<Call>,
    history: Vec<Call>,
    rules: Vec<Rule>,
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

pub(crate) fn setup(app: &AppHandle) -> Shared {
    let dir = app.path().app_config_dir().map_err(|e| e.to_string())?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("calling.lock"))
        .map_err(|e| e.to_string())?;
    lock.try_lock()
        .map_err(|_| "Calling is already managed by another ARK instance.")?;
    let file = dir.join("calling.json");
    let store: Store = match fs::read(&file) {
        Ok(data) => serde_json::from_slice(&data).map_err(|e| e.to_string())?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Store::default(),
        Err(error) => return Err(error.to_string()),
    };
    store.settings.validate().map_err(|e| e.to_string())?;
    Ok(Calling {
        file,
        _lock: lock,
        state: Mutex::new(StateData {
            store,
            active: None,
            last_reply: 0,
        }),
    })
}

impl Calling {
    fn state(&self) -> Result<MutexGuard<'_, StateData>, String> {
        self.state
            .lock()
            .map_err(|_| "Calling state is unavailable.".into())
    }

    fn persist(&self, store: &Store) -> Result<(), String> {
        let parent = self
            .file
            .parent()
            .ok_or("Calling storage is unavailable.")?;
        let file = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
        serde_json::to_writer_pretty(file.as_file(), store).map_err(|e| e.to_string())?;
        file.as_file().sync_all().map_err(|e| e.to_string())?;
        file.persist(&self.file).map_err(|e| e.to_string())?;
        Ok(())
    }

    fn update(&self, f: impl FnOnce(&mut Call)) {
        if let Ok(mut state) = self.state()
            && let Some((call, _)) = &mut state.active
        {
            f(call);
        }
    }

    fn finish(&self, result: Result<Outcome, String>) {
        let Ok(mut state) = self.state() else { return };
        let Some((mut call, _)) = state.active.take() else {
            return;
        };
        call.finished = Some(now());
        call.outcome = Some(match result {
            Ok(outcome) => outcome,
            Err(error) => {
                call.error = Some(error);
                Outcome::Failed
            }
        });
        state.store.history.insert(0, call);
        state.store.history.truncate(100);
        if self.persist(&state.store).is_err() {
            tracing::warn!("Could not save calling history");
        }
    }
}

fn shared(state: &Shared) -> Result<&Calling, String> {
    state.as_ref().map_err(Clone::clone)
}

fn credential() -> Result<Option<zeroize::Zeroizing<Vec<u8>>>, String> {
    crate::tts::cloud::read_credential(CREDENTIAL)
}

fn ari(settings: Settings) -> Result<Ari, String> {
    let password = credential()?.ok_or("Save the Asterisk ARI password first.")?;
    let password = std::str::from_utf8(&password).map_err(|_| "ARI password is invalid.")?;
    Ari::new(settings, password).map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) fn calling_status(
    state: State<'_, Shared>,
    speech: State<'_, crate::tts::Shared>,
    stt: State<'_, Arc<Stt>>,
) -> Result<Status, String> {
    let calling = shared(state.inner())?;
    let state = calling.state()?;
    Ok(Status {
        settings: state.store.settings.clone(),
        credential_saved: credential()?.is_some(),
        whisper_installed: stt.available(),
        kokoro_installed: speech
            .inner()
            .as_ref()
            .as_ref()
            .is_ok_and(|voice| voice.call_voice().is_ok()),
        active: state.active.as_ref().map(|(call, _)| call.clone()),
        history: state.store.history.clone(),
        rules: state.store.rules.clone(),
    })
}

#[tauri::command]
pub(crate) fn calling_save(
    state: State<'_, Shared>,
    settings: Settings,
    password: Option<String>,
    clear_password: bool,
) -> Result<(), String> {
    settings.validate().map_err(|e| e.to_string())?;
    if let Some(password) = &password
        && (!(8..=256).contains(&password.len()) || !password.bytes().all(|b| b.is_ascii_graphic()))
    {
        return Err(
            "Use an ARI password of 8–256 printable ASCII characters with no spaces.".into(),
        );
    }
    let calling = shared(state.inner())?;
    let mut state = calling.state()?;
    if state.active.is_some() {
        return Err("Stop the active call before changing its settings.".into());
    }
    let mut next = state.store.clone();
    if next.settings != settings || password.is_some() || clear_password {
        // Authorization is bound to the configuration existing when the rule was armed.
        next.rules.clear();
    }
    next.settings = settings;
    calling.persist(&next)?;
    state.store = next;
    if clear_password {
        crate::tts::cloud::delete_credential(CREDENTIAL)?;
    } else if let Some(password) = password {
        crate::tts::cloud::write_credential(CREDENTIAL, password)?;
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn calling_diagnose(state: State<'_, Shared>) -> Result<Diagnostics, String> {
    let calling = shared(state.inner())?;
    let settings = calling.state()?.store.settings.clone();
    ari(settings)?.diagnose().await.map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) fn calling_start(app: AppHandle, mode: Mode) -> Result<(), String> {
    start(app, Some(mode))
}

#[tauri::command]
pub(crate) fn calling_hangup(state: State<'_, Shared>) -> Result<(), String> {
    if let Some((_, token)) = &shared(state.inner())?.state()?.active {
        token.cancel();
    }
    Ok(())
}

#[tauri::command]
pub(crate) fn calling_arm(
    state: State<'_, Shared>,
    stt: State<'_, Arc<Stt>>,
    at: i64,
    brief: String,
    after_reply: bool,
) -> Result<(), String> {
    let armed_at = now();
    let at = if after_reply {
        armed_at + 12 * 60 * 60 * 1000
    } else {
        at
    };
    let delta = at.saturating_sub(armed_at);
    if !(5_000..=30 * 24 * 60 * 60 * 1000).contains(&delta)
        || brief.len() > 200
        || brief.trim().is_empty()
        || brief.chars().any(char::is_control)
    {
        return Err("Choose a time within the next 30 days and a brief of up to 200 bytes.".into());
    }
    let calling = shared(state.inner())?;
    let mut state = calling.state()?;
    if state.store.settings.sip_server.is_none() || credential()?.is_none() {
        return Err("Save the private SIP configuration before arming a call.".into());
    }
    if !stt.available() {
        return Err("Place ggml-small-q5_1.bin in models/stt before arming a call.".into());
    }
    if state.store.rules.len() >= 16 {
        return Err("Disarm a scheduled call before adding another.".into());
    }
    let mut next = state.store.clone();
    next.rules.push(Rule {
        id: new_id().map_err(|e| e.to_string())?,
        at,
        brief,
        after_reply,
        armed_at,
    });
    calling.persist(&next)?;
    state.store = next;
    Ok(())
}

#[tauri::command]
pub(crate) fn calling_disarm(state: State<'_, Shared>, id: String) -> Result<(), String> {
    let calling = shared(state.inner())?;
    let mut state = calling.state()?;
    let mut next = state.store.clone();
    next.rules.retain(|rule| rule.id != id);
    calling.persist(&next)?;
    state.store = next;
    Ok(())
}

fn start(app: AppHandle, requested: Option<Mode>) -> Result<(), String> {
    let managed = app.state::<Shared>();
    let calling = shared(managed.inner())?;
    let (call, token, settings, brief) = {
        let mut state = calling.state()?;
        if state.active.is_some() {
            return if requested.is_some() {
                Err("A call is already active.".into())
            } else {
                Ok(())
            };
        }
        let started = now();
        let mut next = state.store.clone();
        next.rules.retain(|rule| {
            if rule.after_reply {
                started <= rule.at
            } else {
                started.saturating_sub(rule.at) <= MISSED_WINDOW
            }
        });
        let brief = if requested.is_none() {
            next.rules
                .iter()
                .enumerate()
                .filter(|(_, rule)| {
                    if rule.after_reply {
                        state.last_reply > rule.armed_at
                            && started.saturating_sub(state.last_reply) <= MISSED_WINDOW
                    } else {
                        rule.at <= started
                    }
                })
                .min_by_key(|(_, rule)| rule.at)
                .map(|(index, _)| index)
                .map(|index| next.rules.remove(index).brief)
        } else {
            None
        };
        let Some(mode) = requested.or_else(|| brief.as_ref().map(|_| Mode::Conversation)) else {
            if next.rules.len() != state.store.rules.len() {
                calling.persist(&next)?;
                state.store = next;
            }
            return Ok(());
        };
        let settings = next.settings.clone();
        let call = Call {
            id: new_id().map_err(|e| e.to_string())?,
            mode,
            scheduled: requested.is_none(),
            started,
            answered: None,
            finished: None,
            phase: Phase::Checking,
            outcome: None,
            media: MediaCounts::default(),
            turns: 0,
            interruptions: 0,
            error: None,
        };
        // Consume the authorization before any network work. A failed call never retries implicitly.
        if brief.is_some() {
            calling.persist(&next)?;
            state.store = next;
        }
        let token = CancellationToken::new();
        state.active = Some((call.clone(), token.clone()));
        (call, token, settings, brief)
    };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<Shared>();
        if let Ok(calling) = shared(state.inner()) {
            let result = execute(&app, calling, &call, settings, brief, &token).await;
            calling.finish(result);
        }
    });
    Ok(())
}

pub(crate) fn reply_completed(app: &AppHandle) {
    let state = app.state::<Shared>();
    if let Ok(calling) = shared(state.inner())
        && let Ok(mut data) = calling.state()
    {
        data.last_reply = now();
    }
}

pub(crate) fn schedule(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(2)).await;
            if app.state::<Shared>().inner().is_ok() {
                let _ = start(app.clone(), None);
            }
        }
    });
}

pub(crate) fn quit(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let state = app.state::<Shared>();
        if let Ok(calling) = shared(state.inner()) {
            if let Ok(data) = calling.state()
                && let Some((_, token)) = &data.active
            {
                token.cancel();
            }
            let _ = tokio::time::timeout(Duration::from_secs(7), async {
                while calling.state().is_ok_and(|state| state.active.is_some()) {
                    tokio::time::sleep(Duration::from_millis(80)).await;
                }
            })
            .await;
        }
        app.exit(0);
    });
}

async fn execute(
    app: &AppHandle,
    calling: &Calling,
    call: &Call,
    settings: Settings,
    brief: Option<String>,
    cancel: &CancellationToken,
) -> Result<Outcome, String> {
    let ari = ari(settings)?;
    let desktop = app.state::<Result<crate::desktop::Desktop, String>>();
    let speech = app.state::<crate::tts::Shared>();
    let mut pipeline = None;
    let mut lease = None;
    if call.mode == Mode::Conversation {
        let desktop = desktop.inner().as_ref().map_err(Clone::clone)?;
        lease = Some(desktop.begin(false)?);
        let voice = speech
            .inner()
            .as_ref()
            .as_ref()
            .map_err(Clone::clone)?
            .call_voice()?;
        let stt = app.state::<Arc<Stt>>().inner().clone();
        let load = {
            let stt = stt.clone();
            let cancel = cancel.clone();
            async move {
                tokio::task::spawn_blocking(move || stt.prepare(&cancel))
                    .await
                    .map_err(|error| format!("Whisper worker stopped. {error}"))?
            }
        };
        tokio::select! {
            biased;
            _ = cancel.cancelled() => return Ok(Outcome::Cancelled),
            result = async {
                tokio::try_join!(load, voice.prepare(cancel))?;
                desktop.ollama.inspect(&desktop.config.model).await.map_err(|e| e.to_string())?;
                Ok::<_, String>(())
            } => result?,
        }
        pipeline = Some(Pipeline {
            voice,
            stt,
            ollama: desktop.ollama.clone(),
            model: desktop.config.model.clone(),
            brief,
        });
    }
    let result = ari.call(&call.id, call.mode, cancel, |phase| {
        calling.update(|call| {
            call.phase = phase;
            if phase == Phase::Connected { call.answered = Some(now()); }
        });
    }, |mut media, token| async move {
        if let Some(pipeline) = pipeline {
            pipeline.run(&mut media, calling, &token).await
        } else {
            calling.update(|call| call.phase = Phase::Echoing);
            tokio::select! {
                result = media.echo(|counts| calling.update(|call| call.media = counts)) => result,
                _ = token.cancelled() => Ok(()),
            }
        }
    }).await;
    drop(lease);
    result.map_err(|e| e.to_string())
}

struct Pipeline {
    voice: crate::tts::CallVoice,
    stt: Arc<Stt>,
    ollama: Ollama,
    model: String,
    brief: Option<String>,
}

impl Pipeline {
    async fn run(
        self,
        media: &mut Media,
        calling: &Calling,
        cancel: &CancellationToken,
    ) -> Result<(), Error> {
        let mut context = Vec::new();
        let greeting = if let Some(brief) = &self.brief {
            format!("This is ARK with your scheduled check-in about {brief}.")
        } else {
            "This is ARK. How can I help?".into()
        };
        match self.speak(media, calling, &greeting, cancel).await {
            Err(Error::Interrupted) => calling.update(|call| call.interruptions += 1),
            result => result?,
        }
        loop {
            media.discard_buffered()?;
            calling.update(|call| call.phase = Phase::Listening);
            let samples = media.listen().await?;
            calling.update(|call| {
                call.phase = Phase::Transcribing;
                call.media = media.counts();
            });
            let stt = self.stt.clone();
            let decode_cancel = cancel.clone();
            let input =
                tokio::task::spawn_blocking(move || stt.transcribe(&samples, &decode_cancel))
                    .await
                    .map_err(|error| Error::Speech(format!("Whisper worker stopped. {error}")))?
                    .map_err(Error::Speech)?
                    .ok_or(Error::Interrupted)?;
            if input.is_empty() {
                continue;
            }
            calling.update(|call| call.phase = Phase::Thinking);
            // Keep recent turns in memory only. Phone utterances never authorize calls or actions.
            if context.len() >= 6 {
                context.drain(..2);
            }
            context.push(Message {
                role: Role::User,
                content: input.chars().take(500).collect(),
            });
            let answer = match self.reply(&context, media, calling, cancel).await {
                Ok(answer) => answer,
                Err(Error::Interrupted) => {
                    context.pop();
                    calling.update(|call| {
                        call.interruptions += 1;
                        call.media = media.counts();
                    });
                    continue;
                }
                Err(error) => return Err(error),
            };
            context.push(Message {
                role: Role::Assistant,
                content: answer,
            });
            calling.update(|call| {
                call.turns += 1;
                call.media = media.counts();
            });
        }
    }

    async fn reply(
        &self,
        context: &[Message],
        media: &mut Media,
        calling: &Calling,
        cancel: &CancellationToken,
    ) -> Result<String, Error> {
        let (send_text, mut text) = tokio::sync::mpsc::unbounded_channel();
        let (send_pcm, mut pcm) = tokio::sync::mpsc::channel::<Vec<f32>>(2);
        let turn = cancel.child_token();
        let generate_token = turn.clone();
        let synthesize_token = turn.clone();
        let generate = async move {
            let mut chunker = crate::tts::chunker::Chunker::new();
            let runtime = ark_core::context::RuntimeContext {
                phone_call: true,
                ..Default::default()
            };
            self.ollama
                .chat_with_context(&self.model, context, &runtime, &generate_token, |delta| {
                    for clause in chunker.push(&delta) {
                        send_text
                            .send(clause)
                            .map_err(|_| ark_core::ollama::Error::Receiver)?;
                    }
                    Ok(())
                })
                .await
                .map_err(|e| Error::Speech(e.to_string()))?;
            if let Some(last) = chunker.finish() {
                send_text.send(last).map_err(|_| Error::Media)?;
            }
            Ok::<(), Error>(())
        };
        let synthesize = async move {
            let mut said = Vec::new();
            while let Some(clause) = text.recv().await {
                let audio = self
                    .voice
                    .render(&clause, &synthesize_token)
                    .await
                    .map_err(Error::Speech)?;
                send_pcm.send(audio).await.map_err(|_| Error::Media)?;
                said.push(clause);
            }
            if said.is_empty() {
                return Err(Error::Speech("Ollama returned no speakable answer.".into()));
            }
            Ok(said.join(" "))
        };
        let play = async {
            while let Some(segment) = pcm.recv().await {
                calling.update(|call| call.phase = Phase::Speaking);
                media.speak(&segment).await?;
                calling.update(|call| call.media = media.counts());
            }
            Ok(())
        };
        let result = tokio::try_join!(generate, synthesize, play);
        turn.cancel();
        let ((), answer, ()) = result?;
        Ok(answer)
    }

    async fn speak(
        &self,
        media: &mut Media,
        calling: &Calling,
        text: &str,
        cancel: &CancellationToken,
    ) -> Result<(), Error> {
        calling.update(|call| call.phase = Phase::Speaking);
        for sentence in crate::tts::sentences(text).take(2) {
            let pcm = self
                .voice
                .render(&sentence, cancel)
                .await
                .map_err(Error::Speech)?;
            media.speak(&pcm).await?;
        }
        calling.update(|call| call.media = media.counts());
        Ok(())
    }
}
