use super::SAMPLE_RATE;
use cpal::{
    FromSample, Sample, SampleFormat, SizedSample, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

const LIMIT_SECONDS: usize = 12;
const FRAME_MS: usize = 20;
const ONSET_FRAMES: usize = 3;
const END_SILENCE_MS: usize = 650;
const PADDING_MS: usize = 200;
const VOICE_RMS: f32 = 0.008;

struct Capture {
    samples: Vec<f32>,
    rate: usize,
    frame_samples: usize,
    power: f32,
    voiced_frames: usize,
    first_voice: Option<usize>,
    last_voice: usize,
    error: Option<String>,
}

impl Capture {
    fn new(rate: usize) -> Self {
        Self {
            samples: Vec::with_capacity(rate * LIMIT_SECONDS),
            rate,
            frame_samples: (rate * FRAME_MS / 1000).max(1),
            power: 0.0,
            voiced_frames: 0,
            first_voice: None,
            last_voice: 0,
            error: None,
        }
    }

    fn push(&mut self, sample: f32) {
        self.samples.push(sample);
        self.power += sample * sample;
        let end = self.samples.len();
        if !end.is_multiple_of(self.frame_samples) {
            return;
        }
        let voiced = self.power >= VOICE_RMS.powi(2) * self.frame_samples as f32;
        self.power = 0.0;
        self.voiced_frames = if voiced { self.voiced_frames + 1 } else { 0 };
        if self.voiced_frames == ONSET_FRAMES && self.first_voice.is_none() {
            self.first_voice = Some(end - ONSET_FRAMES * self.frame_samples);
        }
        if voiced {
            self.last_voice = end;
        }
    }

    fn complete(&self) -> bool {
        let len = self.samples.len();
        len >= self.rate * LIMIT_SECONDS
            || (self.first_voice.is_some()
                && len - self.last_voice >= self.rate * END_SILENCE_MS / 1000)
    }

    fn utterance(&self) -> Result<Vec<f32>, String> {
        let start = self
            .first_voice
            .ok_or("No speech was detected within 12 seconds.")?;
        let padding = self.rate * PADDING_MS / 1000;
        let end = (self.last_voice + padding).min(self.samples.len());
        Ok(resample(
            &self.samples[start.saturating_sub(padding)..end],
            self.rate,
        ))
    }
}

pub(super) fn record(
    cancel: &CancellationToken,
    on_listening: impl FnOnce(),
) -> Result<Option<Vec<f32>>, String> {
    if cancel.is_cancelled() {
        return Ok(None);
    }
    let host = cpal::default_host();
    let device = host
        .default_input_device()
        .ok_or("No default Windows microphone is available.")?;
    let supported = device
        .default_input_config()
        .map_err(|error| format!("Could not configure the default microphone. {error}"))?;
    let config = supported.config();
    let capture = Arc::new(Mutex::new(Capture::new(config.sample_rate.0 as usize)));
    let stream = match supported.sample_format() {
        SampleFormat::U8 => build::<u8>(&device, &config, &capture),
        SampleFormat::F32 => build::<f32>(&device, &config, &capture),
        SampleFormat::I16 => build::<i16>(&device, &config, &capture),
        SampleFormat::I32 => build::<i32>(&device, &config, &capture),
        SampleFormat::I64 => build::<i64>(&device, &config, &capture),
        format => return Err(format!("Unsupported microphone sample format {format}.")),
    }
    .map_err(|error| format!("Could not open the default microphone. {error}"))?;
    if cancel.is_cancelled() {
        return Ok(None);
    }
    stream
        .play()
        .map_err(|error| format!("Could not start microphone capture. {error}"))?;
    on_listening();
    let deadline = Instant::now() + Duration::from_secs(LIMIT_SECONDS as u64);
    loop {
        if cancel.is_cancelled() {
            return Ok(None);
        }
        {
            let capture = capture
                .lock()
                .map_err(|_| "Microphone capture is unavailable.")?;
            if let Some(error) = &capture.error {
                return Err(error.clone());
            }
            if capture.complete() || Instant::now() >= deadline {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(stream);
    if cancel.is_cancelled() {
        return Ok(None);
    }
    let capture = capture
        .lock()
        .map_err(|_| "Microphone capture is unavailable.")?;
    if let Some(error) = &capture.error {
        return Err(error.clone());
    }
    if capture.samples.is_empty() {
        return Err("The default microphone provided no audio.".into());
    }
    capture.utterance().map(Some)
}

fn build<T: SizedSample>(
    device: &cpal::Device,
    config: &StreamConfig,
    capture: &Arc<Mutex<Capture>>,
) -> Result<Stream, cpal::BuildStreamError>
where
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels);
    let audio = Arc::clone(capture);
    let errors = Arc::clone(capture);
    device.build_input_stream(
        config,
        move |samples: &[T], _| {
            if let Ok(mut capture) = audio.lock() {
                let remaining = capture.rate * LIMIT_SECONDS - capture.samples.len();
                for frame in samples.chunks_exact(channels).take(remaining) {
                    let mono = frame
                        .iter()
                        .map(|&sample| f32::from_sample(sample))
                        .sum::<f32>()
                        / channels as f32;
                    capture.push(if mono.is_finite() {
                        mono.clamp(-1.0, 1.0)
                    } else {
                        0.0
                    });
                }
            }
        },
        move |error| {
            if let Ok(mut capture) = errors.lock() {
                capture.error = Some(format!("Microphone capture failed. {error}"));
            }
        },
        None,
    )
}

// Average the source samples covered by each output interval. This also filters
// some high-frequency energy before downsampling typical 44.1/48 kHz microphones.
fn resample(samples: &[f32], rate: usize) -> Vec<f32> {
    let count = samples.len() * SAMPLE_RATE / rate;
    let mut output = Vec::with_capacity(count);
    for index in 0..count {
        let mut position = index * rate;
        let end = position + rate;
        let mut sum = 0.0;
        while position < end {
            let source_index = position / SAMPLE_RATE;
            let next = end.min((source_index + 1) * SAMPLE_RATE);
            sum += samples[source_index] * (next - position) as f32;
            position = next;
        }
        output.push(sum / rate as f32);
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_requires_sustained_speech_and_ends_after_silence() {
        let mut capture = Capture::new(48_000);
        for sample in std::iter::repeat_n(0.1, 960).chain(std::iter::repeat_n(0.0, 48_000)) {
            capture.push(sample);
        }
        assert!(capture.utterance().is_err());
        for sample in std::iter::repeat_n(0.1, 4_800).chain(std::iter::repeat_n(0.0, 31_200)) {
            capture.push(sample);
        }
        assert!(capture.complete());
        let utterance = capture.utterance().unwrap();
        assert_eq!(utterance.len(), SAMPLE_RATE / 2);
        assert!((utterance[SAMPLE_RATE / 4] - 0.1).abs() < 1e-6);
    }

    #[test]
    fn resamples_fractional_input_rates_without_losing_duration() {
        let output = resample(&vec![0.25; 44_100], 44_100);
        assert_eq!(output.len(), SAMPLE_RATE);
        assert!(output.iter().all(|&sample| sample == 0.25));
    }
}
