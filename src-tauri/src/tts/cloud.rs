use super::audio::PcmSink;
use serde::Deserialize;
use serde::Serialize;
use std::slice;
use windows::{
    Win32::{
        Foundation::ERROR_NOT_FOUND,
        Security::Credentials::{
            CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree,
            CredReadW, CredWriteW,
        },
    },
    core::{PCWSTR, PWSTR, w},
};
use zeroize::{Zeroize, Zeroizing};

const TARGET: PCWSTR = w!("com.adeel.ark/ElevenLabs");
const BASE: &str = "https://api.elevenlabs.io/v1";

pub fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(std::time::Duration::from_secs(8))
        .timeout(std::time::Duration::from_secs(40))
        .build()
        .map_err(|_| "Could not initialize ElevenLabs HTTPS.".into())
}

fn missing(error: &windows::core::Error) -> bool {
    error.code() == windows::core::HRESULT::from_win32(ERROR_NOT_FOUND.0)
}

pub fn read_key() -> Result<Option<Zeroizing<Vec<u8>>>, String> {
    read_credential(TARGET)
}

pub(crate) fn read_credential(target: PCWSTR) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
    let mut raw = std::ptr::null_mut();
    // Credential Manager owns the allocation until CredFree.
    unsafe {
        match CredReadW(target, CRED_TYPE_GENERIC, None, &mut raw) {
            Ok(()) => {}
            Err(error) if missing(&error) => return Ok(None),
            Err(_) => {
                return Err("Windows Credential Manager could not read the credential.".into());
            }
        }
        let credential = &mut *raw;
        let key = if credential.CredentialBlobSize > 0 && !credential.CredentialBlob.is_null() {
            let blob = slice::from_raw_parts_mut(
                credential.CredentialBlob,
                credential.CredentialBlobSize as usize,
            );
            let key = Zeroizing::new(blob.to_vec());
            blob.zeroize();
            Some(key)
        } else {
            None
        };
        CredFree(raw.cast());
        Ok(key)
    }
}

pub fn write_key(key: String) -> Result<(), String> {
    write_credential(TARGET, key)
}

pub(crate) fn write_credential(target: PCWSTR, key: String) -> Result<(), String> {
    let mut key = Zeroizing::new(key.into_bytes());
    if !(8..=256).contains(&key.len()) || !key.iter().all(u8::is_ascii_graphic) {
        return Err("Use a credential of 8–256 printable ASCII characters without spaces.".into());
    }
    let credential = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(target.0.cast_mut()),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        CredentialBlobSize: key.len() as u32,
        CredentialBlob: key.as_mut_ptr(),
        ..Default::default()
    };
    unsafe { CredWriteW(&credential, 0) }
        .map_err(|_| "Windows Credential Manager could not store the credential.".into())
}

pub fn delete_key() -> Result<(), String> {
    delete_credential(TARGET)
}

pub(crate) fn delete_credential(target: PCWSTR) -> Result<(), String> {
    match unsafe { CredDeleteW(target, CRED_TYPE_GENERIC, None) } {
        Ok(()) => Ok(()),
        Err(error) if missing(&error) => Ok(()),
        Err(_) => Err("Windows Credential Manager could not remove the credential.".into()),
    }
}

fn authenticated(request: reqwest::RequestBuilder) -> Result<reqwest::RequestBuilder, String> {
    let key = read_key()?.ok_or("Save an ElevenLabs API key first.")?;
    let mut value = reqwest::header::HeaderValue::from_bytes(&key)
        .map_err(|_| "The saved ElevenLabs API key is invalid.")?;
    value.set_sensitive(true);
    Ok(request.header("xi-api-key", value))
}

async fn send(request: reqwest::RequestBuilder) -> Result<reqwest::Response, String> {
    let response = authenticated(request)?
        .send()
        .await
        .map_err(|_| "Could not reach ElevenLabs.")?;
    if !response.status().is_success() {
        return Err(format!(
            "ElevenLabs returned HTTP {}. Check the key permissions, voice ID, and subscription.",
            response.status().as_u16()
        ));
    }
    Ok(response)
}

#[derive(Deserialize, Serialize)]
pub struct Usage {
    character_count: u64,
    character_limit: u64,
    next_character_count_reset_unix: Option<u64>,
}

pub async fn usage() -> Result<Usage, String> {
    send(client()?.get(format!("{BASE}/user/subscription")))
        .await?
        .json()
        .await
        .map_err(|_| "ElevenLabs did not return subscription usage.".into())
}

#[derive(Default)]
struct Decoder(Option<u8>);

impl Decoder {
    fn push(&mut self, bytes: &[u8]) -> Vec<f32> {
        let mut input = self.0.take().into_iter().chain(bytes.iter().copied());
        let mut samples = Vec::with_capacity(bytes.len().div_ceil(2));
        while let Some(low) = input.next() {
            match input.next() {
                Some(high) => samples.push(f32::from(i16::from_le_bytes([low, high])) / 32768.0),
                None => self.0 = Some(low),
            }
        }
        samples
    }
}

pub async fn stream(
    client: &reqwest::Client,
    voice: &str,
    text: &str,
    speed: f32,
    sink: &PcmSink,
) -> Result<(), String> {
    let mut response = send(
        client
            .post(format!("{BASE}/text-to-speech/{voice}/stream"))
            .query(&[("output_format", "pcm_24000")])
            .json(&serde_json::json!({
                "text": text, "model_id": "eleven_multilingual_v2",
                "voice_settings": { "speed": speed }
            })),
    )
    .await?;
    let mut decoder = Decoder::default();
    let mut received = 0;
    while let Some(bytes) = response
        .chunk()
        .await
        .map_err(|_| "ElevenLabs audio stream was interrupted.")?
    {
        received += bytes.len();
        if received > 24_000 * 2 * 90 {
            return Err("ElevenLabs audio exceeded the playback limit.".into());
        }
        for part in bytes.chunks(4096) {
            sink.write(&decoder.push(part)).await?;
        }
    }
    if received == 0 || decoder.0.is_some() {
        return Err("ElevenLabs returned incomplete PCM audio.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reconstructs_samples_split_across_http_chunks() {
        let mut pcm = Decoder::default();
        assert!(pcm.push(&[0]).is_empty());
        assert_eq!(pcm.push(&[128, 0, 0, 127]), [-1.0, 0.0]);
        assert_eq!(pcm.push(&[0]), [127.0 / 32768.0]);
        assert!(pcm.0.is_none());
    }
}
