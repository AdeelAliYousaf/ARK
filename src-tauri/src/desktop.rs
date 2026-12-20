use ark_core::{
    config::Config,
    context::{DesktopContext, RuntimeContext, SpeechContext},
    ollama::{Error, Message, Metrics, Model, ModelDetails, Ollama, Role, max_input_bytes},
};
use serde::Serialize;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};
use tauri::{
    Manager, State, WindowEvent,
    ipc::Channel,
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};
use tokio_util::sync::CancellationToken;

pub(crate) struct Desktop {
    pub(crate) config: Config,
    pub(crate) ollama: Ollama,
    memory: Result<ark_core::memory::Memory, String>,
    active: Mutex<Option<Operation>>,
    background: Mutex<Option<CancellationToken>>,
    recent_internet: Mutex<Option<(String, String)>>,
    preload: Mutex<Option<(String, CancellationToken)>>,
    mic_muted: AtomicBool,
}

struct Operation {
    token: CancellationToken,
    microphone: bool,
}

pub(crate) struct Running<'a>(&'a Mutex<Option<Operation>>);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        if let Ok(mut active) = self.0.lock() {
            *active = None;
        }
    }
}

impl Desktop {
    fn runtime(
        &self,
        speech: Option<SpeechContext>,
        spoken_reply: bool,
        memory: String,
    ) -> RuntimeContext {
        RuntimeContext {
            memory,
            spoken_reply,
            phone_call: false,
            desktop: Some(DesktopContext {
                microphone_muted: self.mic_muted.load(Ordering::Acquire),
                dictation: if cfg!(windows) {
                    "Local Whisper Small push-to-talk"
                } else {
                    "unavailable"
                },
                speech,
            }),
            ..RuntimeContext::default()
        }
    }

    pub(crate) fn begin(
        &self,
        microphone: bool,
    ) -> Result<(Running<'_>, CancellationToken), String> {
        let mut active = self
            .active
            .lock()
            .map_err(|_| "Execution state is unavailable.")?;
        if active.is_some() {
            return Err("An operation is already running.".into());
        }
        if microphone && self.mic_muted.load(Ordering::Acquire) {
            return Err("ARK's microphone is muted.".into());
        }
        let token = CancellationToken::new();
        if let Ok(background) = self.background.lock()
            && let Some(background) = background.as_ref()
        {
            background.cancel();
        }
        *active = Some(Operation {
            token: token.clone(),
            microphone,
        });
        Ok((Running(&self.active), token))
    }

    fn cancel(&self, microphone_only: bool) -> Result<(), String> {
        let active = self
            .active
            .lock()
            .map_err(|_| "Execution state is unavailable.")?;
        if let Some(operation) = active
            .as_ref()
            .filter(|operation| operation.microphone || !microphone_only)
        {
            operation.token.cancel();
        }
        Ok(())
    }
}

#[derive(Serialize)]
struct Startup {
    model: String,
    context_length: usize,
    response_tokens: usize,
    max_input_bytes: usize,
    cpu_only: bool,
    gpu_layers: Option<u32>,
    base_url: String,
    config_path: String,
    internet: ark_core::internet::Settings,
}

fn config_path(app: &tauri::AppHandle) -> Result<std::path::PathBuf, tauri::Error> {
    if let Some(path) = std::env::var_os("ARK_CONFIG_PATH") {
        return Ok(path.into());
    }
    Ok(app.path().app_config_dir()?.join("config.json"))
}

fn memory_path(app: &tauri::AppHandle) -> Result<std::path::PathBuf, String> {
    if let Some(path) = std::env::var_os("ARK_MEMORY_PATH") {
        return Ok(path.into());
    }
    app.path()
        .app_data_dir()
        .map(|path| path.join("memory.sqlite3"))
        .map_err(|_| "ARK memory path is unavailable.".into())
}

#[tauri::command]
fn startup(
    app: tauri::AppHandle,
    state: State<'_, Result<Desktop, String>>,
) -> Result<Startup, String> {
    let state = state.inner().as_ref().map_err(Clone::clone)?;
    Ok(Startup {
        model: state.config.model.clone(),
        context_length: state.config.context_length,
        response_tokens: state.config.response_tokens,
        max_input_bytes: max_input_bytes(&state.config),
        cpu_only: state.config.cpu_only,
        gpu_layers: state.config.gpu_layers,
        base_url: state.config.base_url.clone(),
        internet: state.config.internet.clone(),
        config_path: config_path(&app)
            .map_err(|error| error.to_string())?
            .display()
            .to_string(),
    })
}

#[tauri::command]
async fn list_models(state: State<'_, Result<Desktop, String>>) -> Result<Vec<Model>, String> {
    state
        .inner()
        .as_ref()
        .map_err(Clone::clone)?
        .ollama
        .models()
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
async fn inspect_model(
    model: String,
    state: State<'_, Result<Desktop, String>>,
) -> Result<ModelDetails, String> {
    state
        .inner()
        .as_ref()
        .map_err(Clone::clone)?
        .ollama
        .inspect(&model)
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
async fn preload_model(
    model: String,
    #[cfg(windows)] speech: State<'_, crate::tts::Shared>,
    state: State<'_, Result<Desktop, String>>,
) -> Result<(), String> {
    let state = state.inner().as_ref().map_err(Clone::clone)?;
    state.config.validate_model(&model)?;
    let token = {
        let mut current = state
            .preload
            .lock()
            .map_err(|_| "Model loading state is unavailable.")?;
        if current
            .as_ref()
            .is_some_and(|(loading, _)| loading == &model)
        {
            return Ok(());
        }
        if let Some((_, previous)) = current.take() {
            previous.cancel();
        }
        let token = CancellationToken::new();
        *current = Some((model.clone(), token.clone()));
        token
    };
    let result = state.ollama.preload(&model, &token).await;
    if result.is_ok() && !token.is_cancelled() && state.config.keep_alive_seconds > 0 {
        #[cfg(windows)]
        let speech_context = speech
            .inner()
            .as_ref()
            .as_ref()
            .ok()
            .and_then(|speech| speech.context());
        #[cfg(not(windows))]
        let speech_context = None;
        let spoken_reply = speech_context
            .as_ref()
            .is_some_and(|speech| speech.auto_read);
        let runtime = state.runtime(speech_context, spoken_reply, String::new());
        let warmup = [Message {
            role: Role::User,
            content: "Say ready.".into(),
        }];
        if let Err(error) = state
            .ollama
            .chat_with_context(&model, &warmup, &runtime, &token, |_| Ok(()))
            .await
        {
            tracing::debug!(%error, "Conversation prompt preload did not complete");
        }
    }
    #[cfg(windows)]
    if result.is_ok() && !token.is_cancelled() {
        let speech = speech.inner().clone();
        let speech_token = token.child_token();
        tauri::async_runtime::spawn(async move {
            if let Ok(speech) = speech.as_ref()
                && let Err(error) = speech.preload_automatic(&speech_token).await
            {
                tracing::debug!(%error, "Automatic speech preload did not complete");
            }
        });
    }
    if let Ok(mut current) = state.preload.lock()
        && !token.is_cancelled()
    {
        *current = None;
    }
    match result {
        Ok(()) | Err(Error::Cancelled) => Ok(()),
        Err(error) => {
            tracing::debug!(%error, "Model preload did not complete");
            Err(error.to_string())
        }
    }
}

#[derive(Default, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
struct InternetOptions {
    output: Option<tauri::ipc::JavaScriptChannelId>,
    mode: Option<ark_core::internet::Mode>,
    disabled: bool,
}

// The optional research payload preserves the existing chat and speech IPC contract.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
async fn generate(
    model: String,
    messages: Vec<Message>,
    output: Channel<String>,
    internet: Option<InternetOptions>,
    #[cfg(windows)] speech_output: Option<tauri::ipc::JavaScriptChannelId>,
    webview: tauri::Webview,
    #[cfg(windows)] speech: State<'_, crate::tts::Shared>,
    state: State<'_, Result<Desktop, String>>,
) -> Result<Metrics, String> {
    let state = state.inner().as_ref().map_err(Clone::clone)?;
    let (_generation, token) = state.begin(false)?;
    if let Ok(mut preload) = state.preload.lock()
        && let Some((_, previous)) = preload.take()
    {
        previous.cancel();
    }
    tracing::info!("Generation started");
    let internet = internet.unwrap_or_default();
    let internet_output = internet
        .output
        .map(|channel| channel.channel_on(webview.clone()));
    #[cfg(windows)]
    let app = webview.app_handle().clone();
    #[cfg(windows)]
    let mut spoken = crate::tts::automatic(
        speech_output.map(|channel| channel.channel_on(webview)),
        speech.inner(),
        &token,
    );
    let mut memory_warning = None;
    let question = messages
        .last()
        .map(|message| message.content.as_str())
        .unwrap_or("");
    let budget = max_input_bytes(&state.config)
        .saturating_sub(question.len() + 240)
        .min(900);
    let retained = ark_core::ollama::bounded_context_with_memory(&messages, &state.config, budget)
        .map_err(|error| error.to_string())?;
    let memory = match state.memory.as_ref() {
        Ok(store) => match store.recall(question, retained, budget) {
            Ok(memory) => memory,
            Err(error) => {
                memory_warning = Some(error);
                String::new()
            }
        },
        Err(error) => {
            memory_warning = Some(error.clone());
            String::new()
        }
    };
    let mut answer = String::new();
    #[cfg(windows)]
    let mut runtime = state.runtime(
        speech
            .inner()
            .as_ref()
            .as_ref()
            .ok()
            .and_then(|speech| speech.context()),
        spoken.is_some(),
        memory,
    );
    #[cfg(not(windows))]
    let mut runtime = state.runtime(None, false, memory);
    runtime.internet_mode = internet.mode;
    runtime.internet_disabled = internet.disabled;
    if let Ok(previous) = state.recent_internet.lock()
        && let Some((previous_question, public_query)) = previous.as_ref()
        && messages
            .iter()
            .rev()
            .nth(2)
            .is_some_and(|message| &message.content == previous_question)
    {
        runtime.previous_public_query = Some(public_query.clone());
    }
    runtime.internet_observer = internet_output.map(|channel| {
        std::sync::Arc::new(move |event| {
            let _ = channel.send(event);
        }) as ark_core::internet::Observer
    });
    let result = state
        .ollama
        .chat_with_context(&model, &messages, &runtime, &token, |delta| {
            #[cfg(windows)]
            if let Some(speech) = &mut spoken {
                return match speech.push(delta) {
                    Some(text) => {
                        answer.push_str(&text);
                        output.send(text).map_err(|_| Error::Receiver)
                    }
                    None => Ok(()),
                };
            }
            answer.push_str(&delta);
            output.send(delta).map_err(|_| Error::Receiver)
        })
        .await;
    match result {
        Ok(mut metrics) => {
            if let Ok(mut previous) = state.recent_internet.lock() {
                *previous = metrics
                    .research
                    .as_ref()
                    .map(|report| (question.to_owned(), report.query.clone()));
            }
            #[cfg(windows)]
            crate::calling::reply_completed(&app);
            #[cfg(windows)]
            if let Some(tail) = spoken.take().and_then(crate::tts::Incremental::finish) {
                answer.push_str(&tail);
                output.send(tail).map_err(|_| Error::Receiver.to_string())?;
            }
            metrics.citation_warning = metrics
                .research
                .as_ref()
                .and_then(|report| report.citation_warning(&answer));
            tracing::info!(
                tokens = metrics.eval_count,
                duration_ns = metrics.total_duration,
                cpu_fallback = metrics.cpu_fallback,
                "Generation completed"
            );
            if !token.is_cancelled()
                && metrics.done_reason != "length"
                && metrics.research.is_none()
                && let Ok(store) = &state.memory
                && let Err(error) = store.record(question, &answer)
            {
                memory_warning = Some(error);
            }
            metrics.memory_warning = memory_warning;
            Ok(metrics)
        }
        Err(Error::Cancelled) => {
            tracing::info!("Generation cancelled");
            Err(Error::Cancelled.to_string())
        }
        Err(error) => {
            token.cancel();
            tracing::warn!(%error, "Generation failed");
            Err(error.to_string())
        }
    }
}

fn memory_store<'a>(
    state: &'a State<'_, Result<Desktop, String>>,
) -> Result<&'a ark_core::memory::Memory, String> {
    state
        .inner()
        .as_ref()
        .map_err(Clone::clone)?
        .memory
        .as_ref()
        .map_err(Clone::clone)
}

#[tauri::command]
fn internet_monitors(
    state: State<'_, Result<Desktop, String>>,
) -> Result<Vec<ark_core::monitoring::Monitor>, String> {
    memory_store(&state)?.monitors()
}

#[tauri::command]
fn internet_monitor_add(
    query: String,
    interval_minutes: u32,
    state: State<'_, Result<Desktop, String>>,
) -> Result<(), String> {
    let desktop = state.inner().as_ref().map_err(Clone::clone)?;
    if !desktop.config.internet.enabled {
        return Err("Internet intelligence is disabled in ARK configuration.".into());
    }
    let (_operation, _) = desktop.begin(false)?;
    memory_store(&state)?.add_monitor(&query, interval_minutes)
}

#[tauri::command]
fn internet_monitor_remove(
    id: i64,
    state: State<'_, Result<Desktop, String>>,
) -> Result<(), String> {
    let desktop = state.inner().as_ref().map_err(Clone::clone)?;
    let (_operation, _) = desktop.begin(false)?;
    memory_store(&state)?.remove_monitor(id)
}

fn schedule_internet(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(60));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            let state = app.state::<Result<Desktop, String>>();
            let Ok(desktop) = state.inner().as_ref() else {
                continue;
            };
            if !desktop.config.internet.enabled {
                continue;
            }
            let Ok(store) = &desktop.memory else { continue };
            let Ok(Some(monitor)) = store.due_monitor() else {
                continue;
            };
            let token = CancellationToken::new();
            {
                let Ok(active) = desktop.active.lock() else {
                    continue;
                };
                if active.is_some() {
                    continue;
                }
                let Ok(mut background) = desktop.background.lock() else {
                    continue;
                };
                *background = Some(token.clone());
            }
            let report = tokio::select! {
                biased;
                _ = token.cancelled() => None,
                report = desktop.ollama.monitor_internet(&monitor.query) => Some(report),
            };
            // Serialize completion against owner changes and foreground operations.
            if let Ok(_active) = desktop.active.lock() {
                if !token.is_cancelled()
                    && let Some(report) = report
                    && let Err(error) = store.finish_monitor(&monitor, &report)
                {
                    tracing::warn!(%error, "Internet monitor update failed");
                }
                if let Ok(mut background) = desktop.background.lock() {
                    *background = None;
                }
            }
        }
    });
}

#[tauri::command]
fn memory_snapshot(
    query: String,
    before: Option<i64>,
    state: State<'_, Result<Desktop, String>>,
) -> Result<ark_core::memory::Snapshot, String> {
    memory_store(&state)?.snapshot(&query, before)
}

#[tauri::command]
fn memory_set_enabled(
    enabled: bool,
    state: State<'_, Result<Desktop, String>>,
) -> Result<(), String> {
    let (_operation, _) = state.inner().as_ref().map_err(Clone::clone)?.begin(false)?;
    memory_store(&state)?.set_enabled(enabled)
}

#[tauri::command]
fn memory_save(
    id: Option<i64>,
    content: String,
    state: State<'_, Result<Desktop, String>>,
) -> Result<(), String> {
    let (_operation, _) = state.inner().as_ref().map_err(Clone::clone)?.begin(false)?;
    memory_store(&state)?.save_fact(id, &content)
}

#[tauri::command]
fn memory_forget(id: i64, state: State<'_, Result<Desktop, String>>) -> Result<(), String> {
    let (_operation, _) = state.inner().as_ref().map_err(Clone::clone)?.begin(false)?;
    memory_store(&state)?.forget(id)
}

#[tauri::command]
fn memory_clear(state: State<'_, Result<Desktop, String>>) -> Result<(), String> {
    let (_operation, _) = state.inner().as_ref().map_err(Clone::clone)?.begin(false)?;
    memory_store(&state)?.clear()
}

#[tauri::command]
fn cancel(
    #[cfg(windows)] speech: State<'_, crate::tts::Shared>,
    state: State<'_, Result<Desktop, String>>,
) -> Result<(), String> {
    #[cfg(windows)]
    if let Ok(speech) = speech.inner().as_ref() {
        speech.stop();
    }
    state.inner().as_ref().map_err(Clone::clone)?.cancel(false)
}

#[tauri::command]
fn mute_microphone(muted: bool, state: State<'_, Result<Desktop, String>>) -> Result<(), String> {
    let state = state.inner().as_ref().map_err(Clone::clone)?;
    state.mic_muted.store(muted, Ordering::Release);
    if muted {
        state.cancel(true)?;
    }
    Ok(())
}

#[tauri::command]
async fn dictate(
    barge_in: Option<bool>,
    #[cfg(windows)] speech: State<'_, crate::tts::Shared>,
    #[cfg(windows)] stt: State<'_, std::sync::Arc<crate::stt::Stt>>,
    #[cfg(windows)] progress: Option<tauri::ipc::JavaScriptChannelId>,
    #[cfg(windows)] webview: tauri::Webview,
    state: State<'_, Result<Desktop, String>>,
) -> Result<Option<String>, String> {
    #[cfg(windows)]
    {
        let state = state.inner().as_ref().map_err(Clone::clone)?;
        if state.mic_muted.load(Ordering::Acquire) {
            return Err("ARK's microphone is muted.".into());
        }
        let _audio = if let Ok(speech) = speech.inner().as_ref() {
            Some(speech.interrupt_for_mic().await)
        } else {
            None
        };
        if barge_in.unwrap_or(false) {
            state.cancel(false)?;
            tokio::time::timeout(std::time::Duration::from_secs(3), async {
                while state
                    .active
                    .lock()
                    .map_err(|_| "Execution state is unavailable.")?
                    .is_some()
                {
                    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                }
                Ok::<(), &str>(())
            })
            .await
            .map_err(|_| "The active generation did not stop in time.")??;
        }
        let (_listening, token) = state.begin(true)?;
        let stt = stt.inner().clone();
        let progress = progress.map(|channel| channel.channel_on(webview));
        tauri::async_runtime::spawn_blocking(move || {
            stt.dictate(&token, |phase| {
                if let Some(progress) = &progress {
                    let _ = progress.send(phase);
                }
            })
        })
        .await
        .map_err(|error| format!("Dictation worker stopped. {error}"))?
    }
    #[cfg(not(windows))]
    {
        let _ = (state, barge_in);
        Err("Windows dictation is unavailable on this platform.".into())
    }
}

#[tauri::command]
async fn speak(
    text: String,
    rate: Option<i32>,
    state: State<'_, Result<Desktop, String>>,
) -> Result<(), String> {
    #[cfg(windows)]
    {
        let state = state.inner().as_ref().map_err(Clone::clone)?;
        let (_playback, token) = state.begin(false)?;
        tauri::async_runtime::spawn_blocking(move || {
            crate::voice::speak(&text, rate.unwrap_or(0), &token)
        })
        .await
        .map_err(|error| format!("Speech worker stopped. {error}"))?
    }
    #[cfg(not(windows))]
    {
        let _ = (text, rate, state);
        Err("Windows speech playback is unavailable on this platform.".into())
    }
}

fn reveal(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let result = window
            .show()
            .and_then(|()| window.unminimize())
            .and_then(|()| window.set_focus());
        if let Err(error) = result {
            tracing::warn!(%error, "Could not open the main window");
        }
    }
}

pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let path = config_path(app.handle())?;
            let config = Config::load(&path)
                .map_err(|error| format!("Config at {}: {error}", path.display()));
            let state = config.and_then(|config| {
                let ollama = Ollama::new(config.clone()).map_err(|error| error.to_string())?;
                Ok(Desktop {
                    memory: memory_path(app.handle())
                        .and_then(|path| ark_core::memory::Memory::open(&path)),
                    config,
                    ollama,
                    active: Mutex::new(None),
                    background: Mutex::new(None),
                    recent_internet: Mutex::new(None),
                    preload: Mutex::new(None),
                    mic_muted: AtomicBool::new(false),
                })
            });
            if let Err(error) = &state {
                tracing::error!(%error, "Configuration failed");
            }
            app.manage(state);
            schedule_internet(app.handle().clone());
            #[cfg(windows)]
            app.manage(crate::screen::Controller::default());
            #[cfg(windows)]
            app.manage(std::sync::Arc::new(crate::tts::setup(app.handle())));
            #[cfg(windows)]
            {
                app.manage(std::sync::Arc::new(crate::stt::Stt::new(app.handle())));
                app.manage(crate::calling::setup(app.handle()));
                crate::calling::schedule(app.handle().clone());
            }

            let open = MenuItem::with_id(app, "open", "Open ARK", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit ARK", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &quit])?;
            let mut tray = TrayIconBuilder::new()
                .tooltip("ARK Â· Autonomous Reasoning Kernel")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "open" => reveal(app),
                    "quit" => {
                        #[cfg(windows)]
                        crate::calling::quit(app.clone());
                        #[cfg(not(windows))]
                        app.exit(0);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if matches!(
                        event,
                        TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        }
                    ) {
                        reveal(tray.app_handle());
                    }
                });
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.build(app)?;
            tracing::info!("ARK desktop initialized");
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                #[cfg(windows)]
                let _ = window.state::<crate::screen::Controller>().stop();
                #[cfg(windows)]
                if let Ok(speech) = window
                    .state::<std::sync::Arc<Result<crate::tts::Speech, String>>>()
                    .inner()
                    .as_ref()
                {
                    speech.stop();
                }
                if let Ok(state) = window.state::<Result<Desktop, String>>().inner()
                    && let Err(error) = state.cancel(true)
                {
                    tracing::warn!(%error, "Could not cancel dictation");
                }
                match window.hide() {
                    Ok(()) => api.prevent_close(),
                    Err(error) => tracing::warn!(%error, "Could not hide the main window"),
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            startup,
            list_models,
            inspect_model,
            preload_model,
            generate,
            memory_snapshot,
            memory_set_enabled,
            memory_save,
            memory_forget,
            memory_clear,
            internet_monitors,
            internet_monitor_add,
            internet_monitor_remove,
            #[cfg(windows)]
            crate::screen::screen_windows,
            #[cfg(windows)]
            crate::screen::screen_start,
            #[cfg(windows)]
            crate::screen::screen_next,
            #[cfg(windows)]
            crate::screen::screen_approve,
            #[cfg(windows)]
            crate::screen::screen_stop,
            cancel,
            speak,
            dictate,
            mute_microphone,
            #[cfg(windows)]
            crate::tts::speech_status,
            #[cfg(windows)]
            crate::tts::save_speech,
            #[cfg(windows)]
            crate::tts::save_speech_key,
            #[cfg(windows)]
            crate::tts::remove_speech_key,
            #[cfg(windows)]
            crate::tts::speech_usage,
            #[cfg(windows)]
            crate::tts::install_voice,
            #[cfg(windows)]
            crate::tts::remove_voice,
            #[cfg(windows)]
            crate::tts::play_speech,
            #[cfg(windows)]
            crate::tts::stop_speech,
            #[cfg(windows)]
            crate::calling::calling_status,
            #[cfg(windows)]
            crate::calling::calling_save,
            #[cfg(windows)]
            crate::calling::calling_diagnose,
            #[cfg(windows)]
            crate::calling::calling_start,
            #[cfg(windows)]
            crate::calling::calling_hangup,
            #[cfg(windows)]
            crate::calling::calling_arm,
            #[cfg(windows)]
            crate::calling::calling_disarm,
        ])
        .run(tauri::generate_context!())
        .expect("could not run ARK desktop");
}
