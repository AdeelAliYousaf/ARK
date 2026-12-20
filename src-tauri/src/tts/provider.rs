use super::{Provider, audio::PcmSink, cloud, models::Kokoro, prosody::Delivery, sapi};
use std::{future::Future, pin::Pin};
use tokio_util::sync::CancellationToken;

type Render<'a> = Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>>;

/// Providers emit the same mono, 24 kHz PCM protocol. Transport and playback
/// own their buffering, volume, resampling, and cancellation.
pub trait Synthesizer: Send + Sync {
    fn id(&self) -> Provider;
    fn prepare<'a>(&'a self, _: &'a CancellationToken) -> Render<'a> {
        Box::pin(async { Ok(()) })
    }
    fn synthesize<'a>(
        &'a self,
        text: &'a str,
        delivery: Delivery,
        cancel: &'a CancellationToken,
        sink: &'a PcmSink,
    ) -> Render<'a>;
}

impl Synthesizer for Kokoro {
    fn id(&self) -> Provider {
        Provider::Kokoro
    }

    fn prepare<'a>(&'a self, cancel: &'a CancellationToken) -> Render<'a> {
        Box::pin(self.prime(cancel))
    }

    fn synthesize<'a>(
        &'a self,
        text: &'a str,
        delivery: Delivery,
        cancel: &'a CancellationToken,
        sink: &'a PcmSink,
    ) -> Render<'a> {
        Box::pin(self.render(text, delivery, cancel, sink))
    }
}

pub struct Sapi(pub String);

impl Synthesizer for Sapi {
    fn id(&self) -> Provider {
        Provider::Sapi
    }

    fn synthesize<'a>(
        &'a self,
        text: &'a str,
        delivery: Delivery,
        cancel: &'a CancellationToken,
        sink: &'a PcmSink,
    ) -> Render<'a> {
        Box::pin(sapi::render(text, &self.0, delivery.speed, cancel, sink))
    }
}

pub struct ElevenLabs {
    voice: String,
    client: reqwest::Client,
}

impl ElevenLabs {
    pub fn new(voice: &str) -> Result<Self, String> {
        if voice.is_empty() {
            return Err("Configure an ElevenLabs voice ID first.".into());
        }
        Ok(Self {
            voice: voice.into(),
            client: cloud::client()?,
        })
    }
}

impl Synthesizer for ElevenLabs {
    fn id(&self) -> Provider {
        Provider::ElevenLabs
    }

    fn synthesize<'a>(
        &'a self,
        text: &'a str,
        delivery: Delivery,
        _: &'a CancellationToken,
        sink: &'a PcmSink,
    ) -> Render<'a> {
        Box::pin(cloud::stream(
            &self.client,
            &self.voice,
            text,
            delivery.speed,
            sink,
        ))
    }
}
