use cpal::{
    FromSample, SizedSample,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

pub const SAMPLE_RATE: u32 = 24_000;
const BLOCK: usize = 2048;
const BUFFER_BLOCKS: usize = 48;

struct Block {
    samples: Vec<f32>,
    starts_segment: bool,
}

pub struct PreparedAudio(Vec<Block>);

enum Input {
    Live(mpsc::Receiver<Block>),
    Prepared(std::vec::IntoIter<Block>),
}

impl Input {
    fn next_block(&mut self) -> Result<Block, mpsc::error::TryRecvError> {
        match self {
            Self::Live(input) => input.try_recv(),
            Self::Prepared(input) => input.next().ok_or(mpsc::error::TryRecvError::Disconnected),
        }
    }
}

pub struct PcmSink {
    sender: mpsc::Sender<Block>,
    cancel: CancellationToken,
}

impl PcmSink {
    pub fn is_closed(&self) -> bool {
        self.sender.is_closed()
    }

    pub async fn write(&self, samples: &[f32]) -> Result<(), String> {
        self.queue(samples, false).await
    }

    pub async fn write_segment(&self, samples: &[f32]) -> Result<(), String> {
        self.queue(samples, true).await
    }

    async fn queue(&self, samples: &[f32], segment: bool) -> Result<(), String> {
        for (index, block) in samples.chunks(BLOCK).enumerate() {
            tokio::select! {
                biased;
                _ = self.cancel.cancelled() => return Err("Speech cancelled.".into()),
                result = self.sender.send(Block { samples: block.to_vec(), starts_segment: segment && index == 0 }) => {
                    result.map_err(|_| "Audio playback stopped.")?;
                }
            }
        }
        Ok(())
    }
}

fn pcm_channel(cancel: &CancellationToken) -> (PcmSink, mpsc::Receiver<Block>) {
    // Normal clauses fit ahead of playback so synthesis can immediately start
    // filling the next segment, without waiting for a one-second FIFO to drain.
    let (sender, receiver) = mpsc::channel(BUFFER_BLOCKS);
    (
        PcmSink {
            sender,
            cancel: cancel.clone(),
        },
        receiver,
    )
}

/// Wait for synthesis to finish so an offline CPU model cannot starve playback
/// between sentences. The entire reply stays in memory and remains cancellable.
pub async fn prepare(
    cancel: &CancellationToken,
    produce: impl AsyncFnOnce(&PcmSink) -> Result<(), String>,
) -> Result<PreparedAudio, String> {
    const MAX_SAMPLES: usize = SAMPLE_RATE as usize * 180;
    let (sink, mut receiver) = pcm_channel(cancel);
    let render = async {
        let result = produce(&sink).await;
        drop(sink);
        result
    };
    let collect = async {
        let mut blocks = Vec::new();
        let mut count = 0;
        while let Some(block) = receiver.recv().await {
            count += block.samples.len();
            if count > MAX_SAMPLES {
                return Err("This reply exceeds the three-minute Kokoro audio buffer.".to_owned());
            }
            blocks.push(block);
        }
        Ok(PreparedAudio(blocks))
    };
    let ((), prepared) = tokio::try_join!(render, collect)?;
    Ok(prepared)
}

#[derive(Default)]
struct Meter {
    rms: AtomicU32,
    rate: AtomicU32,
    startup_ms: u64,
    drain_deadline_ms: AtomicU64,
    first_pcm_frames: AtomicU64,
    longest_transition_frames: AtomicU64,
    pcm_samples: AtomicU64,
    underruns: AtomicU64,
    underrun_frames: AtomicU64,
    failed: AtomicBool,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct PlaybackStats {
    pub first_pcm_ms: u64,
    pub longest_transition_ms: u64,
    pub pcm_duration_ms: u64,
    pub underruns: u64,
    pub underrun_ms: u64,
    pub synthesis: SynthesisStats,
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct SynthesisStats {
    pub first_segment_ms: u64,
    pub total_ms: u64,
    pub segments: u32,
}

impl SynthesisStats {
    pub fn record(&mut self, elapsed: Duration) {
        let elapsed = elapsed.as_millis() as u64;
        if self.segments == 0 {
            self.first_segment_ms = elapsed;
        }
        self.segments += 1;
        self.total_ms += elapsed;
    }
}

impl Meter {
    fn stats(&self) -> PlaybackStats {
        let ms = |frames| frames * 1000 / u64::from(self.rate.load(Ordering::Relaxed).max(1));
        PlaybackStats {
            first_pcm_ms: self.startup_ms
                + ms(self
                    .first_pcm_frames
                    .load(Ordering::Relaxed)
                    .saturating_sub(1)),
            longest_transition_ms: ms(self.longest_transition_frames.load(Ordering::Relaxed)),
            pcm_duration_ms: self.pcm_samples.load(Ordering::Relaxed) * 1000
                / u64::from(SAMPLE_RATE),
            underruns: self.underruns.load(Ordering::Relaxed),
            underrun_ms: ms(self.underrun_frames.load(Ordering::Relaxed)),
            synthesis: SynthesisStats::default(),
        }
    }
}

pub async fn open(
    volume: f32,
    cancel: &CancellationToken,
    level: impl FnMut(f32) + Send + 'static,
    requested: Instant,
) -> Result<(PcmSink, oneshot::Receiver<Result<PlaybackStats, String>>), String> {
    let (sink, receiver) = pcm_channel(cancel);
    let finished = start(Input::Live(receiver), volume, cancel, level, requested).await?;
    Ok((sink, finished))
}

pub async fn play_prepared(
    audio: PreparedAudio,
    volume: f32,
    cancel: &CancellationToken,
    level: impl FnMut(f32) + Send + 'static,
    requested: Instant,
) -> Result<oneshot::Receiver<Result<PlaybackStats, String>>, String> {
    start(
        Input::Prepared(audio.0.into_iter()),
        volume,
        cancel,
        level,
        requested,
    )
    .await
}

async fn start(
    input: Input,
    volume: f32,
    cancel: &CancellationToken,
    mut level: impl FnMut(f32) + Send + 'static,
    requested: Instant,
) -> Result<oneshot::Receiver<Result<PlaybackStats, String>>, String> {
    let (ready, started) = oneshot::channel();
    let (complete, finished) = oneshot::channel();
    let token = cancel.clone();
    std::thread::Builder::new()
        .name("ark-audio-output".into())
        .spawn(move || {
            let started = Instant::now();
            let meter = Arc::new(Meter {
                startup_ms: started.duration_since(requested).as_millis() as u64,
                ..Meter::default()
            });
            let stream = match output(input, volume, &token, &meter, started) {
                Ok(stream) => stream,
                Err(error) => {
                    let _ = ready.send(Err(error));
                    return;
                }
            };
            if ready.send(Ok(())).is_err() {
                return;
            }
            while !token.is_cancelled() && !meter.failed.load(Ordering::Relaxed) {
                level(f32::from_bits(meter.rms.load(Ordering::Relaxed)));
                let deadline = meter.drain_deadline_ms.load(Ordering::Acquire);
                if deadline != 0 && started.elapsed().as_millis() >= u128::from(deadline) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(33));
            }
            drop(stream);
            level(0.0);
            let _ = complete.send(if meter.failed.load(Ordering::Relaxed) {
                Err("Windows audio output failed.".into())
            } else {
                Ok(meter.stats())
            });
        })
        .map_err(|error| error.to_string())?;
    started
        .await
        .map_err(|_| "Windows audio worker did not start.")??;
    Ok(finished)
}

fn output(
    input: Input,
    volume: f32,
    cancel: &CancellationToken,
    meter: &Arc<Meter>,
    started: Instant,
) -> Result<cpal::Stream, String> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or("No Windows audio output device is available.")?;
    let selected = device
        .default_output_config()
        .map_err(|error| error.to_string())?;
    let config = selected.config();
    meter.rate.store(config.sample_rate.0, Ordering::Relaxed);
    let reader = PcmReader::new(input, config.sample_rate.0);
    let stream = match selected.sample_format() {
        cpal::SampleFormat::F32 => build::<f32>(
            &device,
            &config,
            reader,
            volume,
            cancel.clone(),
            meter.clone(),
            started,
        ),
        cpal::SampleFormat::I16 => build::<i16>(
            &device,
            &config,
            reader,
            volume,
            cancel.clone(),
            meter.clone(),
            started,
        ),
        cpal::SampleFormat::U16 => build::<u16>(
            &device,
            &config,
            reader,
            volume,
            cancel.clone(),
            meter.clone(),
            started,
        ),
        cpal::SampleFormat::I32 => build::<i32>(
            &device,
            &config,
            reader,
            volume,
            cancel.clone(),
            meter.clone(),
            started,
        ),
        _ => return Err("The default audio device uses an unsupported sample format.".into()),
    }
    .map_err(|error| error.to_string())?;
    stream.play().map_err(|error| error.to_string())?;
    Ok(stream)
}

fn build<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    mut reader: PcmReader,
    volume: f32,
    cancel: CancellationToken,
    meter: Arc<Meter>,
    started: Instant,
) -> Result<cpal::Stream, cpal::BuildStreamError> {
    let channels = usize::from(config.channels);
    let rate = config.sample_rate.0;
    let error_meter = meter.clone();
    device.build_output_stream(
        config,
        move |out: &mut [T], info| {
            if cancel.is_cancelled() {
                out.fill(T::from_sample(0.0));
                return;
            }
            let mut sum = 0.0;
            for frame in out.chunks_mut(channels) {
                let value = (reader.next(&meter) * volume).clamp(-1.0, 1.0);
                frame.fill(T::from_sample(value));
                sum += value * value;
            }
            let count = (out.len() / channels).max(1);
            if reader.drained && meter.drain_deadline_ms.load(Ordering::Relaxed) == 0 {
                let time = info.timestamp();
                let queued = time
                    .playback
                    .duration_since(&time.callback)
                    .unwrap_or_default();
                let length = Duration::from_secs_f64(count as f64 / f64::from(rate));
                let deadline = started.elapsed() + queued + length;
                meter
                    .drain_deadline_ms
                    .store(deadline.as_millis().max(1) as u64, Ordering::Release);
            }
            reader.publish(&meter);
            meter
                .rms
                .store((sum / count as f32).sqrt().to_bits(), Ordering::Relaxed);
        },
        move |_| error_meter.failed.store(true, Ordering::Relaxed),
        None,
    )
}

struct PcmReader {
    input: Input,
    current: std::vec::IntoIter<f32>,
    anchor: Option<Sample>,
    next: Option<Sample>,
    position: f64,
    step: f64,
    disconnected: bool,
    drained: bool,
    frame: u64,
    last_audible: Option<u64>,
    transition_from: Option<u64>,
    empty: bool,
    underrun_frames: u64,
    pcm_samples: u64,
}

#[derive(Clone, Copy)]
struct Sample {
    value: f32,
    starts_segment: bool,
}

impl Sample {
    fn new(value: f32, starts_segment: bool) -> Self {
        Self {
            value: if value.is_finite() { value } else { 0.0 },
            starts_segment,
        }
    }
}

impl PcmReader {
    fn new(input: Input, rate: u32) -> Self {
        Self {
            input,
            current: Vec::new().into_iter(),
            anchor: None,
            next: None,
            position: 0.0,
            step: f64::from(SAMPLE_RATE) / f64::from(rate),
            disconnected: false,
            drained: false,
            frame: 0,
            last_audible: None,
            transition_from: None,
            empty: false,
            underrun_frames: 0,
            pcm_samples: 0,
        }
    }

    fn source_sample(&mut self) -> Option<Sample> {
        if let Some(sample) = self.current.next() {
            return Some(Sample::new(sample, false));
        }
        match self.input.next_block() {
            Ok(frame) => {
                self.pcm_samples += frame.samples.len() as u64;
                self.current = frame.samples.into_iter();
                self.current
                    .next()
                    .map(|sample| Sample::new(sample, frame.starts_segment))
            }
            Err(mpsc::error::TryRecvError::Disconnected) => {
                self.disconnected = true;
                None
            }
            Err(mpsc::error::TryRecvError::Empty) => None,
        }
    }

    fn publish(&self, meter: &Meter) {
        meter.pcm_samples.store(self.pcm_samples, Ordering::Relaxed);
        meter
            .underrun_frames
            .store(self.underrun_frames, Ordering::Relaxed);
    }

    fn next(&mut self, meter: &Meter) -> f32 {
        self.frame += 1;
        if self.anchor.is_none() {
            self.anchor = self.source_sample();
        }
        let Some(first) = self.anchor.as_mut() else {
            if self.disconnected {
                self.drained = true;
            } else if self.last_audible.is_some() {
                self.underrun_frames += 1;
                if !self.empty {
                    meter.underruns.fetch_add(1, Ordering::Relaxed);
                    self.empty = true;
                }
            }
            return 0.0;
        };
        if std::mem::take(&mut first.starts_segment) {
            self.transition_from = self.transition_from.or(self.last_audible);
        }
        let first = first.value;
        self.empty = false;
        if self.next.is_none() {
            self.next = self.source_sample();
        }
        let value =
            first + (self.next.map_or(first, |sample| sample.value) - first) * self.position as f32;
        if value.abs() > 0.005 {
            if self.last_audible.is_none() {
                meter.first_pcm_frames.store(self.frame, Ordering::Relaxed);
            }
            if let Some(previous) = self.transition_from.take() {
                meter
                    .longest_transition_frames
                    .fetch_max(self.frame - previous, Ordering::Relaxed);
            }
            self.last_audible = Some(self.frame);
        }
        self.position += self.step;
        while self.position >= 1.0 {
            self.position -= 1.0;
            self.anchor = self.next.take();
            if self.anchor.is_none() {
                self.position = 0.0;
                break;
            }
            self.next = self.source_sample();
        }
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn counts_starvation_and_a_transition_without_counting_stream_end() {
        let token = CancellationToken::new();
        let (sink, input) = pcm_channel(&token);
        let meter = Meter::default();
        meter.rate.store(SAMPLE_RATE, Ordering::Relaxed);
        let mut reader = PcmReader::new(Input::Live(input), SAMPLE_RATE);
        sink.write_segment(&[0.1; 240]).await.unwrap();
        for _ in 0..480 {
            reader.next(&meter);
        }
        sink.write_segment(&[0.1; 240]).await.unwrap();
        drop(sink);
        for _ in 0..500 {
            reader.next(&meter);
        }
        reader.publish(&meter);
        let stats = meter.stats();
        assert_eq!(stats.underruns, 1);
        assert_eq!(stats.underrun_ms, 10);
        assert_eq!(stats.longest_transition_ms, 10);
        assert_eq!(stats.pcm_duration_ms, 20);
        assert!(reader.drained);
    }

    #[tokio::test]
    async fn prepared_reply_plays_every_segment_without_starving() {
        let token = CancellationToken::new();
        let prepared = prepare(&token, async |sink| {
            sink.write_segment(&[0.1; 240]).await?;
            tokio::task::yield_now().await;
            sink.write_segment(&[0.2; 240]).await
        })
        .await
        .unwrap();
        let meter = Meter::default();
        meter.rate.store(SAMPLE_RATE, Ordering::Relaxed);
        let mut reader = PcmReader::new(Input::Prepared(prepared.0.into_iter()), SAMPLE_RATE);
        let output: Vec<_> = (0..500).map(|_| reader.next(&meter)).collect();
        reader.publish(&meter);
        assert_eq!(&output[..240], &[0.1; 240]);
        assert_eq!(&output[240..480], &[0.2; 240]);
        assert_eq!(meter.stats().underruns, 0);
        assert!(reader.drained);
    }
}
