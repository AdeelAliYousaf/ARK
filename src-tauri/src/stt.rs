mod microphone;

use sha2::{Digest, Sha256};
use std::{
    ffi::c_void,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::Mutex,
};
use tauri::{AppHandle, Manager, path::BaseDirectory};
use tokio_util::sync::CancellationToken;
use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState,
};

const MODEL: &str = "models/stt/ggml-small-q5_1.bin";
const MODEL_BYTES: u64 = 190_085_487;
const MODEL_SHA256: &str = "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb";
const SAMPLE_RATE: usize = 16_000;
const AUDIO_FRAME_SAMPLES: usize = SAMPLE_RATE / 50;
const MAX_AUDIO_CONTEXT: usize = 30 * SAMPLE_RATE / AUDIO_FRAME_SAMPLES;

pub(crate) struct Stt {
    model: Result<PathBuf, String>,
    engine: Mutex<Option<WhisperState>>,
}

#[derive(serde::Serialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DictationPhase {
    Listening,
    Transcribing,
}

impl Stt {
    pub(crate) fn new(app: &AppHandle) -> Self {
        let model = if cfg!(debug_assertions) {
            Ok(Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(MODEL))
        } else {
            app.path()
                .resolve(MODEL, BaseDirectory::Resource)
                .map_err(|error| format!("Could not resolve the Whisper model path. {error}"))
        };
        Self {
            model,
            engine: Mutex::new(None),
        }
    }

    fn model_path(&self) -> Result<&Path, String> {
        let path = self.model.as_deref().map_err(Clone::clone)?;
        let metadata = path
            .metadata()
            .map_err(|error| format!("Could not read Whisper model {}. {error}", path.display()))?;
        if !metadata.is_file() || metadata.len() != MODEL_BYTES {
            return Err(format!(
                "Invalid Whisper model at {}. Expected ggml-small-q5_1.bin ({MODEL_BYTES} bytes).",
                path.display()
            ));
        }
        Ok(path)
    }

    pub(crate) fn available(&self) -> bool {
        self.model_path().is_ok()
    }

    pub(crate) fn prepare(&self, cancel: &CancellationToken) -> Result<(), String> {
        if cancel.is_cancelled() {
            return Ok(());
        }
        let path = self.model_path()?;
        let mut engine = self.engine.lock().map_err(|_| "Whisper is unavailable.")?;
        if engine.is_some() || cancel.is_cancelled() {
            return Ok(());
        }

        // Read through Rust so the Windows model path can contain any valid Unicode characters.
        let mut model = Vec::with_capacity(MODEL_BYTES as usize);
        File::open(path)
            .and_then(|file| file.take(MODEL_BYTES + 1).read_to_end(&mut model))
            .map_err(|error| format!("Could not read Whisper model {}. {error}", path.display()))?;
        if model.len() as u64 != MODEL_BYTES
            || format!("{:x}", Sha256::digest(&model)) != MODEL_SHA256
        {
            return Err(format!(
                "Whisper model {} failed integrity verification.",
                path.display()
            ));
        }
        if cancel.is_cancelled() {
            return Ok(());
        }
        whisper_rs::install_logging_hooks();
        let mut params = WhisperContextParameters::default();
        params.use_gpu(false);
        let context = WhisperContext::new_from_buffer_with_params(&model, params)
            .map_err(|error| format!("Could not load Whisper model {}. {error}", path.display()))?;
        *engine = Some(
            context
                .create_state()
                .map_err(|error| format!("Could not initialize Whisper. {error}"))?,
        );
        Ok(())
    }

    pub(crate) fn dictate(
        &self,
        cancel: &CancellationToken,
        progress: impl Fn(DictationPhase),
    ) -> Result<Option<String>, String> {
        self.prepare(cancel)?;
        let Some(samples) = microphone::record(cancel, || progress(DictationPhase::Listening))?
        else {
            return Ok(None);
        };
        progress(DictationPhase::Transcribing);
        match self.transcribe(&samples, cancel)? {
            Some(text) if text.is_empty() => Err("Whisper did not recognize speech.".into()),
            result => Ok(result),
        }
    }

    pub(crate) fn transcribe(
        &self,
        samples: &[f32],
        cancel: &CancellationToken,
    ) -> Result<Option<String>, String> {
        let mut engine = self.engine.lock().map_err(|_| "Whisper is unavailable.")?;
        if cancel.is_cancelled() {
            return Ok(None);
        }
        if samples.is_empty() {
            return Ok(Some(String::new()));
        }
        let engine = engine.as_mut().ok_or("Whisper has not been initialized.")?;
        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        let threads = std::thread::available_parallelism().map_or(1, |count| count.get().min(4));
        params.set_n_threads(threads as i32);
        // Keep the entire utterance with trailing silence. Both capture paths produce short turns.
        let padded = samples
            .len()
            .saturating_add(3 * SAMPLE_RATE)
            .max(8 * SAMPLE_RATE);
        let context = padded.div_ceil(AUDIO_FRAME_SAMPLES).min(MAX_AUDIO_CONTEXT);
        params.set_audio_ctx(context as i32);
        params.set_language(None);
        params.set_translate(false);
        params.set_no_context(true);
        params.set_no_timestamps(true);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        params.set_temperature_inc(0.0);
        // Whisper calls this only during `full`. It borrows the token without owning or mutating it.
        unsafe {
            params.set_abort_callback(Some(cancelled));
            params.set_abort_callback_user_data(std::ptr::from_ref(cancel).cast_mut().cast());
        }
        let result = engine.full(params, samples);
        if cancel.is_cancelled() {
            return Ok(None);
        }
        result.map_err(|error| format!("Whisper transcription failed. {error}"))?;
        let mut transcript = String::new();
        for segment in engine.as_iter() {
            transcript.push_str(
                &segment
                    .to_str_lossy()
                    .map_err(|error| format!("Could not read Whisper transcription. {error}"))?,
            );
        }
        Ok(Some(transcript.trim().to_owned()))
    }
}

unsafe extern "C" fn cancelled(data: *mut c_void) -> bool {
    // The pointer is valid until the synchronous Whisper call returns.
    unsafe { (&*data.cast::<CancellationToken>()).is_cancelled() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_a_missing_or_invalid_model() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("ggml-small-q5_1.bin");
        let stt = Stt {
            model: Ok(path.clone()),
            engine: Mutex::new(None),
        };
        let cancel = CancellationToken::new();
        assert!(!stt.available());
        assert!(
            stt.prepare(&cancel)
                .unwrap_err()
                .contains("Could not read Whisper model")
        );
        std::fs::write(path, b"invalid model").unwrap();
        assert!(!stt.available());
        assert!(
            stt.prepare(&cancel)
                .unwrap_err()
                .contains("Invalid Whisper model")
        );
    }

    #[test]
    #[ignore = "requires the local model and a 16 kHz mono WAV fixture"]
    fn transcribes_real_whisper_audio() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(MODEL);
        let stt = Stt {
            model: Ok(path),
            engine: Mutex::new(None),
        };
        let wave = sherpa_onnx::Wave::read(&std::env::var("ARK_STT_TEST_WAVE").unwrap()).unwrap();
        let phrase = std::env::var("ARK_STT_TEST_PHRASE").unwrap().to_lowercase();
        assert!(!phrase.trim().is_empty());
        assert_eq!(wave.sample_rate() as usize, SAMPLE_RATE);
        let cancel = CancellationToken::new();
        let started = std::time::Instant::now();
        stt.prepare(&cancel).unwrap();
        eprintln!("Whisper model preparation took {:?}", started.elapsed());
        for _ in 0..2 {
            let started = std::time::Instant::now();
            let result = stt.transcribe(wave.samples(), &cancel).unwrap().unwrap();
            assert!(result.to_lowercase().contains(&phrase), "{result}");
            eprintln!("Whisper transcription took {:?}", started.elapsed());
        }
        cancel.cancel();
        assert_eq!(stt.transcribe(wave.samples(), &cancel).unwrap(), None);
    }
}
