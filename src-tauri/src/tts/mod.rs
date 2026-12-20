mod audio;
pub(crate) mod chunker;
pub(crate) mod cloud;
mod models;
mod prosody;
mod provider;
mod sapi;

use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tauri::{Manager, State, ipc::Channel};
use tokio_util::sync::CancellationToken;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    Kokoro,
    ElevenLabs,
    Sapi,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub provider: Provider,
    pub kokoro_voice: String,
    pub sapi_voice: String,
    pub eleven_voice: String,
    pub speed: f32,
    pub volume: f32,
    pub auto_read: bool,
    pub kokoro_threads: Option<u8>,
    pub kokoro_continuous: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            provider: Provider::Kokoro,
            kokoro_voice: "bm_george".into(),
            sapi_voice: String::new(),
            eleven_voice: String::new(),
            speed: 1.0,
            volume: 0.8,
            auto_read: false,
            kokoro_threads: None,
            kokoro_continuous: true,
        }
    }
}

impl Settings {
    fn validate(&self) -> Result<(), String> {
        if !(0.7..=1.2).contains(&self.speed)
            || !(0.0..=1.0).contains(&self.volume)
            || self.kokoro_voice.is_empty()
            || self.kokoro_voice.len() > 48
            || !self
                .kokoro_voice
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
            || self.sapi_voice.len() > 512
            || self.sapi_voice.contains('\0')
            || self.eleven_voice.len() > 64
            || !self
                .eleven_voice
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
            || (self.provider == Provider::ElevenLabs && self.auto_read)
            || self
                .kokoro_threads
                .is_some_and(|threads| !(1..=4).contains(&threads))
        {
            return Err(
                "Invalid speech settings. ElevenLabs requires permission for each playback.".into(),
            );
        }
        Ok(())
    }
}

#[derive(Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    Preparing { provider: Provider },
    Provider { provider: Provider },
    Level { rms: f32 },
    Fallback { reason: String },
    Playback { stats: audio::PlaybackStats },
    Finished { error: Option<String> },
}

pub type Shared = Arc<Result<Speech, String>>;

fn state_ref<'a>(state: &State<'a, Shared>) -> Result<&'a Speech, String> {
    state.inner().as_ref().as_ref().map_err(Clone::clone)
}

pub struct Speech {
    settings: Mutex<Settings>,
    file: PathBuf,
    models: models::ModelStore,
    lane: tokio::sync::Mutex<()>,
    active: Mutex<Option<CancellationToken>>,
}

pub fn setup(app: &tauri::AppHandle) -> Result<Speech, String> {
    let file = match std::env::var_os("ARK_SPEECH_SETTINGS_PATH") {
        Some(path) => PathBuf::from(path),
        None => app
            .path()
            .app_config_dir()
            .map_err(|error| error.to_string())?
            .join("speech.json"),
    };
    let settings = match fs::read(&file) {
        Ok(contents) => serde_json::from_slice::<Settings>(&contents)
            .map_err(|error| format!("Invalid speech settings: {error}"))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Settings::default(),
        Err(error) => return Err(error.to_string()),
    };
    settings.validate()?;
    let models = app
        .path()
        .app_local_data_dir()
        .map_err(|error| error.to_string())?
        .join("voices");
    let models = models::ModelStore::new(models);
    models.unload_when_idle();
    Ok(Speech {
        settings: Mutex::new(settings),
        file,
        models,
        lane: tokio::sync::Mutex::new(()),
        active: Mutex::new(None),
    })
}

struct Active<'a>(&'a Mutex<Option<CancellationToken>>);

impl Speech {
    pub async fn preload_automatic(&self, cancel: &CancellationToken) -> Result<(), String> {
        let settings = self.settings()?;
        if !settings.auto_read || settings.provider != Provider::Kokoro {
            return Ok(());
        }
        let mut engine = self.models.location(&settings.kokoro_voice)?;
        if let Some(threads) = settings.kokoro_threads {
            engine = engine.with_threads(i32::from(threads));
        }
        engine.prime(cancel).await?;
        // Populate CUDA kernels before the first audible response.
        #[cfg(feature = "cuda-tts")]
        engine.samples("Ready.", settings.speed, cancel).await?;
        Ok(())
    }

    pub fn call_voice(&self) -> Result<CallVoice, String> {
        let settings = self.settings()?;
        let mut engine = self.models.location(&settings.kokoro_voice)?;
        if let Some(threads) = settings.kokoro_threads {
            engine = engine.with_threads(i32::from(threads));
        }
        Ok(CallVoice {
            engine,
            speed: settings.speed,
        })
    }

    pub fn context(&self) -> Option<ark_core::context::SpeechContext> {
        let settings = self.settings().ok()?;
        let elevenlabs = if settings.eleven_voice.is_empty() {
            "voice ID missing"
        } else {
            match cloud::read_key() {
                Ok(Some(_)) => {
                    "configured, connection unverified; explicit consent required per playback"
                }
                Ok(None) => "API key missing",
                Err(_) => "credential status unavailable",
            }
        };
        Some(ark_core::context::SpeechContext {
            selected_provider: match settings.provider {
                Provider::Kokoro => "offline Kokoro",
                Provider::Sapi => "Windows SAPI",
                Provider::ElevenLabs => "ElevenLabs",
            },
            auto_read: settings.auto_read,
            kokoro_voice_installed: self.models.location(&settings.kokoro_voice).is_ok(),
            kokoro_voice: settings.kokoro_voice,
            windows_sapi: "available as a fallback; device checked when used",
            elevenlabs,
        })
    }
}

pub struct CallVoice {
    engine: models::Kokoro,
    speed: f32,
}

impl CallVoice {
    pub async fn prepare(&self, cancel: &CancellationToken) -> Result<(), String> {
        self.engine.prime(cancel).await
    }

    pub async fn render(&self, text: &str, cancel: &CancellationToken) -> Result<Vec<f32>, String> {
        self.engine.samples(text, self.speed, cancel).await
    }
}

impl Drop for Active<'_> {
    fn drop(&mut self) {
        if let Ok(mut operation) = self.0.lock()
            && let Some(token) = operation.take()
        {
            token.cancel();
        }
    }
}

impl Speech {
    pub fn settings(&self) -> Result<Settings, String> {
        self.settings
            .lock()
            .map(|value| value.clone())
            .map_err(|_| "Speech settings are unavailable.".into())
    }

    pub fn stop(&self) {
        if let Ok(active) = self.active.lock()
            && let Some(token) = active.as_ref()
        {
            token.cancel();
        }
    }

    pub async fn interrupt_for_mic(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.stop();
        self.lane.lock().await
    }

    async fn play(
        &self,
        settings: Settings,
        mut sentences: tokio::sync::mpsc::UnboundedReceiver<Segment>,
        allow_cloud: bool,
        events: Option<Channel<Event>>,
        token: CancellationToken,
    ) -> Result<(), String> {
        settings.validate()?;
        let started = Instant::now();
        if settings.provider == Provider::ElevenLabs && !allow_cloud {
            return Err("Approve sending this text to ElevenLabs before playback.".into());
        }
        let _lane = self
            .lane
            .try_lock()
            .map_err(|_| "Speech or dictation is already running.")?;
        *self
            .active
            .lock()
            .map_err(|_| "Speech state is unavailable.")? = Some(token.clone());
        let _active = Active(&self.active);
        let deadline = if settings.provider == Provider::Kokoro && settings.kokoro_continuous {
            Duration::from_secs(480)
        } else {
            Duration::from_secs(1800)
        };
        tokio::select! {
            biased;
            _ = token.cancelled() => Ok(()),
            result = tokio::time::timeout(deadline, self.play_inner(&settings, &mut sentences, &events, &token, started)) => {
                result.map_err(|_| "Speech exceeded the playback deadline.")?
            }
        }
    }

    async fn play_inner(
        &self,
        settings: &Settings,
        sentences: &mut tokio::sync::mpsc::UnboundedReceiver<Segment>,
        events: &Option<Channel<Event>>,
        token: &CancellationToken,
        started: Instant,
    ) -> Result<(), String> {
        let windows = || Box::new(provider::Sapi(settings.sapi_voice.clone()));
        let mut engine: Box<dyn provider::Synthesizer> = match settings.provider {
            Provider::Kokoro => match self.models.location(&settings.kokoro_voice) {
                Ok(engine) => Box::new(if let Some(threads) = settings.kokoro_threads {
                    engine.with_threads(i32::from(threads))
                } else {
                    engine
                }),
                Err(reason) => {
                    notify(events, Event::Fallback { reason });
                    windows()
                }
            },
            Provider::ElevenLabs => Box::new(provider::ElevenLabs::new(&settings.eleven_voice)?),
            Provider::Sapi => windows(),
        };
        if engine.id() == Provider::Kokoro {
            notify(
                events,
                Event::Preparing {
                    provider: engine.id(),
                },
            );
        }
        // Load the CPU session while Ollama is still streaming the initial clause.
        if let Err(reason) = engine.prepare(token).await {
            if token.is_cancelled() {
                return Ok(());
            }
            notify(events, Event::Fallback { reason });
            engine = windows();
        }
        let Some(first) = sentences.recv().await else {
            return Ok(());
        };
        let continuous = settings.kokoro_continuous && engine.id() == Provider::Kokoro;
        let initial_provider = engine.id();
        let tone = first.tone;
        let mut pending = Some(first);
        let mut synthesis = audio::SynthesisStats::default();
        let mut render = async |sink: &audio::PcmSink| {
            loop {
                let sentence = match pending.take() {
                    Some(sentence) => sentence,
                    None => match sentences.recv().await {
                        Some(sentence) => sentence,
                        None => break,
                    },
                };
                let delivery = sentence.tone.delivery(settings.speed, &sentence.text);
                let began = Instant::now();
                if let Err(reason) = engine
                    .synthesize(&sentence.text, delivery, token, sink)
                    .await
                {
                    if token.is_cancelled() {
                        return Ok(());
                    }
                    if engine.id() != Provider::Kokoro || sink.is_closed() {
                        return Err(reason);
                    }
                    let missing_pronunciation = reason == models::MISSING_PRONUNCIATION;
                    notify(events, Event::Fallback { reason });
                    let fallback: Box<dyn provider::Synthesizer> = windows();
                    if !continuous {
                        notify(
                            events,
                            Event::Provider {
                                provider: fallback.id(),
                            },
                        );
                    }
                    fallback
                        .synthesize(&sentence.text, delivery, token, sink)
                        .await?;
                    if missing_pronunciation {
                        if !continuous {
                            notify(
                                events,
                                Event::Provider {
                                    provider: engine.id(),
                                },
                            );
                        }
                    } else {
                        engine = fallback;
                    }
                }
                synthesis.record(began.elapsed());
            }
            Ok(())
        };
        let meter = events.clone();
        let level = move |rms| notify(&meter, Event::Level { rms });
        let finished = if continuous {
            let prepared = audio::prepare(token, render).await?;
            notify(
                events,
                Event::Provider {
                    provider: engine.id(),
                },
            );
            audio::play_prepared(prepared, settings.volume, token, level, started).await?
        } else {
            let (sink, finished) = audio::open(settings.volume, token, level, started).await?;
            notify(
                events,
                Event::Provider {
                    provider: initial_provider,
                },
            );
            render(&sink).await?;
            drop(sink);
            finished
        };
        let mut stats = finished
            .await
            .map_err(|_| "Audio output ended unexpectedly.")??;
        stats.synthesis = synthesis;
        tracing::info!(
            first_pcm_ms = stats.first_pcm_ms,
            longest_transition_ms = stats.longest_transition_ms,
            underruns = stats.underruns,
            underrun_ms = stats.underrun_ms,
            segments = stats.synthesis.segments,
            synthesis_ms = stats.synthesis.total_ms,
            first_segment_ms = stats.synthesis.first_segment_ms,
            ?tone,
            "Speech playback completed"
        );
        notify(events, Event::Playback { stats });
        Ok(())
    }
}

fn notify(events: &Option<Channel<Event>>, event: Event) {
    if let Some(events) = events {
        let _ = events.send(event);
    }
}

pub const PREVIEW: &str = "Good evening. I am ARK. All systems are ready, and I am standing by.";

pub fn sentences(text: &str) -> impl Iterator<Item = String> + '_ {
    text.unicode_sentences().flat_map(|sentence| {
        let mut chunks = Vec::new();
        let mut chunk = String::new();
        for word in sentence.split_whitespace() {
            if chunk.len() + word.len() > 280 && !chunk.is_empty() {
                chunks.push(std::mem::take(&mut chunk));
            }
            let mut buffer = [0; 4];
            if !chunk.is_empty() {
                chunk.push(' ');
            }
            for char in word.chars() {
                if chunk.len() >= 280 {
                    chunks.push(std::mem::take(&mut chunk));
                }
                chunk.push_str(char.encode_utf8(&mut buffer));
            }
        }
        if !chunk.is_empty() {
            chunks.push(chunk);
        }
        chunks
    })
}

#[derive(Serialize)]
pub struct Status {
    settings: Settings,
    models: Vec<models::Inventory>,
    key_saved: bool,
    credential_error: Option<String>,
    sapi_voices: Vec<sapi::Voice>,
}

#[tauri::command]
pub async fn speech_status(state: State<'_, Shared>) -> Result<Status, String> {
    let state = state_ref(&state)?;
    let (credential, sapi_voices) = tauri::async_runtime::spawn_blocking(|| {
        (
            cloud::read_key().map(|key| key.is_some()),
            sapi::voices().unwrap_or_default(),
        )
    })
    .await
    .map_err(|error| error.to_string())?;
    Ok(Status {
        settings: state.settings()?,
        models: state.models.inventory(),
        key_saved: credential.as_ref().is_ok_and(|saved| *saved),
        credential_error: credential.err(),
        sapi_voices,
    })
}

#[tauri::command]
pub fn save_speech(settings: Settings, state: State<'_, Shared>) -> Result<(), String> {
    settings.validate()?;
    let state = state_ref(&state)?;
    let mut current = state
        .settings
        .lock()
        .map_err(|_| "Speech settings are unavailable.")?;
    let parent = state
        .file
        .parent()
        .ok_or("Speech settings path is unavailable.")?;
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
    serde_json::to_writer_pretty(&mut file, &settings).map_err(|error| error.to_string())?;
    file.write_all(b"\n")
        .and_then(|_| file.as_file().sync_all())
        .map_err(|error| error.to_string())?;
    file.persist(&state.file)
        .map_err(|error| error.to_string())?;
    *current = settings;
    Ok(())
}

#[tauri::command]
pub fn save_speech_key(key: String) -> Result<(), String> {
    cloud::write_key(key)
}

#[tauri::command]
pub fn remove_speech_key() -> Result<(), String> {
    cloud::delete_key()
}

#[tauri::command]
pub async fn speech_usage() -> Result<cloud::Usage, String> {
    cloud::usage().await
}

#[derive(Serialize, Clone)]
pub struct DownloadProgress {
    received: u64,
    total: u64,
}

#[tauri::command]
pub async fn install_voice(
    id: String,
    progress: Channel<DownloadProgress>,
    state: State<'_, Shared>,
) -> Result<(), String> {
    state_ref(&state)?
        .models
        .install(&id, |received, total| {
            let _ = progress.send(DownloadProgress { received, total });
        })
        .await
}

#[tauri::command]
pub async fn remove_voice(id: String, state: State<'_, Shared>) -> Result<(), String> {
    let speech = state_ref(&state)?;
    let _idle = speech
        .lane
        .try_lock()
        .map_err(|_| "Stop playback before removing a voice pack.")?;
    speech.models.remove(&id).await
}

#[tauri::command]
pub fn stop_speech(state: State<'_, Shared>) -> Result<(), String> {
    state_ref(&state)?.stop();
    Ok(())
}

#[tauri::command]
pub async fn play_speech(
    text: Option<String>,
    preview: Option<Settings>,
    output: Channel<Event>,
    window: tauri::WebviewWindow,
    state: State<'_, Shared>,
) -> Result<(), String> {
    let speech = state_ref(&state)?;
    let is_preview = preview.is_some();
    let (text, settings) = match preview {
        Some(settings) => (PREVIEW.to_owned(), settings),
        None => (text.unwrap_or_default(), speech.settings()?),
    };
    settings.validate()?;
    if text.len() > 24 * 1024 {
        return Err("Speech text exceeds the playback limit.".into());
    }
    let mut chunker = chunker::Chunker::new();
    let mut items = chunker.push(&text);
    items.extend(chunker.finish());
    if items.is_empty() {
        return Err("This response has no text to read aloud.".into());
    }
    let allow_cloud = if settings.provider == Provider::ElevenLabs {
        let characters = items.iter().map(|text| text.chars().count()).sum();
        if !approve_cloud(window, is_preview, characters).await? {
            return Ok(());
        }
        true
    } else {
        false
    };
    let (send, receive) = tokio::sync::mpsc::unbounded_channel();
    for sentence in items {
        send.send(Segment::neutral(sentence))
            .map_err(|_| "Speech queue is unavailable.")?;
    }
    drop(send);
    speech
        .play(
            settings,
            receive,
            allow_cloud,
            Some(output),
            CancellationToken::new(),
        )
        .await
}

async fn approve_cloud(
    window: tauri::WebviewWindow,
    preview: bool,
    characters: usize,
) -> Result<bool, String> {
    use windows::{
        Win32::{
            Foundation::HWND,
            UI::WindowsAndMessaging::{
                IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_YESNO, MessageBoxW,
            },
        },
        core::{HSTRING, w},
    };
    let hwnd = window.hwnd().map_err(|error| error.to_string())?.0 as isize;
    tauri::async_runtime::spawn_blocking(move || {
        if cloud::read_key()?.is_none() {
            return Err("Save an ElevenLabs API key first.".into());
        }
        let content = if preview { "ARK’s sample phrase" } else { "the spoken text from this response" };
        let message = HSTRING::from(format!("Send {content} ({characters} characters) to ElevenLabs for this playback? This can consume credits."));
        // A native, owner-modal dialog binds the decision to this playback request.
        let result = unsafe { MessageBoxW(Some(HWND(hwnd as *mut _)), &message, w!("ARK cloud speech"), MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING) };
        Ok(result == IDYES)
    }).await.map_err(|error| error.to_string())?
}

struct Segment {
    text: String,
    tone: prosody::Tone,
}

impl Segment {
    fn neutral(text: String) -> Self {
        Self {
            text,
            tone: prosody::Tone::Neutral,
        }
    }
}

pub struct Incremental {
    send: tokio::sync::mpsc::UnboundedSender<Segment>,
    chunker: chunker::Chunker,
    cue: prosody::ReplyCue,
    short_opening: Option<String>,
    received_clause: bool,
}

impl Incremental {
    pub fn push(&mut self, delta: String) -> Option<String> {
        let text = self.cue.push(delta)?;
        self.queue(&text);
        Some(text)
    }

    fn queue(&mut self, text: &str) {
        for clause in self.chunker.push(text) {
            self.queue_clause(clause);
        }
    }

    fn queue_clause(&mut self, mut clause: String) {
        let first = !std::mem::replace(&mut self.received_clause, true);
        if first && clause.ends_with('.') && clause.split_whitespace().take(4).count() < 4 {
            self.short_opening = Some(clause);
            return;
        }
        if let Some(opening) = self.short_opening.take() {
            // A short lead-in can share one Kokoro run with the actual answer.
            // A comma retains a pause without asking Kokoro for a new sentence.
            clause = format!("{}, {clause}", opening.trim_end_matches('.'));
        }
        let _ = self.send.send(Segment {
            text: clause,
            tone: self.cue.tone,
        });
    }

    pub fn finish(mut self) -> Option<String> {
        let tail = self.cue.finish();
        if let Some(text) = &tail {
            self.queue(text);
        }
        if let Some(clause) = std::mem::take(&mut self.chunker).finish() {
            self.queue_clause(clause);
        }
        if let Some(text) = self.short_opening.take() {
            let _ = self.send.send(Segment {
                text,
                tone: self.cue.tone,
            });
        }
        tail
    }
}

pub fn automatic(
    output: Option<Channel<Event>>,
    state: &Shared,
    token: &CancellationToken,
) -> Option<Incremental> {
    let mut settings = state.as_ref().as_ref().ok()?.settings().ok()?;
    if !settings.auto_read || settings.provider == Provider::ElevenLabs {
        return None;
    }
    let output = Some(output?);
    // Automatic replies stream every clause while text generation continues.
    settings.kokoro_continuous = false;
    let (send, receive) = tokio::sync::mpsc::unbounded_channel();
    let state = state.clone();
    let token = token.child_token();
    tauri::async_runtime::spawn(async move {
        if let Ok(speech) = state.as_ref() {
            let result = speech
                .play(settings, receive, false, output.clone(), token)
                .await;
            notify(
                &output,
                Event::Finished {
                    error: result.err(),
                },
            );
        }
    });
    Some(Incremental {
        send,
        chunker: chunker::Chunker::new(),
        cue: prosody::ReplyCue::default(),
        short_opening: None,
        received_clause: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sends_complete_sentences_before_final_text_and_skips_code() {
        let (send, mut receive) = tokio::sync::mpsc::unbounded_channel();
        let mut chunks = Incremental {
            send,
            chunker: chunker::Chunker::new(),
            cue: prosody::ReplyCue::default(),
            short_opening: None,
            received_clause: false,
        };
        assert_eq!(
            chunks
                .push("[[tone=happy]] The system is ready. Sec".into())
                .unwrap(),
            "The system is ready. Sec"
        );
        let first = receive.try_recv().unwrap();
        assert_eq!(first.text, "The system is ready.");
        assert_eq!(first.tone, prosody::Tone::Happy);
        assert!(receive.try_recv().is_err());
        let displayed = chunks
            .push("ond sentence.\n```rust\ncode();\n```\nLast sentence.".into())
            .unwrap();
        assert!(displayed.contains("Last sentence."));
        assert_eq!(receive.try_recv().unwrap().text, "Second sentence.");
        chunks.finish();
        assert_eq!(receive.try_recv().unwrap().text, "Last sentence.");
        assert!(receive.try_recv().is_err());
    }

    #[test]
    fn joins_a_short_opening_to_the_next_clause_for_speech() {
        let (send, mut receive) = tokio::sync::mpsc::unbounded_channel();
        let mut chunks = Incremental {
            send,
            chunker: chunker::Chunker::new(),
            cue: prosody::ReplyCue::default(),
            short_opening: None,
            received_clause: false,
        };
        assert_eq!(
            chunks.push("Good evening. ".into()).unwrap(),
            "Good evening. "
        );
        assert!(receive.try_recv().is_err());
        chunks.push("We are ready to begin. The room is quiet.".into());
        assert_eq!(
            receive.try_recv().unwrap().text,
            "Good evening, We are ready to begin."
        );
        chunks.finish();
        assert_eq!(receive.try_recv().unwrap().text, "The room is quiet.");
        assert!(receive.try_recv().is_err());
    }

    #[test]
    fn queues_every_sentence_even_when_playback_is_behind() {
        let (send, mut receive) = tokio::sync::mpsc::unbounded_channel();
        let mut chunks = Incremental {
            send,
            chunker: chunker::Chunker::new(),
            cue: prosody::ReplyCue::default(),
            short_opening: None,
            received_clause: false,
        };
        let expected: Vec<_> = (1..=40)
            .map(|number| format!("This is sentence number {number}."))
            .collect();
        for sentence in &expected {
            chunks.push(format!("{sentence} "));
        }
        chunks.finish();
        let actual: Vec<_> = std::iter::from_fn(|| receive.try_recv().ok())
            .map(|segment| segment.text)
            .collect();
        assert_eq!(actual, expected);
    }

    #[tokio::test]
    async fn blocks_cloud_calls_without_approval() {
        let folder = tempfile::tempdir().unwrap();
        let speech = Speech {
            settings: Mutex::new(Settings::default()),
            file: folder.path().join("speech.json"),
            models: models::ModelStore::new(folder.path().join("models")),
            lane: tokio::sync::Mutex::new(()),
            active: Mutex::new(None),
        };
        let (send, receive) = tokio::sync::mpsc::unbounded_channel();
        send.send(Segment::neutral("Approval test.".into()))
            .unwrap();
        let settings = Settings {
            provider: Provider::ElevenLabs,
            ..Default::default()
        };
        let error = speech
            .play(settings, receive, false, None, CancellationToken::new())
            .await
            .unwrap_err();
        assert!(error.contains("Approve"));
    }
}
