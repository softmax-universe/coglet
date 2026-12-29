//! Private, separately negotiated conversation transport. Never a Router method.
//!
//! v1 carries text replies and moods. v2 additionally carries streamed 24 kHz
//! mono `s16le` PCM (`SpeechAudio`) and an explicit `TurnDone` terminator, so a
//! hub may speak proactively without the device having opened the turn.
//! v3 adds app-presence frames: the device reports `ForegroundChanged` and a
//! turn may carry the `focus_seq` it was spoken under; the hub answers with
//! `PresenceUpdate`. v1/v2 peers never see these frames.
//! v4 adds unread companion-app bubble summaries (`pending_updates`) and
//! `ConsumeDomainUpdates`.
//! v5 lets the device show replies as text: `SpeechCaption` carries the words of
//! the audio chunk that follows, and `ReplyMode` says whether audio is wanted.
//! v6 lets the device show unread updates themselves: `pending_updates` entries
//! carry `items`, and `DismissDomainUpdates` clears single ones without speech.
//! v7 adds `ConversationImageTurn`. Its frame length sets bit 31; the remaining
//! bits hold the JSON length (at most 192 KiB). Ordinary frames retain 16 KiB.
//! Send image turns only after negotiating v7. Images live for one model turn.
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
pub const VERSION_V3: u32 = 3;
pub const VERSION_V4: u32 = 4;
pub const VERSION_V5: u32 = 5;
pub const VERSION_V6: u32 = 6;
/// v7 carries one transient pasted image to the app-owned model.
pub const VERSION_V7: u32 = 7;
pub use crate::conversation_image::{ConversationImage, MAX_IMAGE_FRAME};
/// v8 adds `SitePresence`: the web page the person is on (ADR-0079).
pub const VERSION_V8: u32 = 8;
/// Backwards-compatible alias for the original text-only version.
pub const VERSION: u32 = VERSION_V1;
/// Versions a current device offers, lowest first.
pub const OFFER: [u32; 2] = [VERSION_V1, VERSION_V2];
/// Versions a v3-capable peer offers, lowest first.
pub const OFFER_V3: [u32; 3] = [VERSION_V1, VERSION_V2, VERSION_V3];
/// Versions a v4-capable peer offers, lowest first.
pub const OFFER_V4: [u32; 4] = [VERSION_V1, VERSION_V2, VERSION_V3, VERSION_V4];
/// Versions a v5-capable peer offers, lowest first.
pub const OFFER_V5: [u32; 5] = [VERSION_V1, VERSION_V2, VERSION_V3, VERSION_V4, VERSION_V5];
/// Versions a v6-capable peer offers, lowest first.
pub const OFFER_V6: [u32; 6] = [
    VERSION_V1, VERSION_V2, VERSION_V3, VERSION_V4, VERSION_V5, VERSION_V6,
];
/// Versions a v7-capable peer offers, lowest first.
pub const OFFER_V7: [u32; 7] = [
    VERSION_V1, VERSION_V2, VERSION_V3, VERSION_V4, VERSION_V5, VERSION_V6, VERSION_V7,
];
/// Versions a v8-capable peer offers, lowest first.
pub const OFFER_V8: [u32; 8] = [
    VERSION_V1, VERSION_V2, VERSION_V3, VERSION_V4, VERSION_V5, VERSION_V6, VERSION_V7, VERSION_V8,
];
/// Most characters of a `PresenceSite.icon`: 8 KiB of PNG in base64.
pub const MAX_SITE_ICON: usize = 10_924;
pub const MAX_FRAME: usize = 16 * 1024;
/// Most `UnreadUpdate`s one domain lists, and one `DismissDomainUpdates` names.
pub const MAX_UNREAD_ITEMS: usize = 16;
/// Maximum UTF-8 bytes in `UnreadUpdate.text`.
pub const MAX_UNREAD_TEXT: usize = 512;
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
        /// v3: latest `ForegroundChanged.seq` the device had observed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        focus_seq: Option<u64>,
    },
    /// v7 only. Separate from text turns so older peers cannot silently ignore an image.
    ConversationImageTurn {
        text: String,
        turn_id: String,
        image: ConversationImage,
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
    /// v3, device -> hub: the frontmost application changed.
    ForegroundChanged {
        seq: u64,
        app_bundle_id: String,
        app_name: String,
        executable_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        process_tag: Option<String>,
    },
    /// v3, hub -> device: which app the cogent is present in, with an optional badge.
    /// v4 adds `pending_updates` for unread companion-app bubbles.
    PresenceUpdate {
        revision: u64,
        active_app: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        badge: Option<PresenceBadge>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pending_updates: Vec<PendingDomainUpdate>,
    },
    /// v4, device -> hub: drain and speak unread updates for `domain`.
    ConsumeDomainUpdates {
        domain: String,
        turn_id: String,
    },
    /// v5, hub -> device: the text of audio `chunk`, sent before its first frame.
    SpeechCaption {
        turn_id: String,
        chunk: u32,
        text: String,
    },
    /// v5, device -> hub: whether replies should carry audio. Sent on attach and on
    /// change; a hub assumes `true` until told otherwise. Without audio every chunk
    /// is a `SpeechReply`.
    ReplyMode {
        audio: bool,
    },
    /// v6, device -> hub: the user has seen and closed these unread updates. The hub
    /// drops them without speaking and answers with a `PresenceUpdate`.
    DismissDomainUpdates {
        domain: String,
        ids: Vec<String>,
    },
    /// v7, hub -> device: the web page with a runtime that the person is on. Without `site`
    /// there is none.
    SitePresence {
        revision: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        site: Option<PresenceSite>,
    },
}
/// A site as the device shows it. The browser vouches for `origin`; `name` and `icon` are
/// the site's own claims.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresenceSite {
    /// `https://host[:port]`, or `http://` on this machine.
    pub origin: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// A PNG in base64.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}
impl PresenceSite {
    pub fn valid(&self) -> bool {
        let Some((scheme, host)) = self.origin.split_once("://") else {
            return false;
        };
        let local =
            scheme == "http" && matches!(host.split(':').next(), Some("localhost" | "127.0.0.1"));
        (scheme == "https" || local)
            && (1..=253).contains(&host.len())
            && host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-:[]".contains(&b))
            && self.name.as_ref().is_none_or(|name| {
                (1..=64).contains(&name.chars().count()) && !name.chars().any(char::is_control)
            })
            && self.icon.as_ref().is_none_or(|icon| {
                (1..=MAX_SITE_ICON).contains(&icon.len())
                    && icon
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b))
            })
    }
}
/// Short badge the device draws next to the face.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresenceBadge {
    /// 1-2 ASCII uppercase alphanumerics.
    pub symbol: String,
    /// 1-64 graphic or space characters.
    pub label: String,
}
impl PresenceBadge {
    pub fn valid(&self) -> bool {
        (1..=2).contains(&self.symbol.len())
            && self
                .symbol
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
            && (1..=64).contains(&self.label.chars().count())
            && self
                .label
                .chars()
                .all(|c| c == ' ' || (!c.is_control() && !c.is_whitespace()))
    }
}
pub fn valid_companion_domain(domain: &str) -> bool {
    (1..=64).contains(&domain.len())
        && domain
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !matches!(domain, "computer" | "face" | "attention")
}
/// Unread updates waiting for click-to-hear on a companion app domain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PendingDomainUpdate {
    pub domain: String,
    pub badge: PresenceBadge,
    pub count: u32,
    /// v6: newest first. Fewer than `count` when the frame has no room for all.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<UnreadUpdate>,
}
/// One unread update, as text to show and an id to dismiss it by.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnreadUpdate {
    pub id: String,
    pub text: String,
}
impl UnreadUpdate {
    pub fn valid(&self) -> bool {
        valid_id(&self.id)
            && !self.text.trim().is_empty()
            && self.text.len() <= MAX_UNREAD_TEXT
            && !self.text.chars().any(char::is_control)
    }
}
/// Unique, valid and at most `MAX_UNREAD_ITEMS`.
fn valid_unread_ids<'a>(ids: impl Iterator<Item = &'a str>) -> bool {
    let mut seen = std::collections::BTreeSet::new();
    let mut ids = ids;
    ids.all(|id| valid_id(id) && seen.insert(id)) && seen.len() <= MAX_UNREAD_ITEMS
}
fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}
impl PendingDomainUpdate {
    pub fn valid(&self) -> bool {
        valid_companion_domain(&self.domain)
            && self.badge.valid()
            && (1..=256).contains(&self.count)
            && self.items.len() <= self.count as usize
            && self.items.iter().all(UnreadUpdate::valid)
            && valid_unread_ids(self.items.iter().map(|i| i.id.as_str()))
    }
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
        let id = valid_id;
        match self {
            Self::Hello { versions } => !versions.is_empty() && versions.len() <= 8,
            Self::Selected { version } => (VERSION_V1..=VERSION_V8).contains(version),
            Self::ForegroundChanged {
                seq,
                app_bundle_id,
                app_name,
                executable_name,
                process_tag,
            } => {
                let field =
                    |s: &str| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control);
                *seq > 0
                    && field(app_bundle_id)
                    && field(app_name)
                    && field(executable_name)
                    && process_tag.as_deref().is_none_or(field)
            }
            Self::PresenceUpdate {
                active_app,
                badge,
                pending_updates,
                ..
            } => {
                let mut seen = std::collections::BTreeSet::new();
                (1..=64).contains(&active_app.len())
                    && active_app
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_".contains(&b))
                    && badge.as_ref().is_none_or(PresenceBadge::valid)
                    && pending_updates.len() <= 8
                    && pending_updates
                        .iter()
                        .all(|u| u.valid() && seen.insert(u.domain.as_str()))
            }
            Self::SitePresence { site, .. } => site.as_ref().is_none_or(PresenceSite::valid),
            Self::ConsumeDomainUpdates { domain, turn_id } => {
                valid_companion_domain(domain) && id(turn_id)
            }
            Self::DismissDomainUpdates { domain, ids } => {
                valid_companion_domain(domain)
                    && !ids.is_empty()
                    && valid_unread_ids(ids.iter().map(String::as_str))
            }
            Self::ConversationTurn {
                text,
                turn_id,
                focus_seq,
                ..
            } => {
                focus_seq.is_none_or(|n| n > 0)
                    && id(turn_id)
                    && !text.trim().is_empty()
                    && text.len() <= 4096
            }
            Self::ConversationImageTurn {
                text,
                turn_id,
                image,
            } => id(turn_id) && !text.trim().is_empty() && text.len() <= 4096 && image.valid(),
            Self::ConversationCancel { turn_id }
            | Self::ConversationError { turn_id }
            | Self::TurnDone { turn_id } => id(turn_id),
            Self::ReplyMode { .. } => true,
            Self::SpeechReply {
                turn_id,
                text,
                chunk,
                ..
            }
            | Self::SpeechCaption {
                turn_id,
                text,
                chunk,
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
    // High bit marks the v7 image frame. Ordinary frames keep their original
    // pre-allocation cap, including on peers that never negotiated images.
    let header = r.read_u32().await?;
    let picture = header & 0x8000_0000 != 0;
    let size = (header & 0x7fff_ffff) as usize;
    let cap = if picture { MAX_IMAGE_FRAME } else { MAX_FRAME };
    if !(1..=cap).contains(&size) {
        return Err("invalid conversation size".into());
    }
    let mut bytes = vec![0; size];
    r.read_exact(&mut bytes).await?;
    let message: Message = serde_json::from_slice(&bytes)?;
    if !message.valid() || (picture != matches!(message, Message::ConversationImageTurn { .. })) {
        return Err("invalid conversation message".into());
    }
    Ok(message)
}
pub async fn write<W: tokio::io::AsyncWrite + Unpin>(w: &mut W, message: &Message) -> Result<()> {
    if !message.valid() {
        return Err("invalid conversation message".into());
    }
    let bytes = serde_json::to_vec(message)?;
    let cap = if matches!(message, Message::ConversationImageTurn { .. }) {
        MAX_IMAGE_FRAME
    } else {
        MAX_FRAME
    };
    if bytes.len() > cap {
        return Err("invalid conversation size".into());
    }
    let mut frame = Vec::with_capacity(4 + bytes.len());
    let marker = if matches!(message, Message::ConversationImageTurn { .. }) {
        0x8000_0000
    } else {
        0
    };
    frame.extend(((bytes.len() as u32) | marker).to_be_bytes());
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
    /// Negotiated version (1..=8).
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
    accept_versioned_with(connection, device, &OFFER).await
}
/// Like [`accept_versioned`] but selects the highest version in `supported_versions`
/// that the peer also offers.
pub async fn accept_versioned_with(
    connection: &Connection,
    device: iroh::EndpointId,
    supported_versions: &[u32],
) -> Result<(SendStream, RecvStream, u32)> {
    accept_inner(connection, device, supported_versions).await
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
        assert!(Message::Selected { version: 3 }.valid());
        assert!(Message::Selected { version: 4 }.valid());
        assert!(Message::Selected { version: 5 }.valid());
        assert!(Message::Selected { version: 6 }.valid());
        assert!(Message::Selected { version: 7 }.valid());
        assert!(Message::Selected { version: 8 }.valid());
        assert!(!Message::Selected { version: 9 }.valid());
        assert_eq!(OFFER, [VERSION_V1, VERSION_V2], "v3 stays opt-in");
        assert_eq!(OFFER_V3, [VERSION_V1, VERSION_V2, VERSION_V3]);
        assert_eq!(OFFER_V4, [VERSION_V1, VERSION_V2, VERSION_V3, VERSION_V4]);
        assert_eq!(OFFER_V5[..4], OFFER_V4);
        assert_eq!(OFFER_V6[..5], OFFER_V5);
        assert_eq!(OFFER_V7[..6], OFFER_V6);
        assert_eq!(OFFER_V8[..7], OFFER_V7);
    }

    #[test]
    fn site_presence_is_bounded_and_omits_what_is_not_there() {
        let site = |origin: &str, name: Option<&str>, icon: Option<String>| Message::SitePresence {
            revision: 3,
            site: Some(PresenceSite {
                origin: origin.into(),
                name: name.map(Into::into),
                icon,
            }),
        };
        assert!(site("https://example.com", Some("Example"), Some("aGk=".into())).valid());
        assert!(site("http://127.0.0.1:8080", None, None).valid());
        for bad in [
            "http://example.com",
            "https://example.com/path",
            "https://a@b",
            "null",
        ] {
            assert!(!site(bad, None, None).valid(), "{bad}");
        }
        assert!(!site("https://a.test", Some("a\nb"), None).valid());
        assert!(!site("https://a.test", None, Some("A".repeat(MAX_SITE_ICON + 1))).valid());
        let none = Message::SitePresence {
            revision: 4,
            site: None,
        };
        assert_eq!(
            serde_json::to_string(&none).unwrap(),
            r#"{"type":"site_presence","revision":4}"#
        );
    }

    #[test]
    fn unread_items_and_dismiss_validation() {
        let item = |id: &str, text: &str| UnreadUpdate {
            id: id.into(),
            text: text.into(),
        };
        let pending = |count, items: Vec<UnreadUpdate>| PendingDomainUpdate {
            domain: "minecraft".into(),
            badge: PresenceBadge {
                symbol: "M".into(),
                label: "Minecraft".into(),
            },
            count,
            items,
        };
        let two = pending(5, vec![item("b", "Newer"), item("a", "Older")]);
        assert!(two.valid());
        let json = serde_json::to_string(&two).unwrap();
        assert!(
            json.ends_with(r#""items":[{"id":"b","text":"Newer"},{"id":"a","text":"Older"}]}"#)
        );
        assert_eq!(
            serde_json::from_str::<PendingDomainUpdate>(&json).unwrap(),
            two
        );
        assert!(
            !serde_json::to_string(&pending(1, vec![]))
                .unwrap()
                .contains("items")
        );
        assert!(!pending(1, two.items.clone()).valid(), "more than count");
        assert!(!pending(2, vec![item("a", "x"), item("a", "y")]).valid());
        assert!(pending(1, vec![item("a", &"x".repeat(512))]).valid());
        for bad in [
            item("a", &"x".repeat(513)),
            item("a", " "),
            item("a", "two\nlines"),
            item("a b", "x"),
            item("", "x"),
        ] {
            assert!(!pending(1, vec![bad]).valid());
        }
        let ids = |n: usize| (0..n).map(|i| i.to_string()).collect::<Vec<_>>();
        let dismiss = |domain: &str, ids: Vec<String>| Message::DismissDomainUpdates {
            domain: domain.into(),
            ids,
        };
        assert!(dismiss("minecraft", ids(16)).valid());
        assert!(!dismiss("minecraft", ids(17)).valid());
        assert!(!dismiss("minecraft", vec![]).valid());
        assert!(!dismiss("minecraft", vec!["a".into(), "a".into()]).valid());
        assert!(!dismiss("computer", ids(1)).valid());
        assert_eq!(
            serde_json::to_string(&dismiss("minecraft", ids(1))).unwrap(),
            r#"{"type":"dismiss_domain_updates","domain":"minecraft","ids":["0"]}"#
        );
    }

    #[test]
    fn caption_and_reply_mode_validation() {
        let caption = |chunk, text: &str| Message::SpeechCaption {
            turn_id: "t".into(),
            chunk,
            text: text.into(),
        };
        assert!(caption(63, &"a".repeat(4096)).valid());
        assert!(!caption(64, "a").valid());
        assert!(!caption(0, "").valid());
        assert!(!caption(0, &"a".repeat(4097)).valid());
        assert_eq!(
            serde_json::to_string(&Message::ReplyMode { audio: false }).unwrap(),
            r#"{"type":"reply_mode","audio":false}"#
        );
    }

    fn fg(seq: u64) -> Message {
        Message::ForegroundChanged {
            seq,
            app_bundle_id: "com.apple.Safari".into(),
            app_name: "Safari".into(),
            executable_name: "Safari".into(),
            process_tag: None,
        }
    }

    #[test]
    fn v3_turn_is_wire_compatible_with_v1_v2() {
        let legacy = br#"{"type":"conversation_turn","text":"hi","turn_id":"t","source":"voice"}"#;
        let m: Message = serde_json::from_slice(legacy).unwrap();
        assert!(matches!(
            &m,
            Message::ConversationTurn {
                focus_seq: None,
                ..
            }
        ));
        assert!(m.valid());
        assert_eq!(serde_json::to_vec(&m).unwrap(), legacy);
        let with = Message::ConversationTurn {
            text: "hi".into(),
            turn_id: "t".into(),
            source: Source::Text,
            focus_seq: Some(7),
        };
        let json = serde_json::to_string(&with).unwrap();
        assert!(json.contains("\"focus_seq\":7"));
        assert_eq!(serde_json::from_str::<Message>(&json).unwrap(), with);
        assert!(with.valid());
        assert!(
            !Message::ConversationTurn {
                text: "hi".into(),
                turn_id: "t".into(),
                source: Source::Text,
                focus_seq: Some(0),
            }
            .valid()
        );
    }

    #[test]
    fn foreground_changed_validation() {
        assert!(fg(1).valid());
        assert!(!fg(0).valid());
        let m = fg(u64::MAX);
        assert!(m.valid());
        let json = serde_json::to_string(&m).unwrap();
        assert!(!json.contains("process_tag"));
        assert_eq!(serde_json::from_str::<Message>(&json).unwrap(), m);
        let long = |n| Message::ForegroundChanged {
            seq: 1,
            app_bundle_id: "a".repeat(n),
            app_name: "n".into(),
            executable_name: "e".into(),
            process_tag: Some("t".repeat(n)),
        };
        assert!(long(256).valid());
        assert!(!long(257).valid());
        assert!(
            !Message::ForegroundChanged {
                seq: 1,
                app_bundle_id: String::new(),
                app_name: "n".into(),
                executable_name: "e".into(),
                process_tag: None,
            }
            .valid()
        );
    }

    #[test]
    fn presence_update_validation() {
        let update = |app: &str, badge: Option<PresenceBadge>| Message::PresenceUpdate {
            revision: 3,
            active_app: app.into(),
            badge,
            pending_updates: Vec::new(),
        };
        let badge = |symbol: &str, label: &str| {
            Some(PresenceBadge {
                symbol: symbol.into(),
                label: label.into(),
            })
        };
        assert!(update("safari", None).valid());
        assert!(update("a-b_9", badge("S1", "Safari tab")).valid());
        assert!(update(&"a".repeat(64), None).valid());
        assert!(!update(&"a".repeat(65), None).valid());
        assert!(!update("", None).valid());
        assert!(!update("Safari", None).valid());
        assert!(!update("a b", None).valid());
        assert!(!update("a", badge("", "x")).valid());
        assert!(!update("a", badge("ABC", "x")).valid());
        assert!(!update("a", badge("a", "x")).valid());
        assert!(!update("a", badge("A", "")).valid());
        assert!(!update("a", badge("A", &"x".repeat(65))).valid());
        assert!(update("a", badge("A", &"é".repeat(64))).valid());
        assert!(!update("a", badge("A", "tab\there")).valid());
        let json = serde_json::to_string(&update("a", None)).unwrap();
        assert!(!json.contains("badge"));
        assert!(!json.contains("pending_updates"));
        let item = |domain: &str, count: u32| PendingDomainUpdate {
            domain: domain.into(),
            badge: PresenceBadge {
                symbol: "M".into(),
                label: "Minecraft".into(),
            },
            count,
            items: vec![],
        };
        let with_pending = |pending_updates: Vec<PendingDomainUpdate>| Message::PresenceUpdate {
            revision: 4,
            active_app: "computer".into(),
            badge: None,
            pending_updates,
        };
        let m4 = with_pending(vec![item("minecraft", 3), item("slack-app", 256)]);
        assert!(m4.valid());
        let m4_json = serde_json::to_string(&m4).unwrap();
        assert!(m4_json.contains(r#""pending_updates""#));
        assert_eq!(serde_json::from_str::<Message>(&m4_json).unwrap(), m4);
        assert!(
            serde_json::from_str::<Message>(
                r#"{"type":"presence_update","revision":4,"active_app":"computer","pending_updates":[{"domain":"minecraft","badge":{"symbol":"M","label":"Minecraft"},"count":1,"extra":true}]}"#
            )
            .is_err()
        );
        assert!(!with_pending(vec![item("minecraft", 0)]).valid());
        assert!(!with_pending(vec![item("minecraft", 257)]).valid());
        assert!(!with_pending(vec![item("computer", 1)]).valid());
        assert!(!with_pending(vec![item("face", 1)]).valid());
        assert!(!with_pending(vec![item("attention", 1)]).valid());
        assert!(!with_pending(vec![item("bad_domain", 1)]).valid());
        assert!(!with_pending(vec![item("Minecraft", 1)]).valid());
        assert!(!with_pending(vec![item("minecraft", 1), item("minecraft", 2)]).valid());
        let eight: Vec<_> = (0..8).map(|i| item(&format!("app-{i}"), 1)).collect();
        let max_update = with_pending(eight.clone());
        assert!(max_update.valid());
        assert!(serde_json::to_vec(&max_update).unwrap().len() <= MAX_FRAME);
        let mut nine = eight;
        nine.push(item("app-8", 1));
        assert!(!with_pending(nine).valid());
        let consume = Message::ConsumeDomainUpdates {
            domain: "minecraft".into(),
            turn_id: "turn-1_ok".into(),
        };
        assert!(consume.valid());
        assert_eq!(
            serde_json::from_str::<Message>(&serde_json::to_string(&consume).unwrap()).unwrap(),
            consume
        );
        for bad_domain in [
            "",
            "computer",
            "face",
            "attention",
            "Bad",
            "bad_1",
            &"a".repeat(65),
        ] {
            assert!(
                !Message::ConsumeDomainUpdates {
                    domain: bad_domain.into(),
                    turn_id: "turn-1".into(),
                }
                .valid(),
                "{bad_domain}"
            );
        }
        assert!(
            !Message::ConsumeDomainUpdates {
                domain: "minecraft".into(),
                turn_id: String::new(),
            }
            .valid()
        );
        assert!(
            serde_json::from_str::<Message>(
                r#"{"type":"presence_update","revision":1,"active_app":"a","badge":{"symbol":"A","label":"x","extra":1}}"#
            )
            .is_err()
        );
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
