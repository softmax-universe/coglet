//! Immutable pre-I/O message intent, separately confirmed runtime inbox custody.
//! `hub.inbox` allocates the index; a caller prediction is never a recording.
use super::{Gateway, Result, decode_json};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};

pub(crate) fn init(conn: &rusqlite::Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS delivery_intents (
        coglet TEXT NOT NULL, id TEXT NOT NULL, message BLOB NOT NULL,
        PRIMARY KEY(coglet,id));",
    )
    .map_err(super::db)
}

/// Only committed steps hand requests to the outbox.
pub fn committed_requests(record: &Value) -> Vec<Value> {
    if record["status"] != "committed" {
        return Vec::new();
    }
    record["llm_requests"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// Stable `hub.inbox` message, without an index. This is intent, not delivery proof.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delivery {
    pub message: Value,
}

impl Gateway {
    /// Persist an immutable message before I/O. Original-ID retry returns the same
    /// intent, even when the receiver has advanced or confirmation was interrupted.
    pub fn reply_delivery(
        &mut self,
        coglet: &str,
        id: &str,
        router: &str,
        message_id: &str,
        seq: u64,
        logical_time: u64,
    ) -> Result<Delivery> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(super::db)?;
        let old: Option<Vec<u8>> = tx
            .query_row(
                "SELECT message FROM delivery_intents WHERE coglet=? AND id=?",
                params![coglet, id],
                |r| r.get(0),
            )
            .optional()
            .map_err(super::db)?;
        if let Some(bytes) = old {
            let message = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
            return Ok(Delivery { message });
        }
        let (request, reply, inbox): (Vec<u8>, Option<Vec<u8>>, Option<Vec<u8>>) = tx
            .query_row(
                "SELECT request,reply,inbox FROM requests WHERE coglet=? AND id=?",
                params![coglet, id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(super::db)?;
        // Old helper versions retained a predicted index. It is not authoritative
        // confirmation and must not silently become current delivery custody.
        if inbox.is_some() {
            return Err("legacy inbox lacks delivery intent".into());
        }
        let request: Value = decode_json("llm-request", &request)?;
        let reply: Value = decode_json("llm-reply", &reply.ok_or("missing recording")?)?;
        let message = json!({"id":message_id,"sender":router,"event":{"source":router,
            "seq":seq,"logical_time":logical_time,"kind":"llm.reply","payload":reply,
            "correlation_id":request["correlation_id"]}});
        let mut indexed = message.clone();
        indexed["index"] = json!(0);
        super::encode_json("inbox-message", &indexed)?;
        let bytes = serde_json::to_vec(&message).map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT INTO delivery_intents(coglet,id,message) VALUES(?,?,?)",
            params![coglet, id, bytes],
        )
        .map_err(super::db)?;
        tx.commit().map_err(super::db)?;
        Ok(Delivery { message })
    }
}
