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
    let mut stream = client
        .get(format!("{base}/api/stream?turn_id={turn_id}"))
        .send()
        .await?
        .error_for_status()?;
    if !stream.status().is_success() {
        return Err("companion stream status".into());
    }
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
                    _ => return Err("uncorrelated companion output".into()),
                };
                output
                    .send(event)
                    .await
                    .map_err(|_| "conversation retired")?;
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
    let (mut send, mut recv) = conversation::accept(&connection, device).await?;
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
        let work = reply(&client, base, &message, &output);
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
