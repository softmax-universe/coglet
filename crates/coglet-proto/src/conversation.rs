//! Private, separately negotiated conversation transport. Never a Router method.
//!
//! v1 carries text replies and moods. v2 additionally carries streamed 24 kHz
//! mono `s16le` PCM (`SpeechAudio`) and an explicit `TurnDone` terminator, so a
//! hub may speak proactively without the device having opened the turn.
use iroh::{
    Endpoint, EndpointAddr,
    endpoint::{Connection, QuicTransportConfig, RecvStream, SendStream},
};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub const ALPN: &[u8] = b"softmax/conversation/1";
pub const VERSION_V1: u32 = 1;
pub const VERSION_V2: u32 = 2;
/// Backwards-compatible alias for the original text-only version.
pub const VERSION: u32 = VERSION_V1;
/// Versions a current device offers, lowest first.
pub const OFFER: [u32; 2] = [VERSION_V1, VERSION_V2];
pub const MAX_FRAME: usize = 16 * 1024;
/// Maximum raw PCM bytes per `SpeechAudio` frame (100 ms @ 24 kHz s16le mono).
pub const MAX_AUDIO_BYTES: usize = 4800;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Message {
    Hello {
        versions: Vec<u32>,
    },
    Selected {
        version: u32,
    },
    ConversationTurn {
        text: String,
        turn_id: String,
        source: Source,
    },
    ConversationCancel {
        turn_id: String,
    },
    SpeechReply {
        turn_id: String,
        text: String,
        chunk: u32,
        final_chunk: bool,
    },
    /// v2: base64 24 kHz mono `s16le` PCM. `seq` orders frames inside `chunk`.
    SpeechAudio {
        turn_id: String,
        chunk: u32,
        seq: u32,
        pcm: String,
        final_audio: bool,
        final_chunk: bool,
    },
    FaceMood {
        turn_id: String,
        name: String,
        intensity: u32,
        duration_ms: u32,
    },
    /// v2: the hub has nothing more to say for this turn.
    TurnDone {
        turn_id: String,
    },
    ConversationError {
        turn_id: String,
    },
}
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Voice,
    Text,
}
/// Facial expression the hub asks the device to show.
#[derive(Debug, Clone, PartialEq)]
pub struct Mood {
    pub name: String,
    pub intensity: u32,
    pub duration_ms: u32,
}

impl Message {
    pub fn valid(&self) -> bool {
        let id = |s: &str| {
            !s.is_empty()
                && s.len() <= 128
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        };
        match self {
            Self::Hello { versions } => !versions.is_empty() && versions.len() <= 8,
            Self::Selected { version } => matches!(*version, VERSION_V1 | VERSION_V2),
            Self::ConversationTurn { text, turn_id, .. } => {
                id(turn_id) && !text.trim().is_empty() && text.len() <= 4096
            }
            Self::ConversationCancel { turn_id }
            | Self::ConversationError { turn_id }
            | Self::TurnDone { turn_id } => id(turn_id),
            Self::SpeechReply {
                turn_id,
                text,
                chunk,
                ..
            } => id(turn_id) && !text.is_empty() && text.len() <= 4096 && *chunk < 64,
            Self::SpeechAudio {
                turn_id,
                chunk,
                seq,
                pcm,
                final_audio,
                final_chunk,
            } => {
                id(turn_id)
                    && *chunk < 64
                    && *seq < 4096
                    && pcm.len() <= 6400
                    && pcm.len() % 4 == 0
                    && decode_base64_pcm_len(pcm).is_some_and(|n| {
                        n <= MAX_AUDIO_BYTES && n % 2 == 0 && (n > 0 || (*seq > 0 && *final_audio))
                    })
                    && (!*final_chunk || *final_audio)
            }
            Self::FaceMood {
                turn_id,
                name,
                intensity,
                duration_ms,
            } => {
                id(turn_id)
                    && !name.is_empty()
                    && name.len() <= 64
                    && *intensity <= 1000
                    && *duration_ms <= 60000
            }
        }
    }
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// RFC 4648 section 4 Base64 with padding.
pub fn encode_base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            B64[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            B64[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Strict RFC 4648 decode: canonical padding only, no whitespace, zero trailing bits.
pub fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let b = text.as_bytes();
    if !b.len().is_multiple_of(4) {
        return None;
    }
    let val = |c: u8| -> Option<u32> {
        match c {
            b'A'..=b'Z' => Some(u32::from(c - b'A')),
            b'a'..=b'z' => Some(u32::from(c - b'a') + 26),
            b'0'..=b'9' => Some(u32::from(c - b'0') + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let mut out = Vec::with_capacity(b.len() / 4 * 3);
    let quads = b.len() / 4;
    for (i, q) in b.chunks(4).enumerate() {
        let last = i + 1 == quads;
        let pad = q.iter().rev().take_while(|c| **c == b'=').count();
        if pad > 2 || (pad > 0 && !last) {
            return None;
        }
        let mut n = 0u32;
        for (j, c) in q.iter().enumerate() {
            n <<= 6;
            if j < 4 - pad {
                n |= val(*c)?;
            }
        }
        match pad {
            0 => out.extend([(n >> 16) as u8, (n >> 8) as u8, n as u8]),
            1 => {
                if n & 0xff != 0 {
                    return None;
                }
                out.extend([(n >> 16) as u8, (n >> 8) as u8]);
            }
            _ => {
                if n & 0xffff != 0 {
                    return None;
                }
                out.push((n >> 16) as u8);
            }
        }
    }
    Some(out)
}

/// Decoded length of a valid canonical Base64 string, or `None` when malformed.
pub fn decode_base64_pcm_len(text: &str) -> Option<usize> {
    decode_base64(text).map(|v| v.len())
}

pub async fn read<R: tokio::io::AsyncRead + Unpin>(r: &mut R) -> Result<Message> {
    let size = r.read_u32().await? as usize;
    if !(1..=MAX_FRAME).contains(&size) {
        return Err("invalid conversation size".into());
    }
    let mut bytes = vec![0; size];
    r.read_exact(&mut bytes).await?;
    let message: Message = serde_json::from_slice(&bytes)?;
    if !message.valid() {
        return Err("invalid conversation message".into());
    }
    Ok(message)
}
pub async fn write<W: tokio::io::AsyncWrite + Unpin>(w: &mut W, message: &Message) -> Result<()> {
    if !message.valid() {
        return Err("invalid conversation message".into());
    }
    let bytes = serde_json::to_vec(message)?;
    if bytes.len() > MAX_FRAME {
        return Err("invalid conversation size".into());
    }
    let mut frame = Vec::with_capacity(4 + bytes.len());
    frame.extend((bytes.len() as u32).to_be_bytes());
    frame.extend(bytes);
    w.write_all(&frame).await?;
    w.flush().await?;
    Ok(())
}

/// Idle devices stay connected (1 s keep-alive) while an abruptly killed peer is
/// evicted within roughly 4 s instead of Quinn's 30 s default.
pub fn conversation_transport_config() -> Result<QuicTransportConfig> {
    Ok(QuicTransportConfig::builder()
        .keep_alive_interval(Duration::from_secs(1))
        .max_idle_timeout(Some(Duration::from_secs(4).try_into()?))
        .build())
}

pub struct Conversation {
    pub connection: Connection,
    pub send: SendStream,
    /// Negotiated version (1 or 2).
    pub version: u32,
    events: tokio::sync::mpsc::Receiver<Message>,
    reader: tokio::task::JoinHandle<()>,
}
impl Drop for Conversation {
    fn drop(&mut self) {
        self.reader.abort();
        self.connection.close(0u32.into(), b"conversation retired");
    }
}
impl Conversation {
    pub async fn connect(endpoint: &Endpoint, addr: EndpointAddr) -> Result<Self> {
        Self::connect_offering(endpoint, addr, &[VERSION_V1]).await
    }
    pub async fn connect_offering(
        endpoint: &Endpoint,
        addr: EndpointAddr,
        offer: &[u32],
    ) -> Result<Self> {
        let offer = offer.to_vec();
        tokio::time::timeout(Duration::from_secs(3), async {
            let connection = endpoint.connect(addr, ALPN).await?;
            let (mut send, mut recv) = connection.open_bi().await?;
            write(
                &mut send,
                &Message::Hello {
                    versions: offer.clone(),
                },
            )
            .await?;
            let version = match read(&mut recv).await? {
                Message::Selected { version } if offer.contains(&version) => version,
                _ => return Err("conversation negotiation refused".into()),
            };
            let (tx, events) = tokio::sync::mpsc::channel(16);
            let closed = connection.clone();
            let reader = tokio::spawn(async move {
                loop {
                    tokio::select! {
                        event = read(&mut recv) => match event {
                            Ok(event) => if tx.send(event).await.is_err() { break; },
                            Err(_) => break,
                        },
                        _ = closed.closed() => break,
                    }
                }
            });
            Ok(Self {
                connection,
                send,
                version,
                events,
                reader,
            })
        })
        .await?
    }
    pub async fn next(&mut self) -> Option<Message> {
        self.events.recv().await
    }
}
/// Server checks the pinned authenticated peer BEFORE accepting any application data.
/// Selects v1 only (legacy text-only peers).
pub async fn accept(
    connection: &Connection,
    device: iroh::EndpointId,
) -> Result<(SendStream, RecvStream)> {
    let (send, recv, _) = accept_inner(connection, device, &[VERSION_V1]).await?;
    Ok((send, recv))
}
/// Like [`accept`] but selects the highest mutually supported version.
pub async fn accept_versioned(
    connection: &Connection,
    device: iroh::EndpointId,
) -> Result<(SendStream, RecvStream, u32)> {
    accept_inner(connection, device, &OFFER).await
}
async fn accept_inner(
    connection: &Connection,
    device: iroh::EndpointId,
    supported: &[u32],
) -> Result<(SendStream, RecvStream, u32)> {
    if connection.remote_id() != device {
        return Err("unpaired conversation peer".into());
    }
    tokio::time::timeout(Duration::from_secs(3), async {
        let (mut send, mut recv) = connection.accept_bi().await?;
        let version = match read(&mut recv).await? {
            Message::Hello { versions } => supported
                .iter()
                .copied()
                .filter(|v| versions.contains(v))
                .max()
                .ok_or("conversation negotiation refused")?,
            _ => return Err("conversation negotiation refused".into()),
        };
        write(&mut send, &Message::Selected { version }).await?;
        Ok((send, recv, version))
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_roundtrips_and_rejects_noncanonical() {
        for len in 0..40usize {
            let data: Vec<u8> = (0..len).map(|i| (i * 37 + 11) as u8).collect();
            let text = encode_base64(&data);
            assert_eq!(decode_base64(&text).unwrap(), data);
        }
        assert_eq!(encode_base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(encode_base64(b"fo"), "Zm8=");
        assert!(decode_base64("Zm9=").is_none(), "non-zero trailing bits");
        assert!(decode_base64("Zm9").is_none());
        assert!(decode_base64("Zm 9").is_none());
        assert!(decode_base64("=Zm9").is_none());
        assert!(decode_base64("Zg==Zg==").is_none());
    }

    #[test]
    fn speech_audio_validation() {
        let audio = |seq, pcm: &[u8], final_audio, final_chunk| Message::SpeechAudio {
            turn_id: "t".into(),
            chunk: 0,
            seq,
            pcm: encode_base64(pcm),
            final_audio,
            final_chunk,
        };
        assert!(audio(0, &[0; 2], false, false).valid());
        assert!(audio(0, &[0; 4800], false, false).valid());
        assert!(!audio(0, &[0; 4802], false, false).valid());
        assert!(!audio(0, &[0; 3], false, false).valid(), "odd sample bytes");
        assert!(!audio(0, &[], true, true).valid(), "empty seq 0");
        assert!(audio(1, &[], true, true).valid(), "empty terminator");
        assert!(!audio(1, &[], false, false).valid());
        assert!(
            !audio(1, &[0; 2], false, true).valid(),
            "final_chunk needs final_audio"
        );
        assert!(!audio(4096, &[0; 2], false, false).valid());
        assert!(
            Message::TurnDone {
                turn_id: "t".into()
            }
            .valid()
        );
        assert!(!Message::TurnDone { turn_id: "".into() }.valid());
        assert!(Message::Selected { version: 2 }.valid());
        assert!(!Message::Selected { version: 3 }.valid());
    }

    #[test]
    fn full_audio_frame_fits_the_wire_limit() {
        let m = Message::SpeechAudio {
            turn_id: "x".repeat(128),
            chunk: 63,
            seq: 4095,
            pcm: encode_base64(&[1; 4800]),
            final_audio: true,
            final_chunk: true,
        };
        assert!(m.valid());
        assert!(serde_json::to_vec(&m).unwrap().len() <= MAX_FRAME);
    }
}
