mod rtp;

use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt};
use reqwest::{Client, Method, header::HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{net::Ipv4Addr, time::Duration};
use tokio::net::TcpStream;
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async_with_config,
    tungstenite::{Message, client::IntoClientRequest, protocol::WebSocketConfig},
};
use tokio_util::sync::CancellationToken;

pub use rtp::{Media, MediaCounts};
pub const OWNER: &str = "ark-owner";

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub ari_port: u16,
    pub ari_user: String,
    pub media_bind: Ipv4Addr,
    pub media_peer: Ipv4Addr,
    pub sip_server: Option<Ipv4Addr>,
    pub caller_name: String,
    pub ring_seconds: u16,
    pub max_seconds: u16,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            ari_port: 8088,
            ari_user: "ark-lab".into(),
            media_bind: Ipv4Addr::LOCALHOST,
            media_peer: Ipv4Addr::LOCALHOST,
            sip_server: None,
            caller_name: "ARK".into(),
            ring_seconds: 25,
            max_seconds: 180,
        }
    }
}

fn tailnet(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    a == 100 && (64..=127).contains(&b)
}

impl Settings {
    pub fn validate(&self) -> Result<(), Error> {
        let valid_address = |ip: Ipv4Addr| ip.is_loopback() || ip.is_private() || tailnet(ip);
        if self.ari_port == 0
            || self.ari_user.is_empty()
            || self.ari_user.len() > 48
            || !self
                .ari_user
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
            || !valid_address(self.media_bind)
            || !valid_address(self.media_peer)
            || self.media_bind.is_loopback() != self.media_peer.is_loopback()
            || self
                .sip_server
                .is_some_and(|ip| !tailnet(ip) && !ip.is_loopback())
            || self.caller_name.trim().is_empty()
            || self.caller_name.len() > 48
            || !self
                .caller_name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b" -_".contains(&b))
            || !(5..=60).contains(&self.ring_seconds)
            || !(20..=600).contains(&self.max_seconds)
        {
            return Err(Error::Settings);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Sip,
    Echo,
    Conversation,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Checking,
    Dialing,
    Ringing,
    Connected,
    Listening,
    Transcribing,
    Thinking,
    Speaking,
    SendingTestAudio,
    Echoing,
    Finishing,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Completed,
    Missed,
    Busy,
    Declined,
    Cancelled,
    Failed,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(
        "Use a loopback ARI port, private IPv4 media addresses, a Tailscale IPv4 SIP address, and valid call limits."
    )]
    Settings,
    #[error("Asterisk ARI is unreachable on Windows loopback.")]
    Connection,
    #[error(
        "ARI rejected the operation with HTTP {0}. Check credentials and Asterisk configuration."
    )]
    Status(u16),
    #[error("The ARI event stream failed or disconnected.")]
    Events,
    #[error("Asterisk returned an invalid response.")]
    Protocol,
    #[error("The owner endpoint must have exactly one registered contact.")]
    Registration,
    #[error(
        "Asterisk reported an unexpected RTP source. Check the configured WSL or mirrored media addresses."
    )]
    MediaPeer,
    #[error("RTP socket failed. Check the Windows bind address and firewall.")]
    Media,
    #[error("Local speech pipeline failed: {0}")]
    Speech(String),
    #[error("Playback interrupted by the caller.")]
    Interrupted,
}

#[derive(Serialize)]
pub struct Diagnostics {
    pub asterisk_version: String,
    pub endpoint_state: String,
    pub registered_contacts: usize,
    pub sip_transport_matches: bool,
    pub ari_events: bool,
    pub rtp_bind: bool,
}

#[derive(Debug, Deserialize)]
struct Event {
    #[serde(rename = "type")]
    kind: String,
    channel: Option<Channel>,
    playback: Option<Playback>,
    cause: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct Channel {
    id: String,
    state: String,
}

#[derive(Debug, Deserialize)]
struct Playback {
    id: String,
}

type Events = WebSocketStream<MaybeTlsStream<TcpStream>>;

pub struct Ari {
    client: Client,
    origin: String,
    settings: Settings,
    auth: HeaderValue,
}

pub fn new_id() -> Result<String, Error> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| Error::Protocol)?;
    Ok(format!("ark-{:032x}", u128::from_ne_bytes(bytes)))
}

impl Ari {
    pub fn new(settings: Settings, password: &str) -> Result<Self, Error> {
        settings.validate()?;
        let mut auth = HeaderValue::try_from(format!(
            "Basic {}",
            STANDARD.encode(format!("{}:{password}", settings.ari_user))
        ))
        .map_err(|_| Error::Settings)?;
        auth.set_sensitive(true);
        let client = Client::builder()
            .timeout(Duration::from_secs(5))
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| Error::Connection)?;
        Ok(Self {
            client,
            origin: format!("http://127.0.0.1:{}/ari", settings.ari_port),
            settings,
            auth,
        })
    }

    async fn request(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, Error> {
        let request = self
            .client
            .request(method, format!("{}{path}", self.origin))
            .header(reqwest::header::AUTHORIZATION, self.auth.clone());
        let request = match body {
            Some(body) => request.json(&body),
            None => request,
        };
        let reply = request.send().await.map_err(|_| Error::Connection)?;
        if !reply.status().is_success() {
            return Err(Error::Status(reply.status().as_u16()));
        }
        let bytes = reply.bytes().await.map_err(|_| Error::Protocol)?;
        if bytes.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&bytes).map_err(|_| Error::Protocol)
    }

    async fn events(&self, app: &str) -> Result<Events, Error> {
        let url = format!(
            "ws://127.0.0.1:{}/ari/events?app={app}",
            self.settings.ari_port
        );
        let mut request = url.into_client_request().map_err(|_| Error::Events)?;
        request
            .headers_mut()
            .insert("authorization", self.auth.clone());
        let config = WebSocketConfig::default().max_message_size(Some(128 * 1024));
        let (events, _) = tokio::time::timeout(
            Duration::from_secs(5),
            connect_async_with_config(request, Some(config), true),
        )
        .await
        .map_err(|_| Error::Events)?
        .map_err(|_| Error::Events)?;
        Ok(events)
    }

    async fn owner(&self) -> Result<(String, usize), Error> {
        let ep = self
            .request(Method::GET, &format!("/endpoints/PJSIP/{OWNER}"), None)
            .await?;
        let state = ep["state"].as_str().ok_or(Error::Protocol)?.to_owned();
        // The endpoint state is aggregate. Inspect the owner AOR for its actual contacts.
        let aor = self
            .request(
                Method::GET,
                "/asterisk/config/dynamic/res_pjsip/aor/ark-owner",
                None,
            )
            .await?;
        let count = field(&aor, "contact")
            .unwrap_or_default()
            .split(',')
            .filter(|s| !s.trim().is_empty())
            .count();
        Ok((state, count))
    }

    async fn transport_matches(&self) -> bool {
        let Some(ip) = self.settings.sip_server else {
            return false;
        };
        let Ok(endpoint) = self
            .request(
                Method::GET,
                "/asterisk/config/dynamic/res_pjsip/endpoint/ark-owner",
                None,
            )
            .await
        else {
            return false;
        };
        if field(&endpoint, "aors") != Some(OWNER)
            || field(&endpoint, "direct_media") != Some("false")
        {
            return false;
        }
        let Some(transport) = field(&endpoint, "transport").filter(|name| {
            !name.is_empty()
                && name.len() <= 64
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        }) else {
            return false;
        };
        let result = self
            .request(
                Method::GET,
                &format!("/asterisk/config/dynamic/res_pjsip/transport/{transport}"),
                None,
            )
            .await;
        result.is_ok_and(|config| {
            field(&config, "bind") == Some(format!("{ip}:5060").as_str())
                && field(&config, "protocol") == Some("udp")
        })
    }

    pub async fn diagnose(&self) -> Result<Diagnostics, Error> {
        let info = self.request(Method::GET, "/asterisk/info", None).await?;
        let (endpoint_state, registered_contacts) = self.owner().await?;
        let app = new_id()?;
        let ari_events = match self.events(&app).await {
            Ok(mut events) => {
                let _ = events.close(None).await;
                true
            }
            Err(_) => false,
        };
        Ok(Diagnostics {
            asterisk_version: info["system"]["version"]
                .as_str()
                .ok_or(Error::Protocol)?
                .to_owned(),
            endpoint_state,
            registered_contacts,
            sip_transport_matches: self.transport_matches().await,
            ari_events,
            rtp_bind: Media::bind(self.settings.media_bind).await.is_ok(),
        })
    }

    pub async fn call<F, Fut>(
        &self,
        id: &str,
        mode: Mode,
        cancel: &CancellationToken,
        update: impl Fn(Phase),
        run_media: F,
    ) -> Result<Outcome, Error>
    where
        F: FnOnce(Media, CancellationToken) -> Fut,
        Fut: Future<Output = Result<(), Error>>,
    {
        if !id.starts_with("ark-")
            || id.len() != 36
            || !id[4..].bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(Error::Settings);
        }
        update(Phase::Checking);
        let (owner_state, count) = self.owner().await?;
        if count != 1 || owner_state != "online" {
            return Err(Error::Registration);
        }
        if !self.transport_matches().await {
            return Err(Error::Settings);
        }
        let mut events = self.events(id).await?;
        let phone = format!("{id}-phone");
        let media_id = format!("{id}-media");
        let bridge = format!("{id}-bridge");
        let playback = format!("{id}-prompt");
        let session = cancel.child_token();
        let work = async {
            let mut media = if mode == Mode::Sip {
                None
            } else {
                Some(Media::bind(self.settings.media_bind).await?)
            };
            update(Phase::Dialing);
            self.request(Method::POST, "/channels", Some(json!({
                "endpoint": format!("PJSIP/{OWNER}"), "app": id, "channelId": phone,
                "callerId": format!("{} <1000>", self.settings.caller_name), "timeout": self.settings.ring_seconds,
            }))).await?;
            let answer = tokio::time::timeout(
                Duration::from_secs(u64::from(self.settings.ring_seconds) + 2),
                async {
                    loop {
                        let event = next(&mut events).await?;
                        let Some(channel) = event.channel.filter(|c| c.id == phone) else {
                            continue;
                        };
                        match event.kind.as_str() {
                            "StasisStart" => break Ok(None),
                            "ChannelStateChange" if channel.state.starts_with("Ring") => {
                                update(Phase::Ringing)
                            }
                            "ChannelDestroyed" => break Ok(Some(outcome(event.cause))),
                            _ => {}
                        }
                    }
                },
            )
            .await
            .unwrap_or(Ok(Some(Outcome::Missed)))?;
            if let Some(outcome) = answer {
                return Ok(outcome);
            }
            update(Phase::Connected);
            self.request(
                Method::POST,
                &format!(
                    "/channels/{phone}/variable?variable=TIMEOUT%28absolute%29&value={}",
                    self.settings.max_seconds
                ),
                None,
            )
            .await?;
            if let Some(media) = media.take() {
                self.request(
                    Method::POST,
                    "/bridges",
                    Some(json!({"type":"mixing,proxy_media","bridgeId":bridge})),
                )
                .await?;
                self.request(Method::POST, "/channels/externalMedia", Some(json!({
                    "app":id, "channelId":media_id, "external_host":media.address()?.to_string(),
                    "format":"ulaw", "transport":"udp", "encapsulation":"rtp", "direction":"both",
                }))).await?;
                let ip: Ipv4Addr = self
                    .media_variable(&media_id, "UNICASTRTP_LOCAL_ADDRESS")
                    .await?
                    .parse()
                    .map_err(|_| Error::MediaPeer)?;
                let port: u16 = self
                    .media_variable(&media_id, "UNICASTRTP_LOCAL_PORT")
                    .await?
                    .parse()
                    .map_err(|_| Error::MediaPeer)?;
                if (!ip.is_unspecified() && ip != self.settings.media_peer) || port == 0 {
                    return Err(Error::MediaPeer);
                }
                media
                    .connect((self.settings.media_peer, port).into())
                    .await?;
                self.request(
                    Method::POST,
                    &format!("/bridges/{bridge}/addChannel"),
                    Some(json!({"channel": [&phone, &media_id]})),
                )
                .await?;
                let end = watch_end(&mut events, &phone, &media_id, None);
                tokio::select! {
                    result = end => result?,
                    result = run_media(media, session.clone()) => result?,
                    _ = tokio::time::sleep(Duration::from_secs(u64::from(self.settings.max_seconds))) => {}
                }
            } else {
                update(Phase::SendingTestAudio);
                self.request(
                    Method::POST,
                    &format!("/channels/{phone}/play/{playback}"),
                    Some(json!({"media":"sound:demo-congrats"})),
                )
                .await?;
                tokio::time::timeout(
                    Duration::from_secs(25),
                    watch_end(&mut events, &phone, &media_id, Some(&playback)),
                )
                .await
                .map_err(|_| Error::Events)??;
            }
            Ok(Outcome::Completed)
        };
        let result = tokio::select! {
            biased;
            _ = cancel.cancelled() => Ok(Outcome::Cancelled),
            result = work => result,
        };
        session.cancel();
        update(Phase::Finishing);
        // IDs are owned by this session, even when cancellation races an ARI response.
        let phone_path = format!("/channels/{phone}");
        let media_path = format!("/channels/{media_id}");
        let bridge_path = format!("/bridges/{bridge}");
        let (phone_result, media_result, bridge_result) = tokio::join!(
            self.request(Method::DELETE, &phone_path, None),
            self.request(Method::DELETE, &media_path, None),
            self.request(Method::DELETE, &bridge_path, None),
        );
        let _ = tokio::time::timeout(Duration::from_secs(1), events.close(None)).await;
        let cleanup = [phone_result, media_result, bridge_result]
            .into_iter()
            .find_map(|result| match result {
                Err(Error::Status(404)) | Ok(_) => None,
                Err(error) => Some(error),
            });
        match (result, cleanup) {
            (Ok(_), Some(error)) => Err(error),
            (result, _) => result,
        }
    }

    async fn media_variable(&self, channel: &str, variable: &str) -> Result<String, Error> {
        self.request(
            Method::GET,
            &format!("/channels/{channel}/variable?variable={variable}"),
            None,
        )
        .await?["value"]
            .as_str()
            .map(str::to_owned)
            .ok_or(Error::Protocol)
    }
}

fn field<'a>(object: &'a Value, name: &str) -> Option<&'a str> {
    object
        .as_array()?
        .iter()
        .find(|row| row["attribute"] == name)?["value"]
        .as_str()
}

fn outcome(cause: Option<u32>) -> Outcome {
    match cause {
        Some(17) => Outcome::Busy,
        Some(21) => Outcome::Declined,
        Some(18 | 19) => Outcome::Missed,
        _ => Outcome::Failed,
    }
}

async fn next(events: &mut Events) -> Result<Event, Error> {
    loop {
        match events.next().await {
            Some(Ok(Message::Text(text))) => {
                return serde_json::from_str(&text).map_err(|_| Error::Events);
            }
            Some(Ok(Message::Ping(data))) => events
                .send(Message::Pong(data))
                .await
                .map_err(|_| Error::Events)?,
            Some(Ok(Message::Pong(_))) => {}
            _ => return Err(Error::Events),
        }
    }
}

async fn watch_end(
    events: &mut Events,
    phone: &str,
    media: &str,
    prompt: Option<&str>,
) -> Result<(), Error> {
    loop {
        let event = next(events).await?;
        match event.kind.as_str() {
            "PlaybackFinished"
                if event
                    .playback
                    .is_some_and(|item| Some(item.id.as_str()) == prompt) =>
            {
                return Ok(());
            }
            "ApplicationReplaced" => return Err(Error::Events),
            "StasisEnd" | "ChannelDestroyed" => {
                if let Some(channel) = event.channel {
                    if channel.id == phone {
                        return if prompt.is_some() {
                            Err(Error::Media)
                        } else {
                            Ok(())
                        };
                    }
                    if channel.id == media {
                        return Err(Error::Media);
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_addresses_are_local_and_sip_target_is_private() {
        let settings = Settings {
            sip_server: Some("100.100.1.2".parse().unwrap()),
            ..Settings::default()
        };
        assert!(settings.validate().is_ok());
        assert!(
            Settings {
                sip_server: Some("8.8.8.8".parse().unwrap()),
                ..settings.clone()
            }
            .validate()
            .is_err()
        );
        assert!(
            Settings {
                media_bind: Ipv4Addr::UNSPECIFIED,
                ..settings
            }
            .validate()
            .is_err()
        );
    }

    #[tokio::test]
    #[ignore = "requires a disposable real Asterisk with a registered local test peer"]
    async fn live_ari_echo() {
        let settings = Settings {
            ari_port: std::env::var("ARK_TEST_ARI_PORT").unwrap().parse().unwrap(),
            media_bind: std::env::var("ARK_TEST_RTP_BIND").unwrap().parse().unwrap(),
            media_peer: std::env::var("ARK_TEST_RTP_PEER").unwrap().parse().unwrap(),
            sip_server: Some(Ipv4Addr::LOCALHOST),
            ring_seconds: 10,
            max_seconds: 24,
            ..Settings::default()
        };
        let ari = Ari::new(settings, &std::env::var("ARK_TEST_ARI_PASSWORD").unwrap()).unwrap();
        let diagnostic = ari.diagnose().await.unwrap();
        assert!(diagnostic.ari_events && diagnostic.rtp_bind && diagnostic.sip_transport_matches);
        assert_eq!(diagnostic.registered_contacts, 1);
        println!(
            "ARI and owner registration ({}): {}",
            diagnostic.asterisk_version, diagnostic.endpoint_state
        );
        let outcome = ari
            .call(
                &new_id().unwrap(),
                Mode::Echo,
                &CancellationToken::new(),
                |phase| println!("{phase:?}"),
                |mut media, _| async move {
                    let task = CancellationToken::new();
                    let done = task.clone();
                    tokio::select! {
                        result = media.echo(|counts| {
                            if counts.received >= 5 && counts.sent >= 5 { done.cancel(); }
                        }) => result,
                        _ = task.cancelled() => Ok(()),
                        _ = tokio::time::sleep(Duration::from_secs(8)) => Err(Error::Media),
                    }?;
                    println!("Echoed RTP packets in both directions");
                    Ok(())
                },
            )
            .await
            .unwrap();
        assert_eq!(outcome, Outcome::Completed);
    }
}
