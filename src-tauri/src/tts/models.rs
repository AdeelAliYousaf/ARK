use super::audio::{PcmSink, SAMPLE_RATE};
use serde::Serialize;
use sha2::{Digest, Sha256};
use sherpa_onnx::{
    GenerationConfig, OfflineTts, OfflineTtsConfig, OfflineTtsKokoroModelConfig,
    OfflineTtsModelConfig,
};
use std::{
    collections::HashSet,
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, Read, Seek, Write},
    os::windows::fs::OpenOptionsExt,
    path::{Component, Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;

const COMPACT: &str = "kokoro-int8-en-v0_19";
const LEXICON: &str = "lexicon-en-us.txt";
pub(super) const MISSING_PRONUNCIATION: &str =
    "Kokoro lacks a pronunciation for a word in this sentence.";
const LEXICON_SIZE: u64 = 6_305_773;
const LEXICON_DIGEST: &str = "8b67ae549a465eee78f92ecb74644ad90c3c58ce65f19c68baf85878a10ef73a";
const EN: &[&str] = &[
    "af",
    "af_bella",
    "af_nicole",
    "af_sarah",
    "af_sky",
    "am_adam",
    "am_michael",
    "bf_emma",
    "bf_isabella",
    "bm_george",
    "bm_lewis",
];
const MULTI_EN: &[&str] = &[
    "af_alloy",
    "af_aoede",
    "af_bella",
    "af_heart",
    "af_jessica",
    "af_kore",
    "af_nicole",
    "af_nova",
    "af_river",
    "af_sarah",
    "af_sky",
    "am_adam",
    "am_echo",
    "am_eric",
    "am_fenrir",
    "am_liam",
    "am_michael",
    "am_onyx",
    "am_puck",
    "am_santa",
    "bf_alice",
    "bf_emma",
    "bf_isabella",
    "bf_lily",
    "bm_daniel",
    "bm_fable",
    "bm_george",
    "bm_lewis",
];

pub struct Pack {
    id: &'static str,
    label: &'static str,
    size: u64,
    digest: &'static str,
    voices: &'static [&'static str],
}
const PACKS: &[Pack] = &[
    Pack {
        id: COMPACT,
        label: "Kokoro English (compact)",
        size: 103_248_205,
        digest: "c9f0dd393615805b0bab050c340834d5e684e732aec91c0e860cd30e982c08bd",
        voices: EN,
    },
    Pack {
        id: "kokoro-int8-multi-lang-v1_0",
        label: "Kokoro expanded English voice set",
        size: 132_353_410,
        digest: "72c347230107ef8a31098ec4d468a605244beef5f1ed00db97efa13518800653",
        voices: MULTI_EN,
    },
];

#[derive(Serialize)]
pub struct Inventory {
    id: &'static str,
    label: &'static str,
    bytes: u64,
    path: Option<String>,
    voices: &'static [&'static str],
    managed: bool,
}

pub struct ModelStore {
    root: PathBuf,
    external: Vec<PathBuf>,
    change: tokio::sync::Mutex<()>,
    warm: Arc<tokio::sync::Mutex<Option<Loaded>>>,
}

fn complete(path: &Path) -> bool {
    ["model.int8.onnx", "voices.bin", "tokens.txt"]
        .iter()
        .all(|file| {
            path.join(file)
                .metadata()
                .is_ok_and(|meta| meta.is_file() && meta.len() > 0)
        })
}

impl ModelStore {
    pub fn new(root: PathBuf) -> Self {
        let external = std::env::var_os("ARK_TTS_MODEL_DIR")
            .map(PathBuf::from)
            .into_iter()
            .chain(if cfg!(debug_assertions) {
                Some(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../models/tts"))
            } else {
                None
            })
            .collect();
        Self {
            root,
            external,
            change: tokio::sync::Mutex::new(()),
            warm: Arc::new(tokio::sync::Mutex::new(None)),
        }
    }

    fn roots(&self) -> impl Iterator<Item = &PathBuf> {
        std::iter::once(&self.root).chain(self.external.iter())
    }

    fn weights(&self, pack: &Pack) -> Option<PathBuf> {
        self.roots().find_map(|root| {
            installed_at(root, pack)
                .filter(|path| complete(path))
                .or_else(|| Some(root.join(pack.id)).filter(|path| complete(path)))
        })
    }

    fn compact_lexicon(&self) -> Option<PathBuf> {
        self.roots().map(|root| root.join(LEXICON)).find(|path| {
            path.metadata()
                .is_ok_and(|metadata| metadata.is_file() && metadata.len() == LEXICON_SIZE)
        })
    }

    fn ready(&self, pack: &Pack) -> Option<(PathBuf, PathBuf)> {
        let path = self.weights(pack)?;
        let lexicon = if pack.id == COMPACT {
            self.compact_lexicon()?
        } else {
            Some(path.join("lexicon-us-en.txt")).filter(|path| path.is_file())?
        };
        Some((path, lexicon))
    }

    pub fn inventory(&self) -> Vec<Inventory> {
        PACKS
            .iter()
            .map(|pack| Inventory {
                id: pack.id,
                label: pack.label,
                bytes: if self.weights(pack).is_some() {
                    0
                } else {
                    pack.size
                } + if pack.id == COMPACT && self.compact_lexicon().is_none() {
                    LEXICON_SIZE
                } else {
                    0
                },
                voices: pack.voices,
                path: self.ready(pack).map(|(path, _)| path.display().to_string()),
                managed: installed_at(&self.root, pack).is_some(),
            })
            .collect()
    }

    pub fn location(&self, voice: &str) -> Result<Kokoro, String> {
        PACKS
            .iter()
            .rev()
            .find_map(|pack| {
                let index = pack.voices.iter().position(|name| *name == voice)?;
                let (path, lexicon) = self.ready(pack)?;
                let mut lexicons = vec![lexicon];
                let british = path.join("lexicon-gb-en.txt");
                if (voice.starts_with("bm_") || voice.starts_with("bf_")) && british.is_file() {
                    lexicons.push(british);
                }
                let custom = self.root.join("lexicon-custom-en.txt");
                if custom.is_file() {
                    lexicons.push(custom);
                }
                Some(Kokoro {
                    key: ModelKey {
                        path,
                        lexicons,
                        threads: default_threads(),
                    },
                    speaker: index as i32,
                    warm: self.warm.clone(),
                })
            })
            .ok_or_else(|| format!("Install a Kokoro voice pack containing {voice}."))
    }

    pub fn unload_when_idle(&self) {
        let cache = Arc::downgrade(&self.warm);
        tauri::async_runtime::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(15)).await;
                let Some(cache) = cache.upgrade() else {
                    break;
                };
                if let Ok(mut engine) = cache.try_lock()
                    && engine
                        .as_ref()
                        .is_some_and(|model| model.used.elapsed() >= Duration::from_secs(1800))
                {
                    let old = engine.take();
                    tauri::async_runtime::spawn_blocking(move || drop(old));
                }
            }
        });
    }

    pub async fn install(&self, id: &str, progress: impl Fn(u64, u64)) -> Result<(), String> {
        let _install = self
            .change
            .try_lock()
            .map_err(|_| "A voice pack installation is already running.")?;
        let pack = PACKS
            .iter()
            .find(|pack| pack.id == id)
            .ok_or("Unknown Kokoro voice pack.")?;
        if self.ready(pack).is_some() {
            return Ok(());
        }
        tokio::fs::create_dir_all(&self.root)
            .await
            .map_err(|error| error.to_string())?;
        let staging = tempfile::Builder::new()
            .prefix(".ark-voice-")
            .tempdir_in(&self.root)
            .map_err(|error| error.to_string())?;
        let needs_lexicon = pack.id == COMPACT && self.compact_lexicon().is_none();
        let weights_exist = self.weights(pack).is_some();
        let weights_size = if weights_exist { 0 } else { pack.size };
        let lexicon_size = if needs_lexicon { LEXICON_SIZE } else { 0 };
        let total = lexicon_size + weights_size;
        if needs_lexicon {
            let path = staging.path().join(LEXICON);
            download(LEXICON, &path, LEXICON_SIZE, LEXICON_DIGEST, |bytes| {
                progress(bytes, total)
            })
            .await?;
            tokio::fs::rename(path, self.root.join(LEXICON))
                .await
                .map_err(|error| error.to_string())?;
        }
        if weights_exist {
            return self
                .ready(pack)
                .map(|_| ())
                .ok_or_else(|| "The installed Kokoro pack lacks its English lexicon.".into());
        }
        let archive_name = format!("{}.tar.bz2", pack.id);
        let cached = self
            .roots()
            .map(|root| root.join(&archive_name))
            .find(|path| {
                path.metadata()
                    .is_ok_and(|metadata| metadata.is_file() && metadata.len() == pack.size)
            });
        let owns_archive = cached.is_none();
        let archive = if let Some(archive) = cached {
            progress(total, total);
            archive
        } else {
            let archive = staging.path().join("voice.tar.bz2");
            download(&archive_name, &archive, pack.size, pack.digest, |bytes| {
                progress(lexicon_size + bytes, total);
            })
            .await?;
            archive
        };
        let root = self.root.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let mut input = OpenOptions::new()
                .read(true)
                .share_mode(1)
                .open(&archive)
                .map_err(|error| format!("Could not open Kokoro archive: {error}"))?;
            verify_archive(&mut input, pack.digest)
                .map_err(|error| format!("Could not verify Kokoro archive: {error}"))?;
            extract(input, staging.path(), pack.id)
                .map_err(|error| format!("Could not extract Kokoro archive: {error}"))?;
            if owns_archive {
                std::fs::remove_file(&archive).map_err(|error| error.to_string())?;
            }
            let extracted = staging.path().join(pack.id);
            if !complete(&extracted)
                || (pack.id != COMPACT && !extracted.join("lexicon-us-en.txt").is_file())
            {
                return Err("The Kokoro archive is missing required assets.".into());
            }
            // Commit a small manifest so Windows never needs to move freshly extracted model files.
            let name = staging
                .path()
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or("The staged Kokoro directory has an invalid name.")?;
            let mut marker =
                tempfile::NamedTempFile::new_in(&root).map_err(|error| error.to_string())?;
            writeln!(marker, "{name}")
                .and_then(|_| marker.as_file().sync_all())
                .map_err(|error| error.to_string())?;
            marker
                .persist(activation_file(&root, pack))
                .map_err(|error| format!("Could not activate Kokoro voice pack: {error}"))?;
            let _ = staging.keep();
            Ok(())
        })
        .await
        .map_err(|error| error.to_string())?
    }

    pub async fn remove(&self, id: &str) -> Result<(), String> {
        let _change = self
            .change
            .try_lock()
            .map_err(|_| "A voice pack operation is already running.")?;
        let pack = PACKS
            .iter()
            .find(|pack| pack.id == id)
            .ok_or("Unknown Kokoro voice pack.")?;
        let root = self.root.clone();
        let old = self.warm.lock().await.take();
        tauri::async_runtime::spawn_blocking(move || {
            drop(old);
            let root = root.canonicalize().map_err(|error| error.to_string())?;
            let model = installed_at(&root, pack)
                .ok_or("The selected voice pack is outside ARK's managed folder.")?;
            let folder = model
                .parent()
                .ok_or("The installed model folder is invalid.")?;
            if folder.canonicalize().map_err(|error| error.to_string())? != folder {
                return Err("The selected voice pack is outside ARK's managed folder.".into());
            }
            std::fs::remove_dir_all(folder).map_err(|error| error.to_string())?;
            std::fs::remove_file(activation_file(&root, pack)).map_err(|error| error.to_string())
        })
        .await
        .map_err(|error| error.to_string())?
    }
}

fn activation_file(root: &Path, pack: &Pack) -> PathBuf {
    root.join(format!("{}.installed", pack.id))
}

fn installed_at(root: &Path, pack: &Pack) -> Option<PathBuf> {
    let file = activation_file(root, pack);
    if std::fs::metadata(&file).ok()?.len() > 64 {
        return None;
    }
    let manifest = std::fs::read_to_string(file).ok()?;
    let name = manifest.trim();
    let suffix = name.strip_prefix(".ark-voice-")?;
    if suffix.is_empty() || !suffix.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return None;
    }
    Some(root.join(name).join(pack.id))
}

async fn download(
    name: &str,
    path: &Path,
    size: u64,
    digest: &str,
    progress: impl Fn(u64),
) -> Result<(), String> {
    let client = reqwest::Client::builder()
        .https_only(true)
        .connect_timeout(std::time::Duration::from_secs(15))
        .timeout(std::time::Duration::from_secs(600))
        .redirect(reqwest::redirect::Policy::limited(5))
        .build()
        .map_err(|error| error.to_string())?;
    let mut response = client
        .get(format!(
            "https://github.com/k2-fsa/sherpa-onnx/releases/download/tts-models/{name}"
        ))
        .send()
        .await
        .map_err(|_| "Could not download the Kokoro asset.")?
        .error_for_status()
        .map_err(|error| error.to_string())?;
    let mut output = tokio::fs::File::create(path)
        .await
        .map_err(|error| error.to_string())?;
    let mut hash = Sha256::new();
    let mut received = 0;
    let mut last_progress = 0;
    progress(0);
    while let Some(bytes) = response
        .chunk()
        .await
        .map_err(|_| "Kokoro download was interrupted.")?
    {
        received += bytes.len() as u64;
        if received > size {
            return Err("Kokoro download exceeded its expected size.".into());
        }
        hash.update(&bytes);
        output
            .write_all(&bytes)
            .await
            .map_err(|error| error.to_string())?;
        if received == size || received - last_progress >= 1_048_576 {
            progress(received);
            last_progress = received;
        }
    }
    output.sync_all().await.map_err(|error| error.to_string())?;
    if received != size || format!("{:x}", hash.finalize()) != digest {
        return Err("Kokoro asset integrity verification failed.".into());
    }
    Ok(())
}

fn verify_archive(file: &mut File, digest: &str) -> std::io::Result<()> {
    let mut hash = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
    }
    if format!("{:x}", hash.finalize()) != digest {
        return Err(std::io::Error::other(
            "The archive does not match the publisher's SHA-256 digest.",
        ));
    }
    file.rewind()
}

fn extract(file: File, destination: &Path, pack: &str) -> std::io::Result<()> {
    let mut archive = tar::Archive::new(bzip2::read::BzDecoder::new(file));
    let mut total = 0;
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.into_owned();
        let (valid, unused_espeak_data) = {
            let mut parts = path.components();
            let valid = parts.next() == Some(Component::Normal(pack.as_ref()))
                && parts
                    .clone()
                    .all(|part| matches!(part, Component::Normal(_)));
            (
                valid,
                parts.next() == Some(Component::Normal("espeak-ng-data".as_ref())),
            )
        };
        if valid && unused_espeak_data {
            continue;
        }
        let kind = entry.header().entry_type();
        total += entry.size();
        if !valid || !(kind.is_file() || kind.is_dir()) || total > 300_000_000 {
            return Err(std::io::Error::other("Invalid Kokoro archive entry."));
        }
        let path = destination.join(path);
        if kind.is_dir() {
            std::fs::create_dir_all(path)?;
        } else {
            std::fs::create_dir_all(
                path.parent()
                    .ok_or_else(|| std::io::Error::other("Missing archive parent."))?,
            )?;
            let mut output = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .map_err(|error| std::io::Error::other(format!("{}: {error}", path.display())))?;
            std::io::copy(&mut entry, &mut output)?;
        }
    }
    Ok(())
}

#[derive(Clone, PartialEq, Eq)]
struct ModelKey {
    path: PathBuf,
    lexicons: Vec<PathBuf>,
    threads: i32,
}

struct Loaded {
    key: ModelKey,
    engine: OfflineTts,
    words: HashSet<String>,
    used: Instant,
}

fn lexicon_words(paths: &[PathBuf]) -> Result<HashSet<String>, String> {
    let mut words = HashSet::new();
    for path in paths {
        let file = File::open(path).map_err(|error| error.to_string())?;
        for line in BufReader::new(file).lines() {
            let line = line.map_err(|error| error.to_string())?;
            if let Some(word) = line.split_whitespace().next() {
                words.insert(word.to_lowercase());
            }
        }
    }
    Ok(words)
}

fn has_pronunciations(text: &str, words: &HashSet<String>) -> bool {
    text.replace('’', "'")
        .split(|ch: char| ch.is_whitespace() || ",.;:!?".contains(ch))
        .map(|word| word.trim_matches(['\'', '-']).to_lowercase())
        .filter(|word| !word.is_empty())
        .all(|word| words.contains(&word) || word.split('-').all(|part| words.contains(part)))
}

fn default_threads() -> i32 {
    std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).clamp(1, 2) as i32)
}

fn trim_edges(samples: &[f32], tail_ms: usize) -> &[f32] {
    // Remove only digital silence. Quiet consonants and word endings must remain intact.
    let Some(first) = samples.iter().position(|sample| *sample != 0.0) else {
        return samples;
    };
    let last = samples
        .iter()
        .rposition(|sample| *sample != 0.0)
        .unwrap_or(first);
    let head = SAMPLE_RATE as usize / 50;
    let tail = tail_ms * SAMPLE_RATE as usize / 1000;
    &samples[first.saturating_sub(head)..(last + 1 + tail).min(samples.len())]
}

pub struct Kokoro {
    key: ModelKey,
    speaker: i32,
    warm: Arc<tokio::sync::Mutex<Option<Loaded>>>,
}

impl Kokoro {
    pub fn with_threads(mut self, threads: i32) -> Self {
        self.key.threads = threads;
        self
    }

    pub async fn prime(&self, cancel: &CancellationToken) -> Result<(), String> {
        self.run(cancel, |_, _| Ok(())).await
    }

    pub async fn render(
        &self,
        text: &str,
        delivery: super::prosody::Delivery,
        cancel: &CancellationToken,
        output: &PcmSink,
    ) -> Result<(), String> {
        // Synthesize a complete clause before trimming its outer silence so that
        // callback boundaries cannot clip a word or shorten its internal pauses.
        let samples = self
            .synthesize_samples(text, delivery.speed, cancel, true)
            .await?;
        output
            .write_segment(trim_edges(&samples, delivery.pause_ms))
            .await
    }

    pub(super) async fn samples(
        &self,
        text: &str,
        speed: f32,
        cancel: &CancellationToken,
    ) -> Result<Vec<f32>, String> {
        self.synthesize_samples(text, speed, cancel, false).await
    }

    async fn synthesize_samples(
        &self,
        text: &str,
        speed: f32,
        cancel: &CancellationToken,
        require_pronunciations: bool,
    ) -> Result<Vec<f32>, String> {
        let text = text.to_owned();
        let speaker = self.speaker;
        self.run(cancel, move |loaded, token| {
            if require_pronunciations && !has_pronunciations(&text, &loaded.words) {
                return Err(MISSING_PRONUNCIATION.into());
            }
            let engine = &loaded.engine;
            if speaker >= engine.num_speakers() {
                return Err("The Kokoro voice ID is unavailable in this pack.".into());
            }
            let config = GenerationConfig {
                sid: speaker,
                speed,
                ..Default::default()
            };
            let stop = token.clone();
            let audio = engine
                .generate_with_config(
                    &text,
                    &config,
                    Some(move |_: &[f32], _: f32| !stop.is_cancelled()),
                )
                .ok_or("Kokoro produced no audio.")?;
            if token.is_cancelled() {
                return Err("Speech cancelled.".into());
            }
            if audio.samples().is_empty() || audio.samples().len() > SAMPLE_RATE as usize * 60 {
                return Err("Kokoro returned an invalid audio length.".into());
            }
            Ok(audio.samples().to_vec())
        })
        .await
    }

    async fn run<T: Send + 'static>(
        &self,
        cancel: &CancellationToken,
        work: impl FnOnce(&Loaded, CancellationToken) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let mut slot = self.warm.clone().lock_owned().await;
        let token = cancel.clone();
        let key = self.key.clone();
        tauri::async_runtime::spawn_blocking(move || {
            if token.is_cancelled() {
                return Err("Speech cancelled.".into());
            }
            if slot.as_ref().is_none_or(|loaded| loaded.key != key) {
                // Release the old graph before initializing a new one.
                *slot = None;
                let words = lexicon_words(&key.lexicons)?;
                let engine = load(&key)?;
                *slot = Some(Loaded {
                    key,
                    engine,
                    words,
                    used: Instant::now(),
                });
            }
            let loaded = slot.as_mut().ok_or("Kokoro could not start.")?;
            let result = work(loaded, token);
            loaded.used = Instant::now();
            result
        })
        .await
        .map_err(|error| error.to_string())?
    }
}

fn load(key: &ModelKey) -> Result<OfflineTts, String> {
    #[cfg(feature = "cuda-tts")]
    match load_with_provider(key, "cuda") {
        Ok(engine) => return Ok(engine),
        Err(error) => tracing::warn!(%error, "CUDA Kokoro initialization failed; using CPU"),
    }
    load_with_provider(key, "cpu")
}

fn load_with_provider(key: &ModelKey, provider: &str) -> Result<OfflineTts, String> {
    let asset = |name| Some(key.path.join(name).to_string_lossy().into_owned());
    let model = if provider == "cuda" && key.path.join("model.onnx").is_file() {
        "model.onnx"
    } else {
        "model.int8.onnx"
    };
    let config = OfflineTtsConfig {
        model: OfflineTtsModelConfig {
            kokoro: OfflineTtsKokoroModelConfig {
                model: asset(model),
                voices: asset("voices.bin"),
                tokens: asset("tokens.txt"),
                // Sherpa applies later entries last, preserving British pronunciations
                // wherever the UK dictionary has a match.
                lexicon: Some(
                    key.lexicons
                        .iter()
                        .map(|path| path.to_string_lossy())
                        .collect::<Vec<_>>()
                        .join(","),
                ),
                ..Default::default()
            },
            num_threads: key.threads,
            provider: Some(provider.into()),
            ..Default::default()
        },
        max_num_sentences: 1,
        ..Default::default()
    };
    let engine = OfflineTts::create(&config).ok_or("Sherpa-ONNX could not load Kokoro.")?;
    if engine.sample_rate() != SAMPLE_RATE as i32 {
        return Err("The Kokoro pack returned an unsupported sample rate.".into());
    }
    Ok(engine)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_unpronounceable_words_without_rejecting_known_compounds() {
        let words = ["good", "evening", "wi", "fi", "it's"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        assert!(has_pronunciations("Good evening. It’s Wi-Fi.", &words));
        assert!(!has_pronunciations("Good evening, Quorvex.", &words));
        assert!(!has_pronunciations("Good evening 123.", &words));
    }

    #[test]
    fn trimming_keeps_quiet_word_edges() {
        let mut samples = vec![0.0; 24_000];
        samples[1_000] = 0.000_001;
        samples[12_000] = 0.1;
        samples[20_000] = -0.000_001;
        let trimmed = trim_edges(&samples, 80);
        assert!(trimmed.contains(&0.000_001));
        assert!(trimmed.contains(&-0.000_001));
    }

    #[tokio::test]
    #[ignore = "downloads the checksum-pinned expanded Kokoro pack"]
    async fn live_install_expanded_pack() {
        let root = PathBuf::from(
            std::env::var_os("ARK_TTS_TEST_INSTALL").expect("set ARK_TTS_TEST_INSTALL"),
        );
        let store = ModelStore::new(root);
        store
            .install(COMPACT, |received, total| {
                if received == total {
                    println!("Verified compact Kokoro assets: {total} downloaded bytes");
                }
            })
            .await
            .unwrap();
        store
            .install("kokoro-int8-multi-lang-v1_0", |received, total| {
                if received == total {
                    println!("Verified download size: {total} bytes");
                }
            })
            .await
            .unwrap();
        let engine = store.location("bm_daniel").unwrap();
        assert_eq!(engine.speaker, 24);
        let audio = engine
            .samples(
                "Good evening. Daniel is ready.",
                1.0,
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        assert!(audio.iter().any(|sample| sample.abs() > 0.025));
        println!("bm_daniel produced {} PCM samples", audio.len());
    }
    #[tokio::test]
    #[ignore = "requires an installed Kokoro voice pack"]
    async fn live_kokoro() {
        let store = ModelStore::new(std::env::temp_dir().join("ark-kokoro-test"));
        for (index, voice) in ["bm_george", "bm_lewis", "bm_daniel"]
            .into_iter()
            .enumerate()
        {
            let Ok(engine) = store.location(voice) else {
                assert_eq!(voice, "bm_daniel", "Missing required voice {voice}");
                continue;
            };
            for phase in [
                if index == 0 {
                    "first session"
                } else {
                    "reused session"
                },
                "repeat",
            ] {
                let started = std::time::Instant::now();
                let pcm = engine
                    .samples(
                        "Good evening. All systems are ready.",
                        1.0,
                        &CancellationToken::new(),
                    )
                    .await
                    .unwrap();
                let elapsed = started.elapsed();
                assert!(pcm.iter().any(|sample| sample.abs() > 0.025));
                println!(
                    "{voice} {phase}: {elapsed:?} for {:.3} seconds of PCM",
                    pcm.len() as f32 / SAMPLE_RATE as f32
                );
            }
        }
    }

    #[tokio::test]
    #[ignore = "benchmarks real CPU synthesis"]
    async fn live_thread_sweep() {
        let root = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("com.adeel.ark/voices");
        let store = ModelStore::new(root);
        let token = CancellationToken::new();
        let phrase = "The room is ready. We can begin when you are.";
        for threads in [2, 3, 4] {
            let engine = store.location("bm_george").unwrap().with_threads(threads);
            let start = std::time::Instant::now();
            engine.prime(&token).await.unwrap();
            let load = start.elapsed();
            let start = std::time::Instant::now();
            let first = engine.samples("Good evening.", 1.0, &token).await.unwrap();
            let first_time = start.elapsed().as_secs_f64();
            let start = std::time::Instant::now();
            let voice = engine.samples(phrase, 1.0, &token).await.unwrap();
            let synthesis = start.elapsed().as_secs_f64();
            let seconds = voice.len() as f64 / f64::from(SAMPLE_RATE);
            let trimmed = trim_edges(&voice, 80).len() as f64 / f64::from(SAMPLE_RATE);
            assert!(first.iter().any(|sample| sample.abs() > 0.025));
            println!(
                "{threads} threads: load {load:?}, warm short clause {first_time:.3}s, sample {synthesis:.3}s / {seconds:.3}s of PCM, RTF {:.2}, {}ms trimmed",
                synthesis / seconds,
                ((seconds - trimmed) * 1000.0).round()
            );
        }
    }
}
