use super::Error;
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    net::{Ipv4Addr, SocketAddr},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    net::UdpSocket,
    time::{Instant, sleep_until},
};

const FRAME: usize = 160;
const RATE: usize = 8000;

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct MediaCounts {
    pub received: u64,
    pub sent: u64,
    pub lost: u64,
}

#[derive(Default)]
struct Stats {
    received: AtomicU64,
    sent: AtomicU64,
    lost: AtomicU64,
}

pub struct Media {
    socket: UdpSocket,
    send_seq: u16,
    clock: u32,
    ssrc: u32,
    stream: Option<(u32, u16, u32)>,
    interruption: Vec<i16>,
    last_send: Option<Instant>,
    stats: Arc<Stats>,
}

impl Media {
    pub(super) async fn bind(ip: Ipv4Addr) -> Result<Self, Error> {
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(|_| Error::Media)?;
        let random = u128::from_ne_bytes(bytes);
        Ok(Self {
            socket: UdpSocket::bind((ip, 0)).await.map_err(|_| Error::Media)?,
            send_seq: random as u16,
            clock: (random >> 32) as u32,
            ssrc: (random >> 64) as u32,
            stream: None,
            interruption: Vec::new(),
            last_send: None,
            stats: Arc::default(),
        })
    }

    pub(super) fn address(&self) -> Result<SocketAddr, Error> {
        self.socket.local_addr().map_err(|_| Error::Media)
    }

    pub(super) async fn connect(&self, peer: SocketAddr) -> Result<(), Error> {
        self.socket.connect(peer).await.map_err(|_| Error::Media)
    }

    pub fn counts(&self) -> MediaCounts {
        MediaCounts {
            received: self.stats.received.load(Ordering::Relaxed),
            sent: self.stats.sent.load(Ordering::Relaxed),
            lost: self.stats.lost.load(Ordering::Relaxed),
        }
    }

    pub fn discard_buffered(&mut self) -> Result<(), Error> {
        if !self.interruption.is_empty() {
            return Ok(());
        }
        let mut packet = [0; 2048];
        for _ in 0..128 {
            match self.socket.try_recv(&mut packet) {
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(_) => return Err(Error::Media),
            }
        }
        self.stream = None;
        Ok(())
    }

    async fn receive(&mut self) -> Result<(Vec<i16>, usize), Error> {
        let mut packet = [0; 2048];
        loop {
            let len = self
                .socket
                .recv(&mut packet)
                .await
                .map_err(|_| Error::Media)?;
            let Some((ssrc, sequence, clock, payload)) = parse(&packet[..len]) else {
                continue;
            };
            let mut gap = 0;
            if let Some((_, next, end)) = self.stream.filter(|stream| stream.0 == ssrc) {
                let delta = sequence.wrapping_sub(next) as i16;
                if delta < 0 {
                    continue;
                }
                self.stats
                    .lost
                    .fetch_add(u64::from(delta as u16), Ordering::Relaxed);
                if delta > 0 {
                    gap = (clock.wrapping_sub(end) as usize).min(FRAME * 8);
                }
            }
            self.stream = Some((
                ssrc,
                sequence.wrapping_add(1),
                clock.wrapping_add(payload.len() as u32),
            ));
            self.stats.received.fetch_add(1, Ordering::Relaxed);
            return Ok((payload.iter().copied().map(decode).collect(), gap));
        }
    }

    async fn send(&mut self, samples: &[i16], marker: bool) -> Result<(), Error> {
        if marker && let Some(last) = self.last_send {
            let gap = last.elapsed().as_millis().saturating_sub(20) * 8;
            self.clock = self.clock.wrapping_add(gap as u32);
        }
        let mut packet = [0xff; 12 + FRAME];
        packet[0] = 0x80;
        packet[1] = if marker { 0x80 } else { 0 };
        packet[2..4].copy_from_slice(&self.send_seq.to_be_bytes());
        packet[4..8].copy_from_slice(&self.clock.to_be_bytes());
        packet[8..12].copy_from_slice(&self.ssrc.to_be_bytes());
        for (out, sample) in packet[12..].iter_mut().zip(samples) {
            *out = encode(*sample);
        }
        self.socket.send(&packet).await.map_err(|_| Error::Media)?;
        self.last_send = Some(Instant::now());
        self.stats.sent.fetch_add(1, Ordering::Relaxed);
        self.send_seq = self.send_seq.wrapping_add(1);
        self.clock = self.clock.wrapping_add(FRAME as u32);
        Ok(())
    }

    pub async fn echo(&mut self, on_packet: impl Fn(MediaCounts)) -> Result<(), Error> {
        let mut buffer = VecDeque::new();
        loop {
            let (pcm, _) = self.receive().await?;
            buffer.extend(pcm);
            while buffer.len() >= FRAME {
                let frame: Vec<_> = buffer.drain(..FRAME).collect();
                self.send(&frame, false).await?;
            }
            on_packet(self.counts());
        }
    }

    pub async fn speak(&mut self, samples_24k: &[f32]) -> Result<(), Error> {
        let mut deadline = Instant::now();
        let mut frame = [0; FRAME];
        let mut onset = Vec::new();
        // Average the three source samples before decimation to suppress aliasing.
        for (index, packet) in samples_24k.chunks(FRAME * 3).enumerate() {
            frame.fill(0);
            for (sample, span) in frame.iter_mut().zip(packet.chunks(3)) {
                let mean = span.iter().sum::<f32>() / span.len() as f32;
                *sample = (mean.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
            }
            self.playback_wait(deadline, &mut onset).await?;
            self.send(&frame, index == 0).await?;
            deadline = (deadline + Duration::from_millis(20)).max(Instant::now());
        }
        self.playback_wait(deadline, &mut onset).await?;
        Ok(())
    }

    async fn playback_wait(
        &mut self,
        deadline: Instant,
        onset: &mut Vec<i16>,
    ) -> Result<(), Error> {
        loop {
            let (pcm, missing) = tokio::select! {
                biased;
                _ = sleep_until(deadline) => return Ok(()),
                result = self.receive() => result?,
            };
            if missing > 0 || !voiced(&pcm, 650.0) {
                onset.clear();
                continue;
            }
            onset.extend(pcm);
            if onset.len() >= FRAME * 5 {
                self.interruption = std::mem::take(onset);
                return Err(Error::Interrupted);
            }
        }
    }

    pub async fn listen(&mut self) -> Result<Vec<f32>, Error> {
        let mut prefix = VecDeque::new();
        let mut speech = std::mem::take(&mut self.interruption);
        let mut quiet = 0;
        let mut onset = 0;
        loop {
            // Some ATAs suppress silent packets. Finish an utterance on a quiet wire too.
            let frame = if speech.is_empty() {
                self.receive().await?
            } else {
                match tokio::time::timeout(Duration::from_millis(650), self.receive()).await {
                    Ok(result) => result?,
                    Err(_) => break,
                }
            };
            let (pcm, missing) = frame;
            let voiced = voiced(&pcm, 280.0);
            if speech.is_empty() {
                onset = if voiced { onset + pcm.len() } else { 0 };
                prefix.extend(pcm);
                while prefix.len() > RATE / 5 {
                    prefix.pop_front();
                }
                if onset >= FRAME * 3 {
                    speech.extend(prefix.drain(..));
                }
            } else {
                quiet = if voiced {
                    0
                } else {
                    quiet + pcm.len() + missing
                };
                speech.resize(speech.len() + missing, 0);
                speech.extend(pcm);
                if quiet >= RATE * 3 / 5 || speech.len() >= RATE * 12 {
                    break;
                }
            }
        }
        // Linear interpolation from the telephone bandwidth to Whisper's 16 kHz input.
        let mut samples = Vec::with_capacity(speech.len() * 2);
        for (index, &a) in speech.iter().enumerate() {
            let b = speech.get(index + 1).copied().unwrap_or(a);
            samples.push(f32::from(a) / 32768.0);
            samples.push((f32::from(a) + f32::from(b)) / 65536.0);
        }
        Ok(samples)
    }
}

fn voiced(samples: &[i16], threshold: f32) -> bool {
    samples.iter().map(|&v| f32::from(v).powi(2)).sum::<f32>()
        > threshold.powi(2) * samples.len() as f32
}

fn parse(bytes: &[u8]) -> Option<(u32, u16, u32, &[u8])> {
    if bytes.len() < 12 || bytes[0] >> 6 != 2 || bytes[1] & 0x7f != 0 {
        return None;
    }
    let mut start = 12 + usize::from(bytes[0] & 0xf) * 4;
    if bytes[0] & 0x10 != 0 {
        let size = u16::from_be_bytes(bytes.get(start + 2..start + 4)?.try_into().ok()?);
        start += 4 + usize::from(size) * 4;
    }
    let end = if bytes[0] & 0x20 != 0 {
        let padding = usize::from(*bytes.last()?);
        if padding == 0 {
            return None;
        }
        bytes.len().checked_sub(padding)?
    } else {
        bytes.len()
    };
    let payload = bytes
        .get(start..end)
        .filter(|payload| (1..=960).contains(&payload.len()))?;
    Some((
        u32::from_be_bytes(bytes[8..12].try_into().ok()?),
        u16::from_be_bytes(bytes[2..4].try_into().ok()?),
        u32::from_be_bytes(bytes[4..8].try_into().ok()?),
        payload,
    ))
}

fn decode(value: u8) -> i16 {
    let value = !value;
    let sample = (((i16::from(value & 15) << 3) + 132) << ((value >> 4) & 7)) - 132;
    if value & 0x80 == 0 { sample } else { -sample }
}

fn encode(value: i16) -> u8 {
    let sign = if value < 0 { 0x80 } else { 0 };
    let magnitude = u32::from(value.unsigned_abs()).min(32635) + 132;
    let exponent = (31 - magnitude.leading_zeros() - 7).min(7);
    let mantissa = (magnitude >> (exponent + 3)) & 15;
    !(sign | ((exponent as u8) << 4) | mantissa as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcmu_reference_and_rtp_bounds() {
        assert_eq!(encode(0), 0xff);
        assert_eq!(decode(0xff), 0);
        assert_eq!(decode(0x80), 32124);
        assert_eq!(decode(0x00), -32124);
        assert_eq!(encode(i16::MIN), 0x00);
        let mut packet = [0xff; 172];
        packet[0] = 0x80;
        packet[1] = 0x80;
        assert_eq!(parse(&packet).unwrap().3.len(), FRAME);
        packet[0] = 0x90;
        assert!(parse(&packet).is_none());
    }

    #[tokio::test]
    async fn echo_uses_the_connected_peer_and_valid_rtp() {
        let mut media = Media::bind(Ipv4Addr::LOCALHOST).await.unwrap();
        let peer = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        media.connect(peer.local_addr().unwrap()).await.unwrap();
        let address = media.address().unwrap();
        let worker = tokio::spawn(async move { media.echo(|_| {}).await });
        let mut packet = [0xff; 172];
        packet[0] = 0x80;
        packet[1] = 0;
        peer.send_to(&packet, address).await.unwrap();
        let (len, from) = tokio::time::timeout(Duration::from_secs(1), peer.recv_from(&mut packet))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(from, address);
        assert!(
            parse(&packet[..len])
                .unwrap()
                .3
                .iter()
                .all(|&byte| byte == 0xff)
        );
        worker.abort();
    }
}
