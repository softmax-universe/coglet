//! Secrets travel only through inherited anonymous pipes, never argv/env/files.
use iroh::{EndpointAddr, EndpointId, RelayUrl, SecretKey};
use serde::Deserialize;
use serde_json::{Value, json};
use softmax_hub_link::{
    Result, connect_link,
    conversation::{self, Conversation, Message, write},
    endpoint,
};
use std::collections::VecDeque;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pairing {
    hub: String,
    addresses: Vec<std::net::SocketAddr>,
    relay: Option<String>,
    invite: Option<String>,
}
async fn read(input: &mut BufReader<tokio::io::Stdin>) -> Result<Option<Value>> {
    // Bounded before parsing, including accidental QR/image/clipboard payloads.
    use tokio::io::AsyncReadExt;
    let mut line = Vec::new();
    let count = (&mut *input)
        .take((conversation::MAX_IMAGE_FRAME + 2) as u64)
        .read_until(b'\n', &mut line)
        .await?;
    if count == 0 {
        return Ok(None);
    }
    if count > conversation::MAX_IMAGE_FRAME + 1 || line.last() != Some(&b'\n') {
        return Err("oversized command".into());
    }
    let command: Value = serde_json::from_slice(&line)?;
    if count > 16384 && command["type"] != "conversation_image_turn" {
        return Err("oversized command".into());
    }
    Ok(Some(command))
}
async fn emit(value: Value) -> Result<()> {
    let mut out = tokio::io::stdout();
    out.write_all(format!("{value}\n").as_bytes()).await?;
    out.flush().await?;
    Ok(())
}
async fn run() -> Result<()> {
    let mut input = BufReader::new(tokio::io::stdin());
    let first = read(&mut input).await?.ok_or("missing identity")?;
    let bytes: [u8; 32] = hex::decode(first["key"].as_str().ok_or("missing key")?)?
        .try_into()
        .map_err(|_| "invalid key")?;
    let device = endpoint(SecretKey::from_bytes(&bytes)).await?;
    emit(json!({"state":"ready", "device":device.id().to_string()})).await?;
    // A persistent reader owns partial pipe lines across select cancellation.
    let (commands, mut incoming) = tokio::sync::mpsc::channel(16);
    let reader = tokio::spawn(async move {
        loop {
            match read(&mut input).await {
                Ok(Some(command)) => {
                    if commands.send(Ok(command)).await.is_err() {
                        break;
                    }
                }
                Ok(None) => break,
                Err(error) => {
                    let _ = commands.send(Err(error)).await;
                    break;
                }
            }
        }
    });
    let mut foreground: Option<Message> = None;
    let mut reply_mode: Option<Message> = None;
    while let Some(command) = incoming.recv().await {
        let command = command?;
        if command["type"] == "foreground_changed" {
            if let Ok(message @ Message::ForegroundChanged { .. }) =
                serde_json::from_value::<Message>(command)
                && message.valid()
            {
                foreground = Some(message);
            }
            continue;
        }
        if command["type"] == "reply_mode" {
            if let Ok(message @ Message::ReplyMode { .. }) = serde_json::from_value(command) {
                reply_mode = Some(message);
            }
            continue;
        }
        // Turns are never queued across an offline interval.
        if command.get("type").is_some() {
            continue;
        }
        // The app can send these before it has read `offline`: {} to
        // disconnect, or a token request for the link that just dropped.
        // Anything with more fields is read as a pairing, and fails if broken.
        if let Some(fields) = command.as_object() {
            if fields.is_empty() {
                continue;
            }
            if fields.len() == 1
                && let Some(request) = fields.get("realtime_token")
            {
                let id = request.get("id").and_then(Value::as_str).unwrap_or("");
                emit(json!({"realtime_token":{"id":id,"error":"unavailable"}})).await?;
                continue;
            }
        }
        let pairing: Pairing = serde_json::from_value(command)?;
        let mut addr = EndpointAddr::new(pairing.hub.parse::<EndpointId>()?);
        for a in pairing.addresses {
            addr = addr.with_ip_addr(a);
        }
        if let Some(relay) = pairing.relay {
            addr = addr.with_relay_url(relay.parse::<RelayUrl>()?);
        }
        // Discover/pinned-only addressing is legal; never trust a different hub ID.
        let result = connect_link(&device, addr.clone(), None).await;
        let result = match (result, pairing.invite) {
            (Err(_), Some(invite)) => connect_link(&device, addr.clone(), Some(invite)).await,
            (other, _) => other,
        };
        let link = result.ok();
        let mut conversation =
            match Conversation::connect_offering(&device, addr, &conversation::OFFER_MAC_MOODS)
                .await
            {
                Ok(conversation) => Some(conversation),
                Err(err) if err.downcast_ref::<tokio::time::error::Elapsed>().is_some() => {
                    if let Some(link) = link {
                        link.connection.close(0u32.into(), b"conversation timeout");
                    }
                    emit(json!({"state":"offline"})).await?;
                    continue;
                }
                Err(_) => None,
            };
        if link.is_none() && conversation.is_none() {
            emit(json!({"state":"offline"})).await?;
            continue;
        }
        if let Some(c) = &mut conversation
            && c.version >= 3
            && let Some(snapshot) = &foreground
        {
            write(&mut c.send, snapshot).await?;
        }
        if let Some(c) = &mut conversation
            && c.version >= 5
            && let Some(mode) = &reply_mode
        {
            write(&mut c.send, mode).await?;
        }
        emit(
            json!({"state":"connected", "conversation_version": conversation.as_ref().map(|c| c.version)}),
        )
        .await?;
        let mut active: Option<String> = None;
        // Recently finished/cancelled turns; late frames for them are dropped.
        let mut retired: VecDeque<String> = VecDeque::new();
        let retire = |retired: &mut VecDeque<String>, id: String| {
            if retired.len() == 16 {
                retired.pop_front();
            }
            retired.push_back(id);
        };
        let mut eof = false;
        // Link-scoped tasks never write stdout. Dropping the set cancels all
        // pending requests, and no old receipt can enter the next link's loop.
        let mut tokens = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                Some(result) = tokens.join_next(), if !tokens.is_empty() => {
                    if link.as_ref().is_some_and(|l| l.connection.close_reason().is_some()) {
                        break;
                    }
                    if let Ok(reply) = result {
                        emit(json!({"realtime_token":reply})).await?;
                    }
                },
                _ = async {
                    match &link { Some(link) => { link.connection.closed().await; }, None => std::future::pending().await }
                } => break,
                event = async {
                    match &mut conversation { Some(c) => c.next().await, None => std::future::pending().await }
                } => {
                    let Some(event) = event else { break; };
                    if matches!(&event, Message::PresenceUpdate { .. } | Message::PlacePresence { .. } | Message::SitePresence { .. }) {
                        emit(serde_json::to_value(&event)?).await?;
                        continue;
                    }
                    // v10 progress is advisory. The Mac currently renders its own
                    // busy state; consume it without opening/retiring a turn or
                    // forwarding an unsupported presentation event to the app.
                    if matches!(&event, Message::TurnProgress { .. }) {
                        continue;
                    }
                    let id = match &event {
                        Message::SpeechReply { turn_id, .. } | Message::FaceMood { turn_id, .. } | Message::ConversationError { turn_id }
                        | Message::SpeechAudio { turn_id, .. } | Message::SpeechCaption { turn_id, .. } | Message::TurnDone { turn_id } => turn_id,
                        _ => break,
                    };
                    // A proactive (hub-initiated) turn opens with its first frame.
                    let opening = matches!(&event,
                        Message::SpeechAudio { chunk: 0, seq: 0, .. }
                        | Message::SpeechReply { chunk: 0, .. }
                        | Message::SpeechCaption { chunk: 0, .. }
                        | Message::FaceMood { .. });
                    if active.is_none() && opening && !retired.contains(id) {
                        active = Some(id.clone());
                    }
                    if active.as_ref() == Some(id) {
                        emit(serde_json::to_value(&event)?).await?;
                        let terminal = matches!(&event,
                            Message::TurnDone { .. }
                            | Message::ConversationError { .. }
                            | Message::SpeechReply { final_chunk: true, .. }
                            | Message::SpeechAudio { final_audio: true, final_chunk: true, .. });
                        if terminal {
                            retire(&mut retired, id.clone());
                            active = None;
                        }
                    } else if opening && !retired.contains(id) && let Some(c) = &mut conversation && c.version >= 2 {
                        // Busy: say so, or the hub counts the update as delivered.
                        retire(&mut retired, id.clone());
                        write(&mut c.send, &Message::ConversationCancel { turn_id: id.clone() }).await?;
                    }
                },
                command = incoming.recv() => {
                    let Some(command) = command else { eof = true; break; };
                    let command = command?;
                    if command.get("type").is_some() {
                        let message = serde_json::from_value::<Message>(command);
                        match message {
                            Ok(message @ Message::ForegroundChanged { .. }) if message.valid() => {
                                if let Some(c) = &mut conversation && c.version >= 3 {
                                    write(&mut c.send, &message).await?;
                                }
                                foreground = Some(message);
                            },
                            Ok(message @ Message::ReplyMode { .. }) => {
                                if let Some(c) = &mut conversation && c.version >= 5 {
                                    write(&mut c.send, &message).await?;
                                }
                                reply_mode = Some(message);
                            },
                            Ok(message @ Message::ConversationImageTurn { .. }) if message.valid() && conversation.is_some() => {
                                let Message::ConversationImageTurn { turn_id, .. } = &message else { unreachable!() };
                                let c = conversation.as_mut().unwrap();
                                if c.version < 7 {
                                    emit(serde_json::to_value(Message::ConversationError { turn_id: turn_id.clone() })?).await?;
                                } else {
                                    if let Some(old) = active.replace(turn_id.clone()) {
                                        retire(&mut retired, old.clone());
                                        write(&mut c.send, &Message::ConversationCancel { turn_id: old }).await?;
                                    }
                                    write(&mut c.send, &message).await?;
                                }
                            },
                            Ok(message @ Message::ConversationTurn { .. }) if message.valid() && conversation.is_some() => {
                                if let Message::ConversationTurn { turn_id, .. } = &message
                                    && let Some(old) = active.replace(turn_id.clone()) {
                                        retire(&mut retired, old.clone());
                                        write(&mut conversation.as_mut().unwrap().send, &Message::ConversationCancel { turn_id: old }).await?;
                                    }
                                write(&mut conversation.as_mut().unwrap().send, &message).await?;
                            },
                            Ok(message @ Message::ConsumeDomainUpdates { .. }) if message.valid() && conversation.is_some() => {
                                let Message::ConsumeDomainUpdates { turn_id, .. } = &message else { unreachable!() };
                                let c = conversation.as_mut().unwrap();
                                if c.version >= 4 {
                                    if let Some(old) = active.replace(turn_id.clone()) {
                                        retire(&mut retired, old.clone());
                                        write(&mut c.send, &Message::ConversationCancel { turn_id: old }).await?;
                                    }
                                    write(&mut c.send, &message).await?;
                                } else {
                                    emit(serde_json::to_value(Message::ConversationError { turn_id: turn_id.clone() })?).await?;
                                }
                            },
                            Ok(message @ Message::DismissDomainUpdates { .. }) if message.valid() => {
                                if let Some(c) = &mut conversation && c.version >= 6 {
                                    write(&mut c.send, &message).await?;
                                }
                            },
                            Ok(message @ Message::ConversationCancel { .. }) if message.valid() => {
                                if let Message::ConversationCancel { turn_id } = &message {
                                    retire(&mut retired, turn_id.clone());
                                    if active.as_ref() == Some(turn_id) { active = None; }
                                    // Always forwarded: rejecting or barging in on a proactive
                                    // turn must abort upstream TTS.
                                    if let Some(c) = &mut conversation { write(&mut c.send, &message).await?; }
                                }
                            },
                            _ => {},
                        }
                        continue;
                    }
                    if let Some(request) = command.get("realtime_token") {
                        let id = request.get("id").and_then(Value::as_str).unwrap_or("");
                        let route = request.get("route").and_then(Value::as_str).unwrap_or("");
                        if id.is_empty() || id.len() > 128 || !["openai_realtime", "gemini_live"].contains(&route) {
                            emit(json!({"realtime_token":{"id":id,"error":"invalid_argument"}})).await?;
                            continue;
                        }
                        // Same session that enrolled: it carries the negotiated
                        // version. A router that did not select Router 2.2 refuses
                        // the method locally (no frame sent) -> `unavailable`.
                        // Bound concurrent mints without ever blocking commands.
                        if tokens.len() >= 16 {
                            emit(json!({"realtime_token":{"id":id,"error":"unavailable"}})).await?;
                            continue;
                        }
                        let session = link.as_ref().map(|l| l.session.clone());
                        let (id, route) = (id.to_owned(), route.to_owned());
                        tokens.spawn(async move {
                        let result = async {
                            let session = session.ok_or("no Router session")?;
                            Ok::<_, Box<dyn std::error::Error + Send + Sync>>(session.request(json!({
                            "method":"hub.realtime_token", "target":null, "timeout_ms":10000,
                            "correlation_id": SecretKey::generate().public().to_string()[..32],
                            "params":{"route":route}
                        })).await?)
                        }.await;
                        match result {
                            Ok(reply) if coglet_proto::realtime::valid_result(&reply["result"])
                                && reply["result"]["route"] == route => {
                                let mut receipt = reply["result"].clone();
                                receipt["id"] = json!(id);
                                receipt
                            },
                            _ => json!({"id":id,"error":"unavailable"}),
                        }
                        });
                        continue;
                    }
                    break;
                }
            }
        }
        drop(tokens); // abort mints and discard completed receipts before offline
        drop(conversation); // abort reader; no retained text, chunks, or replay
        if let Some(link) = link {
            link.connection.close(0u32.into(), b"local disconnect");
        }
        if eof {
            break;
        }
        emit(json!({"state":"offline"})).await?;
    }
    reader.abort();
    device.close().await;
    Ok(())
}
#[tokio::main]
async fn main() {
    if run().await.is_err() {
        // Do not print serde errors: input can contain a private invite/key.
        let _ = emit(json!({"state":"failed"})).await;
        std::process::exit(1);
    }
}
