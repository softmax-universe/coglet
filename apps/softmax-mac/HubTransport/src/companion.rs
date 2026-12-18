//! Explicit numeric-loopback companion adapter. No proxy, DNS, redirect or retries.
use crate::{
    Result,
    conversation::{self, Message},
};
use iroh::{EndpointId, endpoint::Connection};
use serde_json::json;
use std::{net::SocketAddr, time::Duration};

pub fn loopback_url(value: &str) -> Result<String> {
    let addr: SocketAddr = value
        .strip_prefix("http://")
        .ok_or("use numeric loopback HTTP")?
        .parse()?;
    if !addr.ip().is_loopback() || addr.port() == 0 {
        return Err("use numeric loopback HTTP".into());
    }
    Ok(format!("http://{addr}"))
}

async fn reply(
    client: &reqwest::Client,
    base: &str,
    message: &Message,
    output: &tokio::sync::mpsc::Sender<Message>,
    version: u32,
) -> Result<()> {
    let Message::ConversationTurn {
        text,
        turn_id,
        source,
    } = message
    else {
        return Err("not a turn".into());
    };
    // Subscribe before submitting: the companion cannot race its first chunk.
    let mut request = client.get(format!("{base}/api/stream?turn_id={turn_id}"));
    if version >= 2 {
        request = request.header("x-softmax-conversation-version", "2");
    }
    let mut stream = request.send().await?.error_for_status()?;
    if !stream.status().is_success() {
        return Err("companion stream status".into());
    }
    let pcm = version >= 2
        && stream
            .headers()
            .get("x-softmax-tts")
            .and_then(|v| v.to_str().ok())
            == Some("pcm");
    let response = client
        .post(format!("{base}/api/chat"))
        .json(&json!({"text":text,"turn_id":turn_id,"source":source}))
        .send()
        .await?
        .error_for_status()?;
    if !response.status().is_success() {
        return Err("companion chat status".into());
    }
    drop(response);
    let mut pending = Vec::new();
    let mut next = 0;
    let mut total = 0;
    while let Some(bytes) = stream.chunk().await? {
        total += bytes.len();
        if total > 512 * 1024 {
            return Err("companion stream limit".into());
        }
        for byte in bytes {
            if byte != b'\n' {
                if pending.len() >= conversation::MAX_FRAME {
                    return Err("companion line limit".into());
                }
                pending.push(byte);
                continue;
            }
            let line = std::str::from_utf8(&pending)?.trim();
            // SSE data lines contain one complete private-protocol JSON event.
            if let Some(data) = line.strip_prefix("data:") {
                let event: Message = serde_json::from_str(data.trim())?;
                if !event.valid() {
                    return Err("invalid companion output".into());
                }
                let end = match &event {
                    Message::SpeechReply {
                        turn_id: id,
                        chunk,
                        final_chunk,
                        ..
                    } if id == turn_id && *chunk == next => {
                        next += 1;
                        *final_chunk
                    }
                    Message::FaceMood { turn_id: id, .. } if id == turn_id => false,
                    Message::TurnDone { turn_id: id }
                        if id == turn_id && version >= 2 && next > 0 =>
                    {
                        true
                    }
                    _ => return Err("uncorrelated companion output".into()),
                };
                let streamed = if pcm {
                    if let Message::SpeechReply {
                        turn_id,
                        text,
                        chunk,
                        final_chunk,
                    } = &event
                    {
                        stream_tts(client, base, turn_id, text, *chunk, *final_chunk, output)
                            .await?
                    } else {
                        false
                    }
                } else {
                    false
                };
                if !streamed {
                    output
                        .send(event)
                        .await
                        .map_err(|_| "conversation retired")?;
                }
                if end {
                    return Ok(());
                }
            }
            pending.clear();
        }
    }
    Err("incomplete companion reply".into())
}

/// Single turn in flight. Cancel, supersession and disconnect drop the HTTP
/// futures before any more output can be forwarded; nothing is ever retried.
pub async fn serve(connection: Connection, device: EndpointId, base: &str) -> Result<()> {
    let (mut send, mut recv, version) = conversation::accept_versioned(&connection, device).await?;
    let (tx, mut events) = tokio::sync::mpsc::channel(16);
    let reader = tokio::spawn(async move {
        while let Ok(event) = conversation::read(&mut recv).await {
            if tx.send(event).await.is_err() {
                break;
            }
        }
    });
    struct Reader(tokio::task::JoinHandle<()>);
    impl Drop for Reader {
        fn drop(&mut self) {
            self.0.abort();
        }
    }
    let _reader = Reader(reader);
    // Feature unification enables reqwest TLS through iroh. Supply its ring
    // provider explicitly, without mutating process-global crypto policy.
    // Empty roots are intentional: this adapter accepts only plain loopback HTTP.
    let tls = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()?
    .with_root_certificates(rustls::RootCertStore::empty())
    .with_no_client_auth();
    let client = reqwest::Client::builder()
        .tls_backend_preconfigured(tls)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(60))
        .build()?;
    let mut pending = None;
    loop {
        let message = match pending.take() {
            Some(message) => message,
            None => events.recv().await.ok_or("conversation ended")?,
        };
        let Message::ConversationTurn { ref turn_id, .. } = message else {
            continue;
        };
        let id = turn_id.clone();
        let (output, mut replies) = tokio::sync::mpsc::channel(16);
        let work = reply(&client, base, &message, &output, version);
        tokio::pin!(work);
        loop {
            tokio::select! {
                result = &mut work => {
                    // Completed producer may have queued its final frame.
                    while let Ok(event) = replies.try_recv() { conversation::write(&mut send, &event).await?; }
                    if result.is_err() { conversation::write(&mut send, &Message::ConversationError { turn_id: id.clone() }).await?; }
                    break;
                },
                Some(event) = replies.recv() => {
                    // A complete frame write is never raced against cancellation.
                    conversation::write(&mut send, &event).await?;
                },
                incoming = events.recv() => {
                    match incoming.ok_or("conversation ended")? {
                        next @ Message::ConversationTurn { .. } => pending = Some(next),
                        Message::ConversationCancel { turn_id } if turn_id == id => {},
                        _ => return Err("invalid conversation sequence".into()),
                    }
                    break; // drops HTTP producer AND its remaining output
                },
                _ = connection.closed() => return Ok(()),
            }
        }
    }
}
// RFC 4648, deliberately std-only so helper --locked builds need no new crate.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for part in bytes.chunks(3) {
        let n = (u32::from(part[0]) << 16)
            | (u32::from(*part.get(1).unwrap_or(&0)) << 8)
            | u32::from(*part.get(2).unwrap_or(&0));
        out.push(ALPHABET[((n >> 18) & 63) as usize] as char);
        out.push(ALPHABET[((n >> 12) & 63) as usize] as char);
        out.push(if part.len() > 1 {
            ALPHABET[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if part.len() > 2 {
            ALPHABET[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// Returns false only before publishing any PCM; partial streams must fail closed.
async fn stream_tts(
    client: &reqwest::Client,
    base: &str,
    turn: &str,
    text: &str,
    chunk: u32,
    final_chunk: bool,
    output: &tokio::sync::mpsc::Sender<Message>,
) -> Result<bool> {
    let mut response = client
        .post(format!("{base}/api/voice/tts"))
        .json(&json!({"text": text, "format": "pcm"}))
        .send()
        .await?;
    if response.status() != reqwest::StatusCode::OK
        || response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(';').next())
            .map(str::trim)
            != Some("audio/pcm")
    {
        return Ok(false);
    }
    let mut pending = Vec::new();
    let mut total = 0usize;
    let mut seq = 0u32;
    while let Some(bytes) = response.chunk().await? {
        total += bytes.len();
        if total > 2_000_000 {
            return Err("companion audio limit".into());
        }
        pending.extend_from_slice(&bytes);
        while pending.len() >= 2400 {
            let size = pending.len().min(4800) & !1;
            let pcm = base64(&pending[..size]);
            pending.drain(..size);
            if seq >= 4095 {
                return Err("companion audio sequence limit".into());
            }
            output
                .send(Message::SpeechAudio {
                    turn_id: turn.into(),
                    chunk,
                    seq,
                    pcm,
                    final_audio: false,
                    final_chunk: false,
                })
                .await
                .map_err(|_| "conversation retired")?;
            seq += 1;
        }
    }
    if total == 0 {
        return Ok(false);
    }
    if !total.is_multiple_of(2) {
        return Err("odd companion PCM".into());
    }
    output
        .send(Message::SpeechAudio {
            turn_id: turn.into(),
            chunk,
            seq,
            pcm: base64(&pending),
            final_audio: true,
            final_chunk,
        })
        .await
        .map_err(|_| "conversation retired")?;
    Ok(true)
}
