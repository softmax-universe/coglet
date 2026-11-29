//! Hub-side outbox delivery helpers: committed runtime request -> recorded gateway
//! reply -> exact ordinary `llm.reply` inbox message. No new wire method exists: the
//! caller sends [`Delivery::message`] through the frozen `hub.inbox` operation under
//! the router's own authenticated identity, and the same immutable line is the retry
//! payload after any crash (never a second provider call).
use super::{Gateway, Result, decode_json};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

/// Requests a committed step record handed to the outbox. An aborted attempt hands
/// over nothing, so a refused/failed step can never cause provider I/O.
pub fn committed_requests(record: &Value) -> Vec<Value> {
    if record["status"] != "committed" {
        return Vec::new();
    }
    record["llm_requests"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// One immutable `llm.reply` delivery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delivery {
    /// `hub.inbox` `params.message`: no index (the receiving runtime allocates it).
    pub message: Value,
    /// Exact canonical JSONL line the runtime will append, recorded before delivery.
    pub line: Vec<u8>,
}

impl Gateway {
    /// Build (or, after a restart, replay) the inbox delivery for a request whose
    /// terminal reply is already recorded. `index` is the receiving inbox's next
    /// index. A previously recorded line wins over every argument, so a retry
    /// after a crash is byte-identical and cannot reach a provider.
    #[allow(clippy::too_many_arguments)]
    pub fn reply_delivery(
        &mut self,
        coglet: &str,
        id: &str,
        router: &str,
        message_id: &str,
        seq: u64,
        logical_time: u64,
        index: u64,
    ) -> Result<Delivery> {
        let recorded: Option<Vec<u8>> = self
            .conn
            .query_row(
                "SELECT inbox FROM requests WHERE coglet=? AND id=?",
                params![coglet, id],
                |r| r.get(0),
            )
            .optional()
            .map_err(super::db)?
            .flatten();
        if let Some(line) = recorded {
            let mut message: Value = serde_json::from_slice(&line).map_err(|e| e.to_string())?;
            message
                .as_object_mut()
                .ok_or("recorded inbox line is not an object")?
                .remove("index");
            return Ok(Delivery { message, line });
        }
        let request: Vec<u8> = self
            .conn
            .query_row(
                "SELECT request FROM requests WHERE coglet=? AND id=?",
                params![coglet, id],
                |r| r.get(0),
            )
            .map_err(super::db)?;
        let request: Value = decode_json("llm-request", &request)?;
        let reply: Value = decode_json("llm-reply", &self.replay(coglet, id)?)?;
        let message = json!({"id":message_id,"sender":router,"event":{"source":router,
            "seq":seq,"logical_time":logical_time,"kind":"llm.reply","payload":reply,
            "correlation_id":request["correlation_id"]}});
        let mut indexed = message.clone();
        indexed["index"] = json!(index);
        let mut line = serde_json::to_vec(&indexed).map_err(|e| e.to_string())?;
        line.push(b'\n');
        self.record_inbox(coglet, id, &line)?;
        Ok(Delivery { message, line })
    }
}
