use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;
use windows::{
    Win32::{
        Media::Speech::{
            ISpeechVoice, SPF_ASYNC, SPF_IS_NOT_XML, SPF_PURGEBEFORESPEAK, SpVoice,
            SpeechVoiceSpeakFlags,
        },
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize,
        },
    },
    core::BSTR,
};

const MAX_CHARS: usize = 1200;
const PLAYBACK_LIMIT: Duration = Duration::from_secs(90);

pub(crate) struct Apartment;

impl Apartment {
    pub(crate) fn initialize() -> windows::core::Result<Self> {
        // This function is called on a blocking worker. Balance every successful COM initialization.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

pub(crate) fn spoken_text(input: &str) -> String {
    let mut fence = None;
    let mut output = String::new();
    for line in input.lines() {
        let line = line.trim();
        if let Some(marker) = ["```", "~~~"]
            .into_iter()
            .find(|marker| line.starts_with(marker))
        {
            if fence == Some(marker) {
                fence = None;
            } else if fence.is_none() {
                fence = Some(marker);
            }
            continue;
        }
        if fence.is_none() {
            output.push_str(line.trim_start_matches(['#', '>', ' ']));
            output.push(' ');
        }
    }
    let plain: String = output
        .chars()
        .filter(|character| !matches!(character, '`' | '*' | '\0'))
        .take(MAX_CHARS)
        .collect();
    plain.trim().to_owned()
}

pub(crate) fn speak(text: &str, rate: i32, cancel: &CancellationToken) -> Result<(), String> {
    if text.len() > 24 * 1024 || !(-4..=4).contains(&rate) {
        return Err("Speech text or speed exceeds the supported limits.".into());
    }
    let text = spoken_text(text);
    if text.is_empty() {
        return Err("This response has no text to read aloud.".into());
    }
    if cancel.is_cancelled() {
        return Ok(());
    }
    let _apartment = Apartment::initialize().map_err(|error| error.to_string())?;
    // All COM calls and interface drops stay on this worker.
    unsafe {
        let voice: ISpeechVoice = CoCreateInstance(&SpVoice, None, CLSCTX_INPROC_SERVER)
            .map_err(|error| format!("Windows speech voice unavailable. {error}"))?;
        voice.SetRate(rate).map_err(|error| error.to_string())?;
        let read = SpeechVoiceSpeakFlags(SPF_ASYNC.0 | SPF_IS_NOT_XML.0);
        voice
            .Speak(&BSTR::from(text), read)
            .map_err(|error| error.to_string())?;
        let start = Instant::now();
        loop {
            if cancel.is_cancelled() || start.elapsed() >= PLAYBACK_LIMIT {
                let purge = SpeechVoiceSpeakFlags(read.0 | SPF_PURGEBEFORESPEAK.0);
                voice
                    .Speak(&BSTR::new(), purge)
                    .map_err(|error| error.to_string())?;
                return if cancel.is_cancelled() {
                    Ok(())
                } else {
                    Err("Speech exceeded its playback limit.".into())
                };
            }
            if voice
                .WaitUntilDone(60)
                .map_err(|error| error.to_string())?
                .as_bool()
            {
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_fenced_code_and_bounds_speech() {
        assert_eq!(
            spoken_text("# Start\n~~~rs\nsecret\n~~~\n**Now**"),
            "Start Now"
        );
        assert_eq!(spoken_text(&"م".repeat(2000)).chars().count(), MAX_CHARS);
    }
}
