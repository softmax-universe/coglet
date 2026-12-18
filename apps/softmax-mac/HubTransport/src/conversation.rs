//! Private, separately negotiated conversation transport. Never a Router method.
use crate::Result;
use iroh::{
    Endpoint, EndpointAddr,
    endpoint::{Connection, RecvStream, SendStream},
};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub const ALPN: &[u8] = b"softmax/conversation/1";
pub const VERSION_V1: u32 = 1;
pub const VERSION_V2: u32 = 2;
pub const VERSION: u32 = VERSION_V1;
pub const OFFER: [u32; 2] = [VERSION_V1, VERSION_V2];
pub const MAX_FRAME: usize = 16384;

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
    SpeechAudio {
        turn_id: String,
        chunk: u32,
        seq: u32,
        pcm: String,
        final_audio: bool,
        final_chunk: bool,
    },
    TurnDone {
        turn_id: String,
    },
    FaceMood {
        turn_id: String,
        name: String,
        intensity: u32,
        duration_ms: u32,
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
            Self::TurnDone { turn_id } => id(turn_id),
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
                    && pcm
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
                    && (!pcm.is_empty() || (*seq > 0 && *final_audio))
                    && (!final_chunk || *final_audio)
            }
            Self::ConversationTurn { text, turn_id, .. } => {
                id(turn_id) && !text.trim().is_empty() && text.len() <= 4096
            }
            Self::ConversationCancel { turn_id } | Self::ConversationError { turn_id } => {
                id(turn_id)
            }
            Self::SpeechReply {
                turn_id,
                text,
                chunk,
                ..
            } => id(turn_id) && !text.is_empty() && text.len() <= 4096 && *chunk < 64,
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
    w.write_u32(bytes.len() as u32).await?;
    w.write_all(&bytes).await?;
    w.flush().await?;
    Ok(())
}

pub struct Conversation {
    pub version: u32,
    pub connection: Connection,
    pub send: SendStream,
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
        versions: &[u32],
    ) -> Result<Self> {
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            let connection = endpoint.connect(addr, ALPN).await?;
            let (mut send, mut recv) = connection.open_bi().await?;
            write(
                &mut send,
                &Message::Hello {
                    versions: versions.to_vec(),
                },
            )
            .await?;
            let version = match read(&mut recv).await? {
                Message::Selected { version } if versions.contains(&version) => version,
                _ => return Err("conversation negotiation refused".into()),
            };
            let (tx, events) = tokio::sync::mpsc::channel(16);
            let reader = tokio::spawn(async move {
                while let Ok(event) = read(&mut recv).await {
                    if version < VERSION_V2
                        && matches!(
                            event,
                            Message::SpeechAudio { .. } | Message::TurnDone { .. }
                        )
                    {
                        break;
                    }
                    if tx.send(event).await.is_err() {
                        break;
                    }
                }
            });
            Ok(Self {
                version,
                connection,
                send,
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
pub async fn accept(
    connection: &Connection,
    device: iroh::EndpointId,
) -> Result<(SendStream, RecvStream)> {
    if connection.remote_id() != device {
        return Err("unpaired conversation peer".into());
    }
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        let (mut send, mut recv) = connection.accept_bi().await?;
        match read(&mut recv).await? {
            Message::Hello { versions } if versions.contains(&VERSION) => {}
            _ => return Err("conversation negotiation refused".into()),
        }
        write(&mut send, &Message::Selected { version: VERSION }).await?;
        Ok((send, recv))
    })
    .await?
}
/// Versioned companion endpoint, retaining the same authenticated peer fence.
pub async fn accept_versioned(
    connection: &Connection,
    device: iroh::EndpointId,
) -> Result<(SendStream, RecvStream, u32)> {
    if connection.remote_id() != device {
        return Err("unpaired conversation peer".into());
    }
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        let (mut send, mut recv) = connection.accept_bi().await?;
        let version = match read(&mut recv).await? {
            Message::Hello { versions } if versions.contains(&VERSION_V2) => VERSION_V2,
            Message::Hello { versions } if versions.contains(&VERSION_V1) => VERSION_V1,
            _ => return Err("conversation negotiation refused".into()),
        };
        write(&mut send, &Message::Selected { version }).await?;
        Ok((send, recv, version))
    })
    .await?
}
