use super::audio::{PcmSink, SAMPLE_RATE};
use crate::voice::Apartment;
use serde::Serialize;
use tokio_util::sync::CancellationToken;
use windows::{
    Win32::{
        Foundation::HGLOBAL,
        Media::{
            Audio::WAVEFORMATEX,
            Speech::{
                ISpStream, ISpVoice, ISpeechVoice, SPF_ASYNC, SPF_IS_NOT_XML, SPF_PURGEBEFORESPEAK,
                SpStream, SpVoice, SpeechVoiceSpeakFlags,
            },
        },
        System::Com::{
            CLSCTX_INPROC_SERVER, CoCreateInstance, STREAM_SEEK_END, STREAM_SEEK_SET,
            StructuredStorage::CreateStreamOnHGlobal,
        },
    },
    core::{BSTR, GUID, Interface},
};

#[derive(Serialize)]
pub struct Voice {
    id: String,
    label: String,
}

pub fn voices() -> Result<Vec<Voice>, String> {
    let _com = Apartment::initialize().map_err(|error| error.to_string())?;
    // SAPI enumeration and its COM objects are confined to the caller's blocking thread.
    unsafe {
        let voice: ISpeechVoice = CoCreateInstance(&SpVoice, None, CLSCTX_INPROC_SERVER)
            .map_err(|error| error.to_string())?;
        let tokens = voice
            .GetVoices(&BSTR::new(), &BSTR::new())
            .map_err(|error| error.to_string())?;
        (0..tokens.Count().map_err(|error| error.to_string())?)
            .map(|index| {
                let token = tokens.Item(index).map_err(|error| error.to_string())?;
                Ok(Voice {
                    id: token.Id().map_err(|error| error.to_string())?.to_string(),
                    label: token
                        .GetDescription(0)
                        .map_err(|error| error.to_string())?
                        .to_string(),
                })
            })
            .collect()
    }
}

pub async fn render(
    text: &str,
    voice: &str,
    speed: f32,
    cancel: &CancellationToken,
    sink: &PcmSink,
) -> Result<(), String> {
    let (text, voice, cancel) = (text.to_owned(), voice.to_owned(), cancel.clone());
    let samples =
        tauri::async_runtime::spawn_blocking(move || synthesize(&text, &voice, speed, &cancel))
            .await
            .map_err(|error| error.to_string())??;
    sink.write_segment(&samples).await
}

fn synthesize(
    text: &str,
    selected: &str,
    speed: f32,
    cancel: &CancellationToken,
) -> Result<Vec<f32>, String> {
    let _com = Apartment::initialize().map_err(|error| error.to_string())?;
    // SAPI's SPDFID_WaveFormatEx stream format from the Windows SDK.
    const WAVE_FORMAT: GUID = GUID::from_u128(0xc31adbae_527f_4ff5_a230_f62bb61ff70c);
    let format = WAVEFORMATEX {
        wFormatTag: 1,
        nChannels: 1,
        nSamplesPerSec: SAMPLE_RATE,
        nAvgBytesPerSec: SAMPLE_RATE * 2,
        nBlockAlign: 2,
        wBitsPerSample: 16,
        cbSize: 0,
    };
    let create = || -> windows::core::Result<Vec<f32>> {
        // Each SAPI interface stays in this COM apartment and the backing IStream owns its memory.
        unsafe {
            let voice: ISpeechVoice = CoCreateInstance(&SpVoice, None, CLSCTX_INPROC_SERVER)?;
            if !selected.is_empty() {
                let tokens = voice.GetVoices(&BSTR::new(), &BSTR::new())?;
                for index in 0..tokens.Count()? {
                    let token = tokens.Item(index)?;
                    if token.Id()? == selected {
                        voice.putref_Voice(&token)?;
                        break;
                    }
                }
            }
            voice.SetRate(((speed - 1.0) * 10.0).round() as i32)?;
            let buffer = CreateStreamOnHGlobal(HGLOBAL::default(), true)?;
            let stream: ISpStream = CoCreateInstance(&SpStream, None, CLSCTX_INPROC_SERVER)?;
            stream.SetBaseStream(&buffer, &WAVE_FORMAT, &format)?;
            voice.cast::<ISpVoice>()?.SetOutput(&stream, false)?;
            let flags = SpeechVoiceSpeakFlags(SPF_ASYNC.0 | SPF_IS_NOT_XML.0);
            voice.Speak(&BSTR::from(text), flags)?;
            let started = std::time::Instant::now();
            while !voice.WaitUntilDone(25)?.as_bool() {
                if cancel.is_cancelled() || started.elapsed() >= std::time::Duration::from_secs(25)
                {
                    voice.Speak(
                        &BSTR::new(),
                        SpeechVoiceSpeakFlags(flags.0 | SPF_PURGEBEFORESPEAK.0),
                    )?;
                    return Ok(Vec::new());
                }
            }
            let mut length = 0;
            buffer.Seek(0, STREAM_SEEK_END, Some(&mut length))?;
            if length == 0 || !length.is_multiple_of(2) || length > u64::from(SAMPLE_RATE) * 2 * 60
            {
                return Ok(Vec::new());
            }
            buffer.Seek(0, STREAM_SEEK_SET, None)?;
            let mut data = vec![0_u8; length as usize];
            let mut read = 0;
            buffer
                .Read(data.as_mut_ptr().cast(), data.len() as u32, Some(&mut read))
                .ok()?;
            if read as usize != data.len() {
                return Ok(Vec::new());
            }
            Ok(data
                .as_chunks::<2>()
                .0
                .iter()
                .map(|bytes| f32::from(i16::from_le_bytes(*bytes)) / 32768.0)
                .collect())
        }
    };
    let samples =
        create().map_err(|error| format!("Windows SAPI failed to synthesize PCM. {error}"))?;
    if samples.is_empty() {
        return Err(if cancel.is_cancelled() {
            "Speech cancelled."
        } else {
            "Windows SAPI produced no PCM audio."
        }
        .into());
    }
    Ok(samples)
}

#[cfg(test)]
mod tests {
    #[test]
    fn sapi_produces_pcm_for_the_shared_output() {
        let audio = super::synthesize(
            "Windows speech is ready.",
            "",
            1.0,
            &tokio_util::sync::CancellationToken::new(),
        )
        .unwrap();
        assert!(audio.iter().any(|sample| sample.abs() > 0.02));
    }
}
